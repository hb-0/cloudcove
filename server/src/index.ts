// CloudCove Worker entrypoint:
//   /          -> Built-in lightweight Web Drive UI
//   /dav/*     -> RFC 4918 WebDAV server (Basic Auth / Bearer / Cookie)
//   /v1/*      -> Multi-user Auth, Drive File API, and CAS Sync API + WebSocket live feed
//   scheduled  -> Hourly maintenance (expired library purge & GC safety net)

import { blobKey, INLINE_BLOB, type Account } from "./account";
import {
  authenticate,
  authenticateWithLibrary,
  changePassword,
  clearCookieHeader,
  loginUser,
  registerUser,
  revokeCurrentSession,
  sessionCookieHeader,
  type Who,
} from "./auth";
import { activeBackendId, applyActiveStorage, storageBackend, withObjects } from "./blobs";
import type { Env } from "./env";
import { decodeBatch, decodeFramed, encodeBatch } from "./framing";
import { detectRequestLang, type Lang } from "./i18n";
import { ApiError, errorResponse, fail, json, now, P, readJson } from "./http";
import type { Moved } from "./library";
import { isKind, isSha, splitPath, verifyObject, type Kind } from "./objects";
import {
  accountStub,
  createLibrary,
  deleteLibrary,
  formatLibrary,
  getLibrary,
  ingestFileStream,
  libraryStub,
  listLibraries,
  mutateLibrary,
  readFileResponse,
  renameLibrary,
  runCronDue,
  syncLibraryIndex,
} from "./ops";
import { pullChanges } from "./pull";
import { renderFavicon } from "./icon";
import { ensureSchema } from "./schema";
import {
  handleCreateImageToken,
  handleCreateShare,
  handleDeleteImageToken,
  handleDeleteShare,
  handleImageUpload,
  handleListImageTokens,
  handleListShares,
  handlePublicShare,
  handleUpdateShare,
  shareCapabilities,
} from "./shares";
import {
  handleAdminStorageCancelJob,
  handleAdminStorageDeleteProfile,
  handleAdminStorageGet,
  handleAdminStorageMigrate,
  handleAdminStoragePurge,
  handleAdminStorageSaveProfile,
  handleAdminStorageSwitch,
  handleAdminStorageTest,
} from "./storage-admin";
import { renderUi } from "./ui";
import { handleWebDav } from "./webdav";

export { Account } from "./account";
export { Blobs } from "./blobs";
export { Library } from "./library";
export { Limiter } from "./limiter";

const FRAMING_OVERHEAD = 64 * 1024;

function isSchemaMissingError(err: unknown): boolean {
  const msg = err instanceof Error ? err.message : String(err ?? "");
  return /no such (table|column)/i.test(msg);
}

export default {
  async fetch(req: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
    const reqStart = performance.now();
    const url = new URL(req.url);
    let schemaMs = 0;
    let storageMs = 0;
    const initStorage = async () => {
      if (needsActiveStorage(url, req.method)) {
        const t0 = performance.now();
        await applyActiveStorage(env);
        storageMs = performance.now() - t0;
      } else {
        withObjects(env);
      }
    };

    try {
      await initStorage();
    } catch (e) {
      if (!isSchemaMissingError(e)) throw e;
      const ts = performance.now();
      await ensureSchema(env.DB);
      schemaMs = performance.now() - ts;
      await initStorage();
    }

    // WebDAV routes manage their own OPTIONS/401/DAV headers.
    if (url.pathname === "/dav" || url.pathname.startsWith("/dav/")) {
      try {
        return await handleWebDav(req, env, ctx);
      } catch (e) {
        if (isSchemaMissingError(e)) {
          await ensureSchema(env.DB);
          return await handleWebDav(req, env, ctx);
        }
        console.error("webdav error", e);
        return new Response("Internal Server Error", { status: 500 });
      }
    }

    if (req.method === "OPTIONS") {
      return handleCorsPreflight(env, req);
    }

    const lang = detectRequestLang(req);
    let resp: Response;
    try {
      resp = await route(req, env, ctx, url, lang, reqStart, schemaMs, storageMs);
    } catch (e) {
      if (isSchemaMissingError(e) && schemaMs === 0) {
        try {
          const ts = performance.now();
          await ensureSchema(env.DB);
          schemaMs = performance.now() - ts;
          await initStorage();
          resp = await route(req, env, ctx, url, lang, reqStart, schemaMs, storageMs);
          return withCors(env, req, harden(resp));
        } catch (retryErr) {
          e = retryErr;
        }
      }
      if (e instanceof ApiError) {
        resp = errorResponse(e, lang);
      } else {
        console.error(e);
        resp = errorResponse(new ApiError("internal", "服务器内部错误"), lang);
      }
    }
    return withCors(env, req, harden(resp));
  },

  async scheduled(_controller: ScheduledController, env: Env, ctx: ExecutionContext) {
    await ensureSchema(env.DB);
    await applyActiveStorage(env, { force: true });
    ctx.waitUntil(runCronDue(env));
  },
} satisfies ExportedHandler<Env>;

function allowedOrigin(env: Env, req: Request): string | null {
  const origin = req.headers.get("Origin");
  if (!origin || !env.ALLOWED_ORIGINS) return null;
  const list = env.ALLOWED_ORIGINS.split(",")
    .map((s) => s.trim().replace(/\/$/, ""))
    .filter(Boolean);
  return list.includes(origin) ? origin : null;
}

