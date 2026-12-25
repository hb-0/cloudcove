import { describe, expect, it } from "vitest";
import { BASE, basicAuth, call, registerAndLogin } from "./helpers";

describe("WebDAV (RFC 4918 Class 1 & 2) end-to-end", () => {
  it("requires auth with WWW-Authenticate Basic and advertises DAV 1, 2", async () => {
    const unauth = await call(null, "OPTIONS", "/dav");
    expect(unauth.status).toBe(401);
    expect(unauth.headers.get("WWW-Authenticate")).toContain("Basic");
    expect(unauth.headers.get("DAV")).toContain("1, 2");

    await registerAndLogin("dav_user", "davpass123");
    const auth = basicAuth("dav_user", "davpass123");

    const opt = await call(null, "OPTIONS", "/dav", undefined, auth);
    expect(opt.status).toBe(200);
    expect(opt.headers.get("DAV")).toBe("1, 2");
    expect(opt.headers.get("MS-Author-Via")).toBe("DAV");
    expect(opt.headers.get("Allow")).toContain("PROPFIND");
    expect(opt.headers.get("Allow")).toContain("LOCK");
  });

  it("supports MKCOL, PUT, PROPFIND, GET/HEAD/Range, MOVE/COPY (intra & cross-library), LOCK/UNLOCK & DELETE", async () => {
    const u = await registerAndLogin("dav_full", "davpass123");
    const auth = basicAuth("dav_full", "davpass123");

    // 1. MKCOL at /dav/<name> creates a new library; nested MKCOL creates folders (with Chinese path)
    expect((await call(null, "MKCOL", `/dav/${encodeURIComponent("工作文档")}`, undefined, auth)).status).toBe(201);
    expect((await call(null, "MKCOL", `/dav/${encodeURIComponent("归档库")}`, undefined, auth)).status).toBe(201);
    expect(
      (await call(null, "MKCOL", `/dav/${encodeURIComponent("工作文档")}/${encodeURIComponent("项目A")}`, undefined, auth))
        .status,
    ).toBe(201);

    // 2. PUT to missing parent returns 409 Conflict
    const missingParent = await call(
      null,
      "PUT",
      `/dav/${encodeURIComponent("工作文档")}/no-such-dir/a.txt`,
      "hello",
      auth,
    );
    expect(missingParent.status).toBe(409);

    // 3. PUT new file (201) + overwrite (204) + empty file (macOS Finder pattern)
    const fileUrl = `/dav/${encodeURIComponent("工作文档")}/${encodeURIComponent("项目A")}/notes.md`;
    const put0 = await call(null, "PUT", fileUrl, new Uint8Array(0), auth);
    expect(put0.status).toBe(201);

    const put1 = await call(null, "PUT", fileUrl, "# WebDAV 笔记\n内容第一版\n", auth);
    expect(put1.status).toBe(204);
    const etag1 = put1.headers.get("ETag")!;
    expect(etag1).toMatch(/^"[0-9a-f]{64}"$/);

    // 4. WebDAV writes immediately reflect in the Drive/Sync API with source="webdav"
    const libs = (await (await call(u.token, "GET", "/v1/libraries")).json()) as { libraries: any[] };
    const workLib = libs.libraries.find((l) => l.name === "工作文档");
    expect(workLib).toBeDefined();
    const log = (await (await call(u.token, "GET", `/v1/libraries/${workLib.id}/log`)).json()) as { commits: any[] };
    expect(log.commits[0].source).toBe("webdav");
    const viaApi = await call(u.token, "GET", `/v1/libraries/${workLib.id}/fs/file?path=${encodeURIComponent("项目A/notes.md")}`);
    expect(await viaApi.text()).toBe("# WebDAV 笔记\n内容第一版\n");

    // 5. PROPFIND on root (/dav) and nested directory
    const pfRoot = await call(null, "PROPFIND", "/dav/", undefined, { ...auth, Depth: "1" });
    expect(pfRoot.status).toBe(207);
    const rootXml = await pfRoot.text();
    expect(rootXml).toContain("工作文档");
    expect(rootXml).toContain("归档库");

    const pfDir = await call(null, "PROPFIND", `/dav/${encodeURIComponent("工作文档")}/`, undefined, {
      ...auth,
      Depth: "infinity",
    });
    expect(pfDir.status).toBe(207);
    const dirXml = await pfDir.text();
    expect(dirXml).toContain("notes.md");
    expect(dirXml).toContain(etag1);

    // 6. GET, HEAD & Range via WebDAV
    const headRes = await call(null, "HEAD", fileUrl, undefined, auth);
    expect(headRes.status).toBe(200);
    expect(headRes.headers.get("ETag")).toBe(etag1);

    const rangeRes = await call(null, "GET", fileUrl, undefined, { ...auth, Range: "bytes=0-7" });
    expect(rangeRes.status).toBe(206);
    expect(await rangeRes.text()).toBe("# WebDAV");

    // 7. Intra-library COPY & MOVE + Overwrite: F -> 412
    const copyDest = `${BASE}/dav/${encodeURIComponent("工作文档")}/${encodeURIComponent("项目A")}/notes-copy.md`;
    const cp = await call(null, "COPY", fileUrl, undefined, { ...auth, Destination: copyDest });
    expect(cp.status).toBe(201);

    const cpNoOverwrite = await call(null, "COPY", fileUrl, undefined, {
      ...auth,
      Destination: copyDest,
      Overwrite: "F",
    });
    expect(cpNoOverwrite.status).toBe(412);

    const mvDest = `${BASE}/dav/${encodeURIComponent("工作文档")}/moved.md`;
    const mv = await call(null, "MOVE", `/dav/${encodeURIComponent("工作文档")}/${encodeURIComponent("项目A")}/notes-copy.md`, undefined, {
      ...auth,
      Destination: mvDest,
    });
    expect(mv.status).toBe(201);

    // 8. Cross-library O(1) COPY & MOVE
    const crossDst = `${BASE}/dav/${encodeURIComponent("归档库")}/archived-dir`;
    const crossCp = await call(
      null,
      "COPY",
      `/dav/${encodeURIComponent("工作文档")}/${encodeURIComponent("项目A")}`,
      undefined,
      { ...auth, Destination: crossDst },
    );
    expect(crossCp.status).toBe(201);
    const archivedGet = await call(null, "GET", `/dav/${encodeURIComponent("归档库")}/archived-dir/notes.md`, undefined, auth);
    expect(archivedGet.status).toBe(200);
    expect(await archivedGet.text()).toBe("# WebDAV 笔记\n内容第一版\n");

    // 9. macOS Finder LOCK -> PROPPATCH -> blocked write without token (423) -> write with If token -> UNLOCK
    const lockBody = `<?xml version="1.0" encoding="utf-8" ?>
      <D:lockinfo xmlns:D="DAV:">
        <D:lockscope><D:exclusive/></D:lockscope>
        <D:locktype><D:write/></D:locktype>
        <D:owner><D:href>Finder</D:href></D:owner>
      </D:lockinfo>`;
    const lockRes = await call(null, "LOCK", fileUrl, lockBody, { ...auth, Timeout: "Second-600" });
    expect(lockRes.status).toBe(200);
    const lockTokenHeader = lockRes.headers.get("Lock-Token")!;
    expect(lockTokenHeader).toMatch(/^<urn:uuid:.+>$/);

    const pp = await call(null, "PROPPATCH", fileUrl, "<D:propertyupdate xmlns:D='DAV:'/>", auth);
    expect(pp.status).toBe(207);

    // Write without token is rejected with 423 Locked
    const blocked = await call(null, "PUT", fileUrl, "blocked write", auth);
    expect(blocked.status).toBe(423);

    // Write with matching If header succeeds
    const allowed = await call(null, "PUT", fileUrl, "locked write ok", {
      ...auth,
      If: `(${lockTokenHeader})`,
    });
    expect(allowed.status).toBe(204);

    // Refresh lock
    const refreshed = await call(null, "LOCK", fileUrl, "", {
      ...auth,
      If: `(${lockTokenHeader})`,
      Timeout: "Second-1200",
    });
    expect(refreshed.status).toBe(200);

    // Unlock and verify subsequent unlocked write works
    const unlockRes = await call(null, "UNLOCK", fileUrl, undefined, {
      ...auth,
      "Lock-Token": lockTokenHeader,
    });
    expect(unlockRes.status).toBe(204);

    const afterUnlock = await call(null, "PUT", fileUrl, "unlocked write ok", auth);
    expect(afterUnlock.status).toBe(204);

    // 10. DELETE file and library
    expect((await call(null, "DELETE", `/dav/${encodeURIComponent("工作文档")}/moved.md`, undefined, auth)).status).toBe(204);
    expect((await call(null, "GET", `/dav/${encodeURIComponent("工作文档")}/moved.md`, undefined, auth)).status).toBe(404);
    expect((await call(null, "DELETE", `/dav/${encodeURIComponent("归档库")}`, undefined, auth)).status).toBe(204);
  });
});
