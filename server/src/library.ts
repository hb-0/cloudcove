// Per-library Library Durable Object (SQLite + Hibernating WebSockets).
// Responsibilities:
// 1. Atomic compare-and-swap (CAS) head advancement so concurrent writes from
//    Web UI, WebDAV, and sync clients never overwrite each other silently.
// 2. Commit log and per-path file version history index.
// 3. Hibernating WebSocket live feed pushing head updates (and optional inline
//    diffs via `?caps=changes`) to connected sync clients.
// 4. Lightweight RFC 4918 WebDAV lock table for macOS Finder / Windows compatibility.

import { DurableObject } from "cloudflare:workers";
import type { PathChange } from "./account";
import { withObjects } from "./blobs";
import type { Env } from "./env";
import { P } from "./http";
import { pullChanges } from "./pull";

export interface Head {
  commit: string | null;
  seq: number;
}

export interface LogEntry {
  seq: number;
  commit: string;
  parent: string | null;
  time: number;
  device_name: string;
  message: string;
  source: string;
}

export interface FileVersion {
  commit: string;
  sha: string | null;
  size: number;
  time: number;
  device_name: string;
}

export interface DavLock {
  token: string;
  path: string;
  owner: string;
  depth: string;
  expires_at: number;
}

export type Moved =
  | { ok: true; head: Head; entry: LogEntry; changes: PathChange[]; bytes: number; files: number }
  | {
      ok: false;
      code: "head_moved" | "missing_objects" | "bad_object" | "rate_limited" | "not_found";
      message: string;
      head?: Head;
      missing?: string[];
      retry_after?: number;
    };

export interface Thinned {
  head: string | null;
  retained: string[];
  seq: number;
}

const HOUR = 3_600_000;
const DAY = 24 * HOUR;
const LIVE_INLINE_BYTES = 256 * 1024;
const LIVE_MAX_BYTES = 1000 * 1024;
const MAX_LOCK_TIMEOUT = 86_400; // 24h

/** Retention policy: keep head, all commits of last 30 days, hourly up to 1 year, daily beyond. */
export function thinLogRows(rows: { seq: number; at: number }[], now: number): { keep: number[]; drop: number[] } {
  const keep: number[] = [];
  const drop: number[] = [];
  const seen = new Set<string>();
  rows.forEach((r, i) => {
    let bucket: string | null = null;
    if (i > 0 && r.at < now - 30 * DAY) {
      bucket = r.at < now - 365 * DAY ? `d${Math.floor(r.at / DAY)}` : `h${Math.floor(r.at / HOUR)}`;
    }
    if (bucket === null || !seen.has(bucket)) {
      if (bucket) seen.add(bucket);
      keep.push(r.seq);
    } else {
      drop.push(r.seq);
    }
  });
  return { keep, drop };
}