function handleCorsPreflight(env: Env, req: Request): Response {
  const origin = allowedOrigin(env, req);
  if (!origin) return new Response(null, { status: 403 });
  return new Response(null, {
    status: 204,
    headers: {
      "Access-Control-Allow-Origin": origin,
      "Access-Control-Allow-Methods": "GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS",
      "Access-Control-Allow-Headers": `Authorization, Content-Type, ${P.headers.protocol}, ${P.headers.client}, ${P.headers.object}`,
      "Access-Control-Max-Age": "86400",
      Vary: "Origin",
    },
  });
}

function needsActiveStorage(url: URL, method: string): boolean {
  const m = method.toUpperCase();
  const parts = url.pathname.split("/").filter(Boolean);
  if ((m === "GET" || m === "HEAD") && (parts.length === 0 || (parts.length === 1 && parts[0] === "favicon.png"))) {
    return false;
  }
  if (parts[0] === "v1" && parts[1] === "auth") return false;
  if (parts[0] === "v1" && parts[1] === "libraries") {
    // Only file content transfer and CAS sync endpoints read/write env.OBJECTS.
    if (parts.length === 2 || parts.length === 3) return false;
    const sub = parts[3];
    const sub2 = parts[4];
    if (sub === "head" || sub === "log" || sub === "history" || sub === "restore" || sub === "live") {
      return false;
    }
    if (
      sub === "fs" &&
      (sub2 === "list" || sub2 === "search" || sub2 === "mkdir" || sub2 === "move" || sub2 === "copy" || sub2 === "entry")
    ) {
      return false;
    }
  }
  return true;
}

function fmtDur(ms: number): string {
  return ms.toFixed(1);
}

async function handleFsListFast(
  req: Request,
  env: Env,
  ctx: ExecutionContext,
  id: string,
  url: URL,
  reqStart: number,
  schemaMs: number,
  storageMs: number,
): Promise<Response> {
  const segs = splitPath(url.searchParams.get("path") ?? "");
  if (!segs) fail("bad_request", "路径不合法");
  const commitParam = url.searchParams.get("commit");

  const { who, library: row, authDesc, dbDesc, authMs, dbMs } = await authenticateWithLibrary(env, req, ctx, id, {
    allowBasic: true,
  });
  const account = accountStub(env, who.user);
  const lib = libraryStub(env, id);

  const doStart = performance.now();
  let head: Awaited<ReturnType<typeof lib.head>>;
  let node: Awaited<ReturnType<typeof account.resolve>>;

  if (commitParam) {
    const [taken, authHead] = await Promise.all([
      account.take("requests", 1, P.requests_per_minute, 60_000),
      lib.head(),
    ]);
    if (!taken) fail("rate_limited", "请求过于频繁，请稍后再试", { retry_after: 10 });
    head = authHead;
    if (!isSha(commitParam) || !(await lib.hasCommit(who.user, commitParam))) fail("not_found", "提交版本不存在");
    node = await account.resolve(commitParam, segs!);
  } else {
    // Speculatively resolve the D1-indexed head (and check rate limit) in the same Account DO RPC
    // in parallel with lib.head(). Fall back only if D1 lags behind a concurrent write.
    const specHead = row.head ?? null;
    const [authHead, spec] = await Promise.all([
      lib.head(),
      account.takeAndResolve(specHead, segs!, 1, P.requests_per_minute, 60_000).then(
        (v) => ({ ok: true as const, v }),
        (e) => ({ ok: false as const, e }),
      ),
    ]);
    if (!spec.ok) throw spec.e;
    if (!spec.v.ok) fail("rate_limited", "请求过于频繁，请稍后再试", { retry_after: 10 });
    head = authHead;
    if (head.commit === specHead) {
      node = spec.v.node;
    } else {
      node = await account.resolve(head.commit, segs!);
    }
  }
  const doMs = performance.now() - doStart;

  if (!node) fail("not_found", "路径不存在");
  if (node!.kind !== "dir") fail("bad_request", "目标不是目录");

  const totalMs = performance.now() - reqStart;
  const serverTiming = [
    `schema;dur=${fmtDur(schemaMs)}${schemaMs === 0 ? ';desc="skipped"' : ""}`,
    `storage;dur=${fmtDur(storageMs)}${storageMs === 0 ? ';desc="skipped"' : ""}`,
    `auth;dur=${fmtDur(authMs)};desc="${authDesc}"`,
    `db;dur=${fmtDur(dbMs)};desc="${dbDesc}"`,
    `do;dur=${fmtDur(doMs)};desc="head+resolve"`,
    `total;dur=${fmtDur(totalMs)}`,
  ].join(", ");

  return json({ path: segs!.join("/"), head, items: node!.items }, 200, { "Server-Timing": serverTiming });
}

function withCors(env: Env, req: Request, resp: Response): Response {
  const origin = allowedOrigin(env, req);
  if (!origin || resp.status === 101) return resp;
  const h = new Headers(resp.headers);
  h.set("Access-Control-Allow-Origin", origin);
  h.set("Access-Control-Expose-Headers", `${P.headers.object}, ETag, Retry-After, Server-Timing`);
  h.append("Vary", "Origin");
  return new Response(resp.body, { status: resp.status, statusText: resp.statusText, headers: h });
}

