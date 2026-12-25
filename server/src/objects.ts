// Content-addressed object format shared with the future Rust sync client.
// Object ID = SHA-256("<kind>\0" || bytes) as 64 lowercase hex characters.
// Omitting byte length from the hash prefix allows single-pass streaming hashing
// for unknown-length uploads (e.g. WebDAV chunked PUT) while preserving domain
// separation across object kinds.

import { createHash } from "node:crypto";
import protocol from "../shared/protocol.json";

export type Kind = "blob" | "tree" | "commit" | "chunks";
export const KINDS: readonly Kind[] = ["blob", "tree", "commit", "chunks"];
export const isKind = (s: string | null | undefined): s is Kind => KINDS.includes(s as Kind);

export const OBJECT_VERSION: number = protocol.object_version;

/** One entry in a directory tree. Key order is canonical for cross-language hashing. */
export interface Item {
  name: string;
  kind: "file" | "dir";
  /** Whole-file blob SHA (even when chunked) for files; tree SHA for directories. */
  sha: string;
  /** File byte length; omitted for directories. */
  size?: number;
  /** Optional last-modified timestamp in Unix milliseconds (files only). */
  mtime?: number;
  /** Present when file size exceeds chunk_threshold: SHA of the `chunks` object. */
  chunks?: string;
}

/** One snapshot commit in a library's history. Key order is canonical. */
export interface Commit {
  v: number;
  tree: string;
  parent: string | null;
  device: string;
  device_name: string;
  time: number;
  message: string;
  source: string;
}

/** Chunk manifest for files larger than chunk_threshold. */
export interface Chunks {
  size: number;
  /** Whole-file blob SHA: SHA-256("blob\0" || all raw bytes). */
  sha: string;
  /** Ordered list of chunk blob SHAs. */
  chunks: string[];
  /** Optional per-chunk byte size (defaults to protocol.chunk_size when omitted). */
  chunk_size?: number;
}

export class BadObject extends Error {}

const enc = new TextEncoder();
const dec = new TextDecoder("utf-8", { fatal: true, ignoreBOM: false });

/** Canonical content-addressed object SHA-256 without copying large buffers. */
export function objectSha(kind: Kind, bytes: Uint8Array): string {
  return createHash("sha256").update(`${kind}\0`).update(bytes).digest("hex");
}

/** Streaming SHA-256 hasher for a blob (used when streaming large uploads). */
export function createBlobHasher() {
  const h = createHash("sha256");
  h.update("blob\0");
  return {
    update(chunk: Uint8Array) {
      h.update(chunk);
    },
    digest(): string {
      return h.digest("hex");
    },
  };
}

export const isSha = (s: unknown): s is string => typeof s === "string" && /^[0-9a-f]{64}$/.test(s);

export const validName = (n: unknown): n is string =>
  typeof n === "string" && n.length > 0 && n.length <= 255 && n !== "." && n !== ".." && !/[\/\\\0]/.test(n);

/** Parse and validate a relative path into clean segments; rejects traversal and invalid chars. */
export function splitPath(raw: string): string[] | null {
  const trimmed = raw.replace(/^\/+|\/+$/g, "");
  if (!trimmed) return [];
  const parts = trimmed.split("/");
  for (const p of parts) {
    if (!validName(p)) return null;
  }
  return parts;
}

/** Bytewise UTF-8 comparison matching Rust's `a.as_bytes().cmp(b.as_bytes())`. */
export function compareNames(a: string, b: string): number {
  const x = enc.encode(a);
  const y = enc.encode(b);
  const n = Math.min(x.length, y.length);
  for (let i = 0; i < n; i++) {
    if (x[i] !== y[i]) return x[i] - y[i];
  }
  return x.length - y.length;
}

export function encodeTree(items: Item[]): Uint8Array {
  const sorted = [...items].sort((a, b) => compareNames(a.name, b.name));
  return enc.encode(
    JSON.stringify(
      sorted.map((i) => {
        const o: Item = { name: i.name, kind: i.kind, sha: i.sha };
        if (i.size !== undefined) o.size = i.size;
        if (i.mtime !== undefined) o.mtime = i.mtime;
        if (i.chunks !== undefined) o.chunks = i.chunks;
        return o;
      }),
    ),
  );
}

export const EMPTY_TREE_BYTES = encodeTree([]);
export const EMPTY_TREE_SHA = objectSha("tree", EMPTY_TREE_BYTES);

export function decodeTree(bytes: Uint8Array): Item[] {
  let items: unknown;
  try {
    items = JSON.parse(dec.decode(bytes));
  } catch {
    throw new BadObject("tree isn't valid JSON");
  }
  if (!Array.isArray(items)) throw new BadObject("tree isn't an array");
  let last: string | null = null;
  for (const it of items as Item[]) {
    const file = it?.kind === "file";
    const ok =
      it &&
      typeof it === "object" &&
      validName(it.name) &&
      (file || it.kind === "dir") &&
      isSha(it.sha) &&
      (it.chunks === undefined || (file && isSha(it.chunks))) &&
      (it.mtime === undefined || (file && Number.isSafeInteger(it.mtime) && it.mtime >= 0)) &&
      (file ? Number.isSafeInteger(it.size) && it.size! >= 0 : it.size === undefined) &&
      (last === null || compareNames(last, it.name) < 0);
    if (!ok) throw new BadObject(`invalid tree item ${JSON.stringify(it?.name)}`);
    last = it.name;
  }
  return items as Item[];
}