export class Library extends DurableObject<Env> {
  sql: SqlStorage;
  private gone = false;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    withObjects(env);
    this.sql = ctx.storage.sql;
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS log (
        seq INTEGER PRIMARY KEY,
        commit_sha TEXT NOT NULL,
        parent TEXT,
        time INTEGER NOT NULL,
        device_name TEXT NOT NULL,
        message TEXT NOT NULL,
        source TEXT NOT NULL DEFAULT 'api',
        device TEXT NOT NULL DEFAULT '',
        at INTEGER NOT NULL,
        bytes INTEGER NOT NULL DEFAULT 0,
        files INTEGER NOT NULL DEFAULT 0
      );
      CREATE INDEX IF NOT EXISTS log_commit ON log(commit_sha);
      CREATE TABLE IF NOT EXISTS file_versions (
        path TEXT NOT NULL,
        seq INTEGER NOT NULL,
        commit_sha TEXT NOT NULL,
        sha TEXT,
        size INTEGER NOT NULL DEFAULT 0,
        time INTEGER NOT NULL,
        device_name TEXT NOT NULL DEFAULT '',
        PRIMARY KEY (path, seq)
      ) WITHOUT ROWID;
      CREATE TABLE IF NOT EXISTS dav_locks (
        token TEXT PRIMARY KEY,
        path TEXT NOT NULL,
        owner TEXT NOT NULL DEFAULT '',
        depth TEXT NOT NULL DEFAULT '0',
        expires_at INTEGER NOT NULL
      );
      CREATE INDEX IF NOT EXISTS dav_locks_path ON dav_locks(path);
      CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v);
    `);
    ctx.setWebSocketAutoResponse(
      new WebSocketRequestResponsePair(JSON.stringify({ type: "ping" }), JSON.stringify({ type: "pong" })),
    );
  }

  private getMeta(k: string): any {
    return this.sql.exec("SELECT v FROM meta WHERE k = ?", k).toArray()[0]?.v ?? null;
  }

  private setMeta(k: string, v: unknown) {
    this.sql.exec("INSERT OR REPLACE INTO meta (k, v) VALUES (?, ?)", k, v);
  }

  private owns(user: string): boolean {
    const owner = this.getMeta("user");
    return owner === null || owner === user;
  }

  head(): Head {
    if (this.gone) return { commit: null, seq: 0 };
    const r = this.sql.exec("SELECT seq, commit_sha FROM log ORDER BY seq DESC LIMIT 1").toArray()[0];
    return r ? { commit: r.commit_sha as string, seq: r.seq as number } : { commit: null, seq: 0 };
  }

  hasCommit(user: string, commit: string): boolean {
    if (this.gone || !this.owns(user)) return false;
    return this.sql.exec("SELECT 1 FROM log WHERE commit_sha = ? LIMIT 1", commit).toArray().length > 0;
  }

  /** Atomically move head from `expect` to `commit` once Account DO confirms completeness. */
  async move(user: string, expect: string | null, commit: string, device: string): Promise<Moved> {
    if (this.gone) return { ok: false, code: "not_found", message: "资料库不存在" };
    if (!this.owns(user)) return { ok: false, code: "bad_object", message: "无权访问该资料库" };
    if (this.getMeta("user") === null) this.setMeta("user", user);

    const head = this.head();
    if (head.commit !== expect) {
      return { ok: false, code: "head_moved", message: "远端已有新提交，请先同步", head };
    }

    const since = Date.now() - P.commit_window_seconds * 1000;
    const recent = this.sql.exec("SELECT COUNT(*) AS n, MIN(at) AS first FROM log WHERE at > ?", since).one();
    if ((recent.n as number) >= P.commits_per_window) {
      const wait = Math.max(1, Math.ceil(((recent.first as number) - since) / 1000));
      return { ok: false, code: "rate_limited", message: "提交过于频繁，请稍后重试", retry_after: wait };
    }

    const account = this.env.ACCOUNT.get(this.env.ACCOUNT.idFromName(user));
    const v = await account.verify(commit, expect, user);
    if (!v.ok) return { ok: false, code: v.code, message: v.message, missing: v.missing };

    // Re-check head after awaiting Account DO to guard against interleaved calls.
    const current = this.head();
    if (current.commit !== expect) {
      return { ok: false, code: "head_moved", message: "远端已有新提交，请先同步", head: current };
    }

    const prev = this.sql.exec("SELECT bytes, files FROM log WHERE seq = ?", current.seq).toArray()[0];
    const bytes = Math.max(0, ((prev?.bytes as number) ?? 0) + v.bytes);
    const files = Math.max(0, ((prev?.files as number) ?? 0) + v.files);
    const seq = current.seq + 1;

    this.sql.exec(
      "INSERT INTO log (seq, commit_sha, parent, time, device_name, message, source, device, at, bytes, files) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
      seq,
      commit,
      v.parent,
      v.time,
      v.device_name,
      v.message,
      v.source,
      device,
      Date.now(),
      bytes,
      files,
    );

    for (const ch of v.changes) {
      const last = this.sql
        .exec("SELECT sha FROM file_versions WHERE path = ? ORDER BY seq DESC LIMIT 1", ch.path)
        .toArray()[0];
      if (last ? last.sha === ch.sha : ch.sha === null) continue;
      this.sql.exec(
        "INSERT OR IGNORE INTO file_versions (path, seq, commit_sha, sha, size, time, device_name) VALUES (?, ?, ?, ?, ?, ?, ?)",
        ch.path,
        seq,
        commit,
        ch.sha,
        ch.size,
        v.time,
        v.device_name,
      );
    }

    const moved: Head = { commit, seq };
    const plain = JSON.stringify({ type: "head", ...moved });
    const fed: WebSocket[] = [];
    for (const ws of this.ctx.getWebSockets()) {
      const tags = this.ctx.getTags(ws);
      // Only suppress echo for the sync engine's own commits; Web UI / Cloud Browser / WebDAV
      // mutations must still notify every connected sync client (including the same device).
      if (v.source === "sync" && device && tags.includes(`device:${device}`)) continue;
      if (tags.includes("caps:changes")) {
        fed.push(ws);
        continue;
      }
      try {
        ws.send(plain);
      } catch {
        // socket closing
      }
    }
    if (fed.length) {
      this.ctx.waitUntil(this.pushChanges(fed, account, user, moved, v.parent, plain));
    }

    return {
      ok: true,
      head: moved,
      entry: {
        seq,
        commit,
        parent: v.parent,
        time: v.time,
        device_name: v.device_name,
        message: v.message,
        source: v.source,
      },
      changes: v.changes,
      bytes,
      files,
    };
  }

  private async pushChanges(
    targets: WebSocket[],
    account: DurableObjectStub<import("./account").Account>,
    user: string,
    moved: Head,
    from: string | null,
    fallback: string,
  ) {
    let payload: Uint8Array | string = fallback;
    try {
      const framed = await pullChanges(this.env, user, account, moved, from, moved.commit, LIVE_INLINE_BYTES, { from });
      if (framed.length <= LIVE_MAX_BYTES) payload = framed;
    } catch {
      // fall back to plain head message
    }
    for (const ws of targets) {
      try {
        ws.send(payload);
      } catch {
        // closing
      }
    }
  }

  async restore(
    user: string,
    targetCommit: string,
    device: string,
    deviceName: string,
  ): Promise<Moved | { ok: true; head: Head; unchanged: true }> {
    if (this.gone || !this.owns(user)) return { ok: false, code: "not_found", message: "资料库不存在" };
    const exists = this.sql.exec("SELECT 1 FROM log WHERE commit_sha = ? LIMIT 1", targetCommit).toArray().length > 0;
    if (!exists) return { ok: false, code: "not_found", message: "该提交不在此资料库的历史记录中" };
    const head = this.head();
    const account = this.env.ACCOUNT.get(this.env.ACCOUNT.idFromName(user));
    const made = await account.restoreCommit(targetCommit, head.commit, device, deviceName);
    if (!made.ok) return { ok: false, code: made.code, message: made.message };
    if (made.sha === null) return { ok: true, head, unchanged: true };
    return this.move(user, head.commit, made.sha, device);
  }

  log(before: number, limit: number): LogEntry[] {
    if (this.gone) return [];
    return this.sql
      .exec(
        "SELECT seq, commit_sha, parent, time, device_name, message, source FROM log WHERE seq < ? ORDER BY seq DESC LIMIT ?",
        before,
        limit,
      )
      .toArray()
      .map((r) => ({
        seq: r.seq as number,
        commit: r.commit_sha as string,
        parent: r.parent as string | null,
        time: r.time as number,
        device_name: r.device_name as string,
        message: r.message as string,
        source: r.source as string,
      }));
  }

  history(user: string, path: string): FileVersion[] {
    if (this.gone || !this.owns(user)) return [];
    return this.sql
      .exec("SELECT commit_sha, sha, size, time, device_name FROM file_versions WHERE path = ? ORDER BY seq DESC LIMIT 200", path)
      .toArray()
      .map((r) => ({
        commit: r.commit_sha as string,
        sha: r.sha as string | null,
        size: r.size as number,
        time: r.time as number,
        device_name: r.device_name as string,
      }));
  }

  thin(user: string, now: number): Thinned {
    if (this.gone || !this.owns(user)) return { head: null, retained: [], seq: 0 };
    const rows = this.sql.exec("SELECT seq, at FROM log ORDER BY seq DESC").toArray() as { seq: number; at: number }[];
    const { drop } = thinLogRows(rows, now);
    for (let i = 0; i < drop.length; i += 90) {
      const part = drop.slice(i, i + 90);
      this.sql.exec(`DELETE FROM log WHERE seq IN (${part.map(() => "?").join(",")})`, ...part);
      this.sql.exec(`DELETE FROM file_versions WHERE seq IN (${part.map(() => "?").join(",")})`, ...part);
    }
    const left = this.sql.exec("SELECT seq, commit_sha FROM log ORDER BY seq DESC").toArray();
    return {
      head: (left[0]?.commit_sha as string) ?? null,
      retained: left.map((r) => r.commit_sha as string),
      seq: (left[0]?.seq as number) ?? 0,
    };
  }

  /** Return the current head commit and all older historical commit SHAs. */
  snapshotRefs(user: string): { head: string | null; historyCommits: string[] } {
    if (this.gone || !this.owns(user)) return { head: null, historyCommits: [] };
    const rows = this.sql
      .exec("SELECT commit_sha FROM log ORDER BY seq DESC")
      .toArray() as { commit_sha: string }[];
    if (!rows.length) return { head: null, historyCommits: [] };
    return {
      head: rows[0].commit_sha,
      historyCommits: rows.slice(1).map((r) => r.commit_sha),
    };
  }

  /** Remove all historical snapshots while keeping the latest head commit intact. */
  clearHistory(user: string): { clearedCommits: number; head: string | null } {
    if (this.gone || !this.owns(user)) return { clearedCommits: 0, head: null };
    const head = this.head();
    if (!head.commit || head.seq <= 1) {
      return { clearedCommits: 0, head: head.commit };
    }
    const clearedCommits = this.sql
      .exec("SELECT COUNT(*) AS n FROM log WHERE seq < ?", head.seq)
      .one().n as number;
    this.sql.exec("DELETE FROM log WHERE seq < ?", head.seq);
    this.sql.exec("DELETE FROM file_versions WHERE seq < ?", head.seq);
    return { clearedCommits, head: head.commit };
  }

  async purge(user: string): Promise<boolean> {
    if (!this.gone && !this.owns(user)) return false;
    for (const ws of this.ctx.getWebSockets()) {
      try {
        ws.close(4410, "deleted");
      } catch {
        // closed
      }
    }
    await this.ctx.storage.deleteAlarm();
    await this.ctx.storage.deleteAll();
    this.gone = true;
    return true;
  }

  signedOut(sessionPrefixes: string[]) {
    const tags = new Set(sessionPrefixes.map((s) => `session:${s}`));
    for (const ws of this.ctx.getWebSockets()) {
      if (this.ctx.getTags(ws).some((t) => tags.has(t))) {
        try {
          ws.close(4401, "signed out");
        } catch {
          // closed
        }
      }
    }
  }

  // ---- WebDAV Locks (RFC 4918 Class 2 compatibility for macOS Finder / Windows) ----

  private pruneLocks() {
    this.sql.exec("DELETE FROM dav_locks WHERE expires_at <= ?", Date.now());
  }

  private lockConflicts(lockPath: string, lockDepth: string, targetPath: string): boolean {
    if (lockPath === targetPath) return true;
    if (lockDepth === "infinity") {
      if (lockPath === "" || targetPath.startsWith(`${lockPath}/`)) return true;
    }
    // Locking a parent directory conflicts if a descendant is already locked.
    if (targetPath === "" || lockPath.startsWith(`${targetPath}/`)) return true;
    return false;
  }

  acquireLock(
    user: string,
    path: string,
    owner: string,
    depth: string,
    timeoutSec: number,
  ): { ok: true; lock: DavLock } | { ok: false; code: "locked" } {
    if (!this.owns(user)) return { ok: false, code: "locked" };
    if (this.getMeta("user") === null) this.setMeta("user", user);
    this.pruneLocks();
    const norm = path.replace(/^\/+|\/+$/g, "");
    const existing = this.sql.exec("SELECT token, path, depth FROM dav_locks").toArray();
    for (const r of existing) {
      const lp = r.path as string;
      const ld = r.depth as string;
      if (this.lockConflicts(lp, ld, norm) || (depth === "infinity" && (norm === "" || lp.startsWith(`${norm}/`)))) {
        return { ok: false, code: "locked" };
      }
    }
    const sec = Math.max(60, Math.min(MAX_LOCK_TIMEOUT, Math.floor(timeoutSec || 3600)));
    const lock: DavLock = {
      token: `urn:uuid:${crypto.randomUUID()}`,
      path: norm,
      owner: owner.slice(0, 256),
      depth: depth === "0" ? "0" : "infinity",
      expires_at: Date.now() + sec * 1000,
    };
    this.sql.exec(
      "INSERT INTO dav_locks (token, path, owner, depth, expires_at) VALUES (?, ?, ?, ?, ?)",
      lock.token,
      lock.path,
      lock.owner,
      lock.depth,
      lock.expires_at,
    );
    return { ok: true, lock };
  }

  refreshLock(user: string, token: string, timeoutSec: number): DavLock | null {
    if (!this.owns(user)) return null;
    this.pruneLocks();
    const row = this.sql.exec("SELECT token, path, owner, depth FROM dav_locks WHERE token = ?", token).toArray()[0];
    if (!row) return null;
    const sec = Math.max(60, Math.min(MAX_LOCK_TIMEOUT, Math.floor(timeoutSec || 3600)));
    const expires_at = Date.now() + sec * 1000;
    this.sql.exec("UPDATE dav_locks SET expires_at = ? WHERE token = ?", expires_at, token);
    return {
      token: row.token as string,
      path: row.path as string,
      owner: row.owner as string,
      depth: row.depth as string,
      expires_at,
    };
  }

  releaseLock(user: string, token: string): boolean {
    if (!this.owns(user)) return false;
    this.pruneLocks();
    const had = this.sql.exec("SELECT 1 FROM dav_locks WHERE token = ?", token).toArray().length > 0;
    this.sql.exec("DELETE FROM dav_locks WHERE token = ?", token);
    return had;
  }

  checkLock(user: string, path: string, providedTokens: string[]): boolean {
    if (!this.owns(user)) return false;
    this.pruneLocks();
    const norm = path.replace(/^\/+|\/+$/g, "");
    const tokens = new Set(providedTokens);
    const rows = this.sql.exec("SELECT token, path, depth FROM dav_locks").toArray();
    for (const r of rows) {
      const lp = r.path as string;
      const ld = r.depth as string;
      const covers = lp === norm || (ld === "infinity" && (lp === "" || norm.startsWith(`${lp}/`)));
      if (covers && !tokens.has(r.token as string)) return false;
    }
    return true;
  }

  activeLocks(user: string, path: string): DavLock[] {
    if (!this.owns(user)) return [];
    this.pruneLocks();
    const norm = path.replace(/^\/+|\/+$/g, "");
    return this.sql
      .exec("SELECT token, path, owner, depth, expires_at FROM dav_locks WHERE path = ?", norm)
      .toArray()
      .map((r) => ({
        token: r.token as string,
        path: r.path as string,
        owner: r.owner as string,
        depth: r.depth as string,
        expires_at: r.expires_at as number,
      }));
  }

  // ---- Hibernating WebSocket live feed ----

  async fetch(req: Request): Promise<Response> {
    if (req.headers.get("Upgrade")?.toLowerCase() !== "websocket") {
      return new Response("expected WebSocket", { status: 426 });
    }
    const q = new URL(req.url).searchParams;
    const [client, server] = Object.values(new WebSocketPair());
    const caps = (q.get("caps") ?? "")
      .split(",")
      .filter((c) => c === "changes")
      .map((c) => `caps:${c}`);
    this.ctx.acceptWebSocket(server, [`device:${q.get("device") ?? ""}`, `session:${q.get("session") ?? ""}`, ...caps]);
    server.send(JSON.stringify({ type: "head", ...this.head() }));
    return new Response(null, { status: 101, webSocket: client });
  }

  async webSocketMessage(ws: WebSocket, msg: string | ArrayBuffer) {
    if (msg === JSON.stringify({ type: "ping" })) ws.send(JSON.stringify({ type: "pong" }));
  }

  async webSocketClose(ws: WebSocket, code: number) {
    try {
      ws.close(code, "bye");
    } catch {
      // already closed
    }
  }
}
