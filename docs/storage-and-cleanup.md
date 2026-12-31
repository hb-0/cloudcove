# CloudCove Cloud Data Storage & Cleanup Guide

English | [简体中文](storage-and-cleanup.zh-CN.md)

This document explains what CloudCove stores in **D1**, **Durable Objects (DO)**, **R2** (and optional external S3-compatible storage) after deployment to Cloudflare, what happens when you delete a Worker, and how to fully delete D1 and R2.

## 1. Overview

| Location | What it stores | Deleted with the Worker? |
| --- | --- | --- |
| **D1** | Global metadata: accounts, login sessions, library list, audit log, storage backend config, share links, API tokens | No — separate resource, delete manually |
| **Durable Objects** | Object index, commit history, file versions, WebDAV locks, rate-limit state; also file contents in the DO Blobs no-card edition | **Yes** — permanently deleted along with the Worker script |
| **R2** | File contents (SHA-256 content-addressed objects; default backend for the R2 edition) | No — separate resource, empty and delete manually |
| **External S3** (optional) | File contents after switching to an S3 backend | No — delete at your storage provider |
| **GitHub repository** | Code repo cloned into your account by one-click deploy | No — delete on GitHub |

> If you have switched storage backends in the Web UI, file contents may live in R2, DO Blobs, or external S3. Check the active backend (the `storage_settings` table in D1) before deleting anything.

## 2. What D1 Stores

The D1 database (default name `cloudcove-db`) stores only global metadata and configuration, never file contents. See [server/migrations](../server/migrations/) for the schema:

- **users**: Account records — username, display name, password hash (never plaintext), role (`admin`/`user`), quota, creation time, soft-delete marker.
- **sessions**: Login sessions and signed-in devices; stores only the SHA-256 hash of session tokens, device name, expiry and revocation state.
- **libraries**: Library list with name, latest commit `head`, commit sequence, file count and total bytes.
- **audit**: Audit log — user, event type, details, IP hash, timestamp.
- **storage_profiles**: External S3-compatible storage profiles — endpoint, bucket, region, access key, secret key, key prefix. **Secret keys are stored in plaintext; do not leak database exports.**
- **storage_settings**: The active storage backend (`r2`, `s3:<id>`, or `do`).
- **storage_jobs / storage_job_users**: Progress records for manual backend migration or cleanup jobs.
- **share_links**: Public share link records — shared path, expiry, revocation state.
- **api_tokens**: Image-host / API upload tokens; only token hashes, names, library and permission prefix are stored.

Deleting D1 loses all accounts and login state, so you will need to register again; any configured external S3 credentials are lost as well.

## 3. What Durable Objects Store

Each Durable Object is its own SQLite-backed store (see source code):

- **Account DO** (one per user): the `objects` table holds the content-addressed object index and metadata (`sha`, kind, size, state, storage backend) and inlines small object payloads (trees, commits, chunks); `blob_copies` tracks per-backend copies; `meta`, `jobs`, and `gc_*` hold internal state and garbage-collection jobs.
- **Library DO** (one per library): the `log` table holds the commit log (commit id, parent, time, device, message, file count, bytes); `file_versions` holds per-path version history indexes; `dav_locks` holds WebDAV locks; `meta` holds internal state such as library ownership.
- **Limiter DO**: per-IP token bucket for login/register/WebDAV auth rate limiting; clears itself after 2 minutes of inactivity.
- **Blobs DO** (DO Blobs no-card edition only): the `blobs` and `pieces` tables store **actual file contents**, sliced into 1 MiB pieces; default quota is 4 GiB.

## 4. What R2 Stores

The R2 bucket (default name `cloudcove-objects`) stores **file contents themselves**: SHA-256 content-addressed objects (identical content is stored once) plus chunk objects above the inline threshold. The R2 edition uses it as the default backend; public share links and image direct links also read from here (or external S3 / DO Blobs).

The R2 bucket contains no accounts, passwords, indexes, or commit history — those live in D1 and DO.

## 5. What Happens When You Delete the Worker

When you delete the Worker in the Cloudflare dashboard (or run `wrangler delete`):

- **Deleted**: the Worker script, bindings, cron triggers, and its **Durable Object classes and namespaces** — object indexes, commit history, file versions, WebDAV locks and rate-limit state in DO are **permanently cleared**. If you use the DO Blobs no-card edition, **file contents live in DO too and are lost as well**.
- **Not deleted**: the D1 database, the R2 bucket, objects in external S3, and the cloned GitHub repository.
- **Workers Builds project** is normally removed with the Worker; delete any leftover manually in the dashboard.
- If a custom domain was bound, check its DNS records after deletion and clean up if needed.

> If you delete only the Worker but keep D1 and R2, redeploying with the same binding names lets accounts keep working — but DO data such as library commit history and version indexes cannot be recovered.

## 6. How to Fully Delete D1 and R2

Recommended order: confirm data to keep → delete Worker → delete D1 → empty and delete R2 bucket → clean external S3 → delete the cloned GitHub repository.

### Delete D1

Dashboard:

1. Open the Cloudflare dashboard → **Storage & Databases → D1 SQL database**.
2. Select the database (default `cloudcove-db`).
3. Go to **Settings**, click **Delete** and confirm.

CLI:

```bash
npx wrangler d1 delete cloudcove-db
```

> Deletion is irreversible. `wrangler d1 delete` removes the whole database.

### Delete the R2 Bucket

The bucket must be empty first:

1. Open the Cloudflare dashboard → **R2 Object Storage**.
2. Open the bucket (default `cloudcove-objects`).
3. Select and delete all objects inside (use bulk delete in the dashboard, or empty it via CLI first).
4. Go back to the bucket's **Settings**, click **Delete bucket** and confirm.

CLI:

```bash
# Only succeeds when the bucket is empty
npx wrangler r2 bucket delete cloudcove-objects
```

### Other Cleanup

- **External S3**: delete objects under the `cloudcove/` prefix (or your configured prefix) and the bucket at your storage provider.
- **GitHub repository**: open the repo created by one-click deploy (e.g. `your-account/cloudcove-server` or `your-account/cloudcove-server-do`) → **Settings → Danger Zone → Delete this repository**.
- **Cloudflare API Token / GitHub PAT**: revoke them when no longer needed.
