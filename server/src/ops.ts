// Library orchestration, streaming file ingest/chunking, Range downloads,
// CAS mutation retry loop, and hourly Cron maintenance.

import {
  blobKey,
  DAY_MS,
  INLINE_BLOB,
  type Account,
  type CommitMeta,
  type ResolvedNode,
  type TreeMutation,
} from "./account";
import { invalidateLibraryCache, invalidateLibraryCacheById } from "./auth";
import { activeBackendId } from "./blobs";
import type { Env } from "./env";
import { ApiError, fail, newId, now, P } from "./http";
import type { Head, Moved } from "./library";
import { createBlobHasher, encodeChunks, objectSha, validName, type Item } from "./objects";

export const UNDELETE_DAYS = 30;

export interface LibraryRow {
  id: string;
  user_id: string;
  name: string;
  head: string | null;
  seq: number;
  bytes: number;
  files: number;
  created_at: number;
  updated_at: number;
  deleted_at: number | null;
}

export interface LibraryView {
  id: string;
  name: string;
  head: string | null;
  seq: number;
  bytes: number;
  files: number;
  dirs: number;
  finder_items: number;
  created: number;
  updated: number;
}

export function formatLibrary(
  r: LibraryRow,
  stats: { dirs: number; finder_items: number } = { dirs: 0, finder_items: 0 },
): LibraryView {
  return {
    id: r.id,
    name: r.name,
    head: r.head ?? null,
    seq: r.seq ?? 0,
    bytes: r.bytes ?? 0,
    files: r.files ?? 0,
    dirs: stats.dirs,
    finder_items: stats.finder_items,
    created: r.created_at,
    updated: r.updated_at,
  };
}

export const accountStub = (env: Env, user: string) => env.ACCOUNT.get(env.ACCOUNT.idFromName(user));
export const libraryStub = (env: Env, id: string) => env.LIBRARY.get(env.LIBRARY.idFromName(id));

export async function listLibraries(env: Env, user: string): Promise<LibraryView[]> {
  const rows = await env.DB.prepare(
    "SELECT * FROM libraries WHERE user_id = ? AND deleted_at IS NULL ORDER BY created_at ASC",
  )
    .bind(user)
    .all<LibraryRow>();
  if (!rows.results.length) return [];
  const heads = rows.results.map((r) => r.head ?? null);
  const stats = heads.some(Boolean)
    ? await accountStub(env, user).treeStats(heads)
    : heads.map(() => ({ dirs: 0, finder_items: 0 }));
  return rows.results.map((r, i) => formatLibrary(r, stats[i]));
}

export async function getLibrary(env: Env, user: string, id: string): Promise<LibraryRow> {
  const row = await env.DB.prepare("SELECT * FROM libraries WHERE id = ? AND user_id = ? AND deleted_at IS NULL")
    .bind(id, user)
    .first<LibraryRow>();
  if (!row) fail("not_found", "资料库不存在");
  return row!;
}

export async function getLibraryByName(env: Env, user: string, name: string): Promise<LibraryRow | null> {
  return env.DB.prepare(
    "SELECT * FROM libraries WHERE user_id = ? AND name = ? COLLATE NOCASE AND deleted_at IS NULL",
  )
    .bind(user, name)
    .first<LibraryRow>();
}

export async function createLibrary(env: Env, user: string, rawName: string): Promise<LibraryView> {
  const name = rawName.trim();
  if (!validName(name)) fail("bad_request", "资料库名称不合法（不能为空，不能包含 / \\ 等非法字符）");
  const id = newId("l_");
  const t = now();
  try {
    await env.DB.prepare(
      "INSERT INTO libraries (id, user_id, name, head, seq, bytes, files, created_at, updated_at) VALUES (?, ?, ?, NULL, 0, 0, 0, ?, ?)",
    )
      .bind(id, user, name, t, t)
      .run();
  } catch (e) {
    if (/unique|constraint/i.test(String(e))) fail("conflict", "已存在同名资料库");
    throw e;
  }
  return { id, name, head: null, seq: 0, bytes: 0, files: 0, dirs: 0, finder_items: 0, created: t, updated: t };
}

