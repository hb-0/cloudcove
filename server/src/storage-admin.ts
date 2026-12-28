// Admin API handlers for inspecting, configuring, switching, manually migrating,
// and manually purging object storage backends (R2 / S3 / DO Blobs).

import {
  activeBackendId,
  applyActiveStorage,
  backendLabel,
  bucketForBackend,
  bucketFromState,
  defaultBackendId,
  invalidateStorageCache,
  loadStorageState,
  probeBucket,
  rawCapabilities,
} from "./blobs";
import type { Env } from "./env";
import { fail, json, newId, now, readJson } from "./http";
import { accountStub } from "./ops";
import { normalizeS3Endpoint, normalizeS3Prefix, s3BucketFromConfig, s3ProfileId } from "./s3";

interface MaskedProfile {
  id: string;
  name: string;
  endpoint: string;
  bucket: string;
  prefix: string;
  region: string;
  access_key_id: string;
  has_secret: boolean;
  force_path_style: boolean;
  from_env: boolean;
}

interface BackendSummary {
  id: string;
  kind: "r2" | "do" | "s3";
  label: string;
  available: boolean;
  active: boolean;
  primary_count: number;
  primary_bytes: number;
  copy_count: number;
  copy_bytes: number;
}

const kindOf = (id: string): "r2" | "do" | "s3" => (id.startsWith("s3:") ? "s3" : id === "do" ? "do" : "r2");

async function listActiveUserIds(env: Env): Promise<string[]> {
  const rows = (await env.DB.prepare("SELECT id FROM users WHERE deleted_at IS NULL ORDER BY id").all<{ id: string }>())
    .results;
  return rows.map((r) => r.id);
}

async function hasRunningJob(env: Env): Promise<boolean> {
  const row = await env.DB.prepare("SELECT id FROM storage_jobs WHERE status = 'running' LIMIT 1").first();
  return Boolean(row);
}

export async function handleAdminStorageGet(env: Env): Promise<Response> {
  const state = await loadStorageState(env, { force: true });
  const caps = rawCapabilities(env);
  const active = state.activeBackend ?? defaultBackendId(env);

  const primaryTotals = new Map<string, { count: number; bytes: number }>();
  const copyTotals = new Map<string, { count: number; bytes: number }>();
  const users = await listActiveUserIds(env);
  const statsList = await Promise.all(users.map((id) => accountStub(env, id).backendStats()));
  for (const s of statsList) {
    for (const p of s.primary) {
      const prev = primaryTotals.get(p.backend) ?? { count: 0, bytes: 0 };
      primaryTotals.set(p.backend, { count: prev.count + p.count, bytes: prev.bytes + p.bytes });
    }
    for (const c of s.copies) {
      const prev = copyTotals.get(c.backend) ?? { count: 0, bytes: 0 };
      copyTotals.set(c.backend, { count: prev.count + c.count, bytes: prev.bytes + c.bytes });
    }
  }

  const dbProfileIds = new Set(
    (await env.DB.prepare("SELECT id FROM storage_profiles").all<{ id: string }>()).results.map((r) => r.id),
  );

  const ids = new Set<string>([active, ...primaryTotals.keys(), ...copyTotals.keys(), ...state.profiles.keys()]);
  if (caps.has_r2) ids.add("r2");
  if (caps.has_do) ids.add("do");
  if (caps.env_s3_id) ids.add(caps.env_s3_id);

  const backends: BackendSummary[] = [...ids]
    .sort((a, b) => (a === active ? -1 : b === active ? 1 : a.localeCompare(b)))
    .map((id) => {
      const p = primaryTotals.get(id) ?? { count: 0, bytes: 0 };
      const c = copyTotals.get(id) ?? { count: 0, bytes: 0 };
      return {
        id,
        kind: kindOf(id),
        label: backendLabel(id, state.profiles),
        available: bucketFromState(env, id, state) !== null,
        active: id === active,
        primary_count: p.count,
        primary_bytes: p.bytes,
        copy_count: c.count,
        copy_bytes: c.bytes,
      };
    });

  const profiles: MaskedProfile[] = [...state.profiles.values()].map((p) => ({
    id: p.id,
    name: p.name,
    endpoint: p.endpoint,
    bucket: p.bucket,
    prefix: p.prefix,
    region: p.region,
    access_key_id: p.access_key_id,
    has_secret: Boolean(p.secret_access_key),
    force_path_style: p.force_path_style,
    from_env: !dbProfileIds.has(p.id) && p.id === caps.env_s3_id,
  }));

  const jobs = (
    await env.DB.prepare("SELECT * FROM storage_jobs ORDER BY created_at DESC LIMIT 10").all<Record<string, unknown>>()
  ).results;

  return json({
    active_backend: active,
    default_backend: defaultBackendId(env),
    capabilities: caps,
    backends,
    profiles,
    jobs,
  });
}

