// RFC 4918 WebDAV (Class 1 & Class 2) protocol handler mapped directly onto
// CloudCove's content-addressed libraries.
//
// Mount layout:
//   /dav                      -> user's libraries as top-level collections
//   /dav/<library>/           -> root of a library
//   /dav/<library>/<path...>  -> directories and files inside the library
//
// Because all trees live in the user's Account DO and objects are deduplicated
// per user, PROPFIND is zero-R2-I/O and both intra-library and cross-library
// MOVE/COPY are O(1) tree pointer operations with zero file data copying.

import type { TreeEntry } from "./account";
import { authenticateBasic, authenticate, type Who } from "./auth";
import type { Env } from "./env";
import { ApiError, now } from "./http";
import type { DavLock } from "./library";
import {
  accountStub,
  createLibrary,
  deleteLibrary,
  getLibraryByName,
  ingestFileStream,
  libraryStub,
  listLibraries,
  mimeType,
  mutateLibrary,
  readFileResponse,
  renameLibrary,
} from "./ops";
import { validName, type Item } from "./objects";

const DAV_PREFIX = "/dav";
const DAV_ALLOW = "OPTIONS, GET, HEAD, PUT, DELETE, MKCOL, MOVE, COPY, PROPFIND, PROPPATCH, LOCK, UNLOCK";

function davHeaders(extra: Record<string, string> = {}): Record<string, string> {
  return {
    DAV: "1, 2",
    "MS-Author-Via": "DAV",
    Allow: DAV_ALLOW,
    ...extra,
  };
}

function unauthorizedDav(): Response {
  return new Response("Authentication required", {
    status: 401,
    headers: davHeaders({
      "WWW-Authenticate": 'Basic realm="CloudCove WebDAV", charset="UTF-8"',
    }),
  });
}

function xmlEscape(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&apos;");
}

function encodeHref(parts: string[], isDir: boolean): string {
  if (parts.length === 0) return `${DAV_PREFIX}/`;
  const encoded = parts.map((p) => encodeURIComponent(p)).join("/");
  return `${DAV_PREFIX}/${encoded}${isDir ? "/" : ""}`;
}

interface ParsedDavPath {
  libName: string | null;
  segments: string[];
}

function parseDavPath(pathname: string): ParsedDavPath | null {
  let rest = pathname;
  if (rest === DAV_PREFIX || rest === `${DAV_PREFIX}/`) {
    return { libName: null, segments: [] };
  }
  if (!rest.startsWith(`${DAV_PREFIX}/`)) return null;
  rest = rest.slice(DAV_PREFIX.length + 1).replace(/\/+$/, "");
  if (!rest) return { libName: null, segments: [] };
  const rawParts = rest.split("/");
  const decoded: string[] = [];
  for (const part of rawParts) {
    let seg: string;
    try {
      seg = decodeURIComponent(part);
    } catch {
      return null;
    }
    if (!validName(seg)) return null;
    decoded.push(seg);
  }
  return { libName: decoded[0], segments: decoded.slice(1) };
}

function parseDepth(raw: string | null, defaultDepth: number): number {
  if (!raw) return defaultDepth;
  const v = raw.trim().toLowerCase();
  if (v === "0") return 0;
  if (v === "1") return 1;
  return Infinity;
}

function parseIfTokens(req: Request): string[] {
  const tokens: string[] = [];
  const lockToken = req.headers.get("Lock-Token");
  if (lockToken) {
    const m = /<([^>]+)>/.exec(lockToken);
    if (m) tokens.push(m[1]);
  }
  const ifHeader = req.headers.get("If");
  if (ifHeader) {
    for (const m of ifHeader.matchAll(/<(urn:uuid:[^>]+)>/gi)) {
      tokens.push(m[1]);
    }
  }
  return tokens;
}

function parseTimeout(raw: string | null): number {
  if (!raw) return 3600;
  const m = /Second-(\d+)/i.exec(raw);
  if (!m) return 3600;
  return Number(m[1]) || 3600;
}

