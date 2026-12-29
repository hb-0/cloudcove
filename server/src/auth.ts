// Multi-user authentication:
// - Password hashing with PBKDF2-HMAC-SHA256 (100k iterations + random salt)
// - Bearer tokens (API & sync clients)
// - HttpOnly SameSite=Lax cookies (built-in Web UI)
// - HTTP Basic Auth (WebDAV clients) with short-lived in-isolate verification cache
//   keyed on the stored password hash so password changes invalidate immediately.

import type { Env } from "./env";
import {
  P,
  fail,
  hashPassword,
  newId,
  now,
  readJson,
  sha256hex,
  verifyPassword,
} from "./http";
import { clientIp, ipHash, limitAuth } from "./limiter";
import type { LibraryRow } from "./ops";

export const SESSION_COOKIE = "cloudcove_session";
const SESSION_TTL_MS = 90 * 24 * 3_600_000; // 90 days
const BASIC_CACHE_TTL_MS = 60_000;
const DUMMY_HASH =
  "pbkdf2$100000$00000000000000000000000000000000$0000000000000000000000000000000000000000000000000000000000000000";

export interface UserInfo {
  id: string;
  username: string;
  display_name: string;
  role: "admin" | "user";
  quota_bytes: number;
  created_at: number;
}

export interface Who {
  user: string;
  username: string;
  display_name: string;
  role: "admin" | "user";
  session: string | null; // token_hash (null for Basic Auth)
  device: string;
  device_name: string;
  via: "bearer" | "cookie" | "basic" | "query";
}

interface UserRow {
  id: string;
  username: string;
  display_name: string;
  password_hash: string;
  role: "admin" | "user";
  quota_bytes: number;
  created_at: number;
}

// ponytail: in-isolate cache for Basic Auth PBKDF2 verification (capped at 256 entries, 60s TTL).
// Keeps repeated WebDAV requests from Finder/rclone fast without ever storing plaintext passwords;
// upgrade path if needed: issue per-app WebDAV tokens stored by SHA-256 in D1.
const basicCache = new Map<string, number>();

const SESSION_CACHE_TTL_MS = 60_000;
const SESSION_CACHE_MAX = 512;
const sessionCache = new Map<string, { who: Who; lastSeen: number; until: number }>();
const libCache = new Map<string, { library: LibraryRow; until: number }>();

export function invalidateSessionCache(tokenHash?: string | null) {
  if (!tokenHash) return;
  sessionCache.delete(tokenHash);
}

export function invalidateUserSessions(userId: string) {
  for (const [k, v] of sessionCache) {
    if (v.who.user === userId) sessionCache.delete(k);
  }
  const prefix = `${userId}:`;
  for (const k of libCache.keys()) {
    if (k.startsWith(prefix)) libCache.delete(k);
  }
}

export function invalidateLibraryCache(userId: string, libId: string) {
  libCache.delete(`${userId}:${libId}`);
}

export function invalidateLibraryCacheById(libId: string) {
  for (const [k, v] of libCache) {
    if (v.library.id === libId) libCache.delete(k);
  }
}

function setSessionCache(hash: string, who: Who, lastSeen: number) {
  if (sessionCache.size >= SESSION_CACHE_MAX) sessionCache.clear();
  sessionCache.set(hash, { who, lastSeen, until: now() + SESSION_CACHE_TTL_MS });
}

function setLibCache(userId: string, lib: LibraryRow) {
  if (libCache.size >= SESSION_CACHE_MAX) libCache.clear();
  libCache.set(`${userId}:${lib.id}`, { library: lib, until: now() + SESSION_CACHE_TTL_MS });
}

export function defaultQuotaBytes(env: Env): number {
  const q = Number(env.DEFAULT_QUOTA_BYTES);
  return Number.isSafeInteger(q) && q > 0 ? q : P.default_quota_bytes;
}

export function validUsername(s: unknown): s is string {
  return typeof s === "string" && /^[a-zA-Z0-9][a-zA-Z0-9._-]{1,31}$/.test(s);
}

export function validPassword(s: unknown): s is string {
  return typeof s === "string" && s.length >= 6 && s.length <= 128;
}

export function parseCookie(req: Request, name: string): string | null {
  const raw = req.headers.get("Cookie");
  if (!raw) return null;
  for (const part of raw.split(";")) {
    const eq = part.indexOf("=");
    if (eq < 0) continue;
    if (part.slice(0, eq).trim() === name) return decodeURIComponent(part.slice(eq + 1).trim());
  }
  return null;
}