export async function renameLibrary(env: Env, user: string, id: string, rawName: string): Promise<LibraryView> {
  const row = await getLibrary(env, user, id);
  const name = rawName.trim();
  if (!validName(name)) fail("bad_request", "资料库名称不合法");
  const t = now();
  try {
    await env.DB.prepare("UPDATE libraries SET name = ?, updated_at = ? WHERE id = ? AND user_id = ?")
      .bind(name, t, id, user)
      .run();
  } catch (e) {
    if (/unique|constraint/i.test(String(e))) fail("conflict", "已存在同名资料库");
    throw e;
  }
  const [stats] = row.head ? await accountStub(env, user).treeStats([row.head]) : [{ dirs: 0, finder_items: 0 }];
  invalidateLibraryCache(user, id);
  return formatLibrary({ ...row, name, updated_at: t }, stats);
}

export async function deleteLibrary(env: Env, user: string, id: string, immediate = false) {
  const t = now();
  const r = await env.DB.prepare("UPDATE libraries SET deleted_at = ? WHERE id = ? AND user_id = ? AND deleted_at IS NULL")
    .bind(t, id, user)
    .run();
  if (!r.meta.changes) fail("not_found", "资料库不存在");
  invalidateLibraryCache(user, id);
  if (immediate) {
    await libraryStub(env, id).purge(user);
    await env.DB.prepare("DELETE FROM libraries WHERE id = ? AND user_id = ?").bind(id, user).run();
    await accountStub(env, user).scheduleGc(user, 0, true);
  }
}

export async function syncLibraryIndex(env: Env, id: string, moved: Extract<Moved, { ok: true }>) {
  await env.DB.prepare(
    "UPDATE libraries SET head = ?, seq = ?, bytes = ?, files = ?, updated_at = ? WHERE id = ? AND seq < ?",
  )
    .bind(moved.head.commit, moved.head.seq, moved.bytes, moved.files, now(), id, moved.head.seq)
    .run();
  invalidateLibraryCacheById(id);
}

/**
 * Execute a server-side tree mutation (used by Web UI and WebDAV) with automatic
 * retry on concurrent CAS head_moved conflicts.
 */
export async function mutateLibrary(
  env: Env,
  ctx: ExecutionContext,
  user: string,
  libraryId: string,
  mutation: TreeMutation,
  meta: CommitMeta,
): Promise<{ head: Head; replaced: boolean }> {
  const account = accountStub(env, user);
  const lib = libraryStub(env, libraryId);

  for (let attempt = 0; attempt < 4; attempt++) {
    const head = await lib.head();
    const res = await account.applyMutation(head.commit, mutation, meta);
    if (!res.ok) {
      if (res.code === "precondition_failed") throw new ApiError("conflict", res.message);
      fail(res.code, res.message);
    }
    const moved = await lib.move(user, head.commit, res.commit, meta.device);
    if (moved.ok) {
      await syncLibraryIndex(env, libraryId, moved);
      return { head: moved.head, replaced: res.replaced };
    }
    if (moved.code === "head_moved") continue;
    fail(moved.code, moved.message, {
      ...(moved.missing ? { missing: moved.missing } : {}),
      ...(moved.retry_after ? { retry_after: moved.retry_after } : {}),
    });
  }
  fail("head_moved", "并发写入冲突，请稍后重试");
}

// ---- Streaming file ingest (supports arbitrary size with bounded memory) ----

export interface IngestedFile {
  sha: string;
  size: number;
  chunks?: string;
}

async function storeBlob(env: Env, user: string, account: DurableObjectStub<Account>, sha: string, bytes: Uint8Array) {
  if (bytes.length <= INLINE_BLOB) {
    const ok = await account.putSmall(sha, "blob", bytes.slice().buffer as ArrayBuffer);
    if (!ok) fail("quota_exceeded", "存储空间已满");
    return;
  }
  const bid = activeBackendId(env);
  const reserved = await account.reserve(sha, bytes.length, bid);
  if (!reserved) fail("quota_exceeded", "存储空间已满");
  try {
    await env.OBJECTS.put(blobKey(user, sha), bytes);
  } catch (e) {
    await account.release(sha);
    throw e;
  }
  await account.stored(sha, bid);
}

