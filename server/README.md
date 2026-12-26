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

### Option 1: One-Click Deploy (Fastest — auto-provisions D1 & R2 and runs migrations)

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove/tree/main/server)

> Clicking the button clones `server/` into a new repository under your GitHub account, automatically provisions the D1 database and R2 bucket, and runs the `deploy` script in `server/package.json` (which includes D1 migrations).

### Option 2: Fork + Connect to Git in Cloudflare Dashboard (Recommended for easy `Sync fork` upgrades)

1. **Fork** this repository on GitHub.
2. In the Cloudflare Dashboard, go to **Workers & Pages → Create → Workers → Import a repository** and select your forked repo.
3. Configure the build settings:
   - **Root directory**: `server`
   - **Deploy command**: Change the default `npx wrangler deploy` to **`npm run deploy`** (R2 edition) or **`npm run deploy:do`** (no-card DO Blobs fallback).
     > **Why?** The default `npx wrangler deploy` only deploys Worker code and creates an empty D1 database without creating tables. `npm run deploy` runs `wrangler deploy && wrangler d1 migrations apply DB --remote`, ensuring D1 tables are initialized automatically on first deploy and updated on future upgrades.
   - **Build watch paths** (optional): `server/**` (prevents client-only commits from triggering server redeploys).
4. Whenever upstream releases an update, simply click **Sync fork → Update branch** on GitHub to redeploy automatically.

### Option 3: Local CLI Deploy

Wrangler 4 automatically provisions the required D1 database and R2 bucket on first deploy and applies migrations:

- **R2 Edition (Recommended, 10 GB free storage + zero egress fees)**:
  ```bash
  cd server
  npm install
  npx wrangler login
  npm run deploy
  ```

- **No-Card Free Fallback (DO Blobs, 5 GB free DO SQLite storage)**:
  > Note: This mode is intended for lightweight personal testing only. Please enable R2 for long-term or high-traffic usage.

  ```bash
  cd server
  npm install
  npx wrangler login
  npm run deploy:do
  ```

> Tip: If `*.workers.dev` is unreachable in your region (e.g., Mainland China), bind a custom domain in the Cloudflare Dashboard under **Workers & Pages › cloudcove › Settings › Domains & Routes**.

## Personal Drive & Quota Control

- By default, `SIGNUP = "closed"` (personal drive mode): only the first account can self-register on a fresh deployment, after which public registration closes automatically. To allow open sign-ups, set `SIGNUP = "open"` in `wrangler.jsonc` (or create extra accounts via `POST /v1/admin/users`).
- Default `DEFAULT_QUOTA_BYTES` is 9 GiB for the R2 edition (leaving headroom under R2's 10 GB free tier for deletions/GC) and 4 GiB for the DO Blobs fallback (under the 5 GB free DO SQLite cap). Updating this variable applies automatically on redeploy.
