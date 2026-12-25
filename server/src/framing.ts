// Compact binary batch & framed payload codecs shared with the future Rust client.
// Batch entry format: `<sha> <kind> <byte_length>\n<raw_bytes>`
// Framed payload format: `<json_header>\n<batch_entries>`

import { isKind, isSha, type Kind } from "./objects";

const enc = new TextEncoder();
const dec = new TextDecoder("utf-8", { fatal: true, ignoreBOM: false });

export function encodeBatch(objects: [string, Kind, Uint8Array][]): Uint8Array {
  const parts: Uint8Array[] = [];
  let total = 0;
  for (const [sha, kind, bytes] of objects) {
    const header = enc.encode(`${sha} ${kind} ${bytes.length}\n`);
    parts.push(header, bytes);
    total += header.length + bytes.length;
  }
  const out = new Uint8Array(total);
  let at = 0;
  for (const p of parts) {
    out.set(p, at);
    at += p.length;
  }
  return out;
}

export function decodeBatch(buf: Uint8Array): [string, Kind, Uint8Array][] {
  const out: [string, Kind, Uint8Array][] = [];
  let at = 0;
  while (at < buf.length) {
    const nl = buf.indexOf(10, at);
    if (nl < 0) throw new Error("bad batch framing: missing newline");
    const line = dec.decode(buf.subarray(at, nl));
    const [sha, kind, lenStr, extra] = line.split(" ");
    const len = Number(lenStr);
    if (
      extra !== undefined ||
      !isSha(sha) ||
      !isKind(kind) ||
      !Number.isSafeInteger(len) ||
      len < 0 ||
      nl + 1 + len > buf.length
    ) {
      throw new Error("bad batch framing: invalid header");
    }
    out.push([sha, kind, buf.subarray(nl + 1, nl + 1 + len)]);
    at = nl + 1 + len;
  }
  return out;
}

export function encodeFramed(head: unknown, objects: [string, Kind, Uint8Array][]): Uint8Array {
  const h = enc.encode(JSON.stringify(head) + "\n");
  const b = encodeBatch(objects);
  const out = new Uint8Array(h.length + b.length);
  out.set(h);
  out.set(b, h.length);
  return out;
}

export function decodeFramed<T>(buf: Uint8Array): [T, [string, Kind, Uint8Array][]] {
  const nl = buf.indexOf(10);
  if (nl < 0) throw new Error("bad framing: missing header newline");
  let head: T;
  try {
    head = JSON.parse(dec.decode(buf.subarray(0, nl))) as T;
  } catch {
    throw new Error("bad framing: header isn't JSON");
  }
  return [head, decodeBatch(buf.subarray(nl + 1))];
}
