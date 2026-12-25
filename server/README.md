# CloudCove Server

English | [简体中文](README.zh-CN.md)

A Seafile-inspired serverless sync cloud drive backend built on **Cloudflare Workers + R2 + Durable Objects (SQLite) + D1**, providing:

- **Built-in Web Drive UI** (`/`)
- **RFC 4918 WebDAV Server** (`/dav` and `/dav/<library>/...`, compatible with macOS Finder, Windows, and rclone)
- **Content-Addressed Incremental Sync API & WebSocket Live Push** (`/v1/*`, powering the Rust desktop client)

## Local Development & Testing

```bash
cd server
npm install
npm run typecheck
npm test               # Runs integration tests in workerd for both R2 and DO Blobs modes

# Start local dev server (R2 mode)
npm run migrate:local
npm run dev            # Open http://localhost:8787 and http://localhost:8787/dav

# Or start the no-R2 fallback (DO Blobs mode)
npm run migrate:local:do
npm run dev:do
```

## Deploy to Cloudflare

### One-Click Deploy (Recommended — auto-provisions D1 & R2 and runs migrations)

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove/tree/main/server)

> Clicking the button automatically clones `server/` to your GitHub account, provisions the required D1 database and R2 bucket, applies migrations, and deploys the Worker. You can also connect this repository manually in the Cloudflare Dashboard via **Workers & Pages → Connect to Git** (set **Root directory** to `server`).

### Manual Deploy — Option 1: R2 Edition (Recommended, 10 GB free storage + zero egress fees)

```bash
cd server
npx wrangler login
npx wrangler d1 create cloudcove-db
npx wrangler r2 bucket create cloudcove-objects
# Put the returned database_id into server/wrangler.jsonc
npm run deploy
```

### Manual Deploy — Option 2: No-Card Free Fallback (DO Blobs, 5 GB free DO SQLite storage)

> Note: This mode is intended for lightweight personal testing only. Please enable R2 for long-term or high-traffic usage.

```bash
cd server
npx wrangler login
npx wrangler d1 create cloudcove-db
# Put the returned database_id into server/wrangler.do.jsonc
npm run deploy:do
```

> Tip: If `*.workers.dev` is unreachable in your region (e.g., Mainland China), bind a custom domain in the Cloudflare Dashboard under **Workers & Pages › cloudcove › Settings › Domains & Routes**.

## Registration & Multi-User Control

- By default, `SIGNUP = "open"` allows user registration; the first registered account automatically becomes the administrator (`admin`).
- For private personal or small-team deployments, set `SIGNUP = "closed"` in `wrangler.jsonc`: only the initial bootstrap admin can self-register, and subsequent users are created by the admin via `POST /v1/admin/users`.