function harden(resp: Response): Response {
  if (resp.status === 101 || resp.webSocket) return resp;
  if (resp.headers.get("Content-Type")?.startsWith("text/html")) return resp;
  const h = new Headers(resp.headers);
  if (!h.has("X-Content-Type-Options")) h.set("X-Content-Type-Options", "nosniff");
  if (!h.has("Content-Security-Policy")) {
    h.set("Content-Security-Policy", "default-src 'none'; sandbox; frame-ancestors 'none'");
  }
  return new Response(resp.body, { status: resp.status, statusText: resp.statusText, headers: h });
}

async function route(
  req: Request,
  env: Env,
  ctx: ExecutionContext,
  url: URL,
  lang: Lang,
  reqStart: number,
  schemaMs: number,
  storageMs: number,
): Promise<Response> {
  const m = req.method.toUpperCase();
  const parts = url.pathname.split("/").filter(Boolean);
  const is = (method: string, ...pattern: string[]) =>
    m === method && parts.length === pattern.length && pattern.every((p, i) => p === "*" || p === parts[i]);

  // Built-in Web UI & app icon
  if ((m === "GET" || m === "HEAD") && parts.length === 0) {
    return renderUi(env, lang);
  }
  if ((m === "GET" || m === "HEAD") && parts.length === 1 && parts[0] === "favicon.png") {
    return renderFavicon(m === "HEAD");
  }

  // Public share links & image host direct URLs (no auth required; gated by token & R2/S3 mode)
  if ((m === "GET" || m === "HEAD") && parts[0] === "s" && (parts.length === 2 || parts.length === 3)) {
    return handlePublicShare(req, env, ctx, parts[1], url);
  }

  // Image host upload API (supports dedicated `cc_img_` upload tokens or normal auth)
  if (is("POST", "v1", "images", "upload")) {
    return handleImageUpload(env, ctx, req, url);
  }

  // Public status & auth endpoints
  if (is("GET", "v1", "status")) {
    const userCount = await env.DB.prepare("SELECT COUNT(*) AS n FROM users WHERE deleted_at IS NULL").first<{ n: number }>();
    const signupOpen = (env.SIGNUP ?? "closed").toLowerCase() === "open";
    return json({
      ok: true,
      protocol: P.protocol,
      hash_algorithm: P.hash_algorithm,
      storage: storageBackend(env),
      storage_backend: activeBackendId(env),
      shares: shareCapabilities(env),
      signup: signupOpen || (userCount?.n ?? 0) === 0 ? "open" : "closed",
      bootstrap: (userCount?.n ?? 0) === 0,
      limits: {
        max_file_bytes: P.max_file_bytes,
        chunk_threshold: P.chunk_threshold,
        chunk_size: P.chunk_size,
        inline_blob_bytes: P.inline_blob_bytes,
      },
    });
  }

  if (is("POST", "v1", "auth", "register")) {
    const res = await registerUser(env, req);
    return json(res, 201, { "Set-Cookie": sessionCookieHeader(req, res.token) });
  }

  if (is("POST", "v1", "auth", "login")) {
    const res = await loginUser(env, req);
    return json(res, 200, { "Set-Cookie": sessionCookieHeader(req, res.token) });
  }

  // Fast path for folder listing: skips storage lookup, merges session+library D1 query,
  // folds rate limit into Account DO resolve RPC, and returns Server-Timing.
  if (is("GET", "v1", "libraries", "*", "fs", "list")) {
    return handleFsListFast(req, env, ctx, parts[2], url, reqStart, schemaMs, storageMs);
  }

  // Authenticated routes
  const isWs = req.headers.get("Upgrade")?.toLowerCase() === "websocket";
  const who = await authenticate(env, req, ctx, { allowBasic: true, allowQueryToken: isWs });
  const account = accountStub(env, who.user);
  if (!(await account.take("requests", 1, P.requests_per_minute, 60_000))) {
    fail("rate_limited", "请求过于频繁，请稍后再试", { retry_after: 10 });
  }

  if (is("POST", "v1", "auth", "logout")) {
    await revokeCurrentSession(env, who);
    return json({ ok: true }, 200, { "Set-Cookie": clearCookieHeader(req) });
  }

  if (is("POST", "v1", "auth", "password")) {
    const b = await readJson<{ old_password?: string; new_password?: string }>(req);
    await changePassword(env, who.user, b.old_password ?? "", b.new_password ?? "");
    return json({ ok: true });
  }

  if (is("GET", "v1", "me")) {
    const u = await env.DB.prepare(
      "SELECT id, username, display_name, role, quota_bytes, created_at FROM users WHERE id = ? AND deleted_at IS NULL",
    )
      .bind(who.user)
      .first<any>();
    if (!u) fail("not_found", "用户不存在");
    const usage = await account.usage();
    return json({
      user: { ...u, quota_bytes: usage.quota },
      usage,
      storage: storageBackend(env),
      storage_backend: activeBackendId(env),
      shares: shareCapabilities(env),
      webdav_url: `${url.origin}/dav`,
      limits: {
        max_file_bytes: P.max_file_bytes,
        chunk_threshold: P.chunk_threshold,
        chunk_size: P.chunk_size,
      },
    });
  }

  if (is("GET", "v1", "me", "storage")) {
    const libs = await listLibraries(env, who.user);
    const refs = await Promise.all(
      libs.map(async (l) => {
        const r = await libraryStub(env, l.id).snapshotRefs(who.user);
        return { id: l.id, head: r.head, historyCommits: r.historyCommits };
      }),
    );
    const breakdown = await account.storageBreakdown(refs);
    const byId = new Map(breakdown.libraries.map((l) => [l.id, l]));
    return json({
      current: breakdown.current,
      history: breakdown.history,
      reclaimable: breakdown.reclaimable,
      used: breakdown.used,
      quota: breakdown.quota,
      libraries: libs.map((l) => {
        const info = byId.get(l.id);
        return {
          id: l.id,
          name: l.name,
          current_bytes: l.bytes,
          history_bytes: info?.history_bytes ?? 0,
          history_commits: info?.history_commits ?? 0,
        };
      }),
    });
  }

  if (is("POST", "v1", "me", "gc")) {
    const text = await req.text();
    let b: { grace_ms?: number; clear_history?: boolean } = {};
    if (text.trim()) {
      try {
        b = JSON.parse(text) as { grace_ms?: number; clear_history?: boolean };
      } catch {
        fail("bad_request", "请求体不是有效的 JSON");
      }
    }
    const clearHistory = b.clear_history === true;
    let clearedCommits = 0;
    let purgedLibraries = 0;
    if (clearHistory) {
      const libs = (
        await env.DB.prepare("SELECT id, deleted_at FROM libraries WHERE user_id = ? ORDER BY id")
          .bind(who.user)
          .all<{ id: string; deleted_at: number | null }>()
      ).results;
      for (const l of libs) {
        const stub = libraryStub(env, l.id);
        if (l.deleted_at !== null) {
          await stub.purge(who.user);
          await env.DB.prepare("DELETE FROM libraries WHERE id = ? AND user_id = ?").bind(l.id, who.user).run();
          purgedLibraries++;
        } else {
          const res = await stub.clearHistory(who.user);
          clearedCommits += res.clearedCommits;
        }
      }
    }
    const defaultGrace = clearHistory ? 0 : 7 * 86_400_000;
    const graceMs = typeof b.grace_ms === "number" && b.grace_ms >= 0 ? b.grace_ms : defaultGrace;
    const result = await account.runGcNow(who.user, graceMs);
    return json({ ok: true, ...result, clearedCommits, purgedLibraries, usage: await account.usage() });
  }

  if (is("POST", "v1", "admin", "users")) {
    if (who.role !== "admin") fail("forbidden", "仅管理员可创建用户");
    const res = await registerUser(env, req, { asAdmin: true });
    return json({ user: res.user }, 201);
  }

  // Public share links management & image upload tokens
  if (is("GET", "v1", "shares")) return handleListShares(env, who, url);
  if (is("POST", "v1", "shares")) return handleCreateShare(env, who, req, url);
  if (is("PATCH", "v1", "shares", "*")) return handleUpdateShare(env, who, req, parts[2], url);
  if (is("DELETE", "v1", "shares", "*")) return handleDeleteShare(env, who, parts[2]);

  if (is("GET", "v1", "image-tokens")) return handleListImageTokens(env, who);
  if (is("POST", "v1", "image-tokens")) return handleCreateImageToken(env, who, req);
  if (is("DELETE", "v1", "image-tokens", "*")) return handleDeleteImageToken(env, who, parts[2]);

  // Admin storage management & manual migration / purge
  if (parts[0] === "v1" && parts[1] === "admin" && parts[2] === "storage") {
    if (who.role !== "admin") fail("forbidden", "仅管理员可管理存储后端");
    if (is("GET", "v1", "admin", "storage")) return handleAdminStorageGet(env);
    if (is("POST", "v1", "admin", "storage", "profiles")) return handleAdminStorageSaveProfile(env, req);
    if (is("DELETE", "v1", "admin", "storage", "profiles", "*")) return handleAdminStorageDeleteProfile(env, parts[4]);
    if (is("POST", "v1", "admin", "storage", "test")) return handleAdminStorageTest(env, req);
    if (is("POST", "v1", "admin", "storage", "switch")) return handleAdminStorageSwitch(env, req);
    if (is("POST", "v1", "admin", "storage", "migrate")) return handleAdminStorageMigrate(env, req);
    if (is("POST", "v1", "admin", "storage", "purge")) return handleAdminStoragePurge(env, req);
    if (is("POST", "v1", "admin", "storage", "jobs", "cancel")) return handleAdminStorageCancelJob(env, req);
  }

  // Libraries CRUD
  if (is("GET", "v1", "libraries")) {
    return json({ libraries: await listLibraries(env, who.user) });
  }

  if (is("POST", "v1", "libraries")) {
    const b = await readJson<{ name?: string }>(req);
    return json(await createLibrary(env, who.user, b.name ?? ""), 201);
  }

  if (parts[0] === "v1" && parts[1] === "libraries" && parts[2]) {
    return routeLibrary(req, env, ctx, who, account, parts[2], parts.slice(3), url);
  }

  // CAS Objects API (for Rust sync client)
  if (is("POST", "v1", "objects", "missing")) {
    const b = await readJson<{ shas?: unknown }>(req);
    const shas = checkShas(b.shas);
    return json({ missing: await account.missing(shas) });
  }

  if (is("POST", "v1", "objects", "upload")) {
    return handleBatchUpload(req, env, who, account);
  }

  if (is("POST", "v1", "objects", "batch")) {
    const b = await readJson<{ shas?: unknown }>(req);
    return handleBatchDownload(env, who, account, checkShas(b.shas));
  }

  if (is("PUT", "v1", "objects", "*")) {
    return handlePutObject(req, env, who, account, parts[2]);
  }

  if (is("GET", "v1", "objects", "*")) {
    return handleGetObject(env, who, account, parts[2]);
  }

  return fail("not_found", `未知路由 ${m} ${url.pathname}`);
}

