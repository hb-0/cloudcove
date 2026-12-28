import { createHash } from "node:crypto";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { normalizeS3Prefix, s3Bucket, signS3HeadersForTest } from "../src/s3";
import type { Env } from "../src/env";
import { basicAuth, call, createLib, registerAndLogin } from "./helpers";

interface StoredObj {
  bytes: Uint8Array;
  etag: string;
}

const S3_ORIGIN = "https://s3.example.test";
const BUCKET = "cloudcove-test";

function installMockS3(store: Map<string, StoredObj>, log: { method: string; url: string; auth: string; sha: string; md5: string | null }[]) {
  const realFetch = globalThis.fetch;
  return vi.spyOn(globalThis, "fetch").mockImplementation(async (input: RequestInfo | URL, init?: RequestInit) => {
    const reqUrl = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const url = new URL(reqUrl);
    const isPath = url.origin === S3_ORIGIN && (url.pathname === `/${BUCKET}` || url.pathname.startsWith(`/${BUCKET}/`));
    const isVhost = url.origin === `https://${BUCKET}.s3.example.test`;
    if (!isPath && !isVhost) return realFetch(input, init);

    const method = (init?.method ?? "GET").toUpperCase();
    const headers = new Headers(init?.headers);
    const auth = headers.get("Authorization") ?? "";
    const sha = headers.get("x-amz-content-sha256") ?? "";
    const md5 = headers.get("Content-MD5");
    log.push({ method, url: reqUrl, auth, sha, md5 });

    // Basic SigV4 header verification
    if (!auth.startsWith("AWS4-HMAC-SHA256 Credential=test-ak/") || !auth.includes("/us-west-004/s3/aws4_request")) {
      return new Response("InvalidSignature", { status: 403 });
    }
    if (!/^[0-9a-f]{64}$/.test(sha)) {
      return new Response("InvalidContentSHA256", { status: 400 });
    }

    const key = isPath
      ? decodeURIComponent(url.pathname.slice(`/${BUCKET}/`.length))
      : decodeURIComponent(url.pathname.slice(1));

    // Batch delete: POST ?delete=
    if (method === "POST" && url.searchParams.has("delete")) {
      const raw = new Uint8Array(await new Response(init?.body).arrayBuffer());
      const expectedMd5 = createHash("md5").update(raw).digest("base64");
      if (md5 !== expectedMd5) return new Response("BadDigest", { status: 400 });
      const xml = new TextDecoder().decode(raw);
      for (const m of xml.matchAll(/<Key>([^<]+)<\/Key>/g)) {
        const k = m[1]
          .replace(/&lt;/g, "<")
          .replace(/&gt;/g, ">")
          .replace(/&quot;/g, '"')
          .replace(/&apos;/g, "'")
          .replace(/&amp;/g, "&");
        store.delete(k);
      }
      return new Response('<DeleteResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"/>', { status: 200 });
    }

    if (method === "PUT") {
      const bytes = new Uint8Array(await new Response(init?.body).arrayBuffer());
      const expectedSha = createHash("sha256").update(bytes).digest("hex");
      if (sha !== expectedSha) return new Response("SHA256Mismatch", { status: 400 });
      const etag = `"${createHash("md5").update(bytes).digest("hex")}"`;
      store.set(key, { bytes, etag });
      return new Response(null, { status: 200, headers: { ETag: etag } });
    }

    if (method === "HEAD") {
      const item = store.get(key);
      if (!item) return new Response(null, { status: 404 });
      return new Response(null, {
        status: 200,
        headers: {
          "Content-Length": String(item.bytes.length),
          ETag: item.etag,
          "Last-Modified": new Date().toUTCString(),
        },
      });
    }

    if (method === "GET") {
      const item = store.get(key);
      if (!item) return new Response("NoSuchKey", { status: 404 });
      const range = headers.get("Range");
      if (range) {
        const m = /^bytes=(\d+)-(\d*)$/.exec(range);
        if (!m) return new Response("InvalidRange", { status: 416 });
        const start = Number(m[1]);
        const end = m[2] ? Math.min(item.bytes.length - 1, Number(m[2])) : item.bytes.length - 1;
        const slice = item.bytes.subarray(start, end + 1);
        return new Response(slice, {
          status: 206,
          headers: {
            "Content-Length": String(slice.length),
            "Content-Range": `bytes ${start}-${end}/${item.bytes.length}`,
            ETag: item.etag,
          },
        });
      }
      return new Response(item.bytes, {
        status: 200,
        headers: {
          "Content-Length": String(item.bytes.length),
          ETag: item.etag,
        },
      });
    }

    if (method === "DELETE") {
      store.delete(key);
      return new Response(null, { status: 204 });
    }

    return new Response("MethodNotAllowed", { status: 405 });
  });
}