/**
 * Ingest a request body stream into CAS storage:
 * - <= 64 KiB: inline in Account DO SQLite
 * - <= chunkThreshold (32 MiB): single blob in R2 / Blobs DO
 * - > chunkThreshold: sliced into chunkSize (8 MiB) blobs + a `chunks` manifest
 */
export async function ingestFileStream(
  env: Env,
  user: string,
  stream: ReadableStream<Uint8Array> | null,
  opts?: { chunkThreshold?: number; chunkSize?: number; maxFileBytes?: number },
): Promise<IngestedFile> {
  const chunkThreshold = opts?.chunkThreshold ?? P.chunk_threshold;
  const chunkSize = opts?.chunkSize ?? P.chunk_size;
  const maxFileBytes = opts?.maxFileBytes ?? P.max_file_bytes;
  const account = accountStub(env, user);

  if (!stream) {
    const empty = new Uint8Array(0);
    const sha = objectSha("blob", empty);
    await storeBlob(env, user, account, sha, empty);
    return { sha, size: 0 };
  }

  const wholeHasher = createBlobHasher();
  let totalSize = 0;
  let chunked = false;
  const smallParts: Uint8Array[] = [];
  const chunkShas: string[] = [];

  // Active chunk buffer used once `chunked` flips to true.
  let buf = new Uint8Array(0);
  let bufUsed = 0;

  const flushChunk = async (data: Uint8Array) => {
    if (data.length === 0) return;
    const sha = objectSha("blob", data);
    await storeBlob(env, user, account, sha, data);
    chunkShas.push(sha);
  };

  const pushToChunkBuffer = async (part: Uint8Array) => {
    let off = 0;
    while (off < part.length) {
      if (buf.length === 0) buf = new Uint8Array(chunkSize);
      const take = Math.min(chunkSize - bufUsed, part.length - off);
      buf.set(part.subarray(off, off + take), bufUsed);
      bufUsed += take;
      off += take;
      if (bufUsed === chunkSize) {
        await flushChunk(buf);
        buf = new Uint8Array(0);
        bufUsed = 0;
      }
    }
  };

  const reader = stream.getReader();
  try {
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      if (!value || value.length === 0) continue;
      totalSize += value.length;
      if (totalSize > maxFileBytes) fail("too_large", "文件超过允许的最大体积");
      wholeHasher.update(value);

      if (!chunked) {
        smallParts.push(value);
        if (totalSize > chunkThreshold) {
          chunked = true;
          const staged = smallParts.splice(0, smallParts.length);
          for (const p of staged) await pushToChunkBuffer(p);
        }
      } else {
        await pushToChunkBuffer(value);
      }
    }
  } finally {
    reader.releaseLock();
  }

  if (!(await account.take("upload", totalSize, P.upload_bytes_per_hour, 3_600_000))) {
    fail("rate_limited", "上传流量超过每小时限制，请稍后重试", { retry_after: 60 });
  }

  const wholeSha = wholeHasher.digest();

  if (!chunked) {
    const merged = new Uint8Array(totalSize);
    let at = 0;
    for (const p of smallParts) {
      merged.set(p, at);
      at += p.length;
    }
    await storeBlob(env, user, account, wholeSha, merged);
    return { sha: wholeSha, size: totalSize };
  }

  if (bufUsed > 0) {
    await flushChunk(buf.subarray(0, bufUsed));
  }

  const manifestBytes = encodeChunks({
    size: totalSize,
    sha: wholeSha,
    chunks: chunkShas,
    ...(chunkSize !== P.chunk_size ? { chunk_size: chunkSize } : {}),
  });
  const chunksSha = objectSha("chunks", manifestBytes);
  const ok = await account.putSmall(chunksSha, "chunks", manifestBytes.slice().buffer as ArrayBuffer);
  if (!ok) fail("quota_exceeded", "存储空间已满");
  return { sha: wholeSha, size: totalSize, chunks: chunksSha };
}