async function routeLibrary(
  req: Request,
  env: Env,
  ctx: ExecutionContext,
  who: Who,
  account: DurableObjectStub<Account>,
  id: string,
  rest: string[],
  url: URL,
): Promise<Response> {
  const row = await getLibrary(env, who.user, id);
  const lib = libraryStub(env, id);
  const m = req.method.toUpperCase();
  const r = rest.join("/");

  if (m === "GET" && r === "") {
    const [stats] = row.head ? await account.treeStats([row.head]) : [{ dirs: 0, finder_items: 0 }];
    return json(formatLibrary(row, stats));
  }

  if (m === "PATCH" && r === "") {
    const b = await readJson<{ name?: string }>(req);
    return json(await renameLibrary(env, who.user, id, b.name ?? ""));
  }

  if (m === "DELETE" && r === "") {
    const immediate = url.searchParams.get("immediate") === "1";
    await deleteLibrary(env, who.user, id, immediate);
    return json({ ok: true });
  }

  // ---- Sync protocol endpoints ----

  if (m === "GET" && r === "head") {
    return json(await lib.head());
  }

  if (m === "POST" && r === "head") {
    const b = await readJson<{ expect?: string | null; commit?: string }>(req);
    if (!isSha(b.commit) || !(b.expect === null || isSha(b.expect))) {
      fail("bad_request", "expect 和 commit 必须为合法的 SHA-256");
    }
    return await respondMoved(env, id, await lib.move(who.user, b.expect, b.commit, who.device));
  }

  if (m === "POST" && r === "commit") {
    const bytes = await readBoundedBytes(req, "单次提交不能超过 32 MB");
    let push: { expect: string | null; commit: string };
    let objs: [string, Kind, Uint8Array][];
    try {
      [push, objs] = decodeFramed<{ expect: string | null; commit: string }>(bytes);
    } catch {
      return fail("bad_request", "提交二进制帧格式错误");
    }
    if (!push || !isSha(push.commit) || !(push.expect === null || isSha(push.expect))) {
      fail("bad_request", "expect 和 commit 必须为合法的 SHA-256");
    }
    await storeObjects(env, who, account, objs, bytes.length);
    return await respondMoved(env, id, await lib.move(who.user, push.expect, push.commit, who.device));
  }

  if (m === "POST" && r === "changes") {
    const b = await readJson<{ from?: string | null; to?: string | null; budget?: number }>(req);
    if (!b || !(b.from === null || isSha(b.from)) || !(b.to === undefined || b.to === null || isSha(b.to))) {
      fail("bad_request", "from / to 参数不合法");
    }
    const budget = Number.isSafeInteger(b.budget)
      ? Math.min(Math.max(0, b.budget!), P.max_inline_bytes)
      : P.max_inline_bytes;
    const payload = await pullChanges(env, who.user, account, await lib.head(), b.from, b.to, budget);
    return new Response(payload, { headers: { "Content-Type": "application/octet-stream" } });
  }

  if (m === "GET" && r === "log") {
    const before = Number(url.searchParams.get("before") ?? Number.MAX_SAFE_INTEGER);
    const limit = Math.min(500, Math.max(1, Number(url.searchParams.get("limit") ?? 100)));
    return json({ commits: await lib.log(before, limit) });
  }

  if (m === "POST" && r === "history") {
    const b = await readJson<{ path?: string }>(req);
    const segs = typeof b.path === "string" ? splitPath(b.path) : null;
    if (!segs || segs.length === 0) fail("bad_request", "path 不合法");
    return json({ versions: await lib.history(who.user, segs!.join("/")) });
  }

  if (m === "POST" && r === "history/clear") {
    const cleared = await lib.clearHistory(who.user);
    const gc = await account.runGcNow(who.user, 0);
    return json({
      ok: true,
      clearedCommits: cleared.clearedCommits,
      ...gc,
      usage: await account.usage(),
    });
  }

  if (m === "POST" && r === "restore") {
    const b = await readJson<{ commit?: string }>(req);
    if (!isSha(b.commit)) fail("bad_request", "commit 必须为合法的 SHA-256");
    const res = await lib.restore(who.user, b.commit, who.device, who.device_name);
    if (res.ok && "unchanged" in res) return json(res.head);
    if (res.ok) {
      ctx.waitUntil(
        env.DB.prepare("INSERT INTO audit (user_id, kind, detail, time) VALUES (?, 'restore', ?, ?)")
          .bind(who.user, `${id}:${b.commit.slice(0, 12)}`, now())
          .run(),
      );
    }
    return await respondMoved(env, id, res as Moved);
  }

  if (m === "GET" && r === "live") {
    if (req.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      fail("bad_request", "该端点仅接受 WebSocket 升级请求");
    }
    const wsUrl = new URL(req.url);
    wsUrl.searchParams.set("device", who.device);
    wsUrl.searchParams.set("session", (who.session ?? "").slice(0, 16));
    return lib.fetch(new Request(wsUrl, req));
  }

  // ---- Drive file API (used by Web UI & HTTP clients) ----
  // Note: GET fs/list is handled early in route() via handleFsListFast().

  if (m === "GET" && r === "fs/search") {
    const q = (url.searchParams.get("q") ?? "").trim();
    if (!q) fail("bad_request", "搜索关键词不能为空");
    if (q.length > 200) fail("bad_request", "搜索关键词过长");
    const segs = splitPath(url.searchParams.get("path") ?? "");
    if (!segs) fail("bad_request", "路径不合法");
    const rawLimit = Number(url.searchParams.get("limit") ?? 200);
    const limit = Number.isFinite(rawLimit) ? Math.min(500, Math.max(1, Math.trunc(rawLimit))) : 200;
    const head = await lib.head();
    const res = await account.searchTree(head.commit, segs!, q, limit);
    if (!res) fail("not_found", "路径不存在或不是目录");
    return json({ path: segs!.join("/"), query: q, head, items: res!.items, truncated: res!.truncated });
  }

  if ((m === "GET" || m === "HEAD") && r === "fs/file") {
    const segs = splitPath(url.searchParams.get("path") ?? "");
    if (!segs || segs.length === 0) fail("bad_request", "文件路径不合法");
    const commitParam = url.searchParams.get("commit");
    const head = await lib.head();
    let targetCommit = head.commit;
    if (commitParam) {
      if (!isSha(commitParam) || !(await lib.hasCommit(who.user, commitParam))) fail("not_found", "提交版本不存在");
      targetCommit = commitParam;
    }
    const node = await account.resolve(targetCommit, segs!);
    if (!node) fail("not_found", "文件不存在");
    if (node!.kind !== "file") fail("bad_request", "目标是目录，不能按文件下载");
    return readFileResponse(env, who.user, node!, req, {
      headOnly: m === "HEAD",
      download: url.searchParams.get("download") === "1",
    });
  }

  if (m === "PUT" && r === "fs/file") {
    const segs = splitPath(url.searchParams.get("path") ?? "");
    if (!segs || segs.length === 0) fail("bad_request", "文件路径不合法");
    const createParents = url.searchParams.get("parents") === "1";
    const ingested = await ingestFileStream(env, who.user, req.body);
    const { head, replaced } = await mutateLibrary(
      env,
      ctx,
      who.user,
      id,
      {
        op: "put_file",
        path: segs!,
        createParents,
        item: {
          kind: "file",
          sha: ingested.sha,
          size: ingested.size,
          mtime: now(),
          ...(ingested.chunks ? { chunks: ingested.chunks } : {}),
        },
      },
      {
        device: who.device,
        device_name: who.device_name,
        message: `${replaced_hint(segs!)}`,
        source: who.via === "cookie" ? "web" : "api",
      },
    );
    return json({ ok: true, path: segs!.join("/"), ...ingested, head, replaced }, replaced ? 200 : 201);
  }

  if (m === "POST" && r === "fs/file") {
    const b = await readJson<{ path?: string; chunks?: string; parents?: boolean }>(req);
    const segs = splitPath(b.path ?? "");
    if (!segs || segs.length === 0) fail("bad_request", "文件路径不合法");
    if (!isSha(b.chunks)) fail("bad_request", "chunks 必须为合法的 SHA-256");
    const manifest = await account.getChunks(b.chunks);
    if (!manifest) fail("missing_objects", "分块清单不存在，请重新上传", { missing: [b.chunks] });
    if (manifest!.size > P.max_file_bytes) fail("too_large", "文件超过允许的最大体积");
    const { head, replaced } = await mutateLibrary(
      env,
      ctx,
      who.user,
      id,
      {
        op: "put_file",
        path: segs!,
        createParents: b.parents === true,
        item: {
          kind: "file",
          sha: manifest!.sha,
          size: manifest!.size,
          mtime: now(),
          chunks: b.chunks,
        },
      },
      {
        device: who.device,
        device_name: who.device_name,
        message: `${replaced_hint(segs!)}`,
        source: who.via === "cookie" ? "web" : "api",
      },
    );
    return json(
      { ok: true, path: segs!.join("/"), sha: manifest!.sha, size: manifest!.size, chunks: b.chunks, head, replaced },
      replaced ? 200 : 201,
    );
  }

  if (m === "POST" && r === "fs/mkdir") {
    const b = await readJson<{ path?: string; recursive?: boolean }>(req);
    const segs = splitPath(b.path ?? "");
    if (!segs || segs.length === 0) fail("bad_request", "目录路径不合法");
    const { head } = await mutateLibrary(
      env,
      ctx,
      who.user,
      id,
      { op: "mkdir", path: segs!, recursive: b.recursive === true },
      {
        device: who.device,
        device_name: who.device_name,
        message: `新建目录 ${segs!.join("/")}`,
        source: who.via === "cookie" ? "web" : "api",
      },
    );
    return json({ ok: true, path: segs!.join("/"), head }, 201);
  }

  if (m === "POST" && (r === "fs/move" || r === "fs/copy")) {
    const isMove = r === "fs/move";
    const b = await readJson<{ from?: string; to?: string; to_library?: string; overwrite?: boolean }>(req);
    const from = splitPath(b.from ?? "");
    const to = splitPath(b.to ?? "");
    if (!from || !to || from.length === 0 || to.length === 0) fail("bad_request", "源路径或目标路径不合法");
    const targetLibId = typeof b.to_library === "string" && b.to_library.trim() ? b.to_library.trim() : id;
    const meta = {
      device: who.device,
      device_name: who.device_name,
      message: `${isMove ? "移动" : "复制"} ${from!.join("/")} -> ${to!.join("/")}`,
      source: who.via === "cookie" ? "web" : "api",
    };
    if (targetLibId === id) {
      const { head, replaced } = await mutateLibrary(
        env,
        ctx,
        who.user,
        id,
        { op: isMove ? "move" : "copy", from: from!, to: to!, overwrite: b.overwrite ?? false },
        meta,
      );
      return json({ ok: true, from: from!.join("/"), to: to!.join("/"), to_library: id, head, replaced });
    }
    // Cross-library move/copy: zero byte copying because all libraries share the user's Account DO.
    await getLibrary(env, who.user, targetLibId);
    const srcHead = await lib.head();
    const srcNode = await account.resolve(srcHead.commit, from!);
    if (!srcNode) fail("not_found", "源路径不存在");
    const node =
      srcNode!.kind === "dir"
        ? { kind: "dir" as const, sha: srcNode!.sha }
        : {
            kind: "file" as const,
            sha: srcNode!.item.sha,
            size: srcNode!.item.size,
            ...(srcNode!.item.mtime !== undefined ? { mtime: srcNode!.item.mtime } : {}),
            ...(srcNode!.item.chunks ? { chunks: srcNode!.item.chunks } : {}),
          };
    const dstRes = await mutateLibrary(
      env,
      ctx,
      who.user,
      targetLibId,
      { op: "insert_node", path: to!, node, overwrite: b.overwrite ?? false },
      meta,
    );
    let srcAfter = srcHead;
    if (isMove) {
      srcAfter = (await mutateLibrary(env, ctx, who.user, id, { op: "delete", path: from! }, meta)).head;
    }
    return json({
      ok: true,
      from: from!.join("/"),
      to: to!.join("/"),
      to_library: targetLibId,
      head: srcAfter,
      target_head: dstRes.head,
      replaced: dstRes.replaced,
    });
  }

  if (m === "DELETE" && r === "fs/entry") {
    const segs = splitPath(url.searchParams.get("path") ?? "");
    if (!segs || segs.length === 0) fail("bad_request", "路径不合法");
    const { head } = await mutateLibrary(
      env,
      ctx,
      who.user,
      id,
      { op: "delete", path: segs! },
      {
        device: who.device,
        device_name: who.device_name,
        message: `删除 ${segs!.join("/")}`,
        source: who.via === "cookie" ? "web" : "api",
      },
    );
    return json({ ok: true, path: segs!.join("/"), head });
  }

  return fail("not_found", `未知资料库路由 ${m} /v1/libraries/${id}/${r}`);
}