function extractLockOwner(xml: string, fallback: string): string {
  const m = /<(?:[a-z0-9_-]+:)?owner[^>]*>([\s\S]*?)<\/(?:[a-z0-9_-]+:)?owner>/i.exec(xml);
  if (!m) return fallback;
  const text = m[1].replace(/<[^>]+>/g, "").trim();
  return text || fallback;
}

function lockXml(lock: DavLock): string {
  const remaining = Math.max(1, Math.ceil((lock.expires_at - Date.now()) / 1000));
  return `<D:activelock>
  <D:locktype><D:write/></D:locktype>
  <D:lockscope><D:exclusive/></D:lockscope>
  <D:depth>${xmlEscape(lock.depth)}</D:depth>
  <D:owner><D:href>${xmlEscape(lock.owner)}</D:href></D:owner>
  <D:timeout>Second-${remaining}</D:timeout>
  <D:locktoken><D:href>${xmlEscape(lock.token)}</D:href></D:locktoken>
</D:activelock>`;
}

const SUPPORTED_LOCK_XML = `<D:supportedlock>
  <D:lockentry><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockentry>
</D:supportedlock>`;

function propResponseXml(entry: {
  href: string;
  name: string;
  kind: "file" | "dir";
  sha: string;
  size: number;
  mtime: number;
  locks?: DavLock[];
}): string {
  const d = new Date(entry.mtime || Date.now());
  const rfc1123 = d.toUTCString();
  const iso = d.toISOString();
  const fileProps =
    entry.kind === "file"
      ? `<D:getcontentlength>${entry.size}</D:getcontentlength><D:getcontenttype>${xmlEscape(mimeType(entry.name))}</D:getcontenttype>`
      : "";
  const locksXml = entry.locks?.length ? `<D:lockdiscovery>${entry.locks.map(lockXml).join("")}</D:lockdiscovery>` : "<D:lockdiscovery/>";
  return `<D:response>
  <D:href>${xmlEscape(entry.href)}</D:href>
  <D:propstat>
    <D:prop>
      <D:displayname>${xmlEscape(entry.name)}</D:displayname>
      <D:resourcetype>${entry.kind === "dir" ? "<D:collection/>" : ""}</D:resourcetype>
      <D:getlastmodified>${xmlEscape(rfc1123)}</D:getlastmodified>
      <D:creationdate>${xmlEscape(iso)}</D:creationdate>
      <D:getetag>"${xmlEscape(entry.sha)}"</D:getetag>
      ${fileProps}
      ${SUPPORTED_LOCK_XML}
      ${locksXml}
    </D:prop>
    <D:status>HTTP/1.1 200 OK</D:status>
  </D:propstat>
</D:response>`;
}

function multistatus(responses: string[]): Response {
  const body = `<?xml version="1.0" encoding="utf-8"?>\n<D:multistatus xmlns:D="DAV:">\n${responses.join("\n")}\n</D:multistatus>\n`;
  return new Response(body, {
    status: 207,
    headers: davHeaders({ "Content-Type": 'application/xml; charset="utf-8"' }),
  });
}

async function authWebDav(env: Env, req: Request, ctx: ExecutionContext): Promise<Who | null> {
  const authz = req.headers.get("Authorization") ?? "";
  if (authz.startsWith("Basic ")) {
    return authenticateBasic(env, req);
  }
  try {
    return await authenticate(env, req, ctx, { allowBasic: true });
  } catch (e) {
    if (e instanceof ApiError && e.code === "unauthorized") return null;
    throw e;
  }
}

