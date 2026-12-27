import { SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import { decodeBatch, decodeFramed, encodeBatch, encodeFramed } from "../src/framing";
import { P } from "../src/http";
import { encodeCommit, encodeTree, objectSha } from "../src/objects";
import { BASE, call, createLib, dec, enc, makeCommit, putObj, registerAndLogin } from "./helpers";

describe("Multi-user auth, isolation, CAS sync, WebSocket, history & GC", () => {
  it("handles registration, admin bootstrap, login, cookie auth, password change and logout", async () => {
    const status = (await (await call(null, "GET", "/v1/status")).json()) as any;
    expect(status.ok).toBe(true);
    expect(status.storage).toBe("r2");
    expect(status.bootstrap).toBe(true);
    expect(status.signup).toBe("open");

    const alice = await registerAndLogin("alice_auth", "secret123", "Alice");
    expect(alice.user.username).toBe("alice_auth");

    // Public registration closes automatically after the first account is created
    const statusAfter = (await (await call(null, "GET", "/v1/status")).json()) as any;
    expect(statusAfter.bootstrap).toBe(false);
    expect(statusAfter.signup).toBe("closed");
    const blocked = await call(null, "POST", "/v1/auth/register", { username: "stranger", password: "secret123" });
    expect(blocked.status).toBe(403);

    // Duplicate username rejected when created via admin API
    const dup = await call(alice.token, "POST", "/v1/admin/users", { username: "ALICE_AUTH", password: "secret123" });
    expect(dup.status).toBe(409);

    // Cookie authentication works for /v1/me and reflects default 9 GiB quota
    const meCookie = await call(null, "GET", "/v1/me", undefined, { Cookie: alice.cookie });
    expect(meCookie.status).toBe(200);
    const meData = (await meCookie.json()) as any;
    expect(meData.user.username).toBe("alice_auth");
    expect(meData.usage.quota).toBe(9663676416);
    expect(meData.user.quota_bytes).toBe(9663676416);
    expect(meData.webdav_url).toBe(`${BASE}/dav`);

    // Password change invalidates old password
    const ch = await call(alice.token, "POST", "/v1/auth/password", {
      old_password: "secret123",
      new_password: "newpassword456",
    });
    expect(ch.status).toBe(200);

    const badLogin = await call(null, "POST", "/v1/auth/login", { username: "alice_auth", password: "secret123" });
    expect(badLogin.status).toBe(401);
    const goodLogin = await call(null, "POST", "/v1/auth/login", {
      username: "alice_auth",
      password: "newpassword456",
    });
    expect(goodLogin.status).toBe(200);

    // Logout revokes token
    const lo = await call(alice.token, "POST", "/v1/auth/logout");
    expect(lo.status).toBe(200);
    const afterLogout = await call(alice.token, "GET", "/v1/me");
    expect(afterLogout.status).toBe(401);
  });

  it("enforces strict multi-tenant isolation across libraries and objects", async () => {
    const u1 = await registerAndLogin("tenant_one");
    const u2 = await registerAndLogin("tenant_two");

    const lib1 = await createLib(u1.token, "PrivateDocs");
    const blobBytes = enc.encode("top secret content");
    const blobSha = await putObj(u1.token, "blob", blobBytes);

    // u2 cannot see or touch u1's library
    expect((await call(u2.token, "GET", `/v1/libraries/${lib1.id}`)).status).toBe(404);
    expect((await call(u2.token, "GET", `/v1/libraries/${lib1.id}/head`)).status).toBe(404);
    expect((await call(u2.token, "DELETE", `/v1/libraries/${lib1.id}`)).status).toBe(404);

    // u2 cannot fetch u1's object even when knowing its exact SHA-256
    expect((await call(u2.token, "GET", `/v1/objects/${blobSha}`)).status).toBe(404);
  });

  it("supports full CAS sync workflow: missing, batch upload/download, single-request commit, CAS conflict, changes, history & restore", async () => {
    const u = await registerAndLogin("sync_user");
    const lib = await createLib(u.token, "Notes");

    // 1. Check missing objects & upload via framed /commit in a single HTTP request
    const b1 = enc.encode("hello v1\n");
    const b1Sha = objectSha("blob", b1);
    const t1Bytes = encodeTree([{ name: "readme.md", kind: "file", sha: b1Sha, size: b1.length }]);
    const t1Sha = objectSha("tree", t1Bytes);
    const c1Bytes = encodeCommit({
      v: 1,
      tree: t1Sha,
      parent: null,
      device: "dev-a",
      device_name: "MacA",
      time: Date.now(),
      message: "v1",
      source: "sync",
    });
    const c1Sha = objectSha("commit", c1Bytes);

    const miss1 = (await (
      await call(u.token, "POST", "/v1/objects/missing", { shas: [b1Sha, t1Sha, c1Sha] })
    ).json()) as { missing: string[] };
    expect(miss1.missing).toEqual([b1Sha, t1Sha, c1Sha]);

    const pushPayload = encodeFramed(
      { expect: null, commit: c1Sha },
      [
        [b1Sha, "blob", b1],
        [t1Sha, "tree", t1Bytes],
        [c1Sha, "commit", c1Bytes],
      ],
    );
    const pushRes = await call(u.token, "POST", `/v1/libraries/${lib.id}/commit`, pushPayload, {
      "Content-Type": "application/octet-stream",
    });
    expect(pushRes.status).toBe(200);
    expect(await pushRes.json()).toEqual({ commit: c1Sha, seq: 1 });

    // Now none of them should be missing
    const miss2 = (await (
      await call(u.token, "POST", "/v1/objects/missing", { shas: [b1Sha, t1Sha, c1Sha] })
    ).json()) as { missing: string[] };
    expect(miss2.missing).toEqual([]);

    // 2. Upload v2 via /objects/upload + /head, and test CAS conflict on stale expect
    const b2 = enc.encode("hello v2 updated\n");
    const b2Sha = objectSha("blob", b2);
    const bigBytes = new Uint8Array(80 * 1024).fill(0x5a); // > 64 KiB -> stored in R2
    const bigSha = objectSha("blob", bigBytes);
    const t2Bytes = encodeTree([
      { name: "large.bin", kind: "file", sha: bigSha, size: bigBytes.length },
      { name: "readme.md", kind: "file", sha: b2Sha, size: b2.length },
    ]);
    const t2Sha = objectSha("tree", t2Bytes);
    const c2Bytes = encodeCommit({
      v: 1,
      tree: t2Sha,
      parent: c1Sha,
      device: "dev-b",
      device_name: "LinuxB",
      time: Date.now() + 1000,
      message: "v2",
      source: "sync",
    });
    const c2Sha = objectSha("commit", c2Bytes);

    const upBatch = await call(
      u.token,
      "POST",
      "/v1/objects/upload",
      encodeBatch([
        [b2Sha, "blob", b2],
        [bigSha, "blob", bigBytes],
        [t2Sha, "tree", t2Bytes],
        [c2Sha, "commit", c2Bytes],
      ]),
      { "Content-Type": "application/octet-stream" },
    );
    expect(upBatch.status).toBe(200);

    // Stale expect (null instead of c1Sha) must return 409 head_moved with current head
    const stale = await call(u.token, "POST", `/v1/libraries/${lib.id}/head`, { expect: null, commit: c2Sha });
    expect(stale.status).toBe(409);
    const staleBody = (await stale.json()) as any;
    expect(staleBody.error.code).toBe("head_moved");
    expect(staleBody.error.head).toEqual({ commit: c1Sha, seq: 1 });

    // Correct expect advances head to seq 2
    const ok2 = await call(u.token, "POST", `/v1/libraries/${lib.id}/head`, { expect: c1Sha, commit: c2Sha });
    expect(ok2.status).toBe(200);
    expect(await ok2.json()).toEqual({ commit: c2Sha, seq: 2 });

    // 3. Incremental /changes from c1Sha -> c2Sha includes diff, trees, and inlined blobs
    const chRes = await call(u.token, "POST", `/v1/libraries/${lib.id}/changes`, { from: c1Sha });
    expect(chRes.status).toBe(200);
    const [chHead, chObjs] = decodeFramed<{ head: { commit: string; seq: number }; changes: any[] }>(
      new Uint8Array(await chRes.arrayBuffer()),
    );
    expect(chHead.head).toEqual({ commit: c2Sha, seq: 2 });
    expect(chHead.changes.map((c) => c.path)).toEqual(["large.bin", "readme.md"]);
    const objMap = new Map(chObjs.map(([s, k, b]) => [s, { k, b }]));
    expect(objMap.has(c2Sha)).toBe(true);
    expect(objMap.has(t2Sha)).toBe(true);
    expect(dec.decode(objMap.get(b2Sha)!.b)).toBe("hello v2 updated\n");
    expect(objMap.get(bigSha)!.b.length).toBe(80 * 1024);

    // 4. Batch download returns both SQLite-inlined and R2 blobs
    const batchRes = await call(u.token, "POST", "/v1/objects/batch", { shas: [b1Sha, bigSha] });
    expect(batchRes.status).toBe(200);
    const batchObjs = decodeBatch(new Uint8Array(await batchRes.arrayBuffer()));
    expect(batchObjs).toHaveLength(2);
    expect(batchObjs[1][2].length).toBe(80 * 1024);

    // 5. Commit log, per-file history & non-destructive restore to v1
    const logData = (await (await call(u.token, "GET", `/v1/libraries/${lib.id}/log`)).json()) as { commits: any[] };
    expect(logData.commits.map((c) => c.seq)).toEqual([2, 1]);

    const histData = (await (
      await call(u.token, "POST", `/v1/libraries/${lib.id}/history`, { path: "readme.md" })
    ).json()) as { versions: any[] };
    expect(histData.versions).toHaveLength(2);
    expect(histData.versions[0].sha).toBe(b2Sha);
    expect(histData.versions[1].sha).toBe(b1Sha);

    const restRes = await call(u.token, "POST", `/v1/libraries/${lib.id}/restore`, { commit: c1Sha });
    expect(restRes.status).toBe(200);
    expect(await restRes.json()).toMatchObject({ seq: 3 });

    // Current readme.md is restored back to v1 content
    const curFile = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=readme.md`);
    expect(await curFile.text()).toBe("hello v1\n");

    // Older v2 commit version can still be downloaded by commit param
    const oldFile = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=readme.md&commit=${c2Sha}`);
    expect(await oldFile.text()).toBe("hello v2 updated\n");
  });

  it("pushes live head updates over Hibernating WebSockets", async () => {
    const u = await registerAndLogin("ws_user");
    const lib = await createLib(u.token, "LiveLib");

    const wsResp = await SELF.fetch(`${BASE}/v1/libraries/${lib.id}/live?token=${encodeURIComponent(u.token)}`, {
      headers: { Upgrade: "websocket" },
    });
    expect(wsResp.status).toBe(101);
    const ws = wsResp.webSocket!;

    const queue: any[] = [];
    const waiters: ((msg: any) => void)[] = [];
    ws.addEventListener("message", (ev) => {
      const parsed = typeof ev.data === "string" ? JSON.parse(ev.data) : ev.data;
      const w = waiters.shift();
      if (w) w(parsed);
      else queue.push(parsed);
    });
    ws.accept();

    const nextMsg = () =>
      new Promise<any>((resolve, reject) => {
        if (queue.length) return resolve(queue.shift());
        const timer = setTimeout(() => reject(new Error("WebSocket timeout")), 5000);
        waiters.push((msg) => {
          clearTimeout(timer);
          resolve(msg);
        });
      });

    // Initial head message
    const first = await nextMsg();
    expect(first).toEqual({ type: "head", commit: null, seq: 0 });

    // Ping/pong auto-response
    ws.send(JSON.stringify({ type: "ping" }));
    expect(await nextMsg()).toEqual({ type: "pong" });

    // Trigger a write from a different device (pass token=null so Basic auth isn't overwritten)
    const putResp = await call(null, "PUT", `/v1/libraries/${lib.id}/fs/file?path=live.txt`, "live update", {
      Authorization: `Basic ${btoa("ws_user:password123")}`,
    });
    expect(putResp.status).toBe(201);
    const putData = (await putResp.json()) as any;

    const pushed = await nextMsg();
    expect(pushed).toEqual({ type: "head", commit: putData.head.commit, seq: 1 });
    ws.close();
  });

  it("collects unreferenced orphan objects during GC while keeping live objects intact", async () => {
    const u = await registerAndLogin("gc_user");
    const lib = await createLib(u.token, "GcLib");

    // Upload an orphan R2 blob that is never committed
    const orphanBytes = new Uint8Array(70 * 1024).fill(0x33);
    const orphanSha = await putObj(u.token, "blob", orphanBytes);

    // Commit a live R2 blob
    const liveBytes = new Uint8Array(70 * 1024).fill(0x44);
    const c1 = await makeCommit(u.token, { "keep.bin": liveBytes }, null);
    const mv = await call(u.token, "POST", `/v1/libraries/${lib.id}/head`, { expect: null, commit: c1 });
    expect(mv.status).toBe(200);

    // Verify orphan exists before GC
    expect((await call(u.token, "GET", `/v1/objects/${orphanSha}`)).status).toBe(200);

    // Trigger GC with grace_ms = 0
    const gcRes = await call(u.token, "POST", "/v1/me/gc", { grace_ms: 0 });
    expect(gcRes.status).toBe(200);
    const gcBody = (await gcRes.json()) as any;
    expect(gcBody.removed).toBeGreaterThanOrEqual(1);
    expect(gcBody.freedBytes).toBeGreaterThanOrEqual(70 * 1024);

    // Orphan is swept; live file remains downloadable
    expect((await call(u.token, "GET", `/v1/objects/${orphanSha}`)).status).toBe(404);
    const dl = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=keep.bin`);
    expect(dl.status).toBe(200);
    expect((await dl.arrayBuffer()).byteLength).toBe(70 * 1024);
  });

  it("clears library history and reclaims deleted file space while preserving current files", async () => {
    const u = await registerAndLogin("hist_gc_user");
    const lib = await createLib(u.token, "HistLib");

    const bigBytes = new Uint8Array(80 * 1024).fill(0x55);
    const keepBytes = new Uint8Array(70 * 1024).fill(0x66);
    const c1 = await makeCommit(u.token, { "old.bin": bigBytes, "keep.bin": keepBytes }, null);
    expect((await call(u.token, "POST", `/v1/libraries/${lib.id}/head`, { expect: null, commit: c1 })).status).toBe(200);

    // Delete old.bin in c2: old.bin stays referenced by history snapshot c1
    const c2 = await makeCommit(u.token, { "keep.bin": keepBytes }, c1);
    expect((await call(u.token, "POST", `/v1/libraries/${lib.id}/head`, { expect: c1, commit: c2 })).status).toBe(200);

    // Per-library storage breakdown reports exact historical bytes even before GC runs
    const st1 = (await (await call(u.token, "GET", "/v1/me/storage")).json()) as any;
    expect(st1.history).toBeGreaterThanOrEqual(80 * 1024);
    expect(st1.current).toBeGreaterThanOrEqual(70 * 1024);
    expect(st1.libraries).toHaveLength(1);
    expect(st1.libraries[0].history_bytes).toBeGreaterThanOrEqual(80 * 1024);
    expect(st1.libraries[0].history_commits).toBe(1);

    // Plain GC classifies old.bin as history but keeps it
    const gc1 = (await (await call(u.token, "POST", "/v1/me/gc", { grace_ms: 0 })).json()) as any;
    expect(gc1.usage.history).toBeGreaterThanOrEqual(80 * 1024);

    // Clear history + GC reclaims old.bin immediately while keeping keep.bin intact
    const gc2 = (await (await call(u.token, "POST", "/v1/me/gc", { grace_ms: 0, clear_history: true })).json()) as any;
    expect(gc2.clearedCommits).toBe(1);
    expect(gc2.freedBytes).toBeGreaterThanOrEqual(80 * 1024);
    expect(gc2.usage.history).toBe(0);
    expect(gc2.usage.current).toBeGreaterThanOrEqual(70 * 1024);

    const st2 = (await (await call(u.token, "GET", "/v1/me/storage")).json()) as any;
    expect(st2.history).toBe(0);
    expect(st2.libraries[0].history_bytes).toBe(0);
    expect(st2.libraries[0].history_commits).toBe(0);

    // Current file remains downloadable
    const dl = await call(u.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=keep.bin`);
    expect(dl.status).toBe(200);
    expect((await dl.arrayBuffer()).byteLength).toBe(70 * 1024);

    // Single-library history clear endpoint also works after deleting keep.bin
    const c3 = await makeCommit(u.token, {}, c2);
    expect((await call(u.token, "POST", `/v1/libraries/${lib.id}/head`, { expect: c2, commit: c3 })).status).toBe(200);
    const clearLib = (await (await call(u.token, "POST", `/v1/libraries/${lib.id}/history/clear`)).json()) as any;
    expect(clearLib.ok).toBe(true);
    expect(clearLib.clearedCommits).toBe(1);
    expect(clearLib.freedBytes).toBeGreaterThanOrEqual(70 * 1024);
    expect(clearLib.usage.history).toBe(0);
  });

  it("counts nested and duplicate empty directories accurately in library listing", async () => {
    const u = await registerAndLogin("dir_count_user");
    const lib = await createLib(u.token, "DirLib");

    // Initially 0 files and 0 dirs
    const initList = (await (await call(u.token, "GET", "/v1/libraries")).json()) as any;
    expect(initList.libraries[0].dirs).toBe(0);

    // Create two empty dirs (sharing EMPTY_TREE_SHA) plus a nested dir with a file
    expect(
      (await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/mkdir`, { path: "empty-a" })).status,
    ).toBe(201);
    expect(
      (await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/mkdir`, { path: "empty-b" })).status,
    ).toBe(201);
    expect(
      (await call(u.token, "POST", `/v1/libraries/${lib.id}/fs/mkdir`, { path: "work/sub", recursive: true })).status,
    ).toBe(201);

    // Total dirs: empty-a, empty-b, work, work/sub = 4; all 4 are visible Finder items
    const listed = (await (await call(u.token, "GET", "/v1/libraries")).json()) as any;
    expect(listed.libraries[0].dirs).toBe(4);
    expect(listed.libraries[0].finder_items).toBe(4);
    const single = (await (await call(u.token, "GET", `/v1/libraries/${lib.id}`)).json()) as any;
    expect(single.dirs).toBe(4);
    expect(single.finder_items).toBe(4);

    // Add a hidden dot-folder with children, a dot-file, and a .app bundle with internal files
    for (const p of [
      "visible.txt",
      ".gitignore",
      ".wind/profiles/user.config",
      "Demo.app/Contents/Info.plist",
      "Demo.app/Contents/MacOS/demo",
    ]) {
      const r = await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=${encodeURIComponent(p)}&parents=1`, "hi");
      expect(r.status).toBe(201);
    }

    // Dirs: existing 4 + .wind, .wind/profiles, Demo.app, Demo.app/Contents, Demo.app/Contents/MacOS = 9
    // Finder items: existing 4 + visible.txt (1) + .wind hidden dir itself (1) + Demo.app package (1) = 7
    // (skips .gitignore, .wind internals, and Demo.app internals)
    const after = (await (await call(u.token, "GET", `/v1/libraries/${lib.id}`)).json()) as any;
    expect(after.dirs).toBe(9);
    expect(after.finder_items).toBe(7);
  });
});