function replaced_hint(segs: string[]): string {
  return `上传 ${segs.join("/")}`;
}

async function respondMoved(env: Env, id: string, res: Moved): Promise<Response> {
  if (!res.ok) {
    fail(res.code, res.message, {
      ...(res.missing ? { missing: res.missing } : {}),
      ...(res.retry_after ? { retry_after: res.retry_after } : {}),
      ...(res.code === "head_moved" && res.head ? { head: res.head } : {}),
    });
  }
  const ok = res as Extract<Moved, { ok: true }>;
  await syncLibraryIndex(env, id, ok);
  return json(ok.head);
}

function checkShas(shas: unknown): string[] {
  if (!Array.isArray(shas) || shas.length > P.max_shas_per_request || !shas.every(isSha)) {
    fail("bad_request", `shas 必须是最多 ${P.max_shas_per_request} 个合法 SHA-256 的数组`);
  }
  return shas as string[];
}

async function readBoundedBytes(req: Request, tooLargeMsg: string): Promise<Uint8Array> {
  const max = P.max_request_bytes + FRAMING_OVERHEAD;
  if (Number(req.headers.get("Content-Length") ?? 0) > max) fail("too_large", tooLargeMsg);
  const bytes = new Uint8Array(await req.arrayBuffer());
  if (bytes.length > max) fail("too_large", tooLargeMsg);
  return bytes;
}