export async function handleWebDav(req: Request, env: Env, ctx: ExecutionContext): Promise<Response> {
  const who = await authWebDav(env, req, ctx);
  if (!who) return unauthorizedDav();

  const url = new URL(req.url);
  const method = req.method.toUpperCase();

  if (method === "OPTIONS") {
    return new Response(null, { status: 200, headers: davHeaders() });
  }

  const parsed = parseDavPath(url.pathname);
  if (!parsed) return new Response("Invalid WebDAV path", { status: 400, headers: davHeaders() });

  const account = accountStub(env, who.user);
  if (!(await account.take("requests", 1, 600, 60_000))) {
    return new Response("Too many requests", { status: 429, headers: davHeaders({ "Retry-After": "10" }) });
  }

  try {
    switch (method) {
      case "PROPFIND":
        return await handlePropfind(req, env, who, parsed);
      case "GET":
      case "HEAD":
        return await handleGetHead(req, env, who, parsed, method === "HEAD");
      case "PUT":
        return await handlePut(req, env, ctx, who, parsed);
      case "MKCOL":
        return await handleMkcol(req, env, ctx, who, parsed);
      case "DELETE":
        return await handleDelete(req, env, ctx, who, parsed);
      case "MOVE":
        return await handleMoveOrCopy(req, env, ctx, who, parsed, true);
      case "COPY":
        return await handleMoveOrCopy(req, env, ctx, who, parsed, false);
      case "PROPPATCH":
        return handleProppatch(url.pathname);
      case "LOCK":
        return await handleLock(req, env, who, parsed);
      case "UNLOCK":
        return await handleUnlock(req, env, who, parsed);
      default:
        return new Response("Method Not Allowed", { status: 405, headers: davHeaders() });
    }
  } catch (e) {
    if (e instanceof ApiError) {
      if (e.code === "quota_exceeded") return new Response(e.message, { status: 507, headers: davHeaders() });
      return new Response(e.message, { status: e.status, headers: davHeaders() });
    }
    throw e;
  }
}

async function handlePropfind(req: Request, env: Env, who: Who, parsed: ParsedDavPath): Promise<Response> {
  const depth = parseDepth(req.headers.get("Depth"), 1);
  const account = accountStub(env, who.user);

  // Root `/dav/` listing all user libraries.
  if (parsed.libName === null) {
    const libs = await listLibraries(env, who.user);
    const responses: string[] = [
      propResponseXml({
        href: encodeHref([], true),
        name: "dav",
        kind: "dir",
        sha: `root-${libs.length}`,
        size: 0,
        mtime: libs.reduce((m, l) => Math.max(m, l.updated), Date.now()),
      }),
    ];
    if (depth >= 1) {
      let budget = 2000;
      for (const lib of libs) {
        if (budget <= 0) break;
        const head = await libraryStub(env, lib.id).head();
        if (depth === 1) {
          responses.push(
            propResponseXml({
              href: encodeHref([lib.name], true),
              name: lib.name,
              kind: "dir",
              sha: head.commit ?? lib.id,
              size: 0,
              mtime: lib.updated,
            }),
          );
          budget--;
        } else {
          const entries = (await account.listTree(head.commit, [], Infinity, budget)) ?? [];
          for (const e of entries) {
            responses.push(entryToXml(lib.name, e, lib.updated));
            budget--;
          }
        }
      }
    }
    return multistatus(responses);
  }

  const libRow = await getLibraryByName(env, who.user, parsed.libName);
  if (!libRow) return new Response("Not Found", { status: 404, headers: davHeaders() });

  const lib = libraryStub(env, libRow.id);
  const head = await lib.head();
  const entries = await account.listTree(head.commit, parsed.segments, depth, 2000);
  if (!entries) return new Response("Not Found", { status: 404, headers: davHeaders() });

  const relPath = parsed.segments.join("/");
  const locks = await lib.activeLocks(who.user, relPath);
  const responses = entries.map((e, idx) => entryToXml(libRow.name, e, libRow.updated_at, idx === 0 ? locks : undefined));
  return multistatus(responses);
}

function entryToXml(libName: string, entry: TreeEntry, fallbackMtime: number, locks?: DavLock[]): string {
  const fullParts = [libName, ...entry.path];
  const displayName = entry.path.length ? entry.path[entry.path.length - 1] : libName;
  return propResponseXml({
    href: encodeHref(fullParts, entry.kind === "dir"),
    name: displayName,
    kind: entry.kind,
    sha: entry.sha,
    size: entry.size,
    mtime: entry.mtime || fallbackMtime,
    locks,
  });
}