// ---- File download with HTTP Range & transparent chunk reassembly ----

const MIME_MAP: Record<string, string> = {
  txt: "text/plain; charset=utf-8",
  md: "text/markdown; charset=utf-8",
  json: "application/json; charset=utf-8",
  xml: "application/xml; charset=utf-8",
  csv: "text/csv; charset=utf-8",
  yaml: "text/yaml; charset=utf-8",
  yml: "text/yaml; charset=utf-8",
  js: "text/javascript; charset=utf-8",
  ts: "text/plain; charset=utf-8",
  rs: "text/plain; charset=utf-8",
  py: "text/plain; charset=utf-8",
  css: "text/css; charset=utf-8",
  html: "text/html; charset=utf-8",
  htm: "text/html; charset=utf-8",
  pdf: "application/pdf",
  png: "image/png",
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  gif: "image/gif",
  webp: "image/webp",
  avif: "image/avif",
  bmp: "image/bmp",
  svg: "image/svg+xml",
  ico: "image/x-icon",
  mp4: "video/mp4",
  webm: "video/webm",
  mp3: "audio/mpeg",
  wav: "audio/wav",
  ogg: "audio/ogg",
  zip: "application/zip",
  gz: "application/gzip",
  tar: "application/x-tar",
};

export function mimeType(filename: string): string {
  const dot = filename.lastIndexOf(".");
  if (dot < 0) return "application/octet-stream";
  const ext = filename.slice(dot + 1).toLowerCase();
  return MIME_MAP[ext] ?? "application/octet-stream";
}

function parseRange(header: string | null, total: number): { start: number; end: number } | "invalid" | null {
  if (!header) return null;
  const m = /^bytes=(\d*)-(\d*)$/.exec(header.trim());
  if (!m) return "invalid";
  const [, a, b] = m;
  if (!a && !b) return "invalid";
  if (total === 0) return "invalid";
  let start: number;
  let end: number;
  if (!a) {
    const suffix = Number(b);
    if (!Number.isSafeInteger(suffix) || suffix <= 0) return "invalid";
    start = Math.max(0, total - suffix);
    end = total - 1;
  } else {
    start = Number(a);
    end = b ? Number(b) : total - 1;
    if (!Number.isSafeInteger(start) || !Number.isSafeInteger(end) || start < 0 || start >= total || end < start) {
      return "invalid";
    }
    end = Math.min(end, total - 1);
  }
  return { start, end };
}