async function handlePutObject(
  req: Request,
  env: Env,
  who: Who,
  account: DurableObjectStub<Account>,
  sha: string,
): Promise<Response> {
  const kind = req.headers.get(P.headers.object);
  if (!isSha(sha) || !isKind(kind)) fail("bad_request", `请提供合法对象 SHA-256 及 ${P.headers.object} 头`);
  const len = Number(req.headers.get("Content-Length") ?? 0);
  if (len > P.max_request_bytes) fail("too_large", "单个对象最大 32 MB");
  const bytes = new Uint8Array(await req.arrayBuffer());
  if (bytes.length > P.max_request_bytes) fail("too_large", "单个对象最大 32 MB");
  if (!verifyObject(kind as Kind, sha, bytes)) fail("bad_object", "对象内容与 SHA-256 或结构校验不匹配");
  if (!(await account.take("upload", bytes.length, P.upload_bytes_per_hour, 3_600_000))) {
    fail("rate_limited", "上传流量超过限制", { retry_after: 60 });
  }
  if (kind === "blob" && bytes.length > INLINE_BLOB) {
    const bid = activeBackendId(env);
    if (!(await account.reserve(sha, bytes.length, bid))) fail("quota_exceeded", "存储空间已满");
    try {
      await env.OBJECTS.put(blobKey(who.user, sha), bytes);
    } catch (e) {
      await account.release(sha);
      throw e;
    }
    await account.stored(sha, bid);
  } else if (bytes.length > 4 * 1024 * 1024) {
    fail("too_large", "元数据对象最大 4 MB");
  } else if (!(await account.putSmall(sha, kind as Kind, bytes.slice().buffer as ArrayBuffer))) {
    fail("quota_exceeded", "存储空间已满");
  }
  return json({ ok: true });
}