async function handleGetHead(
  req: Request,
  env: Env,
  who: Who,
  parsed: ParsedDavPath,
  headOnly: boolean,
): Promise<Response> {
  if (parsed.libName === null) {
    return new Response(headOnly ? null : "CloudCove WebDAV root", {
      status: 200,
      headers: davHeaders({ "Content-Type": "text/plain; charset=utf-8" }),
    });
  }
  const libRow = await getLibraryByName(env, who.user, parsed.libName);
  if (!libRow) return new Response("Not Found", { status: 404, headers: davHeaders() });
  const head = await libraryStub(env, libRow.id).head();
  const node = await accountStub(env, who.user).resolve(head.commit, parsed.segments);
  if (!node) return new Response("Not Found", { status: 404, headers: davHeaders() });
  if (node.kind === "dir") {
    const body = headOnly ? null : node.items.map((it) => `${it.kind === "dir" ? "[DIR] " : ""}${it.name}`).join("\n");
    return new Response(body, {
      status: 200,
      headers: davHeaders({ "Content-Type": "text/plain; charset=utf-8", ETag: `"${node.sha}"` }),
    });
  }
  const resp = await readFileResponse(env, who.user, node, req, { headOnly });
  const h = new Headers(resp.headers);
  for (const [k, v] of Object.entries(davHeaders())) h.set(k, v);
  return new Response(resp.body, { status: resp.status, statusText: resp.statusText, headers: h });
}

async function handlePut(
  req: Request,
  env: Env,
  ctx: ExecutionContext,
  who: Who,
  parsed: ParsedDavPath,
): Promise<Response> {
  if (!parsed.libName || parsed.segments.length === 0) {
    return new Response("Cannot PUT onto a collection root", { status: 405, headers: davHeaders() });
  }
  const libRow = await getLibraryByName(env, who.user, parsed.libName);
  if (!libRow) return new Response("Library not found", { status: 409, headers: davHeaders() });

  const lib = libraryStub(env, libRow.id);
  const relPath = parsed.segments.join("/");
  if (!(await lib.checkLock(who.user, relPath, parseIfTokens(req)))) {
    return new Response("Locked", { status: 423, headers: davHeaders() });
  }

  const ingested = await ingestFileStream(env, who.user, req.body);
  try {
    const { replaced } = await mutateLibrary(
      env,
      ctx,
      who.user,
      libRow.id,
      {
        op: "put_file",
        path: parsed.segments,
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
        device_name: "WebDAV",
        message: `WebDAV 上传 ${relPath}`,
        source: "webdav",
      },
    );
    return new Response(null, {
      status: replaced ? 204 : 201,
      headers: davHeaders({ ETag: `"${ingested.sha}"` }),
    });
  } catch (e) {
    if (e instanceof ApiError) {
      // RFC 4918: PUT whose intermediate parent collection doesn't exist MUST return 409 Conflict.
      if (e.code === "not_found") return new Response(e.message, { status: 409, headers: davHeaders() });
      if (e.code === "conflict") return new Response(e.message, { status: 405, headers: davHeaders() });
    }
    throw e;
  }
}

async function handleMkcol(
  req: Request,
  env: Env,
  ctx: ExecutionContext,
  who: Who,
  parsed: ParsedDavPath,
): Promise<Response> {
  const len = Number(req.headers.get("Content-Length") ?? 0);
  if (len > 0) return new Response("MKCOL body unsupported", { status: 415, headers: davHeaders() });
  if (!parsed.libName) return new Response("Method Not Allowed", { status: 405, headers: davHeaders() });

  // MKCOL `/dav/<new-library>` creates a new library directly.
  if (parsed.segments.length === 0) {
    const existing = await getLibraryByName(env, who.user, parsed.libName);
    if (existing) return new Response("Already exists", { status: 405, headers: davHeaders() });
    await createLibrary(env, who.user, parsed.libName);
    return new Response(null, { status: 201, headers: davHeaders() });
  }

  const libRow = await getLibraryByName(env, who.user, parsed.libName);
  if (!libRow) return new Response("Parent library does not exist", { status: 409, headers: davHeaders() });

  const lib = libraryStub(env, libRow.id);
  const relPath = parsed.segments.join("/");
  if (!(await lib.checkLock(who.user, relPath, parseIfTokens(req)))) {
    return new Response("Locked", { status: 423, headers: davHeaders() });
  }

  try {
    await mutateLibrary(
      env,
      ctx,
      who.user,
      libRow.id,
      { op: "mkdir", path: parsed.segments },
      {
        device: who.device,
        device_name: "WebDAV",
        message: `WebDAV 新建目录 ${relPath}`,
        source: "webdav",
      },
    );
    return new Response(null, { status: 201, headers: davHeaders() });
  } catch (e) {
    if (e instanceof ApiError) {
      if (e.code === "not_found") return new Response(e.message, { status: 409, headers: davHeaders() });
      if (e.code === "conflict") return new Response(e.message, { status: 405, headers: davHeaders() });
    }
    throw e;
  }
}