export function sessionCookieHeader(req: Request, token: string, maxAgeSec = Math.floor(SESSION_TTL_MS / 1000)): string {
  const secure = new URL(req.url).protocol === "https:" ? "; Secure" : "";
  return `${SESSION_COOKIE}=${encodeURIComponent(token)}; Path=/; HttpOnly; SameSite=Lax; Max-Age=${maxAgeSec}${secure}`;
}

export function clearCookieHeader(req: Request): string {
  const secure = new URL(req.url).protocol === "https:" ? "; Secure" : "";
  return `${SESSION_COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0${secure}`;
}

function publicUser(r: UserRow): UserInfo {
  return {
    id: r.id,
    username: r.username,
    display_name: r.display_name,
    role: r.role,
    quota_bytes: r.quota_bytes,
    created_at: r.created_at,
  };
}

async function createSession(
  env: Env,
  user: UserRow,
  kind: "web" | "client" | "api",
  deviceId: string,
  deviceName: string,
  ip: string | null,
): Promise<string> {
  const token = `cc_${newId("")}${newId("")}`;
  const hash = await sha256hex(token);
  const t = now();
  const iph = ip ? await ipHash(ip) : null;
  await env.DB.batch([
    env.DB.prepare(
      "INSERT INTO sessions (token_hash, user_id, kind, device_id, device_name, created_at, last_seen, expires_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    ).bind(hash, user.id, kind, deviceId.slice(0, 80), deviceName.slice(0, 120), t, t, t + SESSION_TTL_MS),
    env.DB.prepare("INSERT INTO audit (user_id, kind, detail, ip_hash, time) VALUES (?, 'login', ?, ?, ?)").bind(
      user.id,
      kind,
      iph,
      t,
    ),
  ]);
  return token;
}

export async function registerUser(
  env: Env,
  req: Request,
  opts?: { asAdmin?: boolean },
): Promise<{ token: string; user: UserInfo }> {
  const ip = clientIp(req);
  if (!opts?.asAdmin) await limitAuth(env, ip, "register");

  const b = await readJson<{
    username?: string;
    password?: string;
    display_name?: string;
    device_id?: string;
    device_name?: string;
    kind?: "web" | "client" | "api";
    quota_bytes?: number;
  }>(req);

  const username = typeof b.username === "string" ? b.username.trim() : "";
  if (!validUsername(username)) {
    fail("bad_request", "用户名需为 2-32 位字母、数字、点、下划线或短横线，且以字母或数字开头");
  }
  if (!validPassword(b.password)) {
    fail("bad_request", "密码长度需在 6-128 个字符之间");
  }

  const countRow = await env.DB.prepare("SELECT COUNT(*) AS n FROM users WHERE deleted_at IS NULL").first<{ n: number }>();
  const isFirst = (countRow?.n ?? 0) === 0;
  const signupOpen = (env.SIGNUP ?? "closed").toLowerCase() === "open";
  if (!opts?.asAdmin && !isFirst && !signupOpen) {
    fail("forbidden", "当前服务器已关闭公开注册");
  }

  const displayName =
    typeof b.display_name === "string" && b.display_name.trim() ? b.display_name.trim().slice(0, 64) : username;
  const customQuota =
    opts?.asAdmin && Number.isSafeInteger(b.quota_bytes) && b.quota_bytes! > 0 ? b.quota_bytes! : null;
  const quota = customQuota ?? defaultQuotaBytes(env);
  const role: "admin" | "user" = isFirst ? "admin" : "user";
  const id = newId("u_");
  const passwordHash = await hashPassword(b.password);
  const t = now();

  try {
    await env.DB.prepare(
      "INSERT INTO users (id, username, display_name, password_hash, role, quota_bytes, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
      .bind(id, username, displayName, passwordHash, role, quota, t)
      .run();
  } catch (e) {
    if (/unique|constraint/i.test(String(e))) fail("conflict", "该用户名已被注册");
    throw e;
  }

  // Only persist per-user quota when explicitly overridden by an admin; otherwise follow DEFAULT_QUOTA_BYTES.
  const account = env.ACCOUNT.get(env.ACCOUNT.idFromName(id));
  if (customQuota !== null) await account.setQuota(customQuota);
  await account.remember(id);

  const userRow: UserRow = {
    id,
    username,
    display_name: displayName,
    password_hash: passwordHash,
    role,
    quota_bytes: quota,
    created_at: t,
  };
  const kind = b.kind === "web" || b.kind === "client" ? b.kind : "api";
  const token = await createSession(env, userRow, kind, b.device_id ?? "", b.device_name ?? kind, ip);
  return { token, user: publicUser(userRow) };
}

export async function loginUser(env: Env, req: Request): Promise<{ token: string; user: UserInfo }> {
  const ip = clientIp(req);
  await limitAuth(env, ip, "login");

  const b = await readJson<{
    username?: string;
    password?: string;
    device_id?: string;
    device_name?: string;
    kind?: "web" | "client" | "api";
  }>(req);

  const username = typeof b.username === "string" ? b.username.trim() : "";
  const password = typeof b.password === "string" ? b.password : "";
  if (!username || !password) fail("bad_request", "请输入用户名和密码");

  const row = await env.DB.prepare(
    "SELECT id, username, display_name, password_hash, role, quota_bytes, created_at FROM users WHERE username = ? AND deleted_at IS NULL",
  )
    .bind(username)
    .first<UserRow>();

  if (!row) {
    await verifyPassword(password, DUMMY_HASH);
    fail("unauthorized", "用户名或密码错误");
  }
  const ok = await verifyPassword(password, row!.password_hash);
  if (!ok) fail("unauthorized", "用户名或密码错误");

  const kind = b.kind === "web" || b.kind === "client" ? b.kind : "api";
  const token = await createSession(env, row!, kind, b.device_id ?? "", b.device_name ?? kind, ip);
  return { token, user: publicUser(row!) };
}

export async function changePassword(env: Env, userId: string, oldPassword: string, newPassword: string) {
  if (!validPassword(newPassword)) fail("bad_request", "新密码长度需在 6-128 个字符之间");
  const row = await env.DB.prepare("SELECT password_hash FROM users WHERE id = ? AND deleted_at IS NULL")
    .bind(userId)
    .first<{ password_hash: string }>();
  if (!row) fail("not_found", "用户不存在");
  if (!(await verifyPassword(oldPassword, row!.password_hash))) fail("unauthorized", "原密码错误");
  const nextHash = await hashPassword(newPassword);
  await env.DB.prepare("UPDATE users SET password_hash = ? WHERE id = ?").bind(nextHash, userId).run();
  invalidateUserSessions(userId);
}

export async function revokeCurrentSession(env: Env, who: Who) {
  if (!who.session) return;
  invalidateSessionCache(who.session);
  const t = now();
  await env.DB.prepare("UPDATE sessions SET revoked_at = ? WHERE token_hash = ? AND user_id = ?")
    .bind(t, who.session, who.user)
    .run();
  const libs = (
    await env.DB.prepare("SELECT id FROM libraries WHERE user_id = ? AND deleted_at IS NULL")
      .bind(who.user)
      .all<{ id: string }>()
  ).results;
  const prefix = who.session.slice(0, 16);
  await Promise.all(libs.map((l) => env.LIBRARY.get(env.LIBRARY.idFromName(l.id)).signedOut([prefix]).catch(() => {})));
}

async function authenticateToken(
  env: Env,
  ctx: ExecutionContext,
  token: string,
  via: "bearer" | "cookie" | "query",
): Promise<Who> {
  const hash = await sha256hex(token);
  const t = now();
  const cached = sessionCache.get(hash);
  if (cached && cached.until > t) {
    if (t - cached.lastSeen > 5 * 60_000) {
      cached.lastSeen = t;
      ctx.waitUntil(
        env.DB.prepare("UPDATE sessions SET last_seen = ? WHERE token_hash = ?")
          .bind(t, hash)
          .run()
          .catch(() => {}),
      );
    }
    return { ...cached.who, via };
  }
  const row = await env.DB.prepare(
    `SELECT s.user_id, s.device_id, s.device_name, s.last_seen, u.username, u.display_name, u.role
     FROM sessions s JOIN users u ON u.id = s.user_id
     WHERE s.token_hash = ? AND s.revoked_at IS NULL AND s.expires_at > ? AND u.deleted_at IS NULL`,
  )
    .bind(hash, t)
    .first<{
      user_id: string;
      device_id: string;
      device_name: string;
      last_seen: number;
      username: string;
      display_name: string;
      role: "admin" | "user";
    }>();
  if (!row) fail("unauthorized", "登录状态已失效，请重新登录");

  if (t - row.last_seen > 5 * 60_000) {
    ctx.waitUntil(
      env.DB.prepare("UPDATE sessions SET last_seen = ? WHERE token_hash = ?")
        .bind(t, hash)
        .run()
        .catch(() => {}),
    );
  }
  const who: Who = {
    user: row.user_id,
    username: row.username,
    display_name: row.display_name,
    role: row.role,
    session: hash,
    device: row.device_id || hash.slice(0, 16),
    device_name: row.device_name || via,
    via,
  };
  setSessionCache(hash, who, t - row.last_seen > 5 * 60_000 ? t : row.last_seen);
  return who;
}

export async function authenticateBasic(env: Env, req: Request): Promise<Who | null> {
  const authz = req.headers.get("Authorization") ?? "";
  if (!authz.startsWith("Basic ")) return null;
  let decoded: string;
  try {
    decoded = atob(authz.slice(6).trim());
  } catch {
    return null;
  }
  const colon = decoded.indexOf(":");
  if (colon < 0) return null;
  const username = decoded.slice(0, colon);
  const password = decoded.slice(colon + 1);
  if (!username || !password) return null;

  const row = await env.DB.prepare(
    "SELECT id, username, display_name, password_hash, role FROM users WHERE username = ? AND deleted_at IS NULL",
  )
    .bind(username)
    .first<{ id: string; username: string; display_name: string; password_hash: string; role: "admin" | "user" }>();

  const ip = clientIp(req);
  if (!row) {
    await limitAuth(env, ip, "dav-fail");
    await verifyPassword(password, DUMMY_HASH);
    return null;
  }

  const cacheKey = await sha256hex(`${row.id}:${password}:${row.password_hash}`);
  const cachedUntil = basicCache.get(cacheKey);
  const t = now();
  if (!cachedUntil || cachedUntil < t) {
    const ok = await verifyPassword(password, row.password_hash);
    if (!ok) {
      await limitAuth(env, ip, "dav-fail");
      return null;
    }
    if (basicCache.size >= 256) basicCache.clear();
    basicCache.set(cacheKey, t + BASIC_CACHE_TTL_MS);
  }

  return {
    user: row.id,
    username: row.username,
    display_name: row.display_name,
    role: row.role,
    session: null,
    device: "webdav",
    device_name: "WebDAV",
    via: "basic",
  };
}

export async function authenticate(
  env: Env,
  req: Request,
  ctx: ExecutionContext,
  opts?: { allowBasic?: boolean; allowQueryToken?: boolean },
): Promise<Who> {
  const authz = req.headers.get("Authorization") ?? "";
  if (authz.startsWith("Bearer ")) {
    const token = authz.slice(7).trim();
    if (token) return authenticateToken(env, ctx, token, "bearer");
  }
  if (opts?.allowBasic && authz.startsWith("Basic ")) {
    const basic = await authenticateBasic(env, req);
    if (basic) return basic;
    fail("unauthorized", "用户名或密码错误");
  }
  const cookie = parseCookie(req, SESSION_COOKIE);
  if (cookie) return authenticateToken(env, ctx, cookie, "cookie");
  if (opts?.allowQueryToken) {
    const qToken = new URL(req.url).searchParams.get("token");
    if (qToken) return authenticateToken(env, ctx, qToken, "query");
  }
  fail("unauthorized", "请先登录");
}

/**
 * Authenticate a session token (Bearer or Cookie) and load the target library row
 * in a single D1 round-trip. Falls back to separate Basic Auth + library lookup.
 */
export async function authenticateWithLibrary(
  env: Env,
  req: Request,
  ctx: ExecutionContext,
  libId: string,
  opts?: { allowBasic?: boolean },
): Promise<{
  who: Who;
  library: LibraryRow;
  authDesc: string;
  dbDesc: string;
  authMs: number;
  dbMs: number;
}> {
  const authz = req.headers.get("Authorization") ?? "";
  let token: string | null = null;
  let via: "bearer" | "cookie" = "cookie";
  if (authz.startsWith("Bearer ")) {
    const t = authz.slice(7).trim();
    if (t) {
      token = t;
      via = "bearer";
    }
  }
  if (!token && opts?.allowBasic && authz.startsWith("Basic ")) {
    const t0 = performance.now();
    const basic = await authenticateBasic(env, req);
    if (!basic) fail("unauthorized", "用户名或密码错误");
    const authMs = performance.now() - t0;
    const t1 = performance.now();
    const lib = await env.DB.prepare(
      "SELECT * FROM libraries WHERE id = ? AND user_id = ? AND deleted_at IS NULL",
    )
      .bind(libId, basic.user)
      .first<LibraryRow>();
    const dbMs = performance.now() - t1;
    if (!lib) fail("not_found", "资料库不存在");
    return { who: basic, library: lib!, authDesc: "basic", dbDesc: "separate", authMs, dbMs };
  }
  if (!token) {
    token = parseCookie(req, SESSION_COOKIE);
    via = "cookie";
  }
  if (!token) fail("unauthorized", "请先登录");

  const t0 = performance.now();
  const hash = await sha256hex(token);
  const t = now();
  const cachedSession = sessionCache.get(hash);
  if (cachedSession && cachedSession.until > t) {
    if (t - cachedSession.lastSeen > 5 * 60_000) {
      cachedSession.lastSeen = t;
      ctx.waitUntil(
        env.DB.prepare("UPDATE sessions SET last_seen = ? WHERE token_hash = ?")
          .bind(t, hash)
          .run()
          .catch(() => {}),
      );
    }
    const authMs = performance.now() - t0;
    const who: Who = { ...cachedSession.who, via };
    const cachedLib = libCache.get(`${who.user}:${libId}`);
    if (cachedLib && cachedLib.until > t) {
      return { who, library: cachedLib.library, authDesc: "cached", dbDesc: "cached", authMs, dbMs: 0 };
    }
    const t1 = performance.now();
    const lib = await env.DB.prepare(
      "SELECT * FROM libraries WHERE id = ? AND user_id = ? AND deleted_at IS NULL",
    )
      .bind(libId, who.user)
      .first<LibraryRow>();
    const dbMs = performance.now() - t1;
    if (!lib) fail("not_found", "资料库不存在");
    setLibCache(who.user, lib!);
    return { who, library: lib!, authDesc: "cached", dbDesc: "lib-only", authMs, dbMs };
  }

  const row = await env.DB.prepare(
    `SELECT s.user_id, s.device_id, s.device_name, s.last_seen,
            u.username, u.display_name, u.role,
            l.id AS lib_id, l.name AS lib_name, l.head AS lib_head,
            l.seq AS lib_seq, l.bytes AS lib_bytes, l.files AS lib_files,
            l.created_at AS lib_created_at, l.updated_at AS lib_updated_at
     FROM sessions s
     JOIN users u ON u.id = s.user_id
     LEFT JOIN libraries l ON l.id = ? AND l.user_id = s.user_id AND l.deleted_at IS NULL
     WHERE s.token_hash = ? AND s.revoked_at IS NULL AND s.expires_at > ? AND u.deleted_at IS NULL`,
  )
    .bind(libId, hash, t)
    .first<{
      user_id: string;
      device_id: string;
      device_name: string;
      last_seen: number;
      username: string;
      display_name: string;
      role: "admin" | "user";
      lib_id: string | null;
      lib_name: string | null;
      lib_head: string | null;
      lib_seq: number | null;
      lib_bytes: number | null;
      lib_files: number | null;
      lib_created_at: number | null;
      lib_updated_at: number | null;
    }>();
  const authMs = performance.now() - t0;
  if (!row) fail("unauthorized", "登录状态已失效，请重新登录");
  if (t - row.last_seen > 5 * 60_000) {
    ctx.waitUntil(
      env.DB.prepare("UPDATE sessions SET last_seen = ? WHERE token_hash = ?")
        .bind(t, hash)
        .run()
        .catch(() => {}),
    );
  }
  const who: Who = {
    user: row.user_id,
    username: row.username,
    display_name: row.display_name,
    role: row.role,
    session: hash,
    device: row.device_id || hash.slice(0, 16),
    device_name: row.device_name || via,
    via,
  };
  setSessionCache(hash, who, t - row.last_seen > 5 * 60_000 ? t : row.last_seen);
  if (!row.lib_id) fail("not_found", "资料库不存在");
  const library: LibraryRow = {
    id: row.lib_id,
    user_id: row.user_id,
    name: row.lib_name ?? "",
    head: row.lib_head ?? null,
    seq: row.lib_seq ?? 0,
    bytes: row.lib_bytes ?? 0,
    files: row.lib_files ?? 0,
    created_at: row.lib_created_at ?? 0,
    updated_at: row.lib_updated_at ?? 0,
    deleted_at: null,
  };
  setLibCache(row.user_id, library);
  return {
    who,
    library,
    authDesc: "session+lib",
    dbDesc: "merged",
    authMs,
    dbMs: 0,
  };
}
