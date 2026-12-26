import protocol from "../shared/protocol.json";
import { localizeErrorMessage, type Lang } from "./i18n";

export const P = protocol;
export type ErrorCode = keyof typeof protocol.errors;

export interface ErrorExtra {
  retry_after?: number;
  missing?: string[];
  head?: { commit: string | null; seq: number };
}

export class ApiError extends Error {
  constructor(
    public code: ErrorCode,
    message: string,
    public extra: ErrorExtra = {},
  ) {
    super(message);
  }
  get status(): number {
    return P.errors[this.code];
  }
}

export function fail(code: ErrorCode, message: string, extra: ErrorExtra = {}): never {
  throw new ApiError(code, message, extra);
}

export function json(v: unknown, status = 200, headers: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(v), {
    status,
    headers: { "Content-Type": "application/json; charset=utf-8", ...headers },
  });
}

export function errorResponse(e: ApiError, lang: Lang = "en"): Response {
  const headers: Record<string, string> = e.extra.retry_after ? { "Retry-After": String(e.extra.retry_after) } : {};
  return json({ error: { code: e.code, message: localizeErrorMessage(e.message, lang), ...e.extra } }, e.status, headers);
}

export async function readJson<T>(req: Request): Promise<T> {
  try {
    return (await req.json()) as T;
  } catch {
    return fail("bad_request", "请求体不是有效的 JSON");
  }
}

export const now = () => Date.now();

export async function sha256hex(s: string): Promise<string> {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s)));
  return toHex(d);
}

export function toHex(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.length; i++) out += bytes[i].toString(16).padStart(2, "0");
  return out;
}

export function fromHex(hex: string): Uint8Array | null {
  if (hex.length % 2 !== 0 || !/^[0-9a-f]*$/i.test(hex)) return null;
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i++) out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  return out;
}

/** Constant-time string comparison (same-length strings compared without early exit). */
export function constantTimeEqual(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  return diff === 0;
}

/** Random 128-bit ID encoded in lowercase base32 with prefix. */
export function newId(prefix: string): string {
  const b = crypto.getRandomValues(new Uint8Array(16));
  const alphabet = "abcdefghijklmnopqrstuvwxyz234567";
  let bits = 0;
  let v = 0;
  let out = "";
  for (const x of b) {
    v = (v << 8) | x;
    bits += 8;
    while (bits >= 5) {
      out += alphabet[(v >>> (bits - 5)) & 31];
      bits -= 5;
    }
  }
  if (bits) out += alphabet[(v << (5 - bits)) & 31];
  return prefix + out;
}

/** PBKDF2-HMAC-SHA256 (100,000 iterations, the maximum supported by Cloudflare Workers WebCrypto). */
const PBKDF2_ITERATIONS = 100_000;

export async function hashPassword(password: string): Promise<string> {
  const salt = crypto.getRandomValues(new Uint8Array(16));
  const derived = await pbkdf2(password, salt, PBKDF2_ITERATIONS);
  return `pbkdf2$${PBKDF2_ITERATIONS}$${toHex(salt)}$${toHex(derived)}`;
}

export async function verifyPassword(password: string, stored: string): Promise<boolean> {
  const parts = stored.split("$");
  if (parts.length !== 4 || parts[0] !== "pbkdf2") return false;
  const iterations = Number(parts[1]);
  const salt = fromHex(parts[2]);
  if (!Number.isSafeInteger(iterations) || iterations < 10_000 || iterations > 100_000 || !salt) return false;
  const derived = await pbkdf2(password, salt, iterations);
  return constantTimeEqual(toHex(derived), parts[3]);
}

async function pbkdf2(password: string, salt: Uint8Array, iterations: number): Promise<Uint8Array> {
  const key = await crypto.subtle.importKey("raw", new TextEncoder().encode(password), "PBKDF2", false, ["deriveBits"]);
  const bits = await crypto.subtle.deriveBits({ name: "PBKDF2", hash: "SHA-256", salt, iterations }, key, 256);
  return new Uint8Array(bits);
}