async function handleDelete(
  req: Request,
  env: Env,
  ctx: ExecutionContext,
  who: Who,
  parsed: ParsedDavPath,
): Promise<Response> {
  if (!parsed.libName) return new Response("Cannot delete WebDAV root", { status: 403, headers: davHeaders() });
  const libRow = await getLibraryByName(env, who.user, parsed.libName);
  if (!libRow) return new Response("Not Found", { status: 404, headers: davHeaders() });

  if (parsed.segments.length === 0) {
    await deleteLibrary(env, who.user, libRow.id);
    return new Response(null, { status: 204, headers: davHeaders() });
  }

  const lib = libraryStub(env, libRow.id);
  const relPath = parsed.segments.join("/");
  if (!(await lib.checkLock(who.user, relPath, parseIfTokens(req)))) {
    return new Response("Locked", { status: 423, headers: davHeaders() });
  }

  await mutateLibrary(
    env,
    ctx,
    who.user,
    libRow.id,
    { op: "delete", path: parsed.segments },
    {
      device: who.device,
      device_name: "WebDAV",
      message: `WebDAV 删除 ${relPath}`,
      source: "webdav",
    },
  );
  return new Response(null, { status: 204, headers: davHeaders() });
}

function parseDestination(req: Request): ParsedDavPath | null {
  const raw = req.headers.get("Destination");
  if (!raw) return null;
  let pathname: string;
  try {
    pathname = new URL(raw, req.url).pathname;
  } catch {
    return null;
  }
  return parseDavPath(pathname);
}