interface ProfileBody {
  name?: string;
  endpoint?: string;
  bucket?: string;
  prefix?: string;
  region?: string;
  access_key_id?: string;
  secret_access_key?: string;
  force_path_style?: boolean;
  test?: boolean;
}

function parseProfileInput(body: ProfileBody): {
  id: string;
  name: string;
  endpoint: string;
  bucket: string;
  prefix: string;
  region: string;
  access_key_id: string;
  secret_access_key: string;
  force_path_style: boolean;
} {
  let endpoint: string;
  try {
    endpoint = normalizeS3Endpoint(body.endpoint ?? "");
  } catch {
    fail("bad_request", "S3 Endpoint 必须是合法的 http/https 地址");
  }
  const bucket = (body.bucket ?? "").trim();
  let prefix: string;
  try {
    prefix = normalizeS3Prefix(body.prefix ?? "");
  } catch {
    fail("bad_request", "对象前缀（Prefix）为必填项，且必须是合法的相对路径，例如 cloudcove/");
  }
  const access_key_id = (body.access_key_id ?? "").trim();
  const region = (body.region ?? "").trim() || "auto";
  const force_path_style = body.force_path_style !== false;
  if (!bucket) fail("bad_request", "Bucket 名称不能为空");
  if (!access_key_id) fail("bad_request", "Access Key ID 不能为空");
  const name = (body.name ?? "").trim() || bucket;
  const id = s3ProfileId(endpoint, bucket, prefix);
  return {
    id,
    name,
    endpoint,
    bucket,
    prefix,
    region,
    access_key_id,
    secret_access_key: (body.secret_access_key ?? "").trim(),
    force_path_style,
  };
}

export async function handleAdminStorageSaveProfile(env: Env, req: Request): Promise<Response> {
  const body = await readJson<ProfileBody>(req);
  const p = parseProfileInput(body);
  const state = await loadStorageState(env, { force: true });
  const existing = state.profiles.get(p.id);
  const secret = p.secret_access_key || existing?.secret_access_key || "";
  if (!secret) fail("bad_request", "首次创建 S3 配置时必须填写 Secret Access Key");

  if (body.test) {
    try {
      await probeBucket(
        s3BucketFromConfig({
          endpoint: p.endpoint,
          bucket: p.bucket,
          prefix: p.prefix,
          region: p.region,
          access_key_id: p.access_key_id,
          secret_access_key: secret,
          force_path_style: p.force_path_style,
        }),
      );
    } catch (e) {
      fail("bad_request", `S3 连通性测试失败：${e instanceof Error ? e.message : String(e)}`);
    }
  }

  const t = now();
  await env.DB.prepare(
    `INSERT INTO storage_profiles (id, name, endpoint, bucket, prefix, region, access_key_id, secret_access_key, force_path_style, created_at, updated_at)
     VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
     ON CONFLICT(id) DO UPDATE SET
       name = excluded.name,
       endpoint = excluded.endpoint,
       bucket = excluded.bucket,
       prefix = excluded.prefix,
       region = excluded.region,
       access_key_id = excluded.access_key_id,
       secret_access_key = excluded.secret_access_key,
       force_path_style = excluded.force_path_style,
       updated_at = excluded.updated_at`,
  )
    .bind(p.id, p.name, p.endpoint, p.bucket, p.prefix, p.region, p.access_key_id, secret, p.force_path_style ? 1 : 0, t, t)
    .run();

  invalidateStorageCache();
  return json({
    ok: true,
    profile: {
      id: p.id,
      name: p.name,
      endpoint: p.endpoint,
      bucket: p.bucket,
      prefix: p.prefix,
      region: p.region,
      access_key_id: p.access_key_id,
      has_secret: true,
      force_path_style: p.force_path_style,
      from_env: false,
    },
  });
}

