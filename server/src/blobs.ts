// Durable Object fallback blob store when R2 is not bound (free Cloudflare accounts without R2).
// Adapts a single `Blobs` DO onto the subset of `R2Bucket` used by CloudCove:
// `put`, `get` (with range), `head`, `delete`, and `list`.
// Large blobs are sliced into 1 MiB rows to stay below DO SQLite's 2 MiB value limit.

import { DurableObject } from "cloudflare:workers";
import type { Env } from "./env";
import { hasS3Config, isS3Bucket, s3Bucket } from "./s3";

export const PIECE = 1024 * 1024;
const CALL = 8 * 1024 * 1024;

export class Blobs extends DurableObject<Env> {
  sql: SqlStorage;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS blobs (key TEXT PRIMARY KEY, size INTEGER NOT NULL, uploaded INTEGER NOT NULL);
      CREATE TABLE IF NOT EXISTS pieces (key TEXT NOT NULL, n INTEGER NOT NULL, bytes BLOB NOT NULL, PRIMARY KEY (key, n));
    `);
  }

  write(key: string, at: number, bytes: ArrayBuffer, done: boolean) {
    this.ctx.storage.transactionSync(() => {
      if (at === 0) {
        this.sql.exec("DELETE FROM pieces WHERE key = ?", key);
        this.sql.exec("DELETE FROM blobs WHERE key = ?", key);
      }
      const b = new Uint8Array(bytes);
      for (let i = 0; i < b.length; i += PIECE) {
        this.sql.exec(
          "INSERT OR REPLACE INTO pieces (key, n, bytes) VALUES (?, ?, ?)",
          key,
          (at + i) / PIECE,
          b.subarray(i, i + PIECE),
        );
      }
      if (done) {
        this.sql.exec("INSERT OR REPLACE INTO blobs (key, size, uploaded) VALUES (?, ?, ?)", key, at + b.length, Date.now());
      }
    });
  }

  size(key: string): number | null {
    return (this.sql.exec("SELECT size FROM blobs WHERE key = ?", key).toArray()[0]?.size as number | undefined) ?? null;
  }

  read(key: string, off: number, len: number): ArrayBuffer | null {
    const size = this.size(key);
    if (size === null) return null;
    const end = Math.min(size, off + Math.max(0, len));
    if (end <= off) return new ArrayBuffer(0);
    const out = new Uint8Array(end - off);
    const rows = this.sql
      .exec(
        "SELECT n, bytes FROM pieces WHERE key = ? AND n >= ? AND n <= ? ORDER BY n",
        key,
        Math.floor(off / PIECE),
        Math.floor((end - 1) / PIECE),
      )
      .toArray();
    for (const r of rows) {
      const p = new Uint8Array(r.bytes as ArrayBuffer);
      const start = (r.n as number) * PIECE;
      const from = Math.max(off, start);
      const to = Math.min(end, start + p.length);
      if (to > from) out.set(p.subarray(from - start, to - start), from - off);
    }
    return out.buffer;
  }

  remove(keys: string[]) {
    this.ctx.storage.transactionSync(() => {
      for (const k of keys) {
        this.sql.exec("DELETE FROM pieces WHERE key = ?", k);
        this.sql.exec("DELETE FROM blobs WHERE key = ?", k);
      }
    });
  }

  list(prefix: string, after: string, limit: number): { key: string; size: number; uploaded: number }[] {
    return this.sql
      .exec(
        "SELECT key, size, uploaded FROM blobs WHERE key > ? AND substr(key, 1, ?) = ? ORDER BY key LIMIT ?",
        after,
        prefix.length,
        prefix,
        limit,
      )
      .toArray()
      .map((r) => ({ key: r.key as string, size: r.size as number, uploaded: r.uploaded as number }));
  }

  stored(): number {
    return this.sql.exec("SELECT COALESCE(SUM(size), 0) AS n FROM blobs").one().n as number;
  }
}

type Stub = DurableObjectStub<Blobs>;

async function bytesOf(v: unknown): Promise<Uint8Array> {
  if (v instanceof Uint8Array) return v;
  if (v instanceof ArrayBuffer) return new Uint8Array(v);
  if (ArrayBuffer.isView(v)) return new Uint8Array(v.buffer, v.byteOffset, v.byteLength);
  if (typeof v === "string") return new TextEncoder().encode(v);
  if (v instanceof ReadableStream) return new Uint8Array(await new Response(v).arrayBuffer());
  if (v instanceof Blob) return new Uint8Array(await v.arrayBuffer());
  throw new Error("unsupported blob value");
}

function lazy(key: string, size: number, s: Stub, off: number, end: number) {
  const all = async () => {
    const out = new Uint8Array(end - off);
    for (let at = off; at < end; at += CALL) {
      const b = await s.read(key, at, Math.min(CALL, end - at));
      if (b === null) throw new Error(`${key} disappeared while being read`);
      out.set(new Uint8Array(b), at - off);
    }
    return out.buffer;
  };
  return {
    key,
    size,
    etag: "",
    httpEtag: "",
    uploaded: new Date(),
    get body() {
      let at = off;
      return new ReadableStream<Uint8Array>({
        async pull(c) {
          if (at >= end) {
            c.close();
            return;
          }
          const b = await s.read(key, at, Math.min(PIECE, end - at));
          if (b === null) {
            c.error(new Error(`${key} disappeared while being read`));
            return;
          }
          at += b.byteLength || end;
          c.enqueue(new Uint8Array(b));
        },
      });
    },
    arrayBuffer: all,
    text: async () => new TextDecoder().decode(await all()),
  };
}

const doBuckets = new WeakSet<object>();
export const isDoBucket = (b: unknown): boolean => typeof b === "object" && b !== null && doBuckets.has(b);

export function doBucket(ns: DurableObjectNamespace<Blobs>, hint?: string): R2Bucket {
  const id = ns.idFromName("blobs");
  const opts = hint ? { locationHint: hint as DurableObjectLocationHint } : undefined;
  const at = (): Stub => ns.get(id, opts);
  const bucket = {
    async put(key: string, value: unknown) {
      const s = at();
      const b = await bytesOf(value);
      if (b.length <= CALL) {
        await s.write(key, 0, b.slice().buffer as ArrayBuffer, true);
      } else {
        for (let off = 0; off < b.length; off += CALL) {
          await s.write(key, off, b.slice(off, off + CALL).buffer as ArrayBuffer, off + CALL >= b.length);
        }
      }
      return { key, size: b.length } as any;
    },
    async get(key: string, opts?: { range?: { offset?: number; length?: number } }) {
      const s = at();
      const size = await s.size(key);
      if (size === null) return null;
      const off = opts?.range?.offset ?? 0;
      const end = Math.min(size, off + (opts?.range?.length ?? size - off));
      return lazy(key, size, s, off, end);
    },
    async head(key: string) {
      const size = await at().size(key);
      return size === null ? null : { key, size };
    },
    async delete(keys: string | string[]) {
      const list = Array.isArray(keys) ? keys : [keys];
      const s = at();
      for (let i = 0; i < list.length; i += 500) await s.remove(list.slice(i, i + 500));
    },
    async list(o?: { prefix?: string; limit?: number; cursor?: string }) {
      const limit = Math.min(1000, o?.limit ?? 1000);
      const rows = await at().list(o?.prefix ?? "", o?.cursor ?? "", limit + 1);
      const objects = rows.slice(0, limit).map((r) => ({ key: r.key, size: r.size, uploaded: new Date(r.uploaded) }));
      const truncated = rows.length > limit;
      return {
        objects,
        truncated,
        cursor: truncated ? objects[objects.length - 1].key : undefined,
        delimitedPrefixes: [],
      };
    },
  };
  doBuckets.add(bucket);
  return bucket as unknown as R2Bucket;
}

const hintedNs = new WeakSet<object>();

function hinted(ns: any, hint: DurableObjectLocationHint): any {
  if (hintedNs.has(ns)) return ns;
  const proxy = new Proxy(ns, {
    get(target, prop) {
      if (prop === "get") {
        return (id: DurableObjectId, o?: { locationHint?: string }) => target.get(id, { locationHint: hint, ...o });
      }
      const v = Reflect.get(target, prop);
      return typeof v === "function" ? v.bind(target) : v;
    },
  });
  hintedNs.add(proxy);
  return proxy;
}

/** Attach S3 adapter or `Blobs` DO onto `env.OBJECTS` when R2 isn't bound, and apply optional `LOCATION_HINT`. */
export function withObjects(env: Env): Env {
  const hint = (env.LOCATION_HINT || undefined) as DurableObjectLocationHint | undefined;
  if (hint) {
    const e = env as any;
    for (const k of ["ACCOUNT", "LIBRARY", "LIMITER"]) {
      if (e[k]) e[k] = hinted(e[k], hint);
    }
  }
  if (!env.OBJECTS && hasS3Config(env)) {
    (env as { OBJECTS: R2Bucket }).OBJECTS = s3Bucket(env);
  } else if (!env.OBJECTS && env.BLOBS) {
    (env as { OBJECTS: R2Bucket }).OBJECTS = doBucket(env.BLOBS, hint);
  }
  return env;
}

export const storageBackend = (env: Env): "r2" | "s3" | "do" =>
  isS3Bucket(env.OBJECTS) ? "s3" : !env.OBJECTS || isDoBucket(env.OBJECTS) ? "do" : "r2";
