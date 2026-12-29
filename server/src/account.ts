// Per-user Account Durable Object (SQLite-backed).
// Stores the user's object index plus all small objects (trees, commits,
// chunks manifests, and blobs <= 64 KiB) directly in SQLite so tree traversal,
// diffing, commit verification and WebDAV PROPFIND incur zero external network I/O.
// Larger blobs live in R2 (or the Blobs DO fallback) under `u/<user_id>/o/<sha>`.
// Background garbage collection and deleted-library cleanup run step-by-step
// in DO alarms to stay well within Cloudflare Workers Free plan limits.

import { DurableObject } from "cloudflare:workers";
import { activeBackendId, bucketForBackend, bucketFromState, defaultBackendId, loadStorageState, withObjects } from "./blobs";
import type { Env } from "./env";
import { P } from "./http";
import {
  BadObject,
  EMPTY_TREE_BYTES,
  EMPTY_TREE_SHA,
  OBJECT_VERSION,
  compareNames,
  decodeChunks,
  decodeCommit,
  decodeTree,
  diff,
  encodeCommit,
  encodeTree,
  introduced,
  objectSha,
  stored,
  type Chunks,
  type Item,
  type Kind,
} from "./objects";

export const INLINE_BLOB: number = P.inline_blob_bytes;
export const DAY_MS = 86_400_000;
export const GRACE_MS = 7 * DAY_MS;
export const RELEASE_GRACE_MS = 10 * 60_000;
export const MAX_CHANGE_TREES = 400;
export const MAX_CHANGES = 2000;
export const MAX_CHANGE_TREE_BYTES = 1024 * 1024;

export const blobKey = (userId: string, sha: string) => `u/${userId}/o/${sha}`;

export interface SmallObject {
  sha: string;
  kind: Kind;
  bytes: ArrayBuffer;
}

export interface PathChange {
  path: string;
  sha: string | null;
  size: number;
}

export interface ChangedFile {
  path: string;
  before: string | null;
  sha: string | null;
  size: number;
  mtime?: number;
  chunks?: string;
}

export type Verified =
  | {
      ok: true;
      time: number;
      device_name: string;
      message: string;
      source: string;
      parent: string | null;
      changes: PathChange[];
      bytes: number;
      files: number;
    }
  | { ok: false; code: "missing_objects" | "bad_object"; message: string; missing?: string[] };

export type ResolvedNode =
  | { kind: "dir"; sha: string; items: Item[]; mtime: number }
  | { kind: "file"; item: Item; chunks?: Chunks; mtime: number };

export interface TreeEntry {
  path: string[];
  kind: "file" | "dir";
  sha: string;
  size: number;
  mtime: number;
}

export interface SearchHit {
  path: string;
  name: string;
  kind: "file" | "dir";
  sha: string;
  size?: number;
  mtime?: number;
  chunks?: string;
}

export interface SearchResult {
  items: SearchHit[];
  truncated: boolean;
}

export type TreeMutation =
  | { op: "put_file"; path: string[]; item: Omit<Item, "name">; createParents?: boolean }
  | { op: "mkdir"; path: string[]; recursive?: boolean }
  | { op: "delete"; path: string[] }
  | { op: "move"; from: string[]; to: string[]; overwrite?: boolean }
  | { op: "copy"; from: string[]; to: string[]; overwrite?: boolean }
  | { op: "insert_node"; path: string[]; node: Omit<Item, "name">; overwrite?: boolean; createParents?: boolean };

export interface CommitMeta {
  device: string;
  device_name: string;
  message: string;
  source: string;
}

export type MutationResult =
  | { ok: true; commit: string; replaced: boolean }
  | { ok: false; code: "not_found" | "conflict" | "precondition_failed" | "bad_request" | "quota_exceeded"; message: string };

type JobName = "drop" | "gc" | "migrate" | "purge_backend";

export interface BackendStat {
  backend: string;
  count: number;
  bytes: number;
}

export interface MigrateJobState {
  jobId: string;
  sourceBackend: string;
  targetBackend: string;
  done: number;
  bytes: number;
  skipped: number;
  retries: number;
}

export interface PurgeBackendJobState {
  jobId: string;
  backend: string;
  includeUnmigrated: boolean;
  done: number;
  bytes: number;
  retries: number;
}

const MIGRATE_BATCH_LIMIT = 10;
const MIGRATE_BATCH_BYTES = 16 * 1024 * 1024;
const PURGE_BATCH_LIMIT = 50;
const JOB_MAX_RETRIES = 5;

class MissingObj extends Error {
  constructor(public sha: string) {
    super(sha);
  }
}
class TooBig extends Error {}

