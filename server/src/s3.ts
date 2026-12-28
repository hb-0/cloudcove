// Minimal S3-compatible object store adapter (AWS SigV4, zero external dependencies).
// Works with Backblaze B2, Oracle OCI Object Storage, Cloudflare R2, AWS S3, MinIO, etc.
// Only implements the `R2Bucket` subset CloudCove uses: `put`, `get` (with range), `head`, and `delete`.

import { createHash, createHmac } from "node:crypto";
import type { Env } from "./env";

const EMPTY_SHA256 = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const DELETE_BATCH_LIMIT = 500;
export const DEFAULT_S3_PREFIX = "cloudcove/";

export interface S3Profile {
  id: string;
  name: string;
  endpoint: string;
  bucket: string;
  prefix: string;
  region: string;
  access_key_id: string;
  secret_access_key: string;
  force_path_style: boolean;
}

export type S3ConfigInput = Pick<
  S3Profile,
  "endpoint" | "bucket" | "prefix" | "region" | "access_key_id" | "secret_access_key" | "force_path_style"
>;

interface S3Config {
  endpoint: URL;
  basePath: string;
  bucket: string;
  prefix: string;
  region: string;
  accessKeyId: string;
  secretAccessKey: string;
  forcePathStyle: boolean;
}

const s3Buckets = new WeakSet<object>();
export const isS3Bucket = (b: unknown): boolean => typeof b === "object" && b !== null && s3Buckets.has(b);

export function normalizeS3Endpoint(raw: string): string {
  const trimmed = raw.trim().replace(/\/+$/, "");
  const u = new URL(trimmed);
  if (u.protocol !== "http:" && u.protocol !== "https:") {
    throw new Error("S3 endpoint must use http or https");
  }
  return `${u.origin}${u.pathname.replace(/\/+$/, "")}`;
}

export function normalizeS3Prefix(raw: string): string {
  const trimmed = raw.trim().replace(/^\/+|\/+$/g, "");
  if (!trimmed) {
    throw new Error("S3 prefix is required");
  }
  const parts = trimmed.split("/").filter(Boolean);
  if (!parts.length || parts.some((p) => p === "." || p === "..")) {
    throw new Error("S3 prefix must be a valid relative path");
  }
  return `${parts.join("/")}/`;
}

export function s3ProfileId(endpoint: string, bucket: string, prefix: string): string {
  const norm = `${normalizeS3Endpoint(endpoint)}|${bucket.trim()}|${normalizeS3Prefix(prefix)}`;
  return `s3:${createHash("sha256").update(norm).digest("hex").slice(0, 12)}`;
}

export function hasS3Config(env: Env): boolean {
  return Boolean(
    env.S3_ENDPOINT?.trim() &&
      env.S3_BUCKET?.trim() &&
      env.S3_ACCESS_KEY_ID?.trim() &&
      env.S3_SECRET_ACCESS_KEY?.trim(),
  );
}

export function envS3Profile(env: Env): S3Profile | null {
  if (!hasS3Config(env)) return null;
  const endpoint = normalizeS3Endpoint(env.S3_ENDPOINT!);
  const bucket = env.S3_BUCKET!.trim();
  const prefix = normalizeS3Prefix(env.S3_PREFIX ?? DEFAULT_S3_PREFIX);
  return {
    id: s3ProfileId(endpoint, bucket, prefix),
    name: `${bucket} (env)`,
    endpoint,
    bucket,
    prefix,
    region: env.S3_REGION?.trim() || "auto",
    access_key_id: env.S3_ACCESS_KEY_ID!.trim(),
    secret_access_key: env.S3_SECRET_ACCESS_KEY!.trim(),
    force_path_style: (env.S3_FORCE_PATH_STYLE ?? "true").trim().toLowerCase() !== "false",
  };
}

function parseS3Config(input: S3ConfigInput): S3Config {
  const raw = normalizeS3Endpoint(input.endpoint);
  const endpoint = new URL(raw);
  const basePath = endpoint.pathname.replace(/\/+$/, "");
  endpoint.pathname = "/";
  endpoint.search = "";
  endpoint.hash = "";
  return {
    endpoint,
    basePath,
    bucket: input.bucket.trim(),
    prefix: normalizeS3Prefix(input.prefix),
    region: input.region?.trim() || "auto",
    accessKeyId: input.access_key_id.trim(),
    secretAccessKey: input.secret_access_key.trim(),
    forcePathStyle: input.force_path_style !== false,
  };
}

