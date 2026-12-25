// Incremental pull helper shared by `POST /v1/libraries/:id/changes` and
// Library DO WebSocket live feeds (`?caps=changes`).

import { blobKey, INLINE_BLOB, type Account } from "./account";
import type { Env } from "./env";
import { encodeFramed } from "./framing";
import type { Head } from "./library";
import type { Kind } from "./objects";

export async function pullChanges(
  env: Env,
  user: string,
  account: DurableObjectStub<Account>,
  head: Head,
  from: string | null,
  to: string | null | undefined,
  budget: number,
  extra: Record<string, unknown> = {},
): Promise<Uint8Array> {
  const target = to === undefined ? head.commit : to;
  const got = from === target ? { changes: [], objects: [] } : await account.changes(from, target);
  const out: [string, Kind, Uint8Array][] = got.objects.map((o) => [o.sha, o.kind, new Uint8Array(o.bytes)]);

  if (got.changes && budget > 0) {
    const want = new Map<string, number>();
    for (const c of got.changes) {
      if (c.sha && !c.chunks && c.size <= budget) want.set(c.sha, c.size);
    }
    let size = 0;
    let r2Reads = 0;
    const inlineShas = [...want.keys()].filter((s) => want.get(s)! <= INLINE_BLOB);
    const held = new Map(
      (inlineShas.length ? await account.getSmall(inlineShas) : []).map((o) => [o.sha, new Uint8Array(o.bytes)]),
    );
    for (const [sha, n] of [...want].sort((a, b) => a[1] - b[1])) {
      if (size + n > budget) break;
      const small = held.get(sha);
      if (small) {
        size += small.length;
        out.push([sha, "blob", small]);
        continue;
      }
      if (++r2Reads > 32) break;
      const obj = await env.OBJECTS.get(blobKey(user, sha));
      if (!obj) continue;
      const bytes = new Uint8Array(await obj.arrayBuffer());
      size += bytes.length;
      out.push([sha, "blob", bytes]);
    }
  }

  return encodeFramed({ head, to: target, changes: got.changes, ...extra }, out);
}