async function handleGetObject(
  env: Env,
  who: Who,
  account: DurableObjectStub<Account>,
  sha: string,
): Promise<Response> {
  if (!isSha(sha)) fail("bad_request", "对象 ID 不合法");
  const [hit] = await account.getSmall([sha]);
  if (hit) {
    return new Response(hit.bytes, {
      headers: {
        [P.headers.object]: hit.kind,
        "Content-Type": "application/octet-stream",
        "Cache-Control": "private, max-age=31536000, immutable",
      },
    });
  }
  const obj = await env.OBJECTS.get(blobKey(who.user, sha));
  if (!obj) fail("not_found", "对象不存在");
  return new Response(obj!.body, {
    headers: {
      [P.headers.object]: "blob",
      "Content-Type": "application/octet-stream",
      "Cache-Control": "private, max-age=31536000, immutable",
    },
  });
}

async function storeObjects(
  env: Env,
  who: Who,
  account: DurableObjectStub<Account>,
  objs: [string, Kind, Uint8Array][],
  totalSize: number,
) {
  if (objs.length > P.max_upload_objects) fail("bad_request", `单次最多上传 ${P.max_upload_objects} 个对象`);
  for (const [sha, kind, bytes] of objs) {
    if (kind !== "blob" && bytes.length > 4 * 1024 * 1024) fail("too_large", "元数据对象最大 4 MB");
    if (!verifyObject(kind, sha, bytes)) fail("bad_object", `对象 ${sha} 校验失败`);
  }
  if (!objs.length) return;
  if (!(await account.take("upload", totalSize, P.upload_bytes_per_hour, 3_600_000))) {
    fail("rate_limited", "上传流量超过限制", { retry_after: 60 });
  }
  const list = objs.map(([sha, kind, bytes]) => ({
    sha,
    kind,
    size: bytes.length,
    ...(kind === "blob" && bytes.length > INLINE_BLOB ? {} : { bytes: bytes.slice().buffer as ArrayBuffer }),
  }));
  const bid = activeBackendId(env);
  const r = await account.accept(list, bid);
  if (!r.ok) fail("quota_exceeded", "存储空间已满");
  const blobs = new Map(objs.map(([s, , b]) => [s, b]));
  if (r.put.length) {
    try {
      await Promise.all(r.put.map((s) => env.OBJECTS.put(blobKey(who.user, s), blobs.get(s)!)));
      await account.storedMany(r.put, bid);
    } catch (e) {
      await Promise.all(r.put.map((s) => account.release(s).catch(() => {})));
      throw e;
    }
  }
}