export function encodeCommit(c: Commit): Uint8Array {
  const { v, tree, parent, device, device_name, time, message, source } = c;
  return enc.encode(JSON.stringify({ v, tree, parent, device, device_name, time, message, source }));
}

export function decodeCommit(bytes: Uint8Array): Commit {
  let c: Commit;
  try {
    c = JSON.parse(dec.decode(bytes));
  } catch {
    throw new BadObject("commit isn't valid JSON");
  }
  const ok =
    c &&
    typeof c === "object" &&
    Number.isSafeInteger(c.v) &&
    isSha(c.tree) &&
    (c.parent === null || isSha(c.parent)) &&
    typeof c.device === "string" &&
    typeof c.device_name === "string" &&
    Number.isSafeInteger(c.time) &&
    typeof c.message === "string" &&
    typeof c.source === "string";
  if (!ok) throw new BadObject("invalid commit object");
  return c;
}

export function encodeChunks(c: Chunks): Uint8Array {
  const obj: Chunks = { size: c.size, sha: c.sha, chunks: c.chunks };
  if (c.chunk_size !== undefined) obj.chunk_size = c.chunk_size;
  return enc.encode(JSON.stringify(obj));
}

export function decodeChunks(bytes: Uint8Array): Chunks {
  let c: Chunks;
  try {
    c = JSON.parse(dec.decode(bytes));
  } catch {
    throw new BadObject("chunks manifest isn't valid JSON");
  }
  if (
    !c ||
    typeof c !== "object" ||
    !Number.isSafeInteger(c.size) ||
    c.size < 0 ||
    !isSha(c.sha) ||
    !Array.isArray(c.chunks) ||
    c.chunks.length === 0 ||
    !c.chunks.every(isSha) ||
    (c.chunk_size !== undefined && (!Number.isSafeInteger(c.chunk_size) || c.chunk_size <= 0))
  ) {
    throw new BadObject("invalid chunks manifest");
  }
  return c;
}

/** The backing object that holds an item's direct payload. */
export function stored(it: Item): [string, Kind] {
  if (it.chunks) return [it.chunks, "chunks"];
  return [it.sha, it.kind === "file" ? "blob" : "tree"];
}

/**
 * Objects tree `next` introduces relative to `prev`.
 * Only recurses into subtrees whose SHAs differ.
 */
export async function introduced(
  next: string,
  prev: string | null,
  fetchTree: (sha: string) => Promise<Item[]>,
  out: [string, Kind][] = [],
): Promise<[string, Kind][]> {
  if (next === prev) return out;
  out.push([next, "tree"]);
  const old = new Map((prev ? await fetchTree(prev) : []).map((i) => [i.name, i]));
  for (const it of await fetchTree(next)) {
    const b = old.get(it.name);
    if (b && b.kind === it.kind && b.sha === it.sha && b.size === it.size && b.chunks === it.chunks) continue;
    if (it.kind === "dir") await introduced(it.sha, b?.kind === "dir" ? b.sha : null, fetchTree, out);
    else out.push(stored(it));
  }
  return out;
}

/** Files differing between two trees, as `[path, before, after]`. */
export async function diff(
  a: string | null,
  b: string | null,
  fetchTree: (sha: string) => Promise<Item[]>,
  prefix = "",
  out: [string, Item | null, Item | null][] = [],
): Promise<[string, Item | null, Item | null][]> {
  if (a === b) return out;
  const la = new Map((a ? await fetchTree(a) : []).map((i) => [i.name, i]));
  const lb = new Map((b ? await fetchTree(b) : []).map((i) => [i.name, i]));
  const names = [...new Set([...la.keys(), ...lb.keys()])].sort(compareNames);
  for (const n of names) {
    const x = la.get(n) ?? null;
    const y = lb.get(n) ?? null;
    if (x?.sha === y?.sha && x?.kind === y?.kind && x?.chunks === y?.chunks) continue;
    const path = prefix ? `${prefix}/${n}` : n;
    await diff(x?.kind === "dir" ? x.sha : null, y?.kind === "dir" ? y.sha : null, fetchTree, path, out);
    const fx = x?.kind === "file" ? x : null;
    const fy = y?.kind === "file" ? y : null;
    if (fx || fy) out.push([path, fx, fy]);
  }
  return out;
}

/** Verify object bytes against expected SHA and structural validity. */
export function verifyObject(kind: Kind, sha: string, bytes: Uint8Array): boolean {
  if (!isSha(sha)) return false;
  if (objectSha(kind, bytes) !== sha) return false;
  try {
    if (kind === "tree") decodeTree(bytes);
    else if (kind === "commit") decodeCommit(bytes);
    else if (kind === "chunks") decodeChunks(bytes);
    return true;
  } catch {
    return false;
  }
}