export class Account extends DurableObject<Env> {
  sql: SqlStorage;
  private buckets = new Map<string, { tokens: number; at: number; saved: number }>();
  private treeStatsCache = new Map<string, { dirs: number; finder_items: number }>();
  private running = false;
  private gcKnown = false;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    withObjects(env);
    this.sql = ctx.storage.sql;
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS objects (
        sha TEXT PRIMARY KEY,
        kind TEXT NOT NULL,
        size INTEGER NOT NULL,
        state INTEGER NOT NULL,          -- 0 reserved/uploading, 1 stored
        bytes BLOB,                      -- trees, commits, chunks, and blobs <= INLINE_BLOB
        created INTEGER NOT NULL,
        epoch INTEGER,                   -- NULL: never committed yet; 0: committed; >0: last GC epoch
        cur INTEGER,                     -- 1: reachable from a head; 0: history only
        backend TEXT                     -- external blob storage id ('r2' | 'do' | 's3:<id>'); NULL = deployment default
      );
      CREATE INDEX IF NOT EXISTS objects_created ON objects(created);
      CREATE TABLE IF NOT EXISTS blob_copies (
        sha TEXT NOT NULL,
        backend TEXT NOT NULL,
        size INTEGER NOT NULL DEFAULT 0,
        created INTEGER NOT NULL,
        PRIMARY KEY (sha, backend)
      );
      CREATE INDEX IF NOT EXISTS blob_copies_backend ON blob_copies(backend);
      CREATE TABLE IF NOT EXISTS meta (k TEXT PRIMARY KEY, v);
      CREATE TABLE IF NOT EXISTS jobs (name TEXT PRIMARY KEY, due INTEGER NOT NULL, state TEXT NOT NULL);
      CREATE TABLE IF NOT EXISTS gc_todo (sha TEXT PRIMARY KEY);
      CREATE TABLE IF NOT EXISTS gc_roots (sha TEXT PRIMARY KEY);
    `);
    // Upgrade existing Account DOs created before `backend` existed.
    const cols = this.sql.exec("PRAGMA table_info(objects)").toArray();
    if (!cols.some((c) => c.name === "backend")) {
      this.sql.exec("ALTER TABLE objects ADD COLUMN backend TEXT");
    }
    this.sql.exec(
      "CREATE INDEX IF NOT EXISTS objects_backend ON objects(backend) WHERE state = 1 AND bytes IS NULL AND kind = 'blob'",
    );
  }

  private getMeta(k: string): any {
    return this.sql.exec("SELECT v FROM meta WHERE k = ?", k).toArray()[0]?.v ?? null;
  }

  private setMeta(k: string, v: unknown) {
    this.sql.exec("INSERT OR REPLACE INTO meta (k, v) VALUES (?, ?)", k, v);
  }

  private defaultQuota(): number {
    const q = Number(this.env.DEFAULT_QUOTA_BYTES);
    return Number.isSafeInteger(q) && q > 0 ? q : P.default_quota_bytes;
  }

  quota(): number {
    return (this.getMeta("custom_quota") as number | null) ?? this.defaultQuota();
  }

  setQuota(bytes: number) {
    this.setMeta("custom_quota", bytes);
  }

  used(): number {
    return this.sql.exec("SELECT COALESCE(SUM(size), 0) AS n FROM objects").one().n as number;
  }

  usage(): { current: number; history: number; quota: number } {
    const used = this.used();
    const history = Math.min(used, (this.getMeta("history") as number | null) ?? 0);
    return { current: used - history, history, quota: this.quota() };
  }

  /**
   * Compute live, per-library historical, and reclaimable storage directly from the
   * Account DO SQLite object graph (zero external R2 I/O).
   * ponytail: bounded to 50,000 visited objects per traversal to stay within Worker CPU limits;
   * for very large accounts, switch to incremental cached counters maintained by stepGc.
   */
  storageBreakdown(libs: { id: string; head: string | null; historyCommits: string[] }[]): {
    current: number;
    history: number;
    reclaimable: number;
    used: number;
    quota: number;
    libraries: { id: string; history_bytes: number; history_commits: number }[];
  } {
    const MAX_VISITED = 50_000;
    const collect = (roots: string[], exclude?: Set<string>) => {
      const sizes = new Map<string, number>();
      const stack: string[] = [];
      for (const r of roots) {
        if (r && !exclude?.has(r)) stack.push(r);
      }
      while (stack.length && sizes.size < MAX_VISITED) {
        const sha = stack.pop()!;
        if (sizes.has(sha) || exclude?.has(sha)) continue;
        const row = this.sql
          .exec("SELECT kind, size, bytes FROM objects WHERE sha = ? AND state = 1", sha)
          .toArray()[0];
        if (!row) continue;
        sizes.set(sha, row.size as number);
        const kind = row.kind as Kind;
        const raw = row.bytes ? new Uint8Array(row.bytes as ArrayBuffer) : null;
        if (!raw) continue;
        try {
          if (kind === "commit") {
            const c = decodeCommit(raw);
            if (!exclude?.has(c.tree) && !sizes.has(c.tree)) stack.push(c.tree);
          } else if (kind === "tree") {
            for (const it of decodeTree(raw)) {
              const [childSha] = stored(it);
              if (!exclude?.has(childSha) && !sizes.has(childSha)) stack.push(childSha);
            }
          } else if (kind === "chunks") {
            for (const chunkSha of decodeChunks(raw).chunks) {
              if (!exclude?.has(chunkSha) && !sizes.has(chunkSha)) stack.push(chunkSha);
            }
          }
        } catch (e) {
          if (!(e instanceof BadObject)) throw e;
        }
      }
      let bytes = 0;
      for (const sz of sizes.values()) bytes += sz;
      return { sizes, bytes };
    };

    const used = this.used();
    const headRoots = libs.map((l) => l.head).filter((h): h is string => !!h);
    const live = collect(headRoots);
    const liveSet = new Set(live.sizes.keys());

    const unionHistory = new Map<string, number>();
    const perLib: { id: string; history_bytes: number; history_commits: number }[] = [];
    for (const lib of libs) {
      if (!lib.historyCommits.length) {
        perLib.push({ id: lib.id, history_bytes: 0, history_commits: 0 });
        continue;
      }
      const h = collect(lib.historyCommits, liveSet);
      for (const [sha, sz] of h.sizes) unionHistory.set(sha, sz);
      perLib.push({
        id: lib.id,
        history_bytes: h.bytes,
        history_commits: lib.historyCommits.length,
      });
    }

    let history = 0;
    for (const sz of unionHistory.values()) history += sz;
    const current = Math.min(used, live.bytes);
    history = Math.min(used - current, history);
    const reclaimable = Math.max(0, used - current - history);
    return {
      current,
      history,
      reclaimable,
      used,
      quota: this.quota(),
      libraries: perLib,
    };
  }

  /**
   * Count total subdirectories and macOS Finder-visible items reachable from each commit head
   * (zero external R2 I/O). Finder item count skips dot-prefixed hidden entries and treats
   * macOS package bundles (.app, .pages, etc.) as a single item without recursing inside.
   * ponytail: in-memory head cache capped at 256 entries (cleared on overflow).
   */
  treeStats(heads: (string | null)[]): { dirs: number; finder_items: number }[] {
    const MAC_BUNDLE_EXTS = new Set([
      ".app",
      ".bundle",
      ".framework",
      ".pages",
      ".numbers",
      ".key",
      ".rtfd",
      ".pkg",
      ".xcodeproj",
      ".xcworkspace",
      ".playground",
      ".sparsebundle",
      ".photoslibrary",
      ".scptd",
      ".workflow",
    ]);
    const isMacBundle = (name: string) => {
      const dot = name.lastIndexOf(".");
      return dot > 0 && MAC_BUNDLE_EXTS.has(name.slice(dot).toLowerCase());
    };

    const dirMemo = new Map<string, number>([[EMPTY_TREE_SHA, 0]]);
    const finderMemo = new Map<string, number>([[EMPTY_TREE_SHA, 0]]);

    const countDirs = (treeSha: string, depth = 0): number => {
      const cached = dirMemo.get(treeSha);
      if (cached !== undefined) return cached;
      if (depth > 256) return 0;
      const raw = this.small(treeSha, "tree");
      if (!raw) return 0;
      let total = 0;
      try {
        for (const it of decodeTree(raw)) {
          if (it.kind === "dir") {
            total += 1 + countDirs(it.sha, depth + 1);
          }
        }
      } catch (e) {
        if (!(e instanceof BadObject)) throw e;
      }
      dirMemo.set(treeSha, total);
      return total;
    };

    const countFinder = (treeSha: string, depth = 0): number => {
      const cached = finderMemo.get(treeSha);
      if (cached !== undefined) return cached;
      if (depth > 256) return 0;
      const raw = this.small(treeSha, "tree");
      if (!raw) return 0;
      let total = 0;
      try {
        for (const it of decodeTree(raw)) {
          if (it.name.startsWith(".")) {
            // Finder Get Info skips hidden files but counts a hidden directory itself as 1 item without recursing inside.
            if (it.kind === "dir") total += 1;
            continue;
          }
          total += 1;
          if (it.kind === "dir" && !isMacBundle(it.name)) {
            total += countFinder(it.sha, depth + 1);
          }
        }
      } catch (e) {
        if (!(e instanceof BadObject)) throw e;
      }
      finderMemo.set(treeSha, total);
      return total;
    };

    return heads.map((head) => {
      if (!head) return { dirs: 0, finder_items: 0 };
      const hit = this.treeStatsCache.get(head);
      if (hit !== undefined) return hit;
      const cb = this.small(head, "commit");
      if (!cb) return { dirs: 0, finder_items: 0 };
      let stats = { dirs: 0, finder_items: 0 };
      try {
        const root = decodeCommit(cb).tree;
        stats = { dirs: countDirs(root), finder_items: countFinder(root) };
      } catch (e) {
        if (!(e instanceof BadObject)) throw e;
      }
      if (this.treeStatsCache.size >= 256) this.treeStatsCache.clear();
      this.treeStatsCache.set(head, stats);
      return stats;
    });
  }

  private touch(shas: string[]) {
    const t = Date.now();
    for (let i = 0; i < shas.length; i += 90) {
      const part = shas.slice(i, i + 90);
      this.sql.exec(
        `UPDATE objects SET created = ? WHERE created < ? AND sha IN (${part.map(() => "?").join(",")})`,
        t,
        t - DAY_MS,
        ...part,
      );
    }
  }

  missing(shas: string[]): string[] {
    const have = new Set<string>();
    for (let i = 0; i < shas.length; i += 90) {
      const part = shas.slice(i, i + 90);
      for (const r of this.sql.exec(
        `SELECT sha FROM objects WHERE state = 1 AND sha IN (${part.map(() => "?").join(",")})`,
        ...part,
      )) {
        have.add(r.sha as string);
      }
    }
    if (have.size) this.touch([...have]);
    return shas.filter((s) => !have.has(s));
  }

  reserve(sha: string, size: number, backend?: string): boolean {
    const row = this.sql.exec("SELECT state FROM objects WHERE sha = ?", sha).toArray()[0];
    if (row) {
      this.touch([sha]);
      return true;
    }
    if (this.used() + size > this.quota()) return false;
    const bid = backend ?? activeBackendId(this.env);
    this.sql.exec(
      "INSERT INTO objects (sha, kind, size, state, created, backend) VALUES (?, 'blob', ?, 0, ?, ?)",
      sha,
      size,
      Date.now(),
      bid,
    );
    return true;
  }

  stored(sha: string, backend?: string) {
    if (backend) {
      this.sql.exec("UPDATE objects SET state = 1, backend = ? WHERE sha = ?", backend, sha);
    } else {
      this.sql.exec("UPDATE objects SET state = 1 WHERE sha = ?", sha);
    }
  }

  release(sha: string) {
    this.sql.exec("DELETE FROM objects WHERE sha = ? AND state = 0", sha);
  }

  putSmall(sha: string, kind: Kind, bytes: ArrayBuffer): boolean {
    if (this.sql.exec("SELECT 1 FROM objects WHERE sha = ? AND state = 1", sha).toArray().length) {
      this.touch([sha]);
      return true;
    }
    if (this.used() + bytes.byteLength > this.quota()) return false;
    this.sql.exec(
      "INSERT OR REPLACE INTO objects (sha, kind, size, state, bytes, created) VALUES (?, ?, ?, 1, ?, ?)",
      sha,
      kind,
      bytes.byteLength,
      bytes,
      Date.now(),
    );
    return true;
  }

  accept(objs: { sha: string; kind: Kind; size: number; bytes?: ArrayBuffer }[], backend?: string): { ok: boolean; put: string[] } {
    const have = new Map<string, number>();
    for (let i = 0; i < objs.length; i += 90) {
      const part = objs.slice(i, i + 90).map((o) => o.sha);
      for (const r of this.sql.exec(`SELECT sha, state FROM objects WHERE sha IN (${part.map(() => "?").join(",")})`, ...part)) {
        have.set(r.sha as string, r.state as number);
      }
    }
    const fresh = objs.filter((o) => !have.has(o.sha));
    const adding = fresh.reduce((n, o) => n + o.size, 0);
    if (adding && this.used() + adding > this.quota()) return { ok: false, put: [] };
    const t = Date.now();
    const bid = backend ?? activeBackendId(this.env);
    for (const o of fresh) {
      if (o.kind === "blob" && !o.bytes) {
        this.sql.exec(
          "INSERT INTO objects (sha, kind, size, state, created, backend) VALUES (?, 'blob', ?, 0, ?, ?)",
          o.sha,
          o.size,
          t,
          bid,
        );
      } else {
        this.sql.exec(
          "INSERT INTO objects (sha, kind, size, state, bytes, created) VALUES (?, ?, ?, 1, ?, ?)",
          o.sha,
          o.kind,
          o.size,
          o.bytes!,
          t,
        );
      }
    }
    for (const o of objs) {
      if (o.kind === "blob" && o.bytes && have.get(o.sha) === 0) {
        this.sql.exec("UPDATE objects SET state = 1, bytes = ?, backend = NULL WHERE sha = ?", o.bytes, o.sha);
      }
    }
    if (have.size) this.touch([...have.keys()]);
    return {
      ok: true,
      put: objs.filter((o) => o.kind === "blob" && !o.bytes && have.get(o.sha) !== 1).map((o) => o.sha),
    };
  }

  storedMany(shas: string[], backend?: string) {
    for (const s of shas) this.stored(s, backend);
  }

  /** Counts and bytes of external blobs currently living on each backend (primary vs migrated copies). */
  backendStats(): { primary: BackendStat[]; copies: BackendStat[] } {
    const def = defaultBackendId(this.env);
    const primary = this.sql
      .exec(
        "SELECT COALESCE(backend, ?) AS backend, COUNT(*) AS count, COALESCE(SUM(size), 0) AS bytes FROM objects WHERE state = 1 AND kind = 'blob' AND bytes IS NULL GROUP BY COALESCE(backend, ?)",
        def,
        def,
      )
      .toArray()
      .map((r) => ({ backend: r.backend as string, count: r.count as number, bytes: r.bytes as number }));
    const copies = this.sql
      .exec(
        "SELECT backend, COUNT(*) AS count, COALESCE(SUM(size), 0) AS bytes FROM blob_copies GROUP BY backend",
      )
      .toArray()
      .map((r) => ({ backend: r.backend as string, count: r.count as number, bytes: r.bytes as number }));
    return { primary, copies };
  }

  getSmall(shas: string[]): SmallObject[] {
    const out: SmallObject[] = [];
    for (let i = 0; i < shas.length; i += 90) {
      const part = shas.slice(i, i + 90);
      for (const r of this.sql.exec(
        `SELECT sha, kind, bytes FROM objects WHERE state = 1 AND bytes IS NOT NULL AND sha IN (${part.map(() => "?").join(",")})`,
        ...part,
      )) {
        out.push({ sha: r.sha as string, kind: r.kind as Kind, bytes: r.bytes as ArrayBuffer });
      }
    }
    return out;
  }

  small(sha: string, kind: Kind): Uint8Array | null {
    const r = this.sql
      .exec("SELECT bytes FROM objects WHERE sha = ? AND kind = ? AND state = 1 AND bytes IS NOT NULL", sha, kind)
      .toArray()[0];
    return r ? new Uint8Array(r.bytes as ArrayBuffer) : null;
  }

  getChunks(sha: string): Chunks | null {
    const b = this.small(sha, "chunks");
    if (!b) return null;
    try {
      return decodeChunks(b);
    } catch {
      return null;
    }
  }

  private readTree(sha: string): Item[] {
    if (sha === EMPTY_TREE_SHA) {
      const b = this.small(sha, "tree");
      return b ? decodeTree(b) : [];
    }
    const b = this.small(sha, "tree");
    if (!b) throw new MissingObj(sha);
    return decodeTree(b);
  }

  /** Rate-limit check + path resolution combined in a single Account DO RPC. */
  takeAndResolve(
    headCommit: string | null,
    segments: string[],
    cost = 1,
    capacity: number = P.requests_per_minute,
    periodMs = 60_000,
  ): { ok: true; node: ResolvedNode | null } | { ok: false } {
    if (!this.take("requests", cost, capacity, periodMs)) {
      return { ok: false };
    }
    return { ok: true, node: this.resolve(headCommit, segments) };
  }

  /** Resolve a path inside a library's commit snapshot with zero external I/O. */
  resolve(headCommit: string | null, segments: string[]): ResolvedNode | null {
    let commitTime = 0;
    let treeSha = EMPTY_TREE_SHA;
    if (headCommit) {
      const cb = this.small(headCommit, "commit");
      if (!cb) return null;
      const c = decodeCommit(cb);
      commitTime = c.time;
      treeSha = c.tree;
    }
    if (segments.length === 0) {
      return { kind: "dir", sha: treeSha, items: headCommit ? this.readTree(treeSha) : [], mtime: commitTime };
    }
    let curTree = treeSha;
    for (let i = 0; i < segments.length; i++) {
      const items = headCommit ? this.readTree(curTree) : [];
      const found = items.find((it) => it.name === segments[i]);
      if (!found) return null;
      if (i === segments.length - 1) {
        if (found.kind === "dir") {
          return { kind: "dir", sha: found.sha, items: this.readTree(found.sha), mtime: commitTime };
        }
        const chunks = found.chunks ? this.getChunks(found.chunks) ?? undefined : undefined;
        return { kind: "file", item: found, chunks, mtime: found.mtime ?? commitTime };
      }
      if (found.kind !== "dir") return null;
      curTree = found.sha;
    }
    return null;
  }

  /**
   * Expand a directory subtree up to `maxDepth` (0 = target itself, 1 = direct children,
   * Infinity = recursive capped at `maxEntries`). Designed for WebDAV PROPFIND in one RPC.
   */
  listTree(headCommit: string | null, segments: string[], maxDepth: number, maxEntries = 2000): TreeEntry[] | null {
    const resolved = this.resolve(headCommit, segments);
    if (!resolved) return null;
    if (resolved.kind === "file") {
      return [
        {
          path: segments,
          kind: "file",
          sha: resolved.item.sha,
          size: resolved.item.size ?? 0,
          mtime: resolved.mtime,
        },
      ];
    }
    const out: TreeEntry[] = [
      { path: segments, kind: "dir", sha: resolved.sha, size: 0, mtime: resolved.mtime },
    ];
    if (maxDepth <= 0) return out;
    const walk = (prefix: string[], items: Item[], depthLeft: number) => {
      for (const it of items) {
        if (out.length >= maxEntries) return;
        const p = [...prefix, it.name];
        if (it.kind === "file") {
          out.push({ path: p, kind: "file", sha: it.sha, size: it.size ?? 0, mtime: it.mtime ?? resolved.mtime });
        } else {
          out.push({ path: p, kind: "dir", sha: it.sha, size: 0, mtime: resolved.mtime });
          if (depthLeft > 1) {
            walk(p, this.readTree(it.sha), depthLeft - 1);
          }
        }
      }
    };
    walk(segments, resolved.items, maxDepth);
    return out;
  }

  /**
   * Case-insensitive substring search by entry name across a directory subtree
   * inside this Account DO (zero external R2/network I/O).
   */
  searchTree(
    headCommit: string | null,
    segments: string[],
    query: string,
    limit = 200,
    maxVisited = 10_000,
  ): SearchResult | null {
    const resolved = this.resolve(headCommit, segments);
    if (!resolved || resolved.kind !== "dir") return null;
    const needle = query.trim().toLowerCase();
    if (!needle) return { items: [], truncated: false };

    const cap = Math.min(500, Math.max(1, limit));
    const items: SearchHit[] = [];
    let visited = 0;
    let truncated = false;

    const basePrefix = segments.join("/");
    const queue: Array<{ prefix: string; entries: Item[] | null; sha?: string }> = [
      { prefix: basePrefix, entries: resolved.items },
    ];
    let headIdx = 0;

    while (headIdx < queue.length) {
      const cur = queue[headIdx++];
      const entries = cur.entries ?? this.readTree(cur.sha!);
      for (const it of entries) {
        visited++;
        if (visited > maxVisited) {
          truncated = true;
          return { items, truncated };
        }
        const fullPath = cur.prefix ? `${cur.prefix}/${it.name}` : it.name;
        if (it.name.toLowerCase().includes(needle)) {
          if (items.length >= cap) {
            truncated = true;
            return { items, truncated };
          }
          items.push({
            path: fullPath,
            name: it.name,
            kind: it.kind,
            sha: it.sha,
            ...(it.size !== undefined ? { size: it.size } : {}),
            mtime: it.mtime ?? resolved.mtime,
            ...(it.chunks ? { chunks: it.chunks } : {}),
          });
        }
        if (it.kind === "dir") {
          queue.push({ prefix: fullPath, entries: null, sha: it.sha });
        }
      }
    }
    return { items, truncated };
  }

  /**
   * Apply a server-side tree mutation (Web UI or WebDAV write) on top of `baseHead`,
   * persist the newly created trees and commit inside this Account DO, and return the
   * new commit SHA for Library DO CAS advancement.
   */
  applyMutation(baseHead: string | null, mutation: TreeMutation, meta: CommitMeta): MutationResult {
    const pendingTrees = new Map<string, Uint8Array>();
    const loadDir = (sha: string): Item[] => {
      const staged = pendingTrees.get(sha);
      if (staged) return decodeTree(staged);
      if (sha === EMPTY_TREE_SHA) {
        const existing = this.small(sha, "tree");
        return existing ? decodeTree(existing) : [];
      }
      return this.readTree(sha);
    };
    const saveDir = (items: Item[]): string => {
      const bytes = encodeTree(items);
      const sha = objectSha("tree", bytes);
      pendingTrees.set(sha, bytes);
      return sha;
    };

    let baseTreeSha = EMPTY_TREE_SHA;
    if (baseHead) {
      const cb = this.small(baseHead, "commit");
      if (!cb) return { ok: false, code: "not_found", message: "基础提交不存在" };
      baseTreeSha = decodeCommit(cb).tree;
    } else {
      pendingTrees.set(EMPTY_TREE_SHA, EMPTY_TREE_BYTES);
    }

    const findNode = (rootSha: string, path: string[]): Item | null => {
      if (path.length === 0) return { name: "", kind: "dir", sha: rootSha };
      let cur = rootSha;
      for (let i = 0; i < path.length; i++) {
        const found = loadDir(cur).find((it) => it.name === path[i]);
        if (!found) return null;
        if (i === path.length - 1) return found;
        if (found.kind !== "dir") return null;
        cur = found.sha;
      }
      return null;
    };

    const setAt = (
      rootSha: string,
      path: string[],
      replacement: Item | null,
      opts: { createParents?: boolean; mode?: "put_file" | "mkdir" | "delete" | "insert"; overwrite?: boolean; recursive?: boolean },
    ): { ok: true; root: string; replaced: boolean } | Extract<MutationResult, { ok: false }> => {
      if (path.length === 0) return { ok: false, code: "bad_request", message: "路径不能为空" };
      const stack: { dirSha: string; items: Item[]; name: string }[] = [];
      let curSha = rootSha;
      for (let i = 0; i < path.length - 1; i++) {
        const seg = path[i];
        const items = loadDir(curSha);
        const child = items.find((it) => it.name === seg);
        if (!child) {
          if (opts.createParents) {
            pendingTrees.set(EMPTY_TREE_SHA, EMPTY_TREE_BYTES);
            stack.push({ dirSha: curSha, items, name: seg });
            curSha = EMPTY_TREE_SHA;
            continue;
          }
          return { ok: false, code: "not_found", message: "父目录不存在" };
        }
        if (child.kind !== "dir") return { ok: false, code: "conflict", message: "父路径不是目录" };
        stack.push({ dirSha: curSha, items, name: seg });
        curSha = child.sha;
      }

      const leafName = path[path.length - 1];
      const leafItems = [...loadDir(curSha)];
      const idx = leafItems.findIndex((it) => it.name === leafName);
      const existing = idx >= 0 ? leafItems[idx] : null;
      let replaced = false;

      if (opts.mode === "delete") {
        if (!existing) return { ok: false, code: "not_found", message: "目标不存在" };
        leafItems.splice(idx, 1);
      } else if (opts.mode === "mkdir") {
        if (existing) {
          if (opts.recursive && existing.kind === "dir") return { ok: true, root: rootSha, replaced: false };
          return { ok: false, code: "conflict", message: "目标路径已存在" };
        }
        pendingTrees.set(EMPTY_TREE_SHA, EMPTY_TREE_BYTES);
        leafItems.push({ name: leafName, kind: "dir", sha: EMPTY_TREE_SHA });
      } else if (opts.mode === "put_file") {
        if (existing && existing.kind === "dir") return { ok: false, code: "conflict", message: "目标路径是目录，无法覆盖为文件" };
        if (existing) {
          leafItems[idx] = replacement!;
          replaced = true;
        } else {
          leafItems.push(replacement!);
        }
      } else {
        // insert (for move / copy / cross-library insert)
        if (existing) {
          if (opts.overwrite === false) return { ok: false, code: "precondition_failed", message: "目标已存在且禁止覆盖" };
          leafItems[idx] = replacement!;
          replaced = true;
        } else {
          leafItems.push(replacement!);
        }
      }

      let updatedSha = saveDir(leafItems);
      for (let i = stack.length - 1; i >= 0; i--) {
        const frame = stack[i];
        const nextItems = [...frame.items];
        const fi = nextItems.findIndex((it) => it.name === frame.name);
        const dirEntry: Item = { name: frame.name, kind: "dir", sha: updatedSha };
        if (fi >= 0) nextItems[fi] = dirEntry;
        else nextItems.push(dirEntry);
        updatedSha = saveDir(nextItems);
      }
      return { ok: true, root: updatedSha, replaced };
    };

    const isDescendant = (parent: string[], candidate: string[]): boolean =>
      candidate.length >= parent.length && parent.every((seg, i) => candidate[i] === seg);

    let newRoot = baseTreeSha;
    let replaced = false;
    const isDelete = mutation.op === "delete";

    switch (mutation.op) {
      case "put_file": {
        const name = mutation.path[mutation.path.length - 1];
        if (!name) return { ok: false, code: "bad_request", message: "无效的文件路径" };
        const res = setAt(
          baseTreeSha,
          mutation.path,
          { ...mutation.item, name, kind: "file" },
          { mode: "put_file", createParents: mutation.createParents },
        );
        if (!res.ok) return res;
        newRoot = res.root;
        replaced = res.replaced;
        break;
      }
      case "mkdir": {
        const res = setAt(baseTreeSha, mutation.path, null, {
          mode: "mkdir",
          createParents: mutation.recursive,
          recursive: mutation.recursive,
        });
        if (!res.ok) return res;
        newRoot = res.root;
        break;
      }
      case "delete": {
        const res = setAt(baseTreeSha, mutation.path, null, { mode: "delete" });
        if (!res.ok) return res;
        newRoot = res.root;
        break;
      }
      case "move":
      case "copy": {
        if (mutation.from.length === 0 || mutation.to.length === 0) {
          return { ok: false, code: "bad_request", message: "源路径和目标路径不能为空" };
        }
        const src = findNode(baseTreeSha, mutation.from);
        if (!src) return { ok: false, code: "not_found", message: "源路径不存在" };
        if (src.kind === "dir" && isDescendant(mutation.from, mutation.to)) {
          return { ok: false, code: "conflict", message: "不能将目录移动或复制到自身子目录" };
        }
        if (mutation.from.join("/") === mutation.to.join("/")) {
          return { ok: false, code: "conflict", message: "源路径与目标路径相同" };
        }
        let workingRoot = baseTreeSha;
        if (mutation.op === "move") {
          const del = setAt(workingRoot, mutation.from, null, { mode: "delete" });
          if (!del.ok) return del;
          workingRoot = del.root;
        }
        const dstName = mutation.to[mutation.to.length - 1];
        const ins = setAt(workingRoot, mutation.to, { ...src, name: dstName }, {
          mode: "insert",
          overwrite: mutation.overwrite ?? true,
        });
        if (!ins.ok) return ins;
        newRoot = ins.root;
        replaced = ins.replaced;
        break;
      }
      case "insert_node": {
        const dstName = mutation.path[mutation.path.length - 1];
        if (!dstName) return { ok: false, code: "bad_request", message: "无效的目标路径" };
        const ins = setAt(baseTreeSha, mutation.path, { ...mutation.node, name: dstName }, {
          mode: "insert",
          overwrite: mutation.overwrite ?? true,
          createParents: mutation.createParents,
        });
        if (!ins.ok) return ins;
        newRoot = ins.root;
        replaced = ins.replaced;
        break;
      }
    }

    const commitBytes = encodeCommit({
      v: OBJECT_VERSION,
      tree: newRoot,
      parent: baseHead,
      device: meta.device,
      device_name: meta.device_name,
      time: Date.now(),
      message: meta.message,
      source: meta.source,
    });
    const commitSha = objectSha("commit", commitBytes);

    // Check quota for new metadata (deletes are always allowed so full accounts can free space).
    const toWrite: [string, Kind, Uint8Array][] = [];
    for (const [sha, bytes] of pendingTrees) toWrite.push([sha, "tree", bytes]);
    toWrite.push([commitSha, "commit", commitBytes]);

    let extraBytes = 0;
    for (const [sha, , bytes] of toWrite) {
      if (!this.sql.exec("SELECT 1 FROM objects WHERE sha = ? AND state = 1", sha).toArray().length) {
        extraBytes += bytes.length;
      }
    }
    if (!isDelete && extraBytes > 0 && this.used() + extraBytes > this.quota()) {
      return { ok: false, code: "quota_exceeded", message: "存储空间已满" };
    }
    const t = Date.now();
    for (const [sha, kind, bytes] of toWrite) {
      this.sql.exec(
        "INSERT OR IGNORE INTO objects (sha, kind, size, state, bytes, created) VALUES (?, ?, ?, 1, ?, ?)",
        sha,
        kind,
        bytes.length,
        bytes.slice().buffer,
        t,
      );
    }
    return { ok: true, commit: commitSha, replaced };
  }

  /**
   * Verify a commit before Library DO moves head from `expect` to `sha`:
   * confirms commit & tree structure, checks every newly referenced blob/chunk exists,
   * marks them committed (`epoch = 0`), and returns changed paths + byte/file deltas.
   */
  async verify(sha: string, expect: string | null, user?: string): Promise<Verified> {
    if (user) this.remember(user);
    const fetchTree = async (t: string): Promise<Item[]> => this.readTree(t);
    try {
      const cb = this.small(sha, "commit");
      if (!cb) return { ok: false, code: "missing_objects", message: "提交对象不存在", missing: [sha] };
      const c = decodeCommit(cb);
      if (c.parent !== expect) {
        return { ok: false, code: "bad_object", message: "提交的父节点与当前 head 不匹配" };
      }
      const pb = c.parent ? this.small(c.parent, "commit") : null;
      if (c.parent && !pb) return { ok: false, code: "bad_object", message: "父提交不存在" };
      const oldTree = pb ? decodeCommit(pb).tree : null;

      let need: [string, Kind][];
      try {
        need = await introduced(c.tree, oldTree, fetchTree);
      } catch (e) {
        if (e instanceof MissingObj) {
          return { ok: false, code: "missing_objects", message: "缺少目录树对象", missing: [e.sha] };
        }
        throw e;
      }

      // Expand chunk manifests so missing chunk blobs are caught before head moves.
      const required = new Set<string>(need.map(([s]) => s));
      for (const [s, k] of need) {
        if (k !== "chunks") continue;
        const manifestBytes = this.small(s, "chunks");
        if (!manifestBytes) continue; // caught by missing() below
        const manifest = decodeChunks(manifestBytes);
        for (const chunkSha of manifest.chunks) required.add(chunkSha);
      }

      const missing = this.missing([...required]);
      if (missing.length) {
        return {
          ok: false,
          code: "missing_objects",
          message: `缺少 ${missing.length} 个对象`,
          missing: missing.slice(0, 100),
        };
      }

      // Mark committed objects (`epoch = 0` from NULL) so GC distinguishes committed vs orphan uploads.
      const all = [sha, ...required];
      for (let i = 0; i < all.length; i += 90) {
        const part = all.slice(i, i + 90);
        this.sql.exec(
          `UPDATE objects SET epoch = 0 WHERE epoch IS NULL AND sha IN (${part.map(() => "?").join(",")})`,
          ...part,
        );
      }

      const d = await diff(oldTree, c.tree, fetchTree);
      const changes: PathChange[] = d.map(([path, , after]) => ({
        path,
        sha: after?.sha ?? null,
        size: after?.size ?? 0,
      }));
      let bytes = 0;
      let files = 0;
      for (const [, before, after] of d) {
        bytes += (after?.size ?? 0) - (before?.size ?? 0);
        files += (after ? 1 : 0) - (before ? 1 : 0);
      }
      if (this.getMeta("dirty") !== 1) this.setMeta("dirty", 1);
      return {
        ok: true,
        time: c.time,
        device_name: c.device_name,
        message: c.message,
        source: c.source,
        parent: c.parent,
        changes,
        bytes,
        files,
      };
    } catch (e) {
      if (e instanceof BadObject) return { ok: false, code: "bad_object", message: e.message };
      throw e;
    }
  }

  /** Compute file changes and newly introduced commit/tree objects between two commits. */
  async changes(from: string | null, to: string | null): Promise<{ changes: ChangedFile[] | null; objects: SmallObject[] }> {
    const none = { changes: null, objects: [] };
    const commitOf = (c: string | null): Uint8Array | null | undefined => (c === null ? null : this.small(c, "commit") ?? undefined);
    const read = new Map<string, Item[]>();
    const rawTrees = new Map<string, Uint8Array>();
    const fetch = async (t: string): Promise<Item[]> => {
      let items = read.get(t);
      if (items) return items;
      if (read.size >= MAX_CHANGE_TREES) throw new TooBig();
      const b = t === EMPTY_TREE_SHA ? this.small(t, "tree") ?? EMPTY_TREE_BYTES : this.small(t, "tree");
      if (!b) throw new MissingObj(t);
      items = decodeTree(b);
      read.set(t, items);
      rawTrees.set(t, b);
      return items;
    };
    try {
      const ca = commitOf(from);
      const cb = commitOf(to);
      if (ca === undefined || cb === undefined) return none;
      const a = ca ? decodeCommit(ca).tree : null;
      const b = cb ? decodeCommit(cb).tree : null;
      const d = await diff(a, b, fetch);
      if (d.length > MAX_CHANGES) return none;
      const changes: ChangedFile[] = d.map(([path, x, y]) => ({
        path,
        before: x?.sha ?? null,
        sha: y?.sha ?? null,
        size: y?.size ?? 0,
        ...(y?.mtime !== undefined ? { mtime: y.mtime } : {}),
        ...(y?.chunks ? { chunks: y.chunks } : {}),
      }));
      const objects: SmallObject[] = [];
      if (cb && to) {
        objects.push({ sha: to, kind: "commit", bytes: cb.slice().buffer as ArrayBuffer });
        let size = cb.length;
        for (const [sha, kind] of b ? await introduced(b, a, fetch) : []) {
          const t = rawTrees.get(sha);
          if (kind !== "tree" || !t || size + t.length > MAX_CHANGE_TREE_BYTES) continue;
          size += t.length;
          objects.push({ sha, kind, bytes: t.slice().buffer as ArrayBuffer });
        }
      }
      return { changes, objects };
    } catch (e) {
      if (e instanceof TooBig || e instanceof MissingObj || e instanceof BadObject) return none;
      throw e;
    }
  }

  /** Build a new commit whose tree matches `target` on top of `parent` (non-destructive restore). */
  restoreCommit(
    target: string,
    parent: string | null,
    device: string,
    deviceName: string,
  ): { ok: true; sha: string | null } | { ok: false; code: "not_found" | "bad_object"; message: string } {
    const tb = this.small(target, "commit");
    if (!tb) return { ok: false, code: "not_found", message: "目标历史版本不存在" };
    try {
      const t = decodeCommit(tb);
      if (parent) {
        const pb = this.small(parent, "commit");
        if (pb && decodeCommit(pb).tree === t.tree) return { ok: true, sha: null };
      }
      const bytes = encodeCommit({
        v: OBJECT_VERSION,
        tree: t.tree,
        parent,
        device,
        device_name: deviceName,
        time: Date.now(),
        message: `恢复至版本 ${target.slice(0, 8)}`,
        source: "restore",
      });
      const sha = objectSha("commit", bytes);
      this.sql.exec(
        "INSERT OR IGNORE INTO objects (sha, kind, size, state, bytes, created) VALUES (?, 'commit', ?, 1, ?, ?)",
        sha,
        bytes.length,
        bytes.slice().buffer,
        Date.now(),
      );
      this.touch([t.tree]);
      return { ok: true, sha };
    } catch (e) {
      if (e instanceof BadObject) return { ok: false, code: "bad_object", message: e.message };
      throw e;
    }
  }

  /** In-memory token bucket persisted at most once per minute to minimize SQLite writes. */
  take(name: string, cost: number, capacity: number, periodMs: number): boolean {
    const t = Date.now();
    let b = this.buckets.get(name);
    if (!b) {
      const saved = this.getMeta(`bucket:${name}`) as string | null;
      const [tokens, at] = saved ? saved.split(":").map(Number) : [capacity, t];
      b = { tokens, at, saved: t };
      this.buckets.set(name, b);
    }
    b.tokens = Math.min(capacity, b.tokens + ((t - b.at) / periodMs) * capacity);
    b.at = t;
    const ok = b.tokens >= cost;
    if (ok) b.tokens -= cost;
    if (t - b.saved >= 60_000) {
      this.setMeta(`bucket:${name}`, `${b.tokens}:${t}`);
      b.saved = t;
    }
    return ok;
  }

  // ---- Background jobs (DO alarm) ----

  remember(user: string) {
    if (this.getMeta("user") === null) this.setMeta("user", user);
    if (!this.gcKnown) {
      this.gcKnown = true;
      if (!this.job("gc")) {
        this.putJob("gc", Date.now() + DAY_MS, { phase: "start" });
        void this.schedule();
      }
    }
  }

  private job(name: JobName): { due: number; state: any } | null {
    const r = this.sql.exec("SELECT due, state FROM jobs WHERE name = ?", name).toArray()[0];
    return r ? { due: r.due as number, state: JSON.parse(r.state as string) } : null;
  }

  private putJob(name: JobName, due: number, state: unknown) {
    this.sql.exec("INSERT OR REPLACE INTO jobs (name, due, state) VALUES (?, ?, ?)", name, due, JSON.stringify(state));
  }

  private dropJob(name: JobName) {
    this.sql.exec("DELETE FROM jobs WHERE name = ?", name);
  }

  private async schedule() {
    const r = this.sql.exec("SELECT MIN(due) AS due FROM jobs").one().due as number | null;
    if (r === null) await this.ctx.storage.deleteAlarm();
    else {
      const at = Math.max(r, Date.now());
      if ((await this.ctx.storage.getAlarm()) !== at || r < Date.now()) await this.ctx.storage.setAlarm(at);
    }
  }

  async scheduleGc(user: string, delayMs = 0, release = false) {
    this.remember(user);
    this.setMeta("dirty", 1);
    if (release) this.setMeta("release", 1);
    const j = this.job("gc");
    const due = Date.now() + delayMs;
    if (!j) this.putJob("gc", due, { phase: "start" });
    else if (j.state.phase === "start" && j.due > due) this.putJob("gc", due, j.state);
    await this.schedule();
  }

  async dropLibraries(user: string, ids: string[], immediate = false) {
    this.remember(user);
    const j = this.job("drop");
    const libs = [...new Set([...(j?.state.libs ?? []), ...ids])];
    const nowList = [...new Set([...(j?.state.now ?? []), ...(immediate ? ids : [])])];
    this.putJob("drop", Date.now(), { libs, now: nowList });
    await this.schedule();
  }

  /** Synchronous full GC pass for admin triggers and automated tests. */
  async runGcNow(user: string, graceMs = 0): Promise<{ removed: number; freedBytes: number }> {
    this.remember(user);
    const t = Date.now();
    const epoch = ((this.getMeta("gc_epoch") as number | null) ?? 0) + 1;
    this.sql.exec("DELETE FROM gc_todo; DELETE FROM gc_roots;");
    const libs = (
      await this.env.DB.prepare("SELECT id FROM libraries WHERE user_id = ? ORDER BY id").bind(user).all<{ id: string }>()
    ).results.map((r) => r.id);

    for (const id of libs) {
      const r = await this.env.LIBRARY.get(this.env.LIBRARY.idFromName(id)).thin(user, t);
      if (r.head) this.sql.exec("INSERT OR IGNORE INTO gc_todo (sha) VALUES (?)", r.head);
      for (const c of r.retained) {
        if (c !== r.head) this.sql.exec("INSERT OR IGNORE INTO gc_roots (sha) VALUES (?)", c);
      }
    }

    // Mark current heads (cur = 1)
    this.drainMark(epoch, 1);
    // Mark history commits (cur = 0)
    this.sql.exec("INSERT OR IGNORE INTO gc_todo (sha) SELECT sha FROM gc_roots; DELETE FROM gc_roots;");
    this.drainMark(epoch, 0);

    const historyBytes = this.sql
      .exec("SELECT COALESCE(SUM(size), 0) AS n FROM objects WHERE created <= ? AND NOT (epoch IS ? AND cur IS 1)", t, epoch)
      .one().n as number;
    this.setMeta("history", historyBytes);

    const cutoff = t - graceMs;
    const storageState = await loadStorageState(this.env, { force: true });
    let removed = 0;
    let freedBytes = 0;
    for (;;) {
      const batch = await this.ctx.blockConcurrencyWhile(async () => {
        const rows = this.sql
          .exec(
            "SELECT sha, kind, size, backend, bytes IS NULL AS r2 FROM objects WHERE state = 1 AND (epoch IS NULL OR epoch != ?) AND created <= ? LIMIT 500",
            epoch,
            cutoff,
          )
          .toArray();
        if (!rows.length) return { count: 0, freed: 0 };
        await this.deleteGrouped(user, rows, storageState);
        for (let i = 0; i < rows.length; i += 90) {
          const part = rows.slice(i, i + 90).map((r) => r.sha as string);
          this.sql.exec(`DELETE FROM objects WHERE sha IN (${part.map(() => "?").join(",")})`, ...part);
        }
        const freed = rows.reduce((n, r) => n + (r.size as number), 0);
        return { count: rows.length, freed };
      });
      removed += batch.count;
      freedBytes += batch.freed;
      if (batch.count < 500) break;
    }

    if (freedBytes > 0) {
      this.setMeta("history", Math.max(0, ((this.getMeta("history") as number | null) ?? 0) - freedBytes));
    }
    this.setMeta("gc_epoch", epoch);
    this.setMeta("gc_full", t);
    this.setMeta("dirty", 0);
    this.sql.exec("DELETE FROM gc_todo; DELETE FROM gc_roots;");
    await this.env.DB.prepare("UPDATE users SET gc_at = ? WHERE id = ?").bind(t, user).run();
    return { removed, freedBytes };
  }

  private drainMark(epoch: number, cur: number) {
    for (;;) {
      const rows = this.sql.exec("SELECT sha FROM gc_todo LIMIT 200").toArray();
      if (!rows.length) break;
      for (const r of rows) {
        this.sql.exec("DELETE FROM gc_todo WHERE sha = ?", r.sha);
        this.markOne(r.sha as string, epoch, cur);
      }
    }
  }

  private markOne(sha: string, epoch: number, cur: number): number {
    const r = this.sql.exec("SELECT kind, bytes, epoch FROM objects WHERE sha = ? AND state = 1", sha).toArray()[0];
    if (!r || r.epoch === epoch) return 1;
    this.sql.exec("UPDATE objects SET epoch = ?, cur = ? WHERE sha = ?", epoch, cur, sha);
    const leaf = (s: string) =>
      this.sql.exec("UPDATE objects SET epoch = ?, cur = ? WHERE sha = ? AND (epoch IS NULL OR epoch != ?)", epoch, cur, s, epoch);
    const push = (s: string) => this.sql.exec("INSERT OR IGNORE INTO gc_todo (sha) VALUES (?)", s);
    const b = r.bytes ? new Uint8Array(r.bytes as ArrayBuffer) : null;
    try {
      if (r.kind === "commit" && b) {
        push(decodeCommit(b).tree);
        return 2;
      }
      if (r.kind === "tree" && b) {
        const items = decodeTree(b);
        for (const it of items) {
          const [s, k] = stored(it);
          if (k === "blob") leaf(s);
          else push(s);
        }
        return 1 + items.length;
      }
      if (r.kind === "chunks" && b) {
        const c = decodeChunks(b);
        for (const chunkSha of c.chunks) leaf(chunkSha);
        return 1 + c.chunks.length;
      }
    } catch (e) {
      if (!(e instanceof BadObject)) throw e;
    }
    return 1;
  }

  async alarm() {
    if (this.running) {
      await this.ctx.storage.setAlarm(Date.now() + 1000);
      return;
    }
    const user = this.getMeta("user") as string | null;
    if (!user) return;
    this.running = true;
    try {
      const t = Date.now();
      const due = new Map(
        this.sql
          .exec("SELECT name, due, state FROM jobs WHERE due <= ?", t)
          .toArray()
          .map((r) => [r.name as JobName, JSON.parse(r.state as string)]),
      );
      const name = (["drop", "migrate", "purge_backend", "gc"] as JobName[]).find((n) => due.has(n));
      if (name) {
        const state = due.get(name);
        const next =
          name === "drop"
            ? await this.stepDrop(user, state)
            : name === "migrate"
              ? await this.stepMigrate(user, state as MigrateJobState)
              : name === "purge_backend"
                ? await this.stepPurgeBackend(user, state as PurgeBackendJobState)
                : await this.stepGc(user, state);
        if (next === null) this.dropJob(name);
        else this.putJob(name, next.due ?? Date.now(), next.state);
      }
    } finally {
      this.running = false;
    }
    await this.schedule();
  }

  private async deleteGrouped(user: string, rows: Record<string, SqlStorageValue>[], storageState: Awaited<ReturnType<typeof loadStorageState>>) {
    const def = defaultBackendId(this.env);
    const byBackend = new Map<string, string[]>();
    for (const r of rows) {
      if (r.kind !== "blob" || !r.r2) continue;
      const bid = (r.backend as string | null) ?? def;
      const list = byBackend.get(bid);
      const key = blobKey(user, r.sha as string);
      if (list) list.push(key);
      else byBackend.set(bid, [key]);
    }
    for (const [bid, keys] of byBackend) {
      const bucket = bucketFromState(this.env, bid, storageState);
      if (bucket && keys.length) await bucket.delete(keys);
    }
  }

  async startMigrateJob(user: string, jobId: string, sourceBackend: string, targetBackend: string) {
    this.remember(user);
    const state: MigrateJobState = { jobId, sourceBackend, targetBackend, done: 0, bytes: 0, skipped: 0, retries: 0 };
    this.putJob("migrate", Date.now(), state);
    await this.schedule();
  }

  async startPurgeBackendJob(user: string, jobId: string, backend: string, includeUnmigrated: boolean) {
    this.remember(user);
    const state: PurgeBackendJobState = { jobId, backend, includeUnmigrated, done: 0, bytes: 0, retries: 0 };
    this.putJob("purge_backend", Date.now(), state);
    await this.schedule();
  }

  async cancelStorageJob(jobId: string) {
    for (const name of ["migrate", "purge_backend"] as const) {
      const j = this.job(name);
      if (j?.state?.jobId === jobId) this.dropJob(name);
    }
    await this.schedule();
  }

  private async jobCancelled(jobId: string): Promise<boolean> {
    const row = await this.env.DB.prepare("SELECT status FROM storage_jobs WHERE id = ?").bind(jobId).first<{ status: string }>();
    return !row || row.status === "cancelled";
  }

  private async reportJobUser(
    jobId: string,
    user: string,
    status: "running" | "done" | "failed" | "cancelled",
    objectsDone: number,
    bytesDone: number,
    skipped: number,
    error = "",
  ) {
    const t = Date.now();
    await this.env.DB.prepare(
      `INSERT INTO storage_job_users (job_id, user_id, status, objects_done, bytes_done, skipped, error, updated_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT(job_id, user_id) DO UPDATE SET
         status = excluded.status,
         objects_done = excluded.objects_done,
         bytes_done = excluded.bytes_done,
         skipped = excluded.skipped,
         error = excluded.error,
         updated_at = excluded.updated_at`,
    )
      .bind(jobId, user, status, objectsDone, bytesDone, skipped, error.slice(0, 500), t)
      .run();

    const agg = await this.env.DB.prepare(
      `SELECT
         COUNT(*) AS users_total,
         SUM(CASE WHEN status IN ('done', 'failed', 'cancelled') THEN 1 ELSE 0 END) AS users_done,
         SUM(CASE WHEN status = 'running' THEN 1 ELSE 0 END) AS users_running,
         SUM(CASE WHEN status = 'failed' THEN 1 ELSE 0 END) AS users_failed,
         COALESCE(SUM(objects_done), 0) AS objects_done,
         COALESCE(SUM(bytes_done), 0) AS bytes_done,
         COALESCE(SUM(skipped), 0) AS skipped,
         MAX(CASE WHEN status = 'failed' THEN error ELSE '' END) AS last_error
       FROM storage_job_users WHERE job_id = ?`,
    )
      .bind(jobId)
      .first<{
        users_total: number;
        users_done: number;
        users_running: number;
        users_failed: number;
        objects_done: number;
        bytes_done: number;
        skipped: number;
        last_error: string | null;
      }>();

    if (!agg) return;
    const curJob = await this.env.DB.prepare("SELECT status FROM storage_jobs WHERE id = ?")
      .bind(jobId)
      .first<{ status: string }>();
    if (!curJob || curJob.status === "cancelled") return;
    const nextStatus =
      (agg.users_running ?? 0) > 0 ? "running" : (agg.users_failed ?? 0) > 0 ? "failed" : "done";
    await this.env.DB.prepare(
      `UPDATE storage_jobs
       SET status = ?, users_total = ?, users_done = ?, objects_done = ?, bytes_done = ?, skipped = ?, error = ?, updated_at = ?
       WHERE id = ? AND status != 'cancelled'`,
    )
      .bind(
        nextStatus,
        agg.users_total ?? 0,
        agg.users_done ?? 0,
        agg.objects_done ?? 0,
        agg.bytes_done ?? 0,
        agg.skipped ?? 0,
        agg.last_error ?? "",
        t,
        jobId,
      )
      .run();
  }

  private async stepMigrate(user: string, s: MigrateJobState): Promise<{ state: MigrateJobState; due?: number } | null> {
    if (await this.jobCancelled(s.jobId)) {
      await this.reportJobUser(s.jobId, user, "cancelled", s.done, s.bytes, s.skipped);
      return null;
    }
    const def = defaultBackendId(this.env);
    const rows = this.sql
      .exec(
        `SELECT sha, size, COALESCE(backend, ?) AS src
         FROM objects
         WHERE state = 1 AND kind = 'blob' AND bytes IS NULL
           AND COALESCE(backend, ?) != ?
           AND (? = '*' OR COALESCE(backend, ?) = ?)
         ORDER BY sha LIMIT ?`,
        def,
        def,
        s.targetBackend,
        s.sourceBackend,
        def,
        s.sourceBackend,
        MIGRATE_BATCH_LIMIT,
      )
      .toArray();

    if (!rows.length) {
      await this.reportJobUser(s.jobId, user, "done", s.done, s.bytes, s.skipped);
      return null;
    }

    let next: MigrateJobState = { ...s, retries: 0 };
    try {
      const dstBucket = await bucketForBackend(this.env, s.targetBackend, { force: true });
      const srcCache = new Map<string, R2Bucket>();
      let batchBytes = 0;

      for (const r of rows) {
        const sha = r.sha as string;
        const size = r.size as number;
        const src = r.src as string;
        if (src === s.targetBackend) continue;

        const key = blobKey(user, sha);
        const existing = await dstBucket.head(key);
        if (existing && existing.size === size) {
          this.ctx.storage.transactionSync(() => {
            this.sql.exec("UPDATE objects SET backend = ? WHERE sha = ?", s.targetBackend, sha);
            this.sql.exec(
              "INSERT OR IGNORE INTO blob_copies (sha, backend, size, created) VALUES (?, ?, ?, ?)",
              sha,
              src,
              size,
              Date.now(),
            );
          });
          next.skipped++;
          continue;
        }

        let srcBucket = srcCache.get(src);
        if (!srcBucket) {
          srcBucket = await bucketForBackend(this.env, src, { force: true });
          srcCache.set(src, srcBucket);
        }
        const obj = await srcBucket.get(key);
        if (!obj) {
          throw new Error(`源对象缺失 (${src}): ${sha.slice(0, 12)}`);
        }
        const buf = await obj.arrayBuffer();
        if (buf.byteLength !== size) {
          throw new Error(`源对象大小不匹配 (${src}): ${sha.slice(0, 12)} expected=${size} got=${buf.byteLength}`);
        }
        await dstBucket.put(key, buf);
        this.ctx.storage.transactionSync(() => {
          this.sql.exec("UPDATE objects SET backend = ? WHERE sha = ?", s.targetBackend, sha);
          this.sql.exec(
            "INSERT OR IGNORE INTO blob_copies (sha, backend, size, created) VALUES (?, ?, ?, ?)",
            sha,
            src,
            size,
            Date.now(),
          );
        });
        next.done++;
        next.bytes += size;
        batchBytes += size;
        if (batchBytes >= MIGRATE_BATCH_BYTES) break;
      }

      await this.reportJobUser(s.jobId, user, "running", next.done, next.bytes, next.skipped);
      return { state: next, due: Date.now() };
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      const retries = s.retries + 1;
      if (retries > JOB_MAX_RETRIES) {
        await this.reportJobUser(s.jobId, user, "failed", next.done, next.bytes, next.skipped, msg);
        return null;
      }
      await this.reportJobUser(s.jobId, user, "running", next.done, next.bytes, next.skipped, msg);
      return { state: { ...next, retries }, due: Date.now() + 5000 * 2 ** (retries - 1) };
    }
  }

  private async stepPurgeBackend(
    user: string,
    s: PurgeBackendJobState,
  ): Promise<{ state: PurgeBackendJobState; due?: number } | null> {
    if (await this.jobCancelled(s.jobId)) {
      await this.reportJobUser(s.jobId, user, "cancelled", s.done, s.bytes, 0);
      return null;
    }

    let next: PurgeBackendJobState = { ...s, retries: 0 };
    try {
      const copyRows = this.sql
        .exec("SELECT sha, size FROM blob_copies WHERE backend = ? ORDER BY sha LIMIT ?", s.backend, PURGE_BATCH_LIMIT)
        .toArray();
      if (copyRows.length) {
        const bucket = await bucketForBackend(this.env, s.backend, { force: true });
        await bucket.delete(copyRows.map((r) => blobKey(user, r.sha as string)));
        this.ctx.storage.transactionSync(() => {
          for (const r of copyRows) {
            this.sql.exec("DELETE FROM blob_copies WHERE backend = ? AND sha = ?", s.backend, r.sha);
          }
        });
        next.done += copyRows.length;
        next.bytes += copyRows.reduce((n, r) => n + (r.size as number), 0);
        await this.reportJobUser(s.jobId, user, "running", next.done, next.bytes, 0);
        return { state: next, due: Date.now() };
      }

      if (s.includeUnmigrated) {
        const def = defaultBackendId(this.env);
        const objRows = this.sql
          .exec(
            `SELECT sha, size FROM objects
             WHERE state = 1 AND kind = 'blob' AND bytes IS NULL AND COALESCE(backend, ?) = ?
             ORDER BY sha LIMIT ?`,
            def,
            s.backend,
            PURGE_BATCH_LIMIT,
          )
          .toArray();
        if (objRows.length) {
          const bucket = await bucketForBackend(this.env, s.backend, { force: true });
          await bucket.delete(objRows.map((r) => blobKey(user, r.sha as string)));
          this.ctx.storage.transactionSync(() => {
            for (const r of objRows) {
              this.sql.exec("DELETE FROM objects WHERE sha = ?", r.sha);
            }
          });
          next.done += objRows.length;
          next.bytes += objRows.reduce((n, r) => n + (r.size as number), 0);
          await this.reportJobUser(s.jobId, user, "running", next.done, next.bytes, 0);
          return { state: next, due: Date.now() };
        }
      }

      await this.reportJobUser(s.jobId, user, "done", next.done, next.bytes, 0);
      return null;
    } catch (e) {
      const msg = e instanceof Error ? e.message : String(e);
      const retries = s.retries + 1;
      if (retries > JOB_MAX_RETRIES) {
        await this.reportJobUser(s.jobId, user, "failed", next.done, next.bytes, 0, msg);
        return null;
      }
      await this.reportJobUser(s.jobId, user, "running", next.done, next.bytes, 0, msg);
      return { state: { ...next, retries }, due: Date.now() + 5000 * 2 ** (retries - 1) };
    }
  }

  private async stepDrop(user: string, s: { libs: string[]; now?: string[] }): Promise<{ state: any; due?: number } | null> {
    const libs = [...s.libs];
    const nowList = s.now ?? [];
    for (let i = 0; libs.length && i < 4; i++) {
      const id = libs[0];
      const cutoff = nowList.includes(id) ? Date.now() : Date.now() - 30 * DAY_MS;
      const due = await this.env.DB.prepare(
        "SELECT 1 FROM libraries WHERE id = ? AND user_id = ? AND deleted_at IS NOT NULL AND deleted_at <= ?",
      )
        .bind(id, user, cutoff)
        .first();
      if (due) {
        await this.env.LIBRARY.get(this.env.LIBRARY.idFromName(id)).purge(user);
        await this.env.DB.prepare("DELETE FROM libraries WHERE id = ? AND user_id = ?").bind(id, user).run();
      }
      libs.shift();
    }
    if (libs.length) return { state: { libs, now: nowList } };
    await this.scheduleGc(user, 0, nowList.length > 0);
    return null;
  }

  private async stepGc(user: string, s: any): Promise<{ state: any; due?: number }> {
    const t = Date.now();
    switch (s.phase) {
      case "start": {
        const release = !!this.getMeta("release");
        if (!release && !this.getMeta("dirty") && t - ((this.getMeta("gc_full") as number | null) ?? 0) < GRACE_MS) {
          return { state: { phase: "start" }, due: t + DAY_MS };
        }
        this.sql.exec("DELETE FROM gc_todo; DELETE FROM gc_roots;");
        const libs = (
          await this.env.DB.prepare("SELECT id FROM libraries WHERE user_id = ? ORDER BY id").bind(user).all<{ id: string }>()
        ).results.map((r) => r.id);
        this.setMeta("dirty", 0);
        this.setMeta("release", 0);
        return {
          state: {
            phase: "thin",
            epoch: ((this.getMeta("gc_epoch") as number | null) ?? 0) + 1,
            started: t,
            libs,
            i: 0,
            release,
          },
        };
      }
      case "thin": {
        const part: string[] = s.libs.slice(s.i, s.i + 6);
        for (const id of part) {
          const r = await this.env.LIBRARY.get(this.env.LIBRARY.idFromName(id)).thin(user, s.started);
          if (r.head) this.sql.exec("INSERT OR IGNORE INTO gc_todo (sha) VALUES (?)", r.head);
          for (const c of r.retained) {
            if (c !== r.head) this.sql.exec("INSERT OR IGNORE INTO gc_roots (sha) VALUES (?)", c);
          }
        }
        const i = s.i + part.length;
        return { state: i >= s.libs.length ? { ...s, i, phase: "mark", cur: 1 } : { ...s, i } };
      }
      case "mark": {
        let budget = 1000;
        let empty = false;
        while (budget > 0 && !empty) {
          const rows = this.sql.exec("SELECT sha FROM gc_todo LIMIT 100").toArray();
          if (!rows.length) empty = true;
          for (const r of rows) {
            this.sql.exec("DELETE FROM gc_todo WHERE sha = ?", r.sha);
            budget -= this.markOne(r.sha as string, s.epoch, s.cur);
          }
        }
        if (!empty) return { state: s };
        if (s.cur === 1) {
          this.sql.exec("INSERT OR IGNORE INTO gc_todo (sha) SELECT sha FROM gc_roots; DELETE FROM gc_roots;");
          return { state: { ...s, cur: 0 } };
        }
        const hist = this.sql
          .exec(
            "SELECT COALESCE(SUM(size), 0) AS n FROM objects WHERE created < ? AND NOT (epoch IS ? AND cur IS 1)",
            s.started,
            s.epoch,
          )
          .one().n as number;
        this.setMeta("history", hist);
        return { state: { ...s, phase: "sweep" } };
      }
      case "sweep": {
        const cutoff = s.started - GRACE_MS;
        const released = s.release ? s.started - RELEASE_GRACE_MS : cutoff;
        const storageState = await loadStorageState(this.env, { force: true });
        for (let k = 0; k < 4; k++) {
          const n = await this.ctx.blockConcurrencyWhile(async () => {
            const rows = this.sql
              .exec(
                "SELECT sha, kind, size, created, backend, bytes IS NULL AS r2 FROM objects WHERE (epoch IS NULL OR epoch != ?) AND (created < ? OR (epoch IS NOT NULL AND created < ?)) LIMIT 500",
                s.epoch,
                cutoff,
                released,
              )
              .toArray();
            await this.deleteGrouped(user, rows, storageState);
            for (let i = 0; i < rows.length; i += 90) {
              const part = rows.slice(i, i + 90).map((r) => r.sha as string);
              this.sql.exec(`DELETE FROM objects WHERE sha IN (${part.map(() => "?").join(",")})`, ...part);
            }
            const freed = rows.reduce((sum, r) => sum + ((r.created as number) < s.started ? (r.size as number) : 0), 0);
            if (freed) this.setMeta("history", Math.max(0, ((this.getMeta("history") as number | null) ?? 0) - freed));
            return rows.length;
          });
          if (n < 500) {
            this.setMeta("gc_epoch", s.epoch);
            this.setMeta("gc_full", t);
            this.sql.exec("DELETE FROM gc_todo; DELETE FROM gc_roots;");
            await this.env.DB.prepare("UPDATE users SET gc_at = ? WHERE id = ?").bind(t, user).run();
            return { state: { phase: "start" }, due: t + DAY_MS };
          }
        }
        return { state: s };
      }
      default:
        return { state: { phase: "start" }, due: t + DAY_MS };
    }
  }

  /** Helper for tests: object count inside this Account DO. */
  objectCount(): number {
    return this.sql.exec("SELECT COUNT(*) AS n FROM objects").one().n as number;
  }
}

export { compareNames };