const encodeRfc3986 = (s: string): string =>
  encodeURIComponent(s).replace(/[!'()*]/g, (c) => `%${c.charCodeAt(0).toString(16).toUpperCase()}`);

const encodeKey = (key: string): string => key.split("/").map(encodeRfc3986).join("/");

const sha256Hex = (data: string | Uint8Array): string => createHash("sha256").update(data).digest("hex");

const hmac = (key: string | Uint8Array, msg: string): Uint8Array => createHmac("sha256", key).update(msg).digest();

const escapeXml = (s: string): string =>
  s.replace(/[<>&'"]/g, (c) =>
    c === "<" ? "&lt;" : c === ">" ? "&gt;" : c === "&" ? "&amp;" : c === "'" ? "&apos;" : "&quot;",
  );

function buildUrl(cfg: S3Config, key?: string, query?: Record<string, string>): URL {
  const url = new URL(cfg.endpoint.origin);
  if (cfg.forcePathStyle) {
    const bucketPart = `${cfg.basePath}/${encodeRfc3986(cfg.bucket)}`;
    url.pathname = key ? `${bucketPart}/${encodeKey(key)}` : bucketPart;
  } else {
    url.hostname = `${cfg.bucket}.${url.hostname}`;
    url.pathname = key ? `${cfg.basePath}/${encodeKey(key)}` : `${cfg.basePath}/`;
  }
  if (query) {
    const keys = Object.keys(query).sort();
    url.search = keys.map((k) => `${encodeRfc3986(k)}=${encodeRfc3986(query[k])}`).join("&");
  }
  return url;
}

function signHeaders(
  cfg: S3Config,
  method: string,
  url: URL,
  payloadHash: string,
  extraHeaders: Record<string, string> = {},
): Headers {
  const amzDate = new Date().toISOString().replace(/[:-]|\.\d{3}/g, "");
  const dateStamp = amzDate.slice(0, 8);
  const scope = `${dateStamp}/${cfg.region}/s3/aws4_request`;

  const headers: Record<string, string> = {
    host: url.host,
    "x-amz-content-sha256": payloadHash,
    "x-amz-date": amzDate,
  };
  for (const [k, v] of Object.entries(extraHeaders)) {
    headers[k.toLowerCase()] = v.trim();
  }

  const headerKeys = Object.keys(headers).sort();
  const canonicalHeaders = headerKeys.map((k) => `${k}:${headers[k]}\n`).join("");
  const signedHeaders = headerKeys.join(";");
  const canonicalUri = url.pathname || "/";
  const canonicalQuery = url.search.startsWith("?") ? url.search.slice(1) : url.search;

  const canonicalRequest = [method, canonicalUri, canonicalQuery, canonicalHeaders, signedHeaders, payloadHash].join(
    "\n",
  );
  const stringToSign = ["AWS4-HMAC-SHA256", amzDate, scope, sha256Hex(canonicalRequest)].join("\n");

  const kDate = hmac(`AWS4${cfg.secretAccessKey}`, dateStamp);
  const kRegion = hmac(kDate, cfg.region);
  const kService = hmac(kRegion, "s3");
  const kSigning = hmac(kService, "aws4_request");
  const signature = createHmac("sha256", kSigning).update(stringToSign).digest("hex");

  const out = new Headers();
  for (const k of headerKeys) {
    if (k !== "host") out.set(k, headers[k]);
  }
  out.set(
    "Authorization",
    `AWS4-HMAC-SHA256 Credential=${cfg.accessKeyId}/${scope}, SignedHeaders=${signedHeaders}, Signature=${signature}`,
  );
  return out;
}

async function bytesOf(v: unknown): Promise<Uint8Array> {
  if (v instanceof Uint8Array) return v;
  if (v instanceof ArrayBuffer) return new Uint8Array(v);
  if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
  if (typeof v === "string") return new TextEncoder().encode(v);
  if (v instanceof ReadableStream) return new Uint8Array(await new Response(v).arrayBuffer());
  if (v instanceof Blob) return new Uint8Array(await v.arrayBuffer());
  throw new Error("unsupported blob value");
}

function parseTotalSize(res: Response): number {
  const cr = res.headers.get("Content-Range");
  if (cr) {
    const slash = cr.lastIndexOf("/");
    if (slash >= 0) {
      const total = Number(cr.slice(slash + 1));
      if (Number.isFinite(total) && total >= 0) return total;
    }
  }
  const cl = Number(res.headers.get("Content-Length") ?? 0);
  return Number.isFinite(cl) && cl >= 0 ? cl : 0;
}

async function responseError(op: string, key: string, res: Response): Promise<Error> {
  let detail = "";
  try {
    detail = (await res.text()).slice(0, 200);
  } catch {}
  return new Error(`S3 ${op} ${key} failed: HTTP ${res.status}${detail ? ` ${detail}` : ""}`);
}

export function s3Bucket(env: Env): R2Bucket {
  const p = envS3Profile(env);
  if (!p) throw new Error("S3 configuration is incomplete");
  return s3BucketFromConfig(p);
}

export function signS3HeadersForTest(
  input: Omit<S3ConfigInput, "prefix">,
  method: string,
  key: string,
  extraHeaders: Record<string, string> = {},
): { url: string; headers: Headers } {
  const raw = normalizeS3Endpoint(input.endpoint);
  const endpoint = new URL(raw);
  const basePath = endpoint.pathname.replace(/\/+$/, "");
  endpoint.pathname = "/";
  endpoint.search = "";
  endpoint.hash = "";
  const cfg: S3Config = {
    endpoint,
    basePath,
    bucket: input.bucket.trim(),
    prefix: "",
    region: input.region?.trim() || "auto",
    accessKeyId: input.access_key_id.trim(),
    secretAccessKey: input.secret_access_key.trim(),
    forcePathStyle: input.force_path_style !== false,
  };
  const url = buildUrl(cfg, key);
  return { url: url.toString(), headers: signHeaders(cfg, method, url, EMPTY_SHA256, extraHeaders) };
}

export function s3BucketFromConfig(input: S3ConfigInput): R2Bucket {
  const cfg = parseS3Config(input);
  const fullKey = (key: string) => `${cfg.prefix}${key.replace(/^\/+/, "")}`;

  const send = (method: string, url: URL, body?: Uint8Array, extraHeaders?: Record<string, string>) => {
    const payloadHash = body ? sha256Hex(body) : EMPTY_SHA256;
    const headers = signHeaders(cfg, method, url, payloadHash, extraHeaders);
    return fetch(url.toString(), {
      method,
      headers,
      body: body ? (body as unknown as BodyInit) : undefined,
    });
  };

  const bucket = {
    async put(key: string, value: unknown) {
      const b = await bytesOf(value);
      const res = await send("PUT", buildUrl(cfg, fullKey(key)), b, {
        "Content-Type": "application/octet-stream",
      });
      if (!res.ok) throw await responseError("PUT", fullKey(key), res);
      const httpEtag = res.headers.get("ETag") ?? "";
      return { key, size: b.length, etag: httpEtag.replaceAll('"', ""), httpEtag } as any;
    },

    async get(key: string, opts?: { range?: { offset?: number; length?: number } }) {
      const range = opts?.range;
      const extra: Record<string, string> = {};
      if (range) {
        const offset = Math.max(0, range.offset ?? 0);
        if (range.length !== undefined && range.length <= 0) {
          const meta = await bucket.head(key);
          if (!meta) return null;
          return {
            ...meta,
            body: new ReadableStream<Uint8Array>({
              start(c) {
                c.close();
              },
            }),
            arrayBuffer: async () => new ArrayBuffer(0),
            text: async () => "",
          };
        }
        extra.Range = range.length !== undefined ? `bytes=${offset}-${offset + range.length - 1}` : `bytes=${offset}-`;
      }
      const res = await send("GET", buildUrl(cfg, fullKey(key)), undefined, extra);
      if (res.status === 404) return null;
      if (!res.ok) throw await responseError("GET", fullKey(key), res);
      const httpEtag = res.headers.get("ETag") ?? "";
      const lastMod = res.headers.get("Last-Modified");
      return {
        key,
        size: parseTotalSize(res),
        etag: httpEtag.replaceAll('"', ""),
        httpEtag,
        uploaded: lastMod ? new Date(lastMod) : new Date(),
        body: res.body ?? new ReadableStream<Uint8Array>({ start: (c) => c.close() }),
        arrayBuffer: () => res.arrayBuffer(),
        text: () => res.text(),
      };
    },

    async head(key: string) {
      const res = await send("HEAD", buildUrl(cfg, fullKey(key)));
      if (res.status === 404) return null;
      if (!res.ok) throw await responseError("HEAD", fullKey(key), res);
      const httpEtag = res.headers.get("ETag") ?? "";
      const lastMod = res.headers.get("Last-Modified");
      return {
        key,
        size: parseTotalSize(res),
        etag: httpEtag.replaceAll('"', ""),
        httpEtag,
        uploaded: lastMod ? new Date(lastMod) : new Date(),
      };
    },

    async delete(keys: string | string[]) {
      const list = (Array.isArray(keys) ? keys : [keys]).filter(Boolean);
      if (!list.length) return;
      if (list.length === 1) {
        const res = await send("DELETE", buildUrl(cfg, fullKey(list[0])));
        if (!res.ok && res.status !== 404) throw await responseError("DELETE", fullKey(list[0]), res);
        return;
      }
      // ponytail: use S3 multi-object delete (POST ?delete) to stay within Cloudflare Free's 50 subrequest limit.
      // Requires the provider to support DeleteObjects XML + Content-MD5 (supported by B2, Oracle, R2, AWS S3, MinIO).
      for (let i = 0; i < list.length; i += DELETE_BATCH_LIMIT) {
        const part = list.slice(i, i + DELETE_BATCH_LIMIT);
        const xml = `<?xml version="1.0" encoding="UTF-8"?><Delete><Quiet>true</Quiet>${part
          .map((k) => `<Object><Key>${escapeXml(fullKey(k))}</Key></Object>`)
          .join("")}</Delete>`;
        const body = new TextEncoder().encode(xml);
        const md5 = createHash("md5").update(body).digest("base64");
        const res = await send("POST", buildUrl(cfg, undefined, { delete: "" }), body, {
          "Content-Type": "application/xml",
          "Content-MD5": md5,
        });
        if (!res.ok) throw await responseError("DELETE_BATCH", `${part.length} keys`, res);
        const text = await res.text();
        if (text.includes("<Error>") && !/<Code>\s*NoSuchKey\s*<\/Code>/.test(text)) {
          throw new Error(`S3 DELETE_BATCH partial error: ${text.slice(0, 200)}`);
        }
      }
    },
  };

  s3Buckets.add(bucket);
  return bucket as unknown as R2Bucket;
}