describe("S3-compatible object storage mode (no R2 bucket bound)", () => {
  const store = new Map<string, StoredObj>();
  const log: { method: string; url: string; auth: string; sha: string; md5: string | null }[] = [];
  let spy: ReturnType<typeof installMockS3>;

  beforeEach(() => {
    store.clear();
    log.length = 0;
    spy = installMockS3(store, log);
  });

  afterEach(() => {
    spy.mockRestore();
  });

  it("reports storage=s3 and supports large blobs, Range reads, WebDAV and GC batch delete", async () => {
    const status = (await (await call(null, "GET", "/v1/status")).json()) as any;
    expect(status.ok).toBe(true);
    expect(status.storage).toBe("s3");

    const u = await registerAndLogin("s3_user", "s3pass123");
    const lib = await createLib(u.token, "S3Drive");

    // Upload two > 64 KiB blobs so both bypass DO inline storage and exercise S3 PUT + batch DELETE
    const size1 = 200_000;
    const payload1 = new Uint8Array(size1);
    for (let i = 0; i < size1; i++) payload1[i] = (i * 19 + 7) & 0xff;
    const size2 = 120_000;
    const payload2 = new Uint8Array(size2);
    for (let i = 0; i < size2; i++) payload2[i] = (i * 13 + 3) & 0xff;

    expect((await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=one.bin`, payload1)).status).toBe(201);
    expect((await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=two.bin`, payload2)).status).toBe(201);
    expect(store.size).toBe(2);
    expect([...store.keys()].every((k) => k.startsWith("cloudcove/u/"))).toBe(true);

    // Verify full download via WebDAV
    const auth = basicAuth("s3_user", "s3pass123");
    const full = await call(null, "GET", "/dav/S3Drive/one.bin", undefined, auth);
    expect(full.status).toBe(200);
    expect(new Uint8Array(await full.arrayBuffer())).toEqual(payload1);

    // Verify Range read
    const start = 50_000;
    const end = 90_000;
    const partial = await call(null, "GET", "/dav/S3Drive/one.bin", undefined, {
      ...auth,
      Range: `bytes=${start}-${end}`,
    });
    expect(partial.status).toBe(206);
    expect(new Uint8Array(await partial.arrayBuffer())).toEqual(payload1.subarray(start, end + 1));

    // Delete library and run GC; expects multi-object POST ?delete batch request
    expect((await call(u.token, "DELETE", `/v1/libraries/${lib.id}?immediate=1`)).status).toBe(200);
    const gc = await call(u.token, "POST", "/v1/me/gc", { grace_ms: 0 });
    expect(gc.status).toBe(200);
    const gcData = (await gc.json()) as any;
    expect(gcData.removed).toBeGreaterThanOrEqual(2);
    expect(gcData.freedBytes).toBeGreaterThanOrEqual(size1 + size2);
    expect(store.size).toBe(0);
    expect(log.some((r) => r.method === "POST" && r.url.includes("?delete=") && Boolean(r.md5))).toBe(true);
  });

  it("handles 404, head, single delete, empty range, prefix normalization, and virtual-hosted-style URLs", async () => {
    expect(() => normalizeS3Prefix("")).toThrow();
    expect(() => normalizeS3Prefix("   ")).toThrow();
    expect(() => normalizeS3Prefix("///")).toThrow();
    expect(() => normalizeS3Prefix("../bad")).toThrow();
    expect(normalizeS3Prefix("cloudcove")).toBe("cloudcove/");
    expect(normalizeS3Prefix("/app/data///")).toBe("app/data/");

    const env = {
      S3_ENDPOINT: S3_ORIGIN,
      S3_BUCKET: BUCKET,
      S3_PREFIX: "/custom/prefix",
      S3_REGION: "us-west-004",
      S3_ACCESS_KEY_ID: "test-ak",
      S3_SECRET_ACCESS_KEY: "test-sk",
      S3_FORCE_PATH_STYLE: "false",
    } as unknown as Env;
    const bucket = s3Bucket(env);

    expect(await bucket.get("missing/key")).toBeNull();
    expect(await bucket.head("missing/key")).toBeNull();

    await bucket.put("u/1/o/a b&c", new TextEncoder().encode("hello s3"));
    expect(log.some((r) => r.url.startsWith(`https://${BUCKET}.s3.example.test/custom/prefix/u/1/o/a%20b%26c`))).toBe(
      true,
    );

    const head = await bucket.head("u/1/o/a b&c");
    expect(head?.size).toBe(8);

    const zero = await bucket.get("u/1/o/a b&c", { range: { offset: 0, length: 0 } });
    expect(zero).not.toBeNull();
    expect((await zero!.arrayBuffer()).byteLength).toBe(0);

    const sliced = await bucket.get("u/1/o/a b&c", { range: { offset: 6, length: 2 } });
    expect(sliced?.size).toBe(8);
    expect(await sliced!.text()).toBe("s3");

    await bucket.delete("u/1/o/a b&c");
    expect(await bucket.head("u/1/o/a b&c")).toBeNull();
    expect(log.some((r) => r.method === "DELETE")).toBe(true);
  });

  it("matches the official AWS SigV4 GET Object with Range test vector byte-for-byte", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2013-05-24T00:00:00.000Z"));

    try {
      const { url, headers } = signS3HeadersForTest(
        {
          endpoint: "https://s3.amazonaws.com",
          bucket: "examplebucket",
          region: "us-east-1",
          access_key_id: "AKIAIOSFODNN7EXAMPLE",
          secret_access_key: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY",
          force_path_style: false,
        },
        "GET",
        "test.txt",
        { Range: "bytes=0-9" },
      );
      expect(url).toBe("https://examplebucket.s3.amazonaws.com/test.txt");
      expect(headers.get("Authorization")).toBe(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/us-east-1/s3/aws4_request, SignedHeaders=host;range;x-amz-content-sha256;x-amz-date, Signature=f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41",
      );
    } finally {
      vi.useRealTimers();
    }
  });
});
