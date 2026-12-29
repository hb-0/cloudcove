import { env, SELF } from "cloudflare:test";
import { describe, expect, it } from "vitest";
import type { Env } from "../src/env";
import { handlePublicShare, IMAGE_QUALITIES, IMAGE_SCALES } from "../src/shares";
import { BASE, call, createLib, enc, registerAndLogin } from "./helpers";

// Tiny valid 1x1 PNG bytes
const PNG_1X1 = new Uint8Array([
  137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0, 31, 21, 196,
  137, 0, 0, 0, 13, 73, 68, 65, 84, 120, 156, 99, 248, 207, 192, 240, 31, 0, 5, 0, 1, 255, 137, 153, 61, 29, 0, 0, 0,
  0, 73, 69, 78, 68, 174, 66, 96, 130,
]);

describe("Share links, image variants, and PicGo upload API (R2 mode)", () => {
  it("reports share capabilities with 4 scale tiers and 2 qualities", async () => {
    const r = await call(null, "GET", "/v1/status");
    expect(r.status).toBe(200);
    const data = (await r.json()) as any;
    expect(data.shares.enabled).toBe(true);
    expect(data.shares.backend).toBe("r2");
    expect(data.shares.images_binding).toBe(true);
    expect(data.shares.scales).toEqual([...IMAGE_SCALES]);
    expect(data.shares.qualities).toEqual([...IMAGE_QUALITIES]);
    expect(data.shares.scales).toEqual([25, 50, 75, 200]);
    expect(data.shares.qualities).toHaveLength(2);
  });

  it("supports generic file shares, expiry, update, and revocation", async () => {
    const u = await registerAndLogin("share_user_1", "pass1234");
    const lib = await createLib(u.token, "ShareDocs");

    const up = await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=notes.txt`, enc.encode("hello public"));
    expect(up.status).toBe(201);

    // Create permanent share link
    const created = await call(u.token, "POST", "/v1/shares", {
      library_id: lib.id,
      path: "notes.txt",
      expires_in_seconds: null,
    });
    expect(created.status).toBe(201);
    const { share } = (await created.json()) as any;
    expect(share.kind).toBe("file");
    expect(share.expires_at).toBeNull();
    expect(share.variants).toBeNull();
    expect(share.markdown).toBe(`[notes.txt](${share.url})`);

    // Public GET without auth
    const pubPath = new URL(share.url).pathname;
    const pub = await call(null, "GET", pubPath);
    expect(pub.status).toBe(200);
    expect(await pub.text()).toBe("hello public");
    expect(pub.headers.get("Cache-Control")).toContain("public");
    expect(pub.headers.get("X-Content-Type-Options")).toBe("nosniff");

    // Force download attachment header
    const dl = await call(null, "GET", `${pubPath}?download=1`);
    expect(dl.status).toBe(200);
    expect(dl.headers.get("Content-Disposition")).toContain("attachment");

    // Force expiration in DB -> 410 Gone
    await (env as unknown as Env).DB.prepare("UPDATE share_links SET expires_at = ? WHERE id = ?")
      .bind(Date.now() - 1000, share.id)
      .run();
    const expired = await call(null, "GET", pubPath);
    expect(expired.status).toBe(410);

    // Extend back to permanent via PATCH
    const extended = await call(u.token, "PATCH", `/v1/shares/${share.id}`, { expires_in_seconds: 0 });
    expect(extended.status).toBe(200);
    const pubAgain = await call(null, "GET", pubPath);
    expect(pubAgain.status).toBe(200);

    // Revoke -> 404 Not Found
    const rev = await call(u.token, "DELETE", `/v1/shares/${share.id}`);
    expect(rev.status).toBe(200);
    const gone = await call(null, "GET", pubPath);
    expect(gone.status).toBe(404);
  });

  it("enforces discrete image scale/quality whitelist (including 200% upscale) and handles fallback & caching", async () => {
    const u = await registerAndLogin("share_user_2", "pass1234");
    const lib = await createLib(u.token, "ImgLib");

    const up = await call(u.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=pic.png`, PNG_1X1);
    expect(up.status).toBe(201);
    const svgUp = await call(
      u.token,
      "PUT",
      `/v1/libraries/${lib.id}/fs/file?path=icon.svg`,
      enc.encode('<svg xmlns="http://www.w3.org/2000/svg"></svg>'),
    );
    expect(svgUp.status).toBe(201);

    const created = await call(u.token, "POST", "/v1/shares", { library_id: lib.id, path: "pic.png" });
    expect(created.status).toBe(201);
    const { share } = (await created.json()) as any;
    const pubPath = new URL(share.url).pathname;

    expect(share.kind).toBe("image");
    expect(share.markdown).toBe(`![pic.png](${share.url})`);
    expect(Object.keys(share.variants).sort((a, b) => Number(a) - Number(b))).toEqual(["25", "50", "75", "200"]);

    // Reject values outside discrete whitelist
    for (const qs of ["?s=10", "?s=100", "?s=300", "?q=80", "?s=abc", "?s=50&q=55"]) {
      const bad = await call(null, "GET", `${pubPath}${qs}`);
      expect(bad.status).toBe(400);
    }

    // Valid whitelist params invoke real local IMAGES binding when bound in wrangler.jsonc
    const genReal = await call(null, "GET", `${pubPath}?s=50&q=75`);
    expect(genReal.status).toBe(200);
    expect(["generated", "hit"]).toContain(genReal.headers.get("X-Image-Variant"));
    expect(genReal.headers.get("Content-Type")).toBe("image/webp");
    expect((await genReal.arrayBuffer()).byteLength).toBeGreaterThan(0);

    // Repeat request hits Cache API
    const hitReal = await call(null, "GET", `${pubPath}?s=50&q=75`);
    expect(hitReal.status).toBe(200);
    expect(hitReal.headers.get("X-Image-Variant")).toBe("hit");

    // SVG passes through original even with valid variant params
    const svgShare = ((await (
      await call(u.token, "POST", "/v1/shares", { library_id: lib.id, path: "icon.svg" })
    ).json()) as any).share;
    expect(svgShare.variants).toBeNull();
    const svgResp = await call(null, "GET", `${new URL(svgShare.url).pathname}?s=25&q=75`);
    expect(svgResp.status).toBe(200);
    expect(svgResp.headers.get("X-Image-Variant")).toBe("original");

    // Verify unbound env.IMAGES falls back cleanly to original bytes
    const pending: Promise<unknown>[] = [];
    const ctx = {
      waitUntil(p: Promise<unknown>) {
        pending.push(p);
      },
      passThroughOnException() {},
    } as unknown as ExecutionContext;
    const unboundUrl = new URL(`${BASE}${pubPath}?s=200&q=90`);
    const unboundResp = await handlePublicShare(
      new Request(unboundUrl.toString()),
      { ...(env as unknown as Env), IMAGES: undefined },
      ctx,
      share.id,
      unboundUrl,
    );
    expect(unboundResp.status).toBe(200);
    expect(unboundResp.headers.get("X-Image-Variant")).toBe("original-fallback");
    expect(new Uint8Array(await unboundResp.arrayBuffer())).toEqual(PNG_1X1);

    // Verify optional env.IMAGES binding transform + 200% upscale (fit: contain) + Cache API hit + error fallback
    const transformedBytes = new Uint8Array([1, 2, 3, 4, 5]);
    let transformCalls = 0;
    let lastTransformOpts: { width?: number; fit?: string } | null = null;
    const fakeImages = {
      async info() {
        return { format: "image/png", fileSize: PNG_1X1.byteLength, width: 400, height: 200 };
      },
      input() {
        return {
          transform(opts: { width?: number; fit?: string }) {
            lastTransformOpts = opts;
            return this;
          },
          async output(opts: { format: string; quality?: number }) {
            transformCalls++;
            expect(opts.format).toBe("image/webp");
            expect(opts.quality).toBe(90);
            return {
              contentType: () => "image/webp",
              image: () =>
                new ReadableStream({
                  start(c) {
                    c.enqueue(transformedBytes);
                    c.close();
                  },
                }),
              response: () => new Response(transformedBytes),
            };
          },
        };
      },
    } as unknown as ImagesBinding;

    const envWithImages = { ...(env as unknown as Env), IMAGES: fakeImages };
    const reqUrl = new URL(`${BASE}${pubPath}?s=200&q=90`);

    const gen = await handlePublicShare(new Request(reqUrl.toString()), envWithImages, ctx, share.id, reqUrl);
    expect(gen.status).toBe(200);
    expect(gen.headers.get("X-Image-Variant")).toBe("generated");
    expect(gen.headers.get("Content-Type")).toBe("image/webp");
    expect(new Uint8Array(await gen.arrayBuffer())).toEqual(transformedBytes);
    expect(lastTransformOpts).toEqual({ width: 800, fit: "contain" });
    expect(transformCalls).toBe(1);
    await Promise.all(pending);

    const hit = await handlePublicShare(new Request(reqUrl.toString()), envWithImages, ctx, share.id, reqUrl);
    expect(hit.status).toBe(200);
    expect(hit.headers.get("X-Image-Variant")).toBe("hit");
    expect(new Uint8Array(await hit.arrayBuffer())).toEqual(transformedBytes);
    expect(transformCalls).toBe(1);

    // Throwing IMAGES binding falls back gracefully to original bytes
    const brokenImages = {
      async info() {
        throw new Error("9422 quota exceeded");
      },
      input() {
        return {
          transform() {
            return this;
          },
          async output() {
            throw new Error("9422 quota exceeded");
          },
        };
      },
    } as unknown as ImagesBinding;
    const errUrl = new URL(`${BASE}${pubPath}?s=75&q=75`);
    const errResp = await handlePublicShare(
      new Request(errUrl.toString()),
      { ...(env as unknown as Env), IMAGES: brokenImages },
      ctx,
      share.id,
      errUrl,
    );
    expect(errResp.status).toBe(200);
    expect(errResp.headers.get("X-Image-Variant")).toBe("original-fallback");
    expect(new Uint8Array(await errResp.arrayBuffer())).toEqual(PNG_1X1);
  });

  it("supports dedicated upload tokens and PicGo multipart/raw uploads", async () => {
    const u = await registerAndLogin("share_user_3", "pass1234");
    const lib = await createLib(u.token, "PicHost");

    const tokResp = await call(u.token, "POST", "/v1/image-tokens", {
      name: "MyPicGo",
      library_id: lib.id,
      prefix: "blog",
      expires_in_seconds: null,
    });
    expect(tokResp.status).toBe(201);
    const { token: rawImgToken, token_info } = (await tokResp.json()) as any;
    expect(rawImgToken.startsWith("cc_img_")).toBe(true);
    expect(token_info.prefix).toBe("blog/");

    // Listing tokens never exposes raw token
    const listResp = await call(u.token, "GET", "/v1/image-tokens");
    expect(listResp.status).toBe(200);
    const listJson = (await listResp.json()) as any;
    expect(listJson.tokens.some((t: any) => t.id === token_info.id)).toBe(true);
    expect(JSON.stringify(listJson)).not.toContain(rawImgToken);

    // Multipart upload like PicGo
    const fd = new FormData();
    fd.append("file", new File([PNG_1X1], "shot.png", { type: "image/png" }));
    const mpResp = await SELF.fetch(`${BASE}/v1/images/upload`, {
      method: "POST",
      headers: { Authorization: `Bearer ${rawImgToken}` },
      body: fd,
    });
    expect(mpResp.status).toBe(201);
    const mpData = (await mpResp.json()) as any;
    expect(mpData.ok).toBe(true);
    expect(mpData.url).toContain("/s/s_");
    expect(mpData.data.url).toBe(mpData.url);
    expect(mpData.markdown).toBe(`![shot.png](${mpData.url})`);
    expect(mpData.share.path.startsWith("blog/")).toBe(true);

    // Uploaded image is publicly readable without auth
    const pubImg = await call(null, "GET", new URL(mpData.url).pathname);
    expect(pubImg.status).toBe(200);
    expect(pubImg.headers.get("Content-Type")).toBe("image/png");
    expect(new Uint8Array(await pubImg.arrayBuffer())).toEqual(PNG_1X1);

    // Non-image upload is rejected
    const badFd = new FormData();
    badFd.append("file", new File([enc.encode("not an image")], "evil.exe", { type: "application/octet-stream" }));
    const badResp = await SELF.fetch(`${BASE}/v1/images/upload`, {
      method: "POST",
      headers: { Authorization: `Bearer ${rawImgToken}` },
      body: badFd,
    });
    expect(badResp.status).toBe(400);

    // Raw binary upload works too
    const rawResp = await call(rawImgToken, "POST", "/v1/images/upload?filename=raw.png", PNG_1X1, {
      "Content-Type": "image/png",
    });
    expect(rawResp.status).toBe(201);

    // Revoking token immediately blocks further uploads
    const delTok = await call(u.token, "DELETE", `/v1/image-tokens/${token_info.id}`);
    expect(delTok.status).toBe(200);
    const blocked = await call(rawImgToken, "POST", "/v1/images/upload?filename=blocked.png", PNG_1X1, {
      "Content-Type": "image/png",
    });
    expect(blocked.status).toBe(401);
  });
});
