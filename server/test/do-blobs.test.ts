import { describe, expect, it } from "vitest";
import { basicAuth, call, createLib, registerAndLogin } from "./helpers";

describe("DO Blobs fallback mode (no R2 bucket bound)", () => {
  it("reports storage=do and supports large blobs, Range reads, WebDAV and GC without R2", async () => {
    const status = (await (await call(null, "GET", "/v1/status")).json()) as any;
    expect(status.ok).toBe(true);
    expect(status.storage).toBe("do");
    expect(status.shares.enabled).toBe(false);

    const u = await registerAndLogin("do_user", "dopass123");
    const lib = await createLib(u.token, "FreeTierDrive");

    // Share links & image hosting must be disabled in DO Blobs mode
    const denyShare = await call(u.token, "POST", "/v1/shares", { library_id: lib.id, path: "big.dat" });
    expect(denyShare.status).toBe(403);
    const denyTok = await call(u.token, "POST", "/v1/image-tokens", { name: "PicGo", library_id: lib.id });
    expect(denyTok.status).toBe(403);
    const denyUp = await call(u.token, "POST", `/v1/images/upload?library_id=${lib.id}&filename=a.png`, new Uint8Array([1, 2, 3]), {
      "Content-Type": "image/png",
    });
    expect(denyUp.status).toBe(403);

    // Upload a > 1.2 MiB blob so Blobs DO exercises multi-piece SQLite storage (> 1 MiB PIECE)
    const size = 1_250_000;
    const payload = new Uint8Array(size);
    for (let i = 0; i < size; i++) payload[i] = (i * 31 + 17) & 0xff;

    const up = await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=big.dat`, payload);
    expect(up.status).toBe(201);

    // Full download via WebDAV matches byte-for-byte
    const auth = basicAuth("do_user", "dopass123");
    const full = await call(null, "GET", "/dav/FreeTierDrive/big.dat", undefined, auth);
    expect(full.status).toBe(200);
    expect(new Uint8Array(await full.arrayBuffer())).toEqual(payload);

    // Cross-piece Range read spanning across the 1 MiB piece boundary (1048576)
    const start = 1_040_000;
    const end = 1_060_000;
    const partial = await call(null, "GET", "/dav/FreeTierDrive/big.dat", undefined, {
      ...auth,
      Range: `bytes=${start}-${end}`,
    });
    expect(partial.status).toBe(206);
    expect(new Uint8Array(await partial.arrayBuffer())).toEqual(payload.subarray(start, end + 1));

    // Delete library immediately and verify GC sweeps DO Blobs storage
    const del = await call(u.token, "DELETE", `/v1/libraries/${lib.id}?immediate=1`);
    expect(del.status).toBe(200);

    const gc = await call(u.token, "POST", "/v1/me/gc", { grace_ms: 0 });
    expect(gc.status).toBe(200);
    const gcData = (await gc.json()) as any;
    expect(gcData.removed).toBeGreaterThanOrEqual(1);
    expect(gcData.freedBytes).toBeGreaterThanOrEqual(size);
  });
});