function encodeContentDisposition(filename: string, disposition: "attachment" | "inline"): string {
  const asciiFallback = filename.replace(/[^\x20-\x7e]/g, "_").replace(/["\\]/g, "_");
  const encoded = encodeURIComponent(filename);
  return `${disposition}; filename="${asciiFallback}"; filename*=UTF-8''${encoded}`;
}

export async function readFileResponse(
  env: Env,
  user: string,
  node: Extract<ResolvedNode, { kind: "file" }>,
  req: Request,
  opts?: { headOnly?: boolean; download?: boolean; chunkSize?: number },
): Promise<Response> {
  const item: Item = node.item;
  const total = item.size ?? 0;
  const etag = `"${item.sha}"`;
  const lastModified = new Date(node.mtime || Date.now()).toUTCString();

  const headers = new Headers({
    "Content-Type": mimeType(item.name),
    ETag: etag,
    "Last-Modified": lastModified,
    "Accept-Ranges": "bytes",
    "X-Content-Type-Options": "nosniff",
    "Content-Security-Policy": "default-src 'none'; sandbox; frame-ancestors 'none'",
  });
  if (opts?.download) {
    headers.set("Content-Disposition", encodeContentDisposition(item.name, "attachment"));
  }

  const inm = req.headers.get("If-None-Match");
  if (inm && inm.split(",").some((t) => t.trim() === etag || t.trim() === `W/${etag}` || t.trim() === "*")) {
    return new Response(null, { status: 304, headers });
  }

  const rangeHeader = req.headers.get("Range");
  const range = parseRange(rangeHeader, total);
  if (range === "invalid") {
    headers.set("Content-Range", `bytes */${total}`);
    return new Response(null, { status: 416, headers });
  }

  const start = range ? range.start : 0;
  const end = range ? range.end : Math.max(0, total - 1);
  const length = total === 0 ? 0 : end - start + 1;
  const status = range ? 206 : 200;

  headers.set("Content-Length", String(length));
  if (range) headers.set("Content-Range", `bytes ${start}-${end}/${total}`);

  if (opts?.headOnly || length === 0) {
    return new Response(null, { status, headers });
  }

  const account = accountStub(env, user);

  // Case 1: unchunked file (inline in Account DO or single R2 object)
  if (!node.chunks) {
    const inline = await account.small(item.sha, "blob");
    if (inline) {
      return new Response(inline.subarray(start, end + 1), { status, headers });
    }
    const obj = await env.OBJECTS.get(blobKey(user, item.sha), range ? { range: { offset: start, length } } : undefined);
    if (!obj) fail("not_found", "文件内容缺失");
    return new Response(obj!.body, { status, headers });
  }

  // Case 2: chunked file — stream seamlessly across chunk boundaries.
  const manifest = node.chunks;
  const chunkSize = opts?.chunkSize ?? manifest.chunk_size ?? P.chunk_size;
  let pos = start;
  const stopAt = end + 1;

  const stream = new ReadableStream<Uint8Array>({
    async pull(controller) {
      if (pos >= stopAt) {
        controller.close();
        return;
      }
      const chunkIndex = Math.floor(pos / chunkSize);
      if (chunkIndex >= manifest.chunks.length) {
        controller.error(new Error("chunk manifest truncated"));
        return;
      }
      const chunkSha = manifest.chunks[chunkIndex];
      const chunkStart = chunkIndex * chunkSize;
      const chunkTotal = Math.min(chunkSize, total - chunkStart);
      const offsetInChunk = pos - chunkStart;
      const want = Math.min(stopAt - pos, chunkTotal - offsetInChunk);

      const inline = await account.small(chunkSha, "blob");
      if (inline) {
        const slice = inline.subarray(offsetInChunk, offsetInChunk + want);
        pos += slice.length;
        controller.enqueue(slice);
        if (pos >= stopAt) controller.close();
        return;
      }

      const obj = await env.OBJECTS.get(blobKey(user, chunkSha), {
        range: { offset: offsetInChunk, length: want },
      });
      if (!obj) {
        controller.error(new Error(`missing chunk ${chunkSha}`));
        return;
      }
      const bytes = new Uint8Array(await obj.arrayBuffer());
      pos += bytes.length;
      controller.enqueue(bytes);
      if (pos >= stopAt) controller.close();
    },
  });

  return new Response(stream, { status, headers });
}

// ---- Scheduled hourly maintenance ----

export async function runCronDue(env: Env) {
  const t = now();
  const expiredLibs = (
    await env.DB.prepare(
      "SELECT id, user_id FROM libraries WHERE deleted_at IS NOT NULL AND deleted_at < ? LIMIT 200",
    )
      .bind(t - UNDELETE_DAYS * DAY_MS)
      .all<{ id: string; user_id: string }>()
  ).results;

  const byUser = new Map<string, string[]>();
  for (const l of expiredLibs) {
    byUser.set(l.user_id, [...(byUser.get(l.user_id) ?? []), l.id]);
  }
  for (const [user, ids] of [...byUser].slice(0, 10)) {
    await accountStub(env, user).dropLibraries(user, ids);
  }

  const lateUsers = (
    await env.DB.prepare(
      "SELECT id FROM users WHERE deleted_at IS NULL AND created_at < ? AND (gc_at IS NULL OR gc_at < ?) ORDER BY gc_at LIMIT 15",
    )
      .bind(t - 2 * DAY_MS, t - 2 * DAY_MS)
      .all<{ id: string }>()
  ).results;
  for (const u of lateUsers) {
    await accountStub(env, u.id).scheduleGc(u.id);
  }
}