async function handleBatchUpload(
  req: Request,
  env: Env,
  who: Who,
  account: DurableObjectStub<Account>,
): Promise<Response> {
  const bytes = await readBoundedBytes(req, "批量上传最大 32 MB");
  let objs: [string, Kind, Uint8Array][];
  try {
    objs = decodeBatch(bytes);
  } catch {
    return fail("bad_request", "批量帧格式错误");
  }
  await storeObjects(env, who, account, objs, bytes.length);
  return json({ ok: true, count: objs.length });
}

async function handleBatchDownload(
  env: Env,
  who: Who,
  account: DurableObjectStub<Account>,
  shas: string[],
): Promise<Response> {
  const small = new Map((await account.getSmall(shas)).map((o) => [o.sha, [o.kind, new Uint8Array(o.bytes)] as const]));
  const blobShas = shas.filter((s) => !small.has(s)).slice(0, 32);
  const fetches = new Map(blobShas.map((s) => [s, env.OBJECTS.get(blobKey(who.user, s)).catch(() => null)] as const));

  const taken: [string, Kind, Uint8Array | R2ObjectBody][] = [];
  let size = 0;
  for (const s of shas) {
    const hit = small.get(s);
    let item: [string, Kind, Uint8Array | R2ObjectBody];
    let n: number;
    if (hit) {
      item = [s, hit[0], hit[1]];
      n = hit[1].length;
    } else {
      const p = fetches.get(s);
      if (!p) break;
      const o = await p;
      if (!o) continue;
      item = [s, "blob", o];
      n = o.size;
    }
    if (size > 0 && size + n > P.max_batch_bytes) break;
    size += n;
    taken.push(item);
  }

  const takenSet = new Set(taken.map(([s]) => s));
  for (const [s, p] of fetches) {
    if (!takenSet.has(s)) p.then((o) => o?.body.cancel()).catch(() => {});
  }
  const out: [string, Kind, Uint8Array][] = await Promise.all(
    taken.map(async ([s, k, b]): Promise<[string, Kind, Uint8Array]> => [
      s,
      k,
      b instanceof Uint8Array ? b : new Uint8Array(await b.arrayBuffer()),
    ]),
  );
  return new Response(encodeBatch(out), { headers: { "Content-Type": "application/octet-stream" } });
}