async function handleMoveOrCopy(
  req: Request,
  env: Env,
  ctx: ExecutionContext,
  who: Who,
  src: ParsedDavPath,
  isMove: boolean,
): Promise<Response> {
  if (!src.libName) return new Response("Bad Request", { status: 400, headers: davHeaders() });
  const dst = parseDestination(req);
  if (!dst || !dst.libName) return new Response("Invalid Destination", { status: 400, headers: davHeaders() });

  const overwrite = (req.headers.get("Overwrite") ?? "T").trim().toUpperCase() !== "F";
  const srcLib = await getLibraryByName(env, who.user, src.libName);
  if (!srcLib) return new Response("Not Found", { status: 404, headers: davHeaders() });

  // Renaming a library: MOVE /dav/libA -> /dav/libB
  if (src.segments.length === 0 && dst.segments.length === 0) {
    if (!isMove) return new Response("Cannot COPY whole library at root", { status: 403, headers: davHeaders() });
    const existing = await getLibraryByName(env, who.user, dst.libName);
    if (existing) {
      return new Response("Destination library already exists", {
        status: overwrite ? 409 : 412,
        headers: davHeaders(),
      });
    }
    await renameLibrary(env, who.user, srcLib.id, dst.libName);
    return new Response(null, { status: 201, headers: davHeaders() });
  }

  if (src.segments.length === 0 || dst.segments.length === 0) {
    return new Response("Cannot move/copy between library root and nested path", { status: 409, headers: davHeaders() });
  }

  const dstLib = await getLibraryByName(env, who.user, dst.libName);
  if (!dstLib) return new Response("Destination library not found", { status: 409, headers: davHeaders() });

  const tokens = parseIfTokens(req);
  const srcRel = src.segments.join("/");
  const dstRel = dst.segments.join("/");
  if (isMove && !(await libraryStub(env, srcLib.id).checkLock(who.user, srcRel, tokens))) {
    return new Response("Source Locked", { status: 423, headers: davHeaders() });
  }
  if (!(await libraryStub(env, dstLib.id).checkLock(who.user, dstRel, tokens))) {
    return new Response("Destination Locked", { status: 423, headers: davHeaders() });
  }

  // Case A: Intra-library O(1) tree pointer move/copy
  if (srcLib.id === dstLib.id) {
    const account = accountStub(env, who.user);
    const lib = libraryStub(env, srcLib.id);
    for (let attempt = 0; attempt < 4; attempt++) {
      const head = await lib.head();
      const res = await account.applyMutation(
        head.commit,
        { op: isMove ? "move" : "copy", from: src.segments, to: dst.segments, overwrite },
        {
          device: who.device,
          device_name: "WebDAV",
          message: `WebDAV ${isMove ? "移动" : "复制"} ${srcRel} -> ${dstRel}`,
          source: "webdav",
        },
      );
      if (!res.ok) {
        if (res.code === "precondition_failed") return new Response(res.message, { status: 412, headers: davHeaders() });
        if (res.code === "not_found") {
          // Distinguish missing source (404) vs missing destination parent (409).
          const srcExists = await account.resolve(head.commit, src.segments);
          return new Response(res.message, { status: srcExists ? 409 : 404, headers: davHeaders() });
        }
        return new Response(res.message, { status: res.code === "conflict" ? 409 : 400, headers: davHeaders() });
      }
      const moved = await lib.move(who.user, head.commit, res.commit, who.device);
      if (moved.ok) {
        ctx.waitUntil(
          env.DB.prepare(
            "UPDATE libraries SET head = ?, seq = ?, bytes = ?, files = ?, updated_at = ? WHERE id = ? AND seq < ?",
          )
            .bind(moved.head.commit, moved.head.seq, moved.bytes, moved.files, now(), srcLib.id, moved.head.seq)
            .run(),
        );
        return new Response(null, { status: res.replaced ? 204 : 201, headers: davHeaders() });
      }
      if (moved.code !== "head_moved") {
        return new Response(moved.message, { status: 409, headers: davHeaders() });
      }
    }
    return new Response("Conflict", { status: 409, headers: davHeaders() });
  }

  // Case B: Cross-library O(1) pointer copy/move (same user shares Account DO & R2 object store)
  const account = accountStub(env, who.user);
  const srcHead = await libraryStub(env, srcLib.id).head();
  const srcNode = await account.resolve(srcHead.commit, src.segments);
  if (!srcNode) return new Response("Not Found", { status: 404, headers: davHeaders() });

  const nodePayload: Omit<Item, "name"> =
    srcNode.kind === "dir"
      ? { kind: "dir", sha: srcNode.sha }
      : {
          kind: "file",
          sha: srcNode.item.sha,
          size: srcNode.item.size,
          ...(srcNode.item.mtime !== undefined ? { mtime: srcNode.item.mtime } : {}),
          ...(srcNode.item.chunks ? { chunks: srcNode.item.chunks } : {}),
        };

  const dstLibStub = libraryStub(env, dstLib.id);
  let replaced = false;
  let inserted = false;
  for (let attempt = 0; attempt < 4; attempt++) {
    const dstHead = await dstLibStub.head();
    const res = await account.applyMutation(
      dstHead.commit,
      { op: "insert_node", path: dst.segments, node: nodePayload, overwrite },
      {
        device: who.device,
        device_name: "WebDAV",
        message: `WebDAV 跨库${isMove ? "移动" : "复制"} ${srcLib.name}/${srcRel} -> ${dstRel}`,
        source: "webdav",
      },
    );
    if (!res.ok) {
      if (res.code === "precondition_failed") return new Response(res.message, { status: 412, headers: davHeaders() });
      if (res.code === "not_found") return new Response(res.message, { status: 409, headers: davHeaders() });
      return new Response(res.message, { status: 409, headers: davHeaders() });
    }
    const moved = await dstLibStub.move(who.user, dstHead.commit, res.commit, who.device);
    if (moved.ok) {
      replaced = res.replaced;
      inserted = true;
      ctx.waitUntil(
        env.DB.prepare(
          "UPDATE libraries SET head = ?, seq = ?, bytes = ?, files = ?, updated_at = ? WHERE id = ? AND seq < ?",
        )
          .bind(moved.head.commit, moved.head.seq, moved.bytes, moved.files, now(), dstLib.id, moved.head.seq)
          .run(),
      );
      break;
    }
    if (moved.code !== "head_moved") return new Response(moved.message, { status: 409, headers: davHeaders() });
  }
  if (!inserted) return new Response("Conflict", { status: 409, headers: davHeaders() });

  if (isMove) {
    await mutateLibrary(
      env,
      ctx,
      who.user,
      srcLib.id,
      { op: "delete", path: src.segments },
      {
        device: who.device,
        device_name: "WebDAV",
        message: `WebDAV 跨库移出 ${srcRel} -> ${dstLib.name}/${dstRel}`,
        source: "webdav",
      },
    );
  }
  return new Response(null, { status: replaced ? 204 : 201, headers: davHeaders() });
}