export async function handleAdminStorageDeleteProfile(env: Env, id: string): Promise<Response> {
  const state = await loadStorageState(env, { force: true });
  const active = state.activeBackend ?? defaultBackendId(env);
  if (id === active) fail("conflict", "不能删除当前正在使用的存储后端");
  const busy = await env.DB.prepare(
    "SELECT id FROM storage_jobs WHERE status = 'running' AND (source_backend = ? OR target_backend = ?) LIMIT 1",
  )
    .bind(id, id)
    .first();
  if (busy) fail("conflict", "有进行中的迁移或清理任务正在使用该后端");
  await env.DB.prepare("DELETE FROM storage_profiles WHERE id = ?").bind(id).run();
  invalidateStorageCache();
  return json({ ok: true });
}

export async function handleAdminStorageTest(env: Env, req: Request): Promise<Response> {
  const body = await readJson<ProfileBody & { backend_id?: string }>(req);
  const start = Date.now();
  let bucket: R2Bucket;
  if (body.backend_id) {
    try {
      bucket = await bucketForBackend(env, body.backend_id, { force: true });
    } catch (e) {
      fail("bad_request", e instanceof Error ? e.message : String(e));
    }
  } else {
    const p = parseProfileInput(body);
    const state = await loadStorageState(env, { force: true });
    const existing = state.profiles.get(p.id);
    const secret = p.secret_access_key || existing?.secret_access_key || "";
    if (!secret) fail("bad_request", "请填写 Secret Access Key");
    bucket = s3BucketFromConfig({
      endpoint: p.endpoint,
      bucket: p.bucket,
      prefix: p.prefix,
      region: p.region,
      access_key_id: p.access_key_id,
      secret_access_key: secret,
      force_path_style: p.force_path_style,
    });
  }
  try {
    await probeBucket(bucket!);
  } catch (e) {
    fail("bad_request", `连通性测试失败：${e instanceof Error ? e.message : String(e)}`);
  }
  return json({ ok: true, latency_ms: Date.now() - start });
}

export async function handleAdminStorageSwitch(env: Env, req: Request): Promise<Response> {
  const body = await readJson<{ backend_id?: string }>(req);
  const target = (body.backend_id ?? "").trim();
  if (!target) fail("bad_request", "请指定目标后端 backend_id");
  const state = await loadStorageState(env, { force: true });
  if (!bucketFromState(env, target, state)) {
    fail("bad_request", `存储后端 ${target} 当前不可用（请检查 Worker 绑定或 S3 配置）`);
  }
  const t = now();
  await env.DB.prepare(
    `INSERT INTO storage_settings (id, active_backend, updated_at)
     VALUES (1, ?, ?)
     ON CONFLICT(id) DO UPDATE SET active_backend = excluded.active_backend, updated_at = excluded.updated_at`,
  )
    .bind(target, t)
    .run();
  invalidateStorageCache();
  await applyActiveStorage(env, { force: true });
  return json({ ok: true, active_backend: activeBackendId(env) });
}

