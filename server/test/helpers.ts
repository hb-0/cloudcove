import { env, SELF } from "cloudflare:test";
import { expect } from "vitest";
import { registerUser } from "../src/auth";
import type { Env } from "../src/env";
import { P } from "../src/http";
import { encodeCommit, encodeTree, objectSha, type Item, type Kind } from "../src/objects";

export const BASE = "https://cloudcove.test";
export const enc = new TextEncoder();
export const dec = new TextDecoder();

export async function call(
  token: string | null,
  method: string,
  path: string,
  body?: unknown,
  headers: Record<string, string> = {},
): Promise<Response> {
  const h: Record<string, string> = { ...headers };
  if (token) h.Authorization = `Bearer ${token}`;
  let payload: BodyInit | undefined;
  if (body instanceof Uint8Array || body instanceof ArrayBuffer || typeof body === "string") {
    payload = body as BodyInit;
  } else if (body !== undefined) {
    if (!h["Content-Type"]) h["Content-Type"] = "application/json";
    payload = JSON.stringify(body);
  }
  return SELF.fetch(`${BASE}${path}`, { method, headers: h, body: payload });
}

export function basicAuth(username: string, password: string): Record<string, string> {
  return { Authorization: `Basic ${btoa(`${username}:${password}`)}` };
}

export async function registerAndLogin(
  username: string,
  password = "password123",
  displayName?: string,
): Promise<{ token: string; user: { id: string; username: string; role: string }; cookie: string }> {
  const body = {
    username,
    password,
    display_name: displayName ?? username,
    device_id: `dev-${username}`,
    device_name: `Device-${username}`,
  };
  const r = await call(null, "POST", "/v1/auth/register", body);
  if (r.status === 403) {
    // Subsequent tests in the same file run after the bootstrap account closed public signup.
    const req = new Request(`${BASE}/v1/admin/users`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body),
    });
    const res = await registerUser(env as unknown as Env, req, { asAdmin: true });
    return { ...res, cookie: `cc_session=${res.token}` };
  }
  expect(r.status).toBe(201);
  const cookie = (r.headers.get("Set-Cookie") ?? "").split(";")[0];
  const data = (await r.json()) as { token: string; user: { id: string; username: string; role: string } };
  return { ...data, cookie };
}

export async function createLib(token: string, name: string): Promise<{ id: string; name: string }> {
  const r = await call(token, "POST", "/v1/libraries", { name });
  expect(r.status).toBe(201);
  return (await r.json()) as { id: string; name: string };
}

export async function putObj(token: string, kind: Kind, bytes: Uint8Array): Promise<string> {
  const sha = objectSha(kind, bytes);
  const r = await call(token, "PUT", `/v1/objects/${sha}`, bytes, { [P.headers.object]: kind });
  expect(r.status).toBe(200);
  return sha;
}

export type FileMap = { [name: string]: string | Uint8Array | FileMap };

export async function uploadTree(token: string, files: FileMap): Promise<string> {
  const items: Item[] = [];
  for (const [name, value] of Object.entries(files)) {
    if (typeof value === "string") {
      const b = enc.encode(value);
      items.push({ name, kind: "file", sha: await putObj(token, "blob", b), size: b.length });
    } else if (value instanceof Uint8Array) {
      items.push({ name, kind: "file", sha: await putObj(token, "blob", value), size: value.length });
    } else {
      items.push({ name, kind: "dir", sha: await uploadTree(token, value) });
    }
  }
  return putObj(token, "tree", encodeTree(items));
}

export async function makeCommit(
  token: string,
  files: FileMap,
  parent: string | null,
  message = "sync commit",
  device = "dev-test",
): Promise<string> {
  const treeSha = await uploadTree(token, files);
  const bytes = encodeCommit({
    v: 1,
    tree: treeSha,
    parent,
    device,
    device_name: "RustClient",
    time: Date.now(),
    message,
    source: "sync",
  });
  return putObj(token, "commit", bytes);
}