function handleProppatch(pathname: string): Response {
  const xml = `<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
    <D:href>${xmlEscape(pathname)}</D:href>
    <D:propstat>
      <D:prop/>
      <D:status>HTTP/1.1 200 OK</D:status>
    </D:propstat>
  </D:response>
</D:multistatus>`;
  return new Response(xml, {
    status: 207,
    headers: davHeaders({ "Content-Type": 'application/xml; charset="utf-8"' }),
  });
}

async function handleLock(req: Request, env: Env, who: Who, parsed: ParsedDavPath): Promise<Response> {
  if (!parsed.libName) return new Response("Cannot lock WebDAV root", { status: 403, headers: davHeaders() });
  const libRow = await getLibraryByName(env, who.user, parsed.libName);
  if (!libRow) return new Response("Not Found", { status: 404, headers: davHeaders() });

  const lib = libraryStub(env, libRow.id);
  const timeoutSec = parseTimeout(req.headers.get("Timeout"));
  const bodyText = await req.text();

  // Lock refresh: empty body + If header with token
  if (!bodyText.trim()) {
    const tokens = parseIfTokens(req);
    if (!tokens.length) return new Response("Missing lock token", { status: 400, headers: davHeaders() });
    const refreshed = await lib.refreshLock(who.user, tokens[0], timeoutSec);
    if (!refreshed) return new Response("Precondition Failed", { status: 412, headers: davHeaders() });
    const xml = `<?xml version="1.0" encoding="utf-8"?><D:prop xmlns:D="DAV:"><D:lockdiscovery>${lockXml(refreshed)}</D:lockdiscovery></D:prop>`;
    return new Response(xml, {
      status: 200,
      headers: davHeaders({
        "Content-Type": 'application/xml; charset="utf-8"',
        "Lock-Token": `<${refreshed.token}>`,
      }),
    });
  }

  const owner = extractLockOwner(bodyText, who.username);
  const depth = (req.headers.get("Depth") ?? "infinity").trim().toLowerCase() === "0" ? "0" : "infinity";
  const relPath = parsed.segments.join("/");
  const res = await lib.acquireLock(who.user, relPath, owner, depth, timeoutSec);
  if (!res.ok) return new Response("Locked", { status: 423, headers: davHeaders() });

  const xml = `<?xml version="1.0" encoding="utf-8"?><D:prop xmlns:D="DAV:"><D:lockdiscovery>${lockXml(res.lock)}</D:lockdiscovery></D:prop>`;
  return new Response(xml, {
    status: 200,
    headers: davHeaders({
      "Content-Type": 'application/xml; charset="utf-8"',
      "Lock-Token": `<${res.lock.token}>`,
    }),
  });
}

async function handleUnlock(req: Request, env: Env, who: Who, parsed: ParsedDavPath): Promise<Response> {
  if (!parsed.libName) return new Response("Bad Request", { status: 400, headers: davHeaders() });
  const libRow = await getLibraryByName(env, who.user, parsed.libName);
  if (!libRow) return new Response("Not Found", { status: 404, headers: davHeaders() });
  const tokens = parseIfTokens(req);
  if (!tokens.length) return new Response("Missing Lock-Token", { status: 400, headers: davHeaders() });
  const ok = await libraryStub(env, libRow.id).releaseLock(who.user, tokens[0]);
  return new Response(null, { status: ok ? 204 : 409, headers: davHeaders() });
}