export async function handleAdminStorageMigrate(env: Env, req: Request): Promise<Response> {
  if (await hasRunningJob(env)) fail("conflict", "已有正在进行的迁移或清理任务");
  const body = await readJson<{ source_backend?: string }>(req);
  const source = (body.source_backend ?? "*").trim() || "*";
  const target = await applyActiveStorage(env, { force: true });
  if (source !== "*" && source === target) fail("bad_request", "源后端不能与当前后端相同");

  const users = await listActiveUserIds(env);
  const jobId = newId("mig");
  const t = now();
  await env.DB.prepare(
    `INSERT INTO storage_jobs (id, kind, source_backend, target_backend, include_unmigrated, status, users_total, users_done, objects_done, bytes_done, skipped, error, created_at, updated_at)
     VALUES (?, 'migrate', ?, ?, 0, ?, ?, 0, 0, 0, 0, '', ?, ?)`,
  )
    .bind(jobId, source, target, users.length ? "running" : "done", users.length, t, t)
    .run();

  if (users.length) {
    await env.DB.batch(
      users.map((u) =>
        env.DB.prepare(
          `INSERT INTO storage_job_users (job_id, user_id, status, objects_done, bytes_done, skipped, error, updated_at)
           VALUES (?, ?, 'running', 0, 0, 0, '', ?)`,
        ).bind(jobId, u, t),
      ),
    );
    await Promise.all(users.map((u) => accountStub(env, u).startMigrateJob(u, jobId, source, target)));
  }

  const job = await env.DB.prepare("SELECT * FROM storage_jobs WHERE id = ?").bind(jobId).first();
  return json({ ok: true, job }, 201);
}

export async function handleAdminStoragePurge(env: Env, req: Request): Promise<Response> {
  if (await hasRunningJob(env)) fail("conflict", "已有正在进行的迁移或清理任务");
  const body = await readJson<{ backend?: string; include_unmigrated?: boolean }>(req);
  const backend = (body.backend ?? "").trim();
  const includeUnmigrated = body.include_unmigrated === true;
  if (!backend) fail("bad_request", "请指定要清理的旧后端 backend");
  const active = await applyActiveStorage(env, { force: true });
  if (backend === active) fail("bad_request", "不能清理当前正在使用的存储后端");

  const users = await listActiveUserIds(env);
  const jobId = newId("prg");
  const t = now();
  await env.DB.prepare(
    `INSERT INTO storage_jobs (id, kind, source_backend, target_backend, include_unmigrated, status, users_total, users_done, objects_done, bytes_done, skipped, error, created_at, updated_at)
     VALUES (?, 'purge_backend', ?, NULL, ?, ?, ?, 0, 0, 0, 0, '', ?, ?)`,
  )
    .bind(jobId, backend, includeUnmigrated ? 1 : 0, users.length ? "running" : "done", users.length, t, t)
    .run();

  if (users.length) {
    await env.DB.batch(
      users.map((u) =>
        env.DB.prepare(
          `INSERT INTO storage_job_users (job_id, user_id, status, objects_done, bytes_done, skipped, error, updated_at)
           VALUES (?, ?, 'running', 0, 0, 0, '', ?)`,
        ).bind(jobId, u, t),
      ),
    );
    await Promise.all(users.map((u) => accountStub(env, u).startPurgeBackendJob(u, jobId, backend, includeUnmigrated)));
  }

  const job = await env.DB.prepare("SELECT * FROM storage_jobs WHERE id = ?").bind(jobId).first();
  return json({ ok: true, job }, 201);
}

export async function handleAdminStorageCancelJob(env: Env, req: Request): Promise<Response> {
  const body = await readJson<{ job_id?: string }>(req);
  const jobId = (body.job_id ?? "").trim();
  if (!jobId) fail("bad_request", "缺少 job_id");
  const t = now();
  await env.DB.prepare(
    "UPDATE storage_jobs SET status = 'cancelled', updated_at = ? WHERE id = ? AND status = 'running'",
  )
    .bind(t, jobId)
    .run();
  const users = (
    await env.DB.prepare("SELECT user_id FROM storage_job_users WHERE job_id = ?").bind(jobId).all<{ user_id: string }>()
  ).results;
  await Promise.all(users.map((u) => accountStub(env, u.user_id).cancelStorageJob(jobId)));
  return json({ ok: true });
}
