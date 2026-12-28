import { createHash } from "node:crypto";
import { env, runDurableObjectAlarm } from "cloudflare:test";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { blobKey } from "../src/account";
import type { Env } from "../src/env";
import { call, createLib, registerAndLogin } from "./helpers";

const S3_ORIGIN = "https://s3.switch.test";
const BUCKET = "switch-bucket";

function installMockS3(store: Map<string, Uint8Array>) {
  const realFetch = globalThis.fetch;
  return vi.spyOn(globalThis, "fetch").mockImplementation(async (input: RequestInfo | URL, init?: RequestInit) => {
    const reqUrl = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    const url = new URL(reqUrl);
    if (url.origin !== S3_ORIGIN || !(url.pathname === `/${BUCKET}` || url.pathname.startsWith(`/${BUCKET}/`))) {
      return realFetch(input, init);
    }
    const method = (init?.method ?? "GET").toUpperCase();
    const key = decodeURIComponent(url.pathname.slice(`/${BUCKET}/`.length));

    if (method === "POST" && url.searchParams.has("delete")) {
      const xml = new TextDecoder().decode(new Uint8Array(await new Response(init?.body).arrayBuffer()));
      for (const m of xml.matchAll(/<Key>([^<]+)<\/Key>/g)) {
        store.delete(m[1].replace(/&amp;/g, "&"));
      }
      return new Response('<DeleteResult xmlns="http://s3.amazonaws.com/doc/2006-03-01/"/>', { status: 200 });
    }
    if (method === "PUT") {
      const bytes = new Uint8Array(await new Response(init?.body).arrayBuffer());
      store.set(key, bytes);
      return new Response(null, { status: 200, headers: { ETag: `"${createHash("md5").update(bytes).digest("hex")}"` } });
    }
    if (method === "HEAD") {
      const item = store.get(key);
      if (!item) return new Response(null, { status: 404 });
      return new Response(null, { status: 200, headers: { "Content-Length": String(item.length) } });
    }
    if (method === "GET") {
      const item = store.get(key);
      if (!item) return new Response("NoSuchKey", { status: 404 });
      return new Response(item, { status: 200, headers: { "Content-Length": String(item.length) } });
    }
    if (method === "DELETE") {
      store.delete(key);
      return new Response(null, { status: 204 });
    }
    return new Response("Unsupported", { status: 405 });
  });
}

async function drainAlarms(userId: string) {
  const e = env as unknown as Env;
  const stub = e.ACCOUNT.get(e.ACCOUNT.idFromName(userId));
  for (let i = 0; i < 20; i++) {
    const ran = await runDurableObjectAlarm(stub);
    if (!ran) break;
  }
}

