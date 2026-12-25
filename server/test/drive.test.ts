import { describe, expect, it } from "vitest";
import { encodeChunks, encodeCommit, encodeTree, objectSha } from "../src/objects";
import { call, createLib, enc, putObj, registerAndLogin } from "./helpers";

describe("Drive file API, Range downloads, chunked large files & Web UI", () => {
  it("serves the built-in Web Drive UI with CSP nonce", async () => {
    const r = await call(null, "GET", "/");
    expect(r.status).toBe(200);
    expect(r.headers.get("Content-Type")).toContain("text/html");
    expect(r.headers.get("Content-Security-Policy")).toContain("script-src 'nonce-");
    const html = await r.text();
    expect(html).toContain("CloudCove 网盘");
  });

  it("uploads, lists, moves, copies, downloads with ETag/Range, and deletes files", async () => {
    const u = await registerAndLogin("drive_user");
    const lib = await createLib(u.token, "MyDrive");

    // Create nested folder
    const mk = await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/mkdir`, { path: "docs/2026", recursive: true });
    expect(mk.status).toBe(201);

    // Upload small inline file and >64 KiB R2 file
    const small = await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=docs/2026/hello.txt`, "Hello 世界!");
    expect(small.status).toBe(201);

    const mediumBytes = new Uint8Array(90_000);
    for (let i = 0; i < mediumBytes.length; i++) mediumBytes[i] = i % 251;
    const med = await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=docs/2026/data.bin`, mediumBytes);
    expect(med.status).toBe(201);

    // List directory
    const ls = (await (await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/list?path=docs/2026`)).json()) as any;
    expect(ls.items.map((i: any) => i.name)).toEqual(["data.bin", "hello.txt"]);

    // Download + ETag 304
    const dl = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=docs/2026/hello.txt&download=1`);
    expect(dl.status).toBe(200);
    expect(dl.headers.get("Content-Disposition")).toContain("attachment");
    const etag = dl.headers.get("ETag")!;
    expect(await dl.text()).toBe("Hello 世界!");

    const notMod = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=docs/2026/hello.txt`, undefined, {
      "If-None-Match": etag,
    });
    expect(notMod.status).toBe(304);

    // HTTP Range (prefix, suffix, invalid 416) on R2-backed blob
    const r1 = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=docs/2026/data.bin`, undefined, {
      Range: "bytes=1000-1999",
    });
    expect(r1.status).toBe(206);
    expect(r1.headers.get("Content-Range")).toBe("bytes 1000-1999/90000");
    const b1 = new Uint8Array(await r1.arrayBuffer());
    expect(b1).toEqual(mediumBytes.subarray(1000, 2000));

    const rSuffix = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=docs/2026/data.bin`, undefined, {
      Range: "bytes=-256",
    });
    expect(rSuffix.status).toBe(206);
    expect(new Uint8Array(await rSuffix.arrayBuffer())).toEqual(mediumBytes.subarray(90_000 - 256));

    const rBad = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=docs/2026/data.bin`, undefined, {
      Range: "bytes=999999-1000000",
    });
    expect(rBad.status).toBe(416);

    // Copy & Move (O(1) tree pointer operations)
    const cp = await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/copy`, {
      from: "docs/2026/hello.txt",
      to: "docs/hello-copy.txt",
    });
    expect(cp.status).toBe(200);

    const mv = await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/move`, {
      from: "docs/hello-copy.txt",
      to: "docs/hello-moved.txt",
    });
    expect(mv.status).toBe(200);
    expect(await (await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=docs/hello-moved.txt`)).text()).toBe(
      "Hello 世界!",
    );

    // Delete
    const del = await call(u.token, "DELETE", `/v1/libraries/${lib.id}/fs/entry?path=docs/hello-moved.txt`);
    expect(del.status).toBe(200);
    expect((await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=docs/hello-moved.txt`)).status).toBe(404);
  });

  it("transparently reassembles chunked files across chunk boundaries for full and Range reads", async () => {
    const u = await registerAndLogin("chunk_user");
    const lib = await createLib(u.token, "Videos");

    // Construct a 190 KiB file split into 70 KiB chunks (> 64 KiB so each chunk lives in R2)
    const chunkSize = 70 * 1024;
    const total = 190 * 1024;
    const full = new Uint8Array(total);
    for (let i = 0; i < total; i++) full[i] = (i * 13 + 7) & 0xff;

    const chunkShas: string[] = [];
    for (let off = 0; off < total; off += chunkSize) {
      const slice = full.subarray(off, Math.min(total, off + chunkSize));
      chunkShas.push(await putObj(u.token, "blob", slice));
    }
    expect(chunkShas).toHaveLength(3);

    const wholeSha = objectSha("blob", full);
    const manifestSha = await putObj(
      u.token,
      "chunks",
      encodeChunks({ size: total, sha: wholeSha, chunks: chunkShas, chunk_size: chunkSize }),
    );
    const treeSha = await putObj(
      u.token,
      "tree",
      encodeTree([{ name: "movie.mp4", kind: "file", sha: wholeSha, size: total, chunks: manifestSha }]),
    );
    const commitSha = await putObj(
      u.token,
      "commit",
      encodeCommit({
        v: 1,
        tree: treeSha,
        parent: null,
        device: "dev-chunk",
        device_name: "Uploader",
        time: Date.now(),
        message: "chunked upload",
        source: "sync",
      }),
    );
    const mv = await call(u.token, "POST", `/v1/libraries/${lib.id}/head`, { expect: null, commit: commitSha });
    expect(mv.status).toBe(200);

    // Full download matches byte-for-byte
    const fullResp = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=movie.mp4`);
    expect(fullResp.status).toBe(200);
    expect(new Uint8Array(await fullResp.arrayBuffer())).toEqual(full);

    // Cross-boundary Range spanning chunk 0, chunk 1, and chunk 2
    const start = 60 * 1024;
    const end = 150 * 1024 + 123;
    const rangeResp = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=movie.mp4`, undefined, {
      Range: `bytes=${start}-${end}`,
    });
    expect(rangeResp.status).toBe(206);
    expect(rangeResp.headers.get("Content-Range")).toBe(`bytes ${start}-${end}/${total}`);
    expect(new Uint8Array(await rangeResp.arrayBuffer())).toEqual(full.subarray(start, end + 1));
  });
});
