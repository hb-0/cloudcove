import { describe, expect, it } from "vitest";
import { encodeChunks, encodeCommit, encodeTree, objectSha } from "../src/objects";
import { call, createLib, enc, putObj, registerAndLogin } from "./helpers";

describe("Drive file API, Range downloads, chunked large files & Web UI", () => {
  it("serves the built-in Web Drive UI with CSP nonce and browser language matching", async () => {
    // Default (no Accept-Language) -> English
    const r = await call(null, "GET", "/");
    expect(r.status).toBe(200);
    expect(r.headers.get("Content-Type")).toContain("text/html");
    expect(r.headers.get("Content-Security-Policy")).toContain("script-src 'nonce-");
    expect(r.headers.get("Vary")).toContain("Accept-Language");
    const htmlEn = await r.text();
    expect(htmlEn).toContain('<html lang="en">');
    expect(htmlEn).toContain("<title>CloudCove Drive</title>");
    expect(htmlEn).toContain('id="btnLangAuth"');
    expect(htmlEn).toContain('id="btnLangApp"');

    // Chinese Accept-Language -> Simplified Chinese
    const rZh = await call(null, "GET", "/", undefined, { "Accept-Language": "zh-CN,zh;q=0.9,en;q=0.8" });
    const htmlZh = await rZh.text();
    expect(htmlZh).toContain('<html lang="zh-CN">');
    expect(htmlZh).toContain("<title>CloudCove 网盘</title>");

    // Unsupported language -> falls back to English
    const rJa = await call(null, "GET", "/", undefined, { "Accept-Language": "ja-JP,fr;q=0.8" });
    const htmlJa = await rJa.text();
    expect(htmlJa).toContain('<html lang="en">');
    expect(htmlJa).toContain("<title>CloudCove Drive</title>");

    // Explicit cookie overrides Accept-Language
    const rCookie = await call(null, "GET", "/", undefined, {
      "Accept-Language": "en-US,en;q=0.9",
      Cookie: "cloudcove_lang=zh",
    });
    const htmlCookie = await rCookie.text();
    expect(htmlCookie).toContain('<html lang="zh-CN">');

    // API error messages also localize according to Accept-Language (default English)
    const errEn = (await (
      await call(null, "POST", "/v1/auth/login", { username: "nobody", password: "wrongpassword" })
    ).json()) as any;
    expect(errEn.error.code).toBe("unauthorized");
    expect(errEn.error.message).toBe("Invalid username or password");

    const errZh = (await (
      await call(
        null,
        "POST",
        "/v1/auth/login",
        { username: "nobody", password: "wrongpassword" },
        { "Accept-Language": "zh-CN" },
      )
    ).json()) as any;
    expect(errZh.error.code).toBe("unauthorized");
    expect(errZh.error.message).toBe("用户名或密码错误");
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

    // Library index stats should be consistent immediately after writes
    const libsAfterUpload = (await (await call(u.token, "GET", "/v1/libraries")).json()) as { libraries: any[] };
    const statAfterUpload = libsAfterUpload.libraries.find((l) => l.id === lib.id);
    expect(statAfterUpload.files).toBe(2);
    expect(statAfterUpload.bytes).toBe(enc.encode("Hello 世界!").byteLength + mediumBytes.byteLength);

    // List directory (fast path: Server-Timing + session cache hit + skipped schema/storage lookup)
    const lsResp = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/list?path=docs/2026`);
    expect(lsResp.status).toBe(200);
    const st = lsResp.headers.get("Server-Timing") ?? "";
    expect(st).toContain('schema;dur=0.0;desc="skipped"');
    expect(st).toContain('storage;dur=0.0;desc="skipped"');
    expect(st).toContain('auth;dur=');
    expect(st).toContain('desc="cached"');
    expect(st).toContain('db;dur=');
    expect(st).toContain('do;dur=');
    expect(st).toContain('total;dur=');
    const ls = (await lsResp.json()) as any;
    expect(ls.items.map((i: any) => i.name)).toEqual(["data.bin", "hello.txt"]);

    // Second list hits the in-isolate session + library cache (zero D1 round-trips)
    const lsResp2 = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/list?path=docs/2026`);
    expect(lsResp2.status).toBe(200);
    const st2 = lsResp2.headers.get("Server-Timing") ?? "";
    expect(st2).toContain('desc="cached"');
    expect(st2).toContain('db;dur=0.0;desc="cached"');

    // Fast path auth & library error semantics
    expect((await call("bad-token", "GET", `/v1/libraries/${lib.id}/fs/list?path=`)).status).toBe(401);
    expect((await call(u.token, "GET", `/v1/libraries/nonexistent-lib/fs/list?path=`)).status).toBe(404);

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
    const libsAfterDelete = (await (await call(u.token, "GET", "/v1/libraries")).json()) as { libraries: any[] };
    const statAfterDelete = libsAfterDelete.libraries.find((l) => l.id === lib.id);
    expect(statAfterDelete.files).toBe(2);
    expect(statAfterDelete.bytes).toBe(enc.encode("Hello 世界!").byteLength + mediumBytes.byteLength);

    // Recursive filename search (case-insensitive, Chinese + English, subtree scoping & limit)
    await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=${encodeURIComponent("notes/项目报告.md")}&parents=1`, "report");
    await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=${encodeURIComponent("docs/2026/Report-Final.txt")}`, "final");

    const sAll = (await (
      await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/search?q=report`)
    ).json()) as any;
    expect(sAll.items.map((i: any) => i.path)).toEqual(["docs/2026/Report-Final.txt"]);
    expect(sAll.truncated).toBe(false);

    const sZh = (await (
      await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/search?q=${encodeURIComponent("报告")}`)
    ).json()) as any;
    expect(sZh.items.map((i: any) => i.path)).toEqual(["notes/项目报告.md"]);

    const sScoped = (await (
      await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/search?q=hello&path=docs`)
    ).json()) as any;
    expect(sScoped.items.map((i: any) => i.path)).toEqual(["docs/2026/hello.txt"]);

    const sCapped = (await (
      await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/search?q=o&limit=1`)
    ).json()) as any;
    expect(sCapped.items).toHaveLength(1);
    expect(sCapped.truncated).toBe(true);

    const sEmpty = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/search?q=`);
    expect(sEmpty.status).toBe(400);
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

  it("commits browser-uploaded chunked files via POST /fs/file and rejects missing or oversized manifests", async () => {
    const u = await registerAndLogin("web_chunk_user");
    const lib = await createLib(u.token, "BigFiles");

    // Verify embedded Web UI HTML contains no raw NUL bytes in script and exposes chunked upload flow
    const html = await (await call(null, "GET", "/")).text();
    const script = html.match(/<script nonce="[^"]+">([\s\S]*?)<\/script>/)?.[1] ?? "";
    expect(script).toContain("uploadChunkedFile");
    expect(script.includes("\0")).toBe(false);

    // Upload 3 chunks via PUT /v1/objects/:sha (including one duplicate chunk to verify dedup)
    const chunkSize = 70 * 1024;
    const c0 = new Uint8Array(chunkSize);
    const c1 = new Uint8Array(chunkSize);
    const c2 = new Uint8Array(30 * 1024);
    for (let i = 0; i < c0.length; i++) c0[i] = (i * 7 + 1) & 0xff;
    c1.set(c0); // duplicate chunk
    for (let i = 0; i < c2.length; i++) c2[i] = (i * 17 + 3) & 0xff;

    const full = new Uint8Array(c0.length + c1.length + c2.length);
    full.set(c0, 0);
    full.set(c1, c0.length);
    full.set(c2, c0.length + c1.length);

    const sha0 = await putObj(u.token, "blob", c0);
    const sha2 = await putObj(u.token, "blob", c2);

    // Missing check reports already-uploaded chunks as present
    const missing = (await (
      await call(u.token, "POST", "/v1/objects/missing", { shas: [sha0, sha2] })
    ).json()) as any;
    expect(missing.missing).toEqual([]);

    const wholeSha = objectSha("blob", full);
    const manifestSha = await putObj(
      u.token,
      "chunks",
      encodeChunks({ size: full.length, sha: wholeSha, chunks: [sha0, sha0, sha2], chunk_size: chunkSize }),
    );

    // Commit chunked file with parents=true
    const commitResp = await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/file`, {
      path: "apps/archive.7z",
      chunks: manifestSha,
      parents: true,
    });
    expect(commitResp.status).toBe(201);
    const committed = (await commitResp.json()) as any;
    expect(committed.ok).toBe(true);
    expect(committed.sha).toBe(wholeSha);
    expect(committed.size).toBe(full.length);
    expect(committed.chunks).toBe(manifestSha);
    expect(committed.replaced).toBe(false);

    // Download back and verify byte-for-byte equality
    const dl = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=apps/archive.7z`);
    expect(dl.status).toBe(200);
    expect(new Uint8Array(await dl.arrayBuffer())).toEqual(full);

    // Overwriting same path returns 200 with replaced=true
    const overwrite = await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/file`, {
      path: "apps/archive.7z",
      chunks: manifestSha,
    });
    expect(overwrite.status).toBe(200);
    expect(((await overwrite.json()) as any).replaced).toBe(true);

    // Reject nonexistent manifest SHA
    const badManifest = await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/file`, {
      path: "apps/missing.7z",
      chunks: "0".repeat(64),
    });
    expect(badManifest.status).toBe(409);

    // Reject manifest referencing a missing chunk blob
    const incompleteManifestSha = await putObj(
      u.token,
      "chunks",
      encodeChunks({ size: 100, sha: wholeSha, chunks: ["f".repeat(64)] }),
    );
    const incompleteResp = await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/file`, {
      path: "apps/incomplete.7z",
      chunks: incompleteManifestSha,
    });
    expect(incompleteResp.status).toBe(409);

    // Reject manifest claiming size > max_file_bytes
    const oversizedManifestSha = await putObj(
      u.token,
      "chunks",
      encodeChunks({ size: 3 * 1024 * 1024 * 1024, sha: wholeSha, chunks: [sha0] }),
    );
    const oversizedResp = await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/file`, {
      path: "apps/huge.7z",
      chunks: oversizedManifestSha,
    });
    expect(oversizedResp.status).toBe(413);
  });

  it("supports cross-library move for files and folders without deleting source on conflict", async () => {
    const owner = await registerAndLogin("xlib_owner");
    const other = await registerAndLogin("xlib_other");
    const libA = await createLib(owner.token, "LibA");
    const libB = await createLib(owner.token, "LibB");
    const otherLib = await createLib(other.token, "OtherLib");

    // Seed file & nested folder in LibA
    expect((await call(owner.token, "PUT", `/v1/libraries/${libA.id}/fs/file?path=note.txt`, "hello cross")).status).toBe(201);
    expect((await call(owner.token, "PUT", `/v1/libraries/${libA.id}/fs/file?path=dir1/sub/deep.txt&parents=1`, "deep")).status).toBe(201);
    expect((await call(owner.token, "PUT", `/v1/libraries/${libB.id}/fs/file?path=existing.txt`, "keep")).status).toBe(201);
    expect((await call(owner.token, "PUT", `/v1/libraries/${libA.id}/fs/file?path=existing.txt`, "src")).status).toBe(201);

    // Move file across libraries
    const mvFile = await call(owner.token, "POST", `/v1/libraries/${libA.id}/fs/move`, {
      from: "note.txt",
      to: "archive/note.txt",
      to_library: libB.id,
    });
    // Target parent dir doesn't exist yet -> fails cleanly and keeps source
    expect(mvFile.status).toBe(404);
    expect((await call(owner.token, "GET", `/v1/libraries/${libA.id}/fs/file?path=note.txt`)).status).toBe(200);

    // Create target dir and move file
    expect((await call(owner.token, "POST", `/v1/libraries/${libB.id}/fs/mkdir`, { path: "archive" })).status).toBe(201);
    const mvFileOk = await call(owner.token, "POST", `/v1/libraries/${libA.id}/fs/move`, {
      from: "note.txt",
      to: "archive/note.txt",
      to_library: libB.id,
    });
    expect(mvFileOk.status).toBe(200);
    expect((await call(owner.token, "GET", `/v1/libraries/${libA.id}/fs/file?path=note.txt`)).status).toBe(404);
    expect(await (await call(owner.token, "GET", `/v1/libraries/${libB.id}/fs/file?path=archive/note.txt`)).text()).toBe("hello cross");

    // Move whole folder across libraries
    const mvDir = await call(owner.token, "POST", `/v1/libraries/${libA.id}/fs/move`, {
      from: "dir1",
      to: "dir1",
      to_library: libB.id,
    });
    expect(mvDir.status).toBe(200);
    expect((await call(owner.token, "GET", `/v1/libraries/${libA.id}/fs/list?path=dir1`)).status).toBe(404);
    expect(await (await call(owner.token, "GET", `/v1/libraries/${libB.id}/fs/file?path=dir1/sub/deep.txt`)).text()).toBe("deep");

    // Conflict with existing file does not delete source
    const mvConflict = await call(owner.token, "POST", `/v1/libraries/${libA.id}/fs/move`, {
      from: "existing.txt",
      to: "existing.txt",
      to_library: libB.id,
    });
    expect(mvConflict.status).toBe(409);
    expect(await (await call(owner.token, "GET", `/v1/libraries/${libA.id}/fs/file?path=existing.txt`)).text()).toBe("src");
    expect(await (await call(owner.token, "GET", `/v1/libraries/${libB.id}/fs/file?path=existing.txt`)).text()).toBe("keep");

    // Cannot move into another user's library
    const mvForbidden = await call(owner.token, "POST", `/v1/libraries/${libA.id}/fs/move`, {
      from: "existing.txt",
      to: "existing.txt",
      to_library: otherLib.id,
    });
    expect(mvForbidden.status).toBe(404);
  });
});
