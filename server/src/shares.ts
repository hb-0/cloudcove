// Public share links (generic files & image host direct links), discrete image variants
// via optional Cloudflare `env.IMAGES` binding with Cache API caching, and dedicated
// long-lived upload tokens for PicGo / external image uploaders.
// Enabled only on R2 or external S3 backends (disabled on DO Blobs fallback).

import { authenticate, type Who } from "./auth";
import { storageBackend } from "./blobs";
import type { Env } from "./env";
import { fail, json, newId, now, P, readJson, sha256hex } from "./http";
import { splitPath } from "./objects";
import {
  accountStub,
  getLibrary,
  ingestFileStream,
  libraryStub,
  mimeType,
  mutateLibrary,
  readFileResponse,
} from "./ops";

export const IMAGE_SCALES = [25, 50, 75, 200] as const;
export const IMAGE_QUALITIES = [75, 90] as const;
export const DEFAULT_VARIANT_QUALITY = 75;
const MAX_SCALED_DIMENSION = 8192;
export const API_TOKEN_PREFIX = "cc_img_";
export const MAX_IMAGE_UPLOAD_BYTES = 32 * 1024 * 1024;
const MAX_EXPIRES_IN_SECONDS = 10 * 365 * 86_400; // 10 years when finite; null = permanent
const SHARE_PUBLIC_MAX_AGE_SECONDS = 300;
const INTERNAL_CACHE_HOST = "https://cloudcove-img-cache.internal";

const IMAGE_EXTS = new Set(["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico", "svg"]);
const IMAGE_MIME_TO_EXT: Record<string, string> = {
  "image/png": "png",
  "image/jpeg": "jpg",
  "image/gif": "gif",
  "image/webp": "webp",
  "image/avif": "avif",
  "image/bmp": "bmp",
  "image/x-icon": "ico",
  "image/vnd.microsoft.icon": "ico",
  "image/svg+xml": "svg",
};
const TRANSFORMABLE_MIMES = new Set(["image/jpeg", "image/png", "image/webp", "image/avif", "image/bmp"]);

const SHARE_DISABLED_MSG = "DO Blobs 存储模式下不支持外链分享与图床功能，请先切换到 R2 或外部 S3 存储";

export interface ShareCapabilities {
  enabled: boolean;
  backend: "r2" | "s3" | "do";
  images_binding: boolean;
  scales: number[];
  qualities: number[];
}

export interface ShareRow {
  id: string;
  user_id: string;
  library_id: string;
  path: string;
  kind: "file" | "image";
  filename: string;
  content_type: string;
  download: number;
  created_at: number;
  expires_at: number | null;
  revoked_at: number | null;
}

export interface ApiTokenRow {
  id: string;
  user_id: string;
  name: string;
  library_id: string;
  prefix: string;
  expires_at: number | null;
  created_at: number;
  last_used_at: number | null;
  revoked_at: number | null;
}

export interface VariantSpec {
  scale: number | null;
  quality: number | null;
  key: string;
}

export function isShareEnabled(env: Env): boolean {
  return storageBackend(env) !== "do";
}

export function requireShareEnabled(env: Env): void {
  if (!isShareEnabled(env)) {
    fail("forbidden", SHARE_DISABLED_MSG);
  }
}

export function shareCapabilities(env: Env): ShareCapabilities {
  return {
    enabled: isShareEnabled(env),
    backend: storageBackend(env),
    images_binding: Boolean(env.IMAGES),
    scales: [...IMAGE_SCALES],
    qualities: [...IMAGE_QUALITIES],
  };
}