describe("Dynamic storage backend switching, manual migration, and purge", () => {
  let s3Store: Map<string, Uint8Array>;
  let spy: ReturnType<typeof installMockS3>;

  beforeEach(() => {
    s3Store = new Map();
    spy = installMockS3(s3Store);
  });

  afterEach(() => {
    spy.mockRestore();
  });

  it("supports instant R2<->S3 switching without dual-read, manual migration keeping source, and manual purge", async () => {
    const admin = await registerAndLogin("stor_admin", "adminpass123");
    const member = await registerAndLogin("stor_member", "memberpass123");
    expect(admin.user.role).toBe("admin");
    expect(member.user.role).toBe("user");

    // Non-admin is blocked from storage management APIs
    expect((await call(member.token, "GET", "/v1/admin/storage")).status).toBe(403);

    const lib = await createLib(admin.token, "SwitchDrive");
    const bigR2 = new Uint8Array(80 * 1024).fill(0x41);
    const upR2 = await call(admin.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=r2.bin`, bigR2);
    expect(upR2.status).toBe(201);
    const r2Sha = ((await upR2.json()) as { sha: string }).sha;

    // Capture original raw R2 binding before switching mutates `env.OBJECTS`
    const e = env as unknown as Env;
    const rawR2 = e.OBJECTS;
    expect(await rawR2.head(blobKey(admin.user.id, r2Sha))).not.toBeNull();

    // Missing/blank prefix must be rejected (required field)
    const badPrefixRes = await call(admin.token, "POST", "/v1/admin/storage/profiles", {
      name: "My S3",
      endpoint: S3_ORIGIN,
      bucket: BUCKET,
      prefix: "   ",
      region: "auto",
      access_key_id: "ak",
      secret_access_key: "sk",
      force_path_style: true,
    });
    expect(badPrefixRes.status).toBe(400);

    // Save S3 profile (with connectivity probe)
    const saveRes = await call(admin.token, "POST", "/v1/admin/storage/profiles", {
      name: "My S3",
      endpoint: S3_ORIGIN,
      bucket: BUCKET,
      prefix: "cloudcove",
      region: "auto",
      access_key_id: "ak",
      secret_access_key: "sk",
      force_path_style: true,
      test: true,
    });
    expect(saveRes.status).toBe(200);
    const savedProfile = ((await saveRes.json()) as { profile: { id: string; prefix: string } }).profile;
    const s3Id = savedProfile.id;
    expect(s3Id.startsWith("s3:")).toBe(true);
    expect(savedProfile.prefix).toBe("cloudcove/");
    // Secret must never be echoed back
    const info1 = (await (await call(admin.token, "GET", "/v1/admin/storage")).json()) as any;
    expect(info1.profiles[0].secret_access_key).toBeUndefined();
    expect(info1.profiles[0].has_secret).toBe(true);
    expect(info1.profiles[0].prefix).toBe("cloudcove/");
    expect(info1.backends.find((b: any) => b.id === "r2").primary_count).toBe(1);

    // Switch immediately R2 -> S3 (no migration triggered)
    const sw1 = await call(admin.token, "POST", "/v1/admin/storage/switch", { backend_id: s3Id });
    expect(sw1.status).toBe(200);
    const st1 = (await (await call(null, "GET", "/v1/status")).json()) as { storage: string; storage_backend: string };
    expect(st1.storage).toBe("s3");
    expect(st1.storage_backend).toBe(s3Id);

    // Reading unmigrated R2 file while active backend is S3 fails (no dual-read)
    expect((await call(admin.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=r2.bin`)).status).toBe(404);

    // Upload new large blob directly to S3
    const bigS3 = new Uint8Array(72 * 1024).fill(0x52);
    const upS3 = await call(admin.token, "PUT", `/v1/libraries/${lib.id}/fs/file?path=s3.bin`, bigS3);
    expect(upS3.status).toBe(201);
    const s3Sha = ((await upS3.json()) as { sha: string }).sha;
    expect(s3Store.has(`cloudcove/${blobKey(admin.user.id, s3Sha)}`)).toBe(true);

    // Switch back S3 -> R2: old R2 file is immediately readable again
    const sw2 = await call(admin.token, "POST", "/v1/admin/storage/switch", { backend_id: "r2" });
    expect(sw2.status).toBe(200);
    const readR2Back = await call(admin.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=r2.bin`);
    expect(readR2Back.status).toBe(200);
    expect(new Uint8Array(await readR2Back.arrayBuffer())).toEqual(bigR2);
    // Unmigrated S3 file is not readable while active backend is R2
    expect((await call(admin.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=s3.bin`)).status).toBe(404);

    // Switch to S3 again and manually migrate R2 -> S3
    expect((await call(admin.token, "POST", "/v1/admin/storage/switch", { backend_id: s3Id })).status).toBe(200);
    const migRes = await call(admin.token, "POST", "/v1/admin/storage/migrate", { source_backend: "r2" });
    expect(migRes.status).toBe(201);
    await drainAlarms(admin.user.id);
    await drainAlarms(member.user.id);

    // Migrated file is now readable from S3, AND original stays untouched in R2
    const readMigrated = await call(admin.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=r2.bin`);
    expect(readMigrated.status).toBe(200);
    expect(new Uint8Array(await readMigrated.arrayBuffer())).toEqual(bigR2);
    expect(s3Store.has(`cloudcove/${blobKey(admin.user.id, r2Sha)}`)).toBe(true);
    expect(await rawR2.head(blobKey(admin.user.id, r2Sha))).not.toBeNull();

    const info2 = (await (await call(admin.token, "GET", "/v1/admin/storage")).json()) as any;
    const r2Row2 = info2.backends.find((b: any) => b.id === "r2");
    const s3Row2 = info2.backends.find((b: any) => b.id === s3Id);
    expect(r2Row2.primary_count).toBe(0);
    expect(r2Row2.copy_count).toBe(1);
    expect(s3Row2.primary_count).toBe(2);
    expect(info2.jobs[0].status).toBe("done");

    // Manual purge of R2 copies only (include_unmigrated: false)
    const purgeCopies = await call(admin.token, "POST", "/v1/admin/storage/purge", {
      backend: "r2",
      include_unmigrated: false,
    });
    expect(purgeCopies.status).toBe(201);
    await drainAlarms(admin.user.id);
    await drainAlarms(member.user.id);
    expect(await rawR2.head(blobKey(admin.user.id, r2Sha))).toBeNull();
    // S3 primary remains intact
    expect((await call(admin.token, "GET", `/v1/libraries/${lib.id}/fs/file?path=r2.bin`)).status).toBe(200);

    // Switch back to R2 and force-purge S3 (including unmigrated objects)
    expect((await call(admin.token, "POST", "/v1/admin/storage/switch", { backend_id: "r2" })).status).toBe(200);
    // Active backend cannot be purged
    expect((await call(admin.token, "POST", "/v1/admin/storage/purge", { backend: "r2" })).status).toBe(400);

    const purgeS3 = await call(admin.token, "POST", "/v1/admin/storage/purge", {
      backend: s3Id,
      include_unmigrated: true,
    });
    expect(purgeS3.status).toBe(201);
    await drainAlarms(admin.user.id);
    await drainAlarms(member.user.id);
    expect(s3Store.size).toBe(0);

    const info3 = (await (await call(admin.token, "GET", "/v1/admin/storage")).json()) as any;
    expect(info3.backends.find((b: any) => b.id === s3Id).primary_count).toBe(0);
    expect(info3.backends.find((b: any) => b.id === s3Id).copy_count).toBe(0);
  });
});
