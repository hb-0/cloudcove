-- Dynamic object storage backend configuration, S3 profiles, and manual
-- migration / cleanup job tracking.

CREATE TABLE IF NOT EXISTS storage_profiles (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL DEFAULT '',
  endpoint TEXT NOT NULL,
  bucket TEXT NOT NULL,
  region TEXT NOT NULL DEFAULT 'auto',
  access_key_id TEXT NOT NULL,
  secret_access_key TEXT NOT NULL,
  force_path_style INTEGER NOT NULL DEFAULT 1,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS storage_settings (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  active_backend TEXT NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS storage_jobs (
  id TEXT PRIMARY KEY,
  kind TEXT NOT NULL,                         -- 'migrate' | 'purge_backend'
  source_backend TEXT NOT NULL,               -- backend id or '*' (all non-active)
  target_backend TEXT,                        -- active backend id for migrate
  include_unmigrated INTEGER NOT NULL DEFAULT 0,
  status TEXT NOT NULL,                       -- 'running' | 'done' | 'failed' | 'cancelled'
  users_total INTEGER NOT NULL DEFAULT 0,
  users_done INTEGER NOT NULL DEFAULT 0,
  objects_done INTEGER NOT NULL DEFAULT 0,
  bytes_done INTEGER NOT NULL DEFAULT 0,
  skipped INTEGER NOT NULL DEFAULT 0,
  error TEXT NOT NULL DEFAULT '',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS storage_job_users (
  job_id TEXT NOT NULL,
  user_id TEXT NOT NULL,
  status TEXT NOT NULL,                       -- 'running' | 'done' | 'failed' | 'cancelled'
  objects_done INTEGER NOT NULL DEFAULT 0,
  bytes_done INTEGER NOT NULL DEFAULT 0,
  skipped INTEGER NOT NULL DEFAULT 0,
  error TEXT NOT NULL DEFAULT '',
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (job_id, user_id)
);