function escapeHtmlAttr(s: string): string {
  return s
    .replace(/&/g, "&amp;")
    .replace(/"/g, "&quot;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");
}

function sanitizeFilename(raw: string): string {
  const base = raw.split(/[\\/]/).pop() ?? "image";
  const cleaned = base
    .replace(/[\x00-\x1f\x7f<>:"|?*]/g, "_")
    .replace(/^\.+/, "")
    .trim();
  if (!cleaned) return "image.png";
  if (cleaned.length <= 120) return cleaned;
  const dot = cleaned.lastIndexOf(".");
  if (dot > 0 && cleaned.length - dot <= 12) {
    const ext = cleaned.slice(dot);
    return cleaned.slice(0, 120 - ext.length) + ext;
  }
  return cleaned.slice(0, 120);
}

function extOf(name: string): string {
  const dot = name.lastIndexOf(".");
  return dot >= 0 ? name.slice(dot + 1).toLowerCase() : "";
}

function normalizePrefix(raw: unknown): string {
  if (raw === undefined || raw === null || raw === "") return "";
  if (typeof raw !== "string") fail("bad_request", "目录前缀不合法");
  const trimmed = raw.trim().replace(/^\/+|\/+$/g, "");
  if (!trimmed) return "";
  const segs = splitPath(trimmed);
  if (!segs || segs.length === 0) fail("bad_request", "目录前缀不合法");
  return `${segs!.join("/")}/`;
}

function parseExpiresAt(raw: unknown): number | null {
  if (raw === undefined || raw === null || raw === "" || raw === 0 || raw === "0") {
    return null;
  }
  const secs = typeof raw === "string" ? Number(raw.trim()) : Number(raw);
  if (!Number.isSafeInteger(secs) || secs < 0 || secs > MAX_EXPIRES_IN_SECONDS) {
    fail("bad_request", "有效期参数不合法");
  }
  if (secs === 0) return null;
  return now() + secs * 1000;
}

export function parseVariantParams(url: URL): VariantSpec | null {
  const sRaw = url.searchParams.get("s");
  const qRaw = url.searchParams.get("q");
  if (sRaw === null && qRaw === null) return null;

  let scale: number | null = null;
  if (sRaw !== null && sRaw !== "") {
    if (!/^\d+$/.test(sRaw)) fail("bad_request", "不支持的图片缩放比例参数，允许值: 25, 50, 75, 200");
    const n = Number(sRaw);
    if (!(IMAGE_SCALES as readonly number[]).includes(n)) {
      fail("bad_request", "不支持的图片缩放比例参数，允许值: 25, 50, 75, 200");
    }
    scale = n;
  }

  let quality: number | null = null;
  if (qRaw !== null && qRaw !== "") {
    if (!/^\d+$/.test(qRaw)) fail("bad_request", "不支持的图片质量参数，允许值: 75, 90");
    const n = Number(qRaw);
    if (!(IMAGE_QUALITIES as readonly number[]).includes(n)) {
      fail("bad_request", "不支持的图片质量参数，允许值: 75, 90");
    }
    quality = n;
  }

  if (scale === null && quality === null) return null;
  const effectiveQuality = quality ?? DEFAULT_VARIANT_QUALITY;
  return {
    scale,
    quality: effectiveQuality,
    key: `s${scale ?? "orig"}_q${effectiveQuality}`,
  };
}

function formatShare(row: ShareRow, origin: string) {
  const url = `${origin}/s/${row.id}/${encodeURIComponent(row.filename)}`;
  const isImg = row.kind === "image";
  const transformable = isImg && TRANSFORMABLE_MIMES.has(row.content_type);
  const t = now();
  const active = row.revoked_at === null && (row.expires_at === null || row.expires_at > t);
  const variants: Record<string, string> | null = transformable
    ? Object.fromEntries(IMAGE_SCALES.map((s) => [String(s), `${url}?s=${s}&q=${DEFAULT_VARIANT_QUALITY}`]))
    : null;
  return {
    id: row.id,
    library_id: row.library_id,
    path: row.path,
    kind: row.kind,
    filename: row.filename,
    content_type: row.content_type,
    download: row.download === 1,
    created_at: row.created_at,
    expires_at: row.expires_at,
    revoked_at: row.revoked_at,
    active,
    url,
    markdown: isImg ? `![${row.filename}](${url})` : `[${row.filename}](${url})`,
    html: isImg
      ? `<img src="${url}" alt="${escapeHtmlAttr(row.filename)}" />`
      : `<a href="${url}">${escapeHtmlAttr(row.filename)}</a>`,
    variants,
  };
}

function publicCacheControl(expiresAt: number | null): string {
  if (expiresAt === null) {
    return `public, max-age=${SHARE_PUBLIC_MAX_AGE_SECONDS}, stale-while-revalidate=86400`;
  }
  const remain = Math.max(0, Math.min(SHARE_PUBLIC_MAX_AGE_SECONDS, Math.floor((expiresAt - now()) / 1000)));
  return remain > 0 ? `public, max-age=${remain}` : "no-store";
}

function withHeaders(resp: Response, overrides: Record<string, string>): Response {
  const h = new Headers(resp.headers);
  for (const [k, v] of Object.entries(overrides)) {
    h.set(k, v);
  }
  return new Response(resp.body, { status: resp.status, statusText: resp.statusText, headers: h });
}

function outputFormatFor(sourceMime: string, hasExplicitQuality: boolean): "image/jpeg" | "image/png" | "image/webp" | "image/avif" {
  if (sourceMime === "image/jpeg") return "image/jpeg";
  if (sourceMime === "image/webp") return "image/webp";
  if (sourceMime === "image/avif") return "image/avif";
  if ((sourceMime === "image/png" || sourceMime === "image/bmp") && hasExplicitQuality) {
    return "image/webp";
  }
  return "image/png";
}

function getDefaultCache(): Cache | null {
  try {
    const c = (globalThis as { caches?: { default?: Cache } }).caches?.default;
    return c ?? null;
  } catch {
    return null;
  }
}

function etagMatches(inm: string | null, etag: string): boolean {
  if (!inm) return false;
  return inm.split(",").some((t) => {
    const s = t.trim();
    return s === etag || s === `W/${etag}` || s === "*";
  });
}

// ---- Public share serving: GET / HEAD /s/:token[/:filename] ----

export async function handlePublicShare(
  req: Request,
  env: Env,
  ctx: ExecutionContext,
  token: string,
  url: URL,
): Promise<Response> {
  const m = req.method.toUpperCase();
  if (m !== "GET" && m !== "HEAD") {
    return new Response("Method Not Allowed", { status: 405, headers: { Allow: "GET, HEAD" } });
  }
  requireShareEnabled(env);

  const row = await env.DB.prepare("SELECT * FROM share_links WHERE id = ?").bind(token).first<ShareRow>();
  if (!row || row.revoked_at !== null) {
    return new Response("Not Found", { status: 404, headers: { "Cache-Control": "no-store" } });
  }
  if (row.expires_at !== null && row.expires_at <= now()) {
    return new Response("Share link expired", { status: 410, headers: { "Cache-Control": "no-store" } });
  }

  const forceDownload = url.searchParams.get("download") === "1" || row.download === 1;
  const variant = forceDownload ? null : parseVariantParams(url);

  const libRow = await env.DB.prepare(
    "SELECT id FROM libraries WHERE id = ? AND user_id = ? AND deleted_at IS NULL",
  )
    .bind(row.library_id, row.user_id)
    .first<{ id: string }>();
  if (!libRow) {
    return new Response("Not Found", { status: 404, headers: { "Cache-Control": "no-store" } });
  }

  const segs = splitPath(row.path);
  if (!segs || segs.length === 0) {
    return new Response("Not Found", { status: 404, headers: { "Cache-Control": "no-store" } });
  }

  const head = await libraryStub(env, row.library_id).head();
  const node = await accountStub(env, row.user_id).resolve(head.commit, segs);
  if (!node || node.kind !== "file") {
    return new Response("Not Found", { status: 404, headers: { "Cache-Control": "no-store" } });
  }

  const cacheControl = publicCacheControl(row.expires_at);
  const contentType = mimeType(node.item.name);
  const isHead = m === "HEAD";

  // Serve original directly if no variant requested, downloading, or format is non-transformable (e.g. GIF/SVG/non-image).
  if (!variant || forceDownload || !TRANSFORMABLE_MIMES.has(contentType)) {
    const orig = await readFileResponse(env, row.user_id, node, req, {
      headOnly: isHead,
      download: forceDownload,
    });
    return withHeaders(orig, {
      "Cache-Control": cacheControl,
      ...(variant ? { "X-Image-Variant": "original" } : {}),
    });
  }

  const variantEtag = `"${node.item.sha}-${variant.key}"`;
  const baseHeaders: Record<string, string> = {
    ETag: variantEtag,
    "Cache-Control": cacheControl,
    "X-Content-Type-Options": "nosniff",
    "Content-Security-Policy": "default-src 'none'; sandbox; frame-ancestors 'none'",
  };

  if (etagMatches(req.headers.get("If-None-Match"), variantEtag)) {
    return new Response(null, { status: 304, headers: { ...baseHeaders, "X-Image-Variant": "hit" } });
  }

  const cache = getDefaultCache();
  const cacheReq = new Request(`${INTERNAL_CACHE_HOST}/v1/${node.item.sha}/${variant.key}`);

  if (cache) {
    try {
      const hit = await cache.match(cacheReq);
      if (hit) {
        const hitType = hit.headers.get("Content-Type") ?? contentType;
        const hitLen = hit.headers.get("Content-Length");
        const headers = new Headers({
          ...baseHeaders,
          "Content-Type": hitType,
          "X-Image-Variant": "hit",
          ...(hitLen ? { "Content-Length": hitLen } : {}),
        });
        return new Response(isHead ? null : hit.body, { status: 200, headers });
      }
    } catch {
      // Cache API unavailable in this runtime; continue.
    }
  }

  if (!env.IMAGES) {
    const orig = await readFileResponse(env, row.user_id, node, req, { headOnly: isHead, download: false });
    return withHeaders(orig, {
      "Cache-Control": cacheControl,
      "X-Image-Variant": "original-fallback",
    });
  }

  try {
    // Always fetch full uncached source bytes for transformation (ignore caller Range / If-None-Match).
    const srcResp = await readFileResponse(env, row.user_id, node, new Request(url.toString()), {
      headOnly: false,
      download: false,
    });
    if (!srcResp.body || srcResp.status !== 200) {
      const orig = await readFileResponse(env, row.user_id, node, req, { headOnly: isHead, download: false });
      return withHeaders(orig, { "Cache-Control": cacheControl, "X-Image-Variant": "original-fallback" });
    }

    const srcBytes = new Uint8Array(await srcResp.arrayBuffer());
    const toStream = (b: Uint8Array) =>
      new ReadableStream<Uint8Array>({
        start(c) {
          c.enqueue(b);
          c.close();
        },
      });

    let transformer = env.IMAGES.input(toStream(srcBytes));
    if (variant.scale !== null) {
      const info = await env.IMAGES.info(toStream(srcBytes));
      if (!("width" in info) || !info.width || !info.height) {
        const orig = await readFileResponse(env, row.user_id, node, req, { headOnly: isHead, download: false });
        return withHeaders(orig, { "Cache-Control": cacheControl, "X-Image-Variant": "original-fallback" });
      }
      const targetWidth = Math.max(
        1,
        Math.min(MAX_SCALED_DIMENSION, Math.round((info.width * variant.scale) / 100)),
      );
      // Use `fit: "contain"` so 200% upscaling is permitted (unlike `scale-down`).
      transformer = transformer.transform({ width: targetWidth, fit: "contain" });
    }
    const outFormat = outputFormatFor(contentType, variant.quality !== null);
    const result = await transformer.output({
      format: outFormat,
      ...(variant.quality !== null ? { quality: variant.quality } : {}),
    });
    const outType = result.contentType() || outFormat;
    const bytes = new Uint8Array(await new Response(result.image()).arrayBuffer());

    if (cache) {
      const toCache = new Response(bytes.slice(), {
        status: 200,
        headers: {
          "Content-Type": outType,
          "Content-Length": String(bytes.byteLength),
          "Cache-Control": "public, max-age=31536000, immutable",
        },
      });
      ctx.waitUntil(cache.put(cacheReq, toCache).catch(() => {}));
    }

    return new Response(isHead ? null : bytes, {
      status: 200,
      headers: {
        ...baseHeaders,
        "Content-Type": outType,
        "Content-Length": String(bytes.byteLength),
        "X-Image-Variant": "generated",
      },
    });
  } catch (e) {
    console.warn("image transform failed, falling back to original", e);
    const orig = await readFileResponse(env, row.user_id, node, req, { headOnly: isHead, download: false });
    return withHeaders(orig, {
      "Cache-Control": cacheControl,
      "X-Image-Variant": "original-fallback",
    });
  }
}

// ---- Authenticated Share Management: /v1/shares ----

export async function handleListShares(env: Env, who: Who, url: URL): Promise<Response> {
  const libFilter = url.searchParams.get("library_id");
  const pathFilter = url.searchParams.get("path");
  let rows: ShareRow[];
  if (libFilter && pathFilter !== null) {
    const segs = splitPath(pathFilter);
    if (!segs) fail("bad_request", "路径不合法");
    rows = (
      await env.DB.prepare(
        "SELECT * FROM share_links WHERE user_id = ? AND library_id = ? AND path = ? AND revoked_at IS NULL ORDER BY created_at DESC LIMIT 200",
      )
        .bind(who.user, libFilter, segs!.join("/"))
        .all<ShareRow>()
    ).results;
  } else {
    rows = (
      await env.DB.prepare(
        "SELECT * FROM share_links WHERE user_id = ? AND revoked_at IS NULL ORDER BY created_at DESC LIMIT 200",
      )
        .bind(who.user)
        .all<ShareRow>()
    ).results;
  }
  return json({
    capabilities: shareCapabilities(env),
    shares: rows.map((r) => formatShare(r, url.origin)),
  });
}

export async function handleCreateShare(env: Env, who: Who, req: Request, url: URL): Promise<Response> {
  requireShareEnabled(env);
  const b = await readJson<{
    library_id?: string;
    path?: string;
    expires_in_seconds?: number | null;
    download?: boolean;
  }>(req);

  const libraryId = (b.library_id ?? "").trim();
  if (!libraryId) fail("bad_request", "请指定资料库");
  const segs = splitPath(b.path ?? "");
  if (!segs || segs.length === 0) fail("bad_request", "文件路径不合法");

  await getLibrary(env, who.user, libraryId);
  const head = await libraryStub(env, libraryId).head();
  const node = await accountStub(env, who.user).resolve(head.commit, segs!);
  if (!node) fail("not_found", "文件不存在");
  if (node!.kind !== "file") fail("bad_request", "暂不支持直接分享目录");

  const filename = node!.item.name;
  const contentType = mimeType(filename);
  const kind: "file" | "image" = IMAGE_EXTS.has(extOf(filename)) || contentType.startsWith("image/") ? "image" : "file";
  const expiresAt = parseExpiresAt(b.expires_in_seconds);
  const id = newId("s_");
  const t = now();
  const downloadFlag = b.download === true ? 1 : 0;

  await env.DB.prepare(
    `INSERT INTO share_links (id, user_id, library_id, path, kind, filename, content_type, download, created_at, expires_at)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
  )
    .bind(id, who.user, libraryId, segs!.join("/"), kind, filename, contentType, downloadFlag, t, expiresAt)
    .run();

  const row: ShareRow = {
    id,
    user_id: who.user,
    library_id: libraryId,
    path: segs!.join("/"),
    kind,
    filename,
    content_type: contentType,
    download: downloadFlag,
    created_at: t,
    expires_at: expiresAt,
    revoked_at: null,
  };
  return json({ share: formatShare(row, url.origin) }, 201);
}

export async function handleUpdateShare(env: Env, who: Who, req: Request, id: string, url: URL): Promise<Response> {
  const existing = await env.DB.prepare(
    "SELECT * FROM share_links WHERE id = ? AND user_id = ? AND revoked_at IS NULL",
  )
    .bind(id, who.user)
    .first<ShareRow>();
  if (!existing) fail("not_found", "分享链接不存在");

  const b = await readJson<{ expires_in_seconds?: number | null; download?: boolean }>(req);
  const expiresAt = "expires_in_seconds" in b ? parseExpiresAt(b.expires_in_seconds) : existing!.expires_at;
  const downloadFlag = "download" in b ? (b.download === true ? 1 : 0) : existing!.download;

  await env.DB.prepare("UPDATE share_links SET expires_at = ?, download = ? WHERE id = ? AND user_id = ?")
    .bind(expiresAt, downloadFlag, id, who.user)
    .run();

  return json({
    share: formatShare({ ...existing!, expires_at: expiresAt, download: downloadFlag }, url.origin),
  });
}

export async function handleDeleteShare(env: Env, who: Who, id: string): Promise<Response> {
  const r = await env.DB.prepare(
    "UPDATE share_links SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL",
  )
    .bind(now(), id, who.user)
    .run();
  if (!r.meta.changes) fail("not_found", "分享链接不存在");
  return json({ ok: true });
}

// ---- Image Upload Tokens: /v1/image-tokens ----

function formatApiToken(r: ApiTokenRow) {
  const t = now();
  return {
    id: r.id,
    name: r.name,
    library_id: r.library_id,
    prefix: r.prefix,
    created_at: r.created_at,
    expires_at: r.expires_at,
    last_used_at: r.last_used_at,
    active: r.revoked_at === null && (r.expires_at === null || r.expires_at > t),
  };
}

export async function handleListImageTokens(env: Env, who: Who): Promise<Response> {
  const rows = (
    await env.DB.prepare(
      "SELECT id, user_id, name, library_id, prefix, expires_at, created_at, last_used_at, revoked_at FROM api_tokens WHERE user_id = ? AND revoked_at IS NULL ORDER BY created_at DESC LIMIT 100",
    )
      .bind(who.user)
      .all<ApiTokenRow>()
  ).results;
  return json({
    capabilities: shareCapabilities(env),
    tokens: rows.map(formatApiToken),
  });
}

export async function handleCreateImageToken(env: Env, who: Who, req: Request): Promise<Response> {
  requireShareEnabled(env);
  const b = await readJson<{
    name?: string;
    library_id?: string;
    prefix?: string;
    expires_in_seconds?: number | null;
  }>(req);

  const name = (b.name ?? "").trim() || "PicGo";
  if (name.length > 64) fail("bad_request", "令牌名称过长");
  const libraryId = (b.library_id ?? "").trim();
  if (!libraryId) fail("bad_request", "请指定目标资料库");
  await getLibrary(env, who.user, libraryId);

  const prefix = normalizePrefix(b.prefix);
  const expiresAt = parseExpiresAt(b.expires_in_seconds);
  const id = newId("t_");
  const rawToken = newId(API_TOKEN_PREFIX);
  const tokenHash = await sha256hex(rawToken);
  const t = now();

  await env.DB.prepare(
    `INSERT INTO api_tokens (id, token_hash, user_id, name, library_id, prefix, expires_at, created_at)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
  )
    .bind(id, tokenHash, who.user, name, libraryId, prefix, expiresAt, t)
    .run();

  return json(
    {
      token: rawToken,
      token_info: formatApiToken({
        id,
        user_id: who.user,
        name,
        library_id: libraryId,
        prefix,
        expires_at: expiresAt,
        created_at: t,
        last_used_at: null,
        revoked_at: null,
      }),
    },
    201,
  );
}

export async function handleDeleteImageToken(env: Env, who: Who, id: string): Promise<Response> {
  const r = await env.DB.prepare(
    "UPDATE api_tokens SET revoked_at = ? WHERE id = ? AND user_id = ? AND revoked_at IS NULL",
  )
    .bind(now(), id, who.user)
    .run();
  if (!r.meta.changes) fail("not_found", "上传令牌不存在");
  return json({ ok: true });
}

interface ImageAuthContext {
  who: Who;
  library_id: string | null;
  prefix: string | null;
  token_id: string | null;
}

async function authenticateForImageUpload(env: Env, req: Request, ctx: ExecutionContext): Promise<ImageAuthContext> {
  const auth = req.headers.get("Authorization") ?? "";
  const m = /^Bearer\s+(.+)$/i.exec(auth.trim());
  const bearer = m?.[1]?.trim();

  if (bearer && bearer.startsWith(API_TOKEN_PREFIX)) {
    const hash = await sha256hex(bearer);
    const row = await env.DB.prepare(
      `SELECT t.id, t.user_id, t.name, t.library_id, t.prefix, t.expires_at, t.revoked_at,
              u.username, u.display_name, u.role
       FROM api_tokens t
       JOIN users u ON u.id = t.user_id AND u.deleted_at IS NULL
       WHERE t.token_hash = ?`,
    )
      .bind(hash)
      .first<{
        id: string;
        user_id: string;
        name: string;
        library_id: string;
        prefix: string;
        expires_at: number | null;
        revoked_at: number | null;
        username: string;
        display_name: string;
        role: "admin" | "user";
      }>();
    if (!row || row.revoked_at !== null || (row.expires_at !== null && row.expires_at <= now())) {
      fail("unauthorized", "上传令牌无效或已过期");
    }
    ctx.waitUntil(
      env.DB.prepare("UPDATE api_tokens SET last_used_at = ? WHERE id = ?").bind(now(), row!.id).run().catch(() => {}),
    );
    return {
      who: {
        user: row!.user_id,
        username: row!.username,
        display_name: row!.display_name,
        role: row!.role,
        session: null,
        device: `imgtok-${row!.id}`,
        device_name: row!.name || "ImageUploader",
        via: "bearer",
      },
      library_id: row!.library_id,
      prefix: row!.prefix,
      token_id: row!.id,
    };
  }

  const who = await authenticate(env, req, ctx, { allowBasic: true });
  return { who, library_id: null, prefix: null, token_id: null };
}

// ---- Image Upload API: POST /v1/images/upload (PicGo compatible) ----

export async function handleImageUpload(env: Env, ctx: ExecutionContext, req: Request, url: URL): Promise<Response> {
  requireShareEnabled(env);
  const authCtx = await authenticateForImageUpload(env, req, ctx);
  const who = authCtx.who;
  const account = accountStub(env, who.user);
  if (!(await account.take("requests", 1, P.requests_per_minute, 60_000))) {
    fail("rate_limited", "请求过于频繁，请稍后再试", { retry_after: 10 });
  }

  const reqType = (req.headers.get("Content-Type") ?? "").toLowerCase();
  let libraryId = authCtx.library_id ?? url.searchParams.get("library_id") ?? "";
  let rawPrefix: unknown = authCtx.prefix ?? url.searchParams.get("prefix") ?? "";
  let rawExpires: unknown = url.searchParams.get("expires_in_seconds");
  let filename = "";
  let contentType = "";
  let stream: ReadableStream<Uint8Array> | null = null;

  if (reqType.includes("multipart/form-data")) {
    let form: FormData;
    try {
      form = await req.formData();
    } catch {
      fail("bad_request", "无法解析上传表单");
    }
    if (!authCtx.library_id) {
      const fLib = form!.get("library_id");
      if (typeof fLib === "string" && fLib.trim()) libraryId = fLib.trim();
    }
    if (!authCtx.prefix) {
      const fPrefix = form!.get("prefix");
      if (typeof fPrefix === "string") rawPrefix = fPrefix;
    }
    const fExp = form!.get("expires_in_seconds");
    if (typeof fExp === "string" && fExp.trim() !== "") rawExpires = fExp.trim();

    const candidate = form!.get("file") ?? form!.get("image");
    let picked: File | null = candidate instanceof File ? candidate : null;
    if (!picked) {
      for (const [, v] of form!.entries()) {
        if (v instanceof File) {
          picked = v;
          break;
        }
      }
    }
    if (!picked) fail("bad_request", "未找到上传的图片文件");
    if (picked!.size <= 0) fail("bad_request", "图片文件不能为空");
    if (picked!.size > MAX_IMAGE_UPLOAD_BYTES) fail("too_large", "单张图片不能超过 32 MB");
    filename = sanitizeFilename(picked!.name || "image.png");
    contentType = (picked!.type || "").toLowerCase();
    stream = picked!.stream();
  } else {
    const headerName = req.headers.get("X-Filename");
    let decodedHeaderName = "";
    if (headerName) {
      try {
        decodedHeaderName = decodeURIComponent(headerName);
      } catch {
        decodedHeaderName = headerName;
      }
    }
    filename = sanitizeFilename(url.searchParams.get("filename") ?? (decodedHeaderName || "image.png"));
    contentType = reqType.split(";")[0].trim();
    const cl = req.headers.get("Content-Length");
    if (cl !== null && Number(cl) === 0) fail("bad_request", "图片文件不能为空");
    const len = Number(cl ?? 0);
    if (len > MAX_IMAGE_UPLOAD_BYTES) fail("too_large", "单张图片不能超过 32 MB");
    stream = req.body;
  }

  libraryId = libraryId.trim();
  if (!libraryId) fail("bad_request", "请指定目标资料库");
  await getLibrary(env, who.user, libraryId);

  const prefix = normalizePrefix(rawPrefix);
  const expiresAt = parseExpiresAt(rawExpires);

  let ext = extOf(filename);
  const mappedMime = mimeType(filename);
  const effectiveMime = contentType.startsWith("image/") ? contentType : mappedMime;
  if (!IMAGE_EXTS.has(ext)) {
    const inferredExt = IMAGE_MIME_TO_EXT[effectiveMime];
    if (!inferredExt) {
      fail("bad_request", "仅支持上传图片格式（png/jpg/jpeg/gif/webp/avif/bmp/ico/svg）");
    }
    ext = inferredExt;
    filename = sanitizeFilename(`${filename}.${ext}`);
  }
  const finalMime = mimeType(filename);

  const d = new Date();
  const yyyy = String(d.getUTCFullYear());
  const mm = String(d.getUTCMonth() + 1).padStart(2, "0");
  const shortId = newId("").slice(0, 8);
  const targetPath = `${prefix}${yyyy}/${mm}/${shortId}_${filename}`;
  const segs = splitPath(targetPath);
  if (!segs || segs.length === 0) fail("bad_request", "目标文件路径不合法");

  const ingested = await ingestFileStream(env, who.user, stream, { maxFileBytes: MAX_IMAGE_UPLOAD_BYTES });
  if (ingested.size <= 0) fail("bad_request", "图片文件不能为空");

  await mutateLibrary(
    env,
    ctx,
    who.user,
    libraryId,
    {
      op: "put_file",
      path: segs!,
      createParents: true,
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
      message: `图床上传 ${segs!.join("/")}`,
      source: authCtx.token_id ? "image_api" : who.via === "cookie" ? "web" : "api",
    },
  );

  const shareId = newId("s_");
  const t = now();
  await env.DB.prepare(
    `INSERT INTO share_links (id, user_id, library_id, path, kind, filename, content_type, download, created_at, expires_at)
     VALUES (?, ?, ?, ?, 'image', ?, ?, 0, ?, ?)`,
  )
    .bind(shareId, who.user, libraryId, segs!.join("/"), filename, finalMime, t, expiresAt)
    .run();

  const row: ShareRow = {
    id: shareId,
    user_id: who.user,
    library_id: libraryId,
    path: segs!.join("/"),
    kind: "image",
    filename,
    content_type: finalMime,
    download: 0,
    created_at: t,
    expires_at: expiresAt,
    revoked_at: null,
  };
  const share = formatShare(row, url.origin);
  return json(
    {
      ok: true,
      url: share.url,
      markdown: share.markdown,
      html: share.html,
      variants: share.variants,
      share,
      data: { url: share.url },
    },
    201,
  );
}
