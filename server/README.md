# CloudCove Server

English | [简体中文](README.zh-CN.md)

A Seafile-inspired serverless sync cloud drive backend built on **Cloudflare Workers + R2 (or external S3-compatible storage / DO Blobs fallback) + Durable Objects (SQLite) + D1**, providing:

- **Built-in Web Drive UI** (`/`)
- **RFC 4918 WebDAV Server** (`/dav` and `/dav/<library>/...`, compatible with macOS Finder, Windows, and rclone)
- **Content-Addressed Incremental Sync API & WebSocket Live Push** (`/v1/*`, powering the Rust desktop client)
- **Public Share Links & Image Host API** (`/s/:token`, `/v1/shares`, `/v1/image-tokens`, `/v1/images/upload`; R2 / S3 modes only)

## Local Development & Testing

```bash
cd server
npm install
npm run typecheck
npm test               # Runs integration tests in workerd for R2, DO Blobs, and S3 modes

# Start local dev server (R2 mode)
npm run migrate:local
npm run dev            # Open http://localhost:8787 and http://localhost:8787/dav

# Or start the external S3-compatible mode (configure S3_* vars in .dev.vars)
npm run migrate:local:s3
npm run dev:s3

# Or start the no-R2 fallback (DO Blobs mode)
npm run migrate:local:do
npm run dev:do
```

## Deploy to Cloudflare

### Option 1: One-Click Deploy (Fastest — auto-provisions D1 and runs migrations)

**R2 Edition (requires R2 subscription):**

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove-server)

**DO Blobs No-Card Edition (no R2 required, intended for lightweight use):**

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove-server-do)

> **Clicking the button does not mean you can deploy right away**: on the page that opens, you must first connect and authorize your **GitHub or GitLab account** (clicking Deploy without one shows `Connect a Git account to continue.`). Once connected, the flow creates a new standalone repository under that account, copies the template repository content (R2 Edition: [hb-0/cloudcove-server](https://github.com/hb-0/cloudcove-server), No-Card Edition: [hb-0/cloudcove-server-do](https://github.com/hb-0/cloudcove-server-do), both auto-synced from `server/` in this repository) into it, automatically provisions the D1 database (and the R2 bucket for the R2 Edition), and runs the `deploy` script in the repository root `package.json` (which includes D1 migrations).
>
> Note: The R2 Edition requires R2 to be enabled on your Cloudflare account first (a subscription is required even for the free tier), otherwise bucket creation will fail; use the DO Blobs No-Card Edition if you don't want to add a payment method.

### Option 2: Fork + Connect to Git in Cloudflare Dashboard (Recommended for easy `Sync fork` upgrades)

1. **Fork** this repository on GitHub.
2. In the Cloudflare Dashboard, go to **Workers & Pages → Create → Workers → Import a repository** and select your forked repo.
3. Configure the build settings:
   - **Root directory**: `server`
   - **Deploy command**: Change the default `npx wrangler deploy` to **`npm run deploy`** (R2 edition), **`npm run deploy:s3`** (external S3-compatible edition — configure `S3_*` secrets first), or **`npm run deploy:do`** (no-card DO Blobs fallback).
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

- **External S3-Compatible Storage Edition (no R2 required — Backblaze B2 / Oracle OCI / AWS S3 / MinIO, etc.)**:
  > Ideal when you don't want to enable R2 and prefer another free or self-hosted S3-compatible bucket. Compute, D1, and Durable Objects still run on Cloudflare's free tier.

  ```bash
  cd server
  npm install
  npx wrangler login

  # Required secrets (Backblaze B2 example)
  npx wrangler secret put S3_ENDPOINT -c wrangler.s3.jsonc          # e.g. https://s3.us-west-004.backblazeb2.com
  npx wrangler secret put S3_BUCKET -c wrangler.s3.jsonc            # bucket name
  npx wrangler secret put S3_ACCESS_KEY_ID -c wrangler.s3.jsonc     # Key ID / Access Key
  npx wrangler secret put S3_SECRET_ACCESS_KEY -c wrangler.s3.jsonc # Application Key / Secret Key

  # Optional (set S3_REGION for providers like B2 / Oracle / MinIO)
  npx wrangler secret put S3_REGION -c wrangler.s3.jsonc            # defaults to auto; e.g. us-west-004 or ap-tokyo-1
  # S3_PREFIX is required and defaults to cloudcove/ in wrangler.s3.jsonc vars (all objects live under <prefix>u/<user_id>/o/<sha>)
  # S3_FORCE_PATH_STYLE defaults to true (path-style); set to false for virtual-hosted-style endpoints

  npm run deploy:s3
  ```

  | Provider | `S3_ENDPOINT` example | `S3_REGION` example | `S3_FORCE_PATH_STYLE` |
  | --- | --- | --- | --- |
  | Backblaze B2 (10 GB free, no card) | `https://s3.<region>.backblazeb2.com` | bucket region (e.g. `us-west-004`) | `true` (default) |
  | Oracle Cloud (20 GB Always Free) | `https://<namespace>.compat.objectstorage.<region>.oraclecloud.com` | bucket region (e.g. `ap-tokyo-1`) | `true` (default) |
  | Cloudflare R2 (S3 API) | `https://<account_id>.r2.cloudflarestorage.com` | `auto` (default) | `true` (default) |
  | Self-hosted MinIO | `https://minio.example.com` | `us-east-1` | `true` (default) |

- **No-Card Free Fallback (DO Blobs, 5 GB free DO SQLite storage)**:
  > Note: This mode is intended for lightweight personal testing only. Please enable R2 or an external S3-compatible store for long-term or high-traffic usage.

  ```bash
  cd server
  npm install
  npx wrangler login
  npm run deploy:do
  ```

> Tip: If `*.workers.dev` is unreachable in your region (e.g., Mainland China), bind a custom domain in the Cloudflare Dashboard under **Workers & Pages › cloudcove › Settings › Domains & Routes**.

## Self-Hosting with `cloudflare/workerd` in Docker (One Command)

We ship a pre-bundled multi-arch image (`linux/amd64` and `linux/arm64`) built on top of Cloudflare's official open-source **`docker.io/cloudflare/workerd:latest`** image, with **automatic schema initialization on first boot** — no Node.js install, no bundling step, no hand-written config, and no manual SQL migrations.

### One-Command Start (All-Local Storage)

```bash
mkdir -p data && sudo chown 65532:65532 data
docker run -d --name cloudcove --restart unless-stopped \
  -p 127.0.0.1:8787:8787 \
  -v $(pwd)/data:/data \
  ghcr.io/hb-0/cloudcove-server:latest
```

> Note: `docker.io/cloudflare/workerd` runs as `nonroot` (UID/GID `65532`), so grant ownership of `./data` to `65532:65532` before starting. The image listens on port `8787` and includes `--experimental` (required for D1 bindings) and `--data-dir=/data`. Open `http://127.0.0.1:8787` to create the first admin account.

### S3 Hybrid Mode (Recommended for Small-Disk VPS)

`workerd` reads env vars from `"vars"` in `wrangler.jsonc` (or via `--env-file`). To store large blobs in Backblaze B2, Oracle OCI, R2, or MinIO, copy [wrangler.workerd.jsonc](wrangler.workerd.jsonc), remove `r2_buckets`, add `S3_ENDPOINT`, `S3_BUCKET`, `S3_PREFIX` (required, defaults to `cloudcove/`), `S3_ACCESS_KEY_ID`, `S3_SECRET_ACCESS_KEY` (plus optional `S3_REGION` / `S3_FORCE_PATH_STYLE`) under `vars`, and mount it:

```bash
docker run -d --name cloudcove --restart unless-stopped \
  -p 127.0.0.1:8787:8787 \
  -v $(pwd)/data:/data \
  -v $(pwd)/wrangler.jsonc:/app/wrangler.jsonc:ro \
  ghcr.io/hb-0/cloudcove-server:latest
```

### Self-Hosting Notes

- **Image Publishing & Local Build**: Tagging `v*` (or running [server-image.yml](../.github/workflows/server-image.yml) manually) publishes images to GHCR. To build from modified source locally, run `docker build -t cloudcove-server .` inside `server/`.
- **HTTPS & Reverse Proxy**: Bind only to `127.0.0.1:8787` and place Caddy or Nginx in front for TLS. Ensure WebSocket upgrade headers are forwarded (for `/v1/*` live push) and raise the max request body size (e.g., `client_max_body_size 64m;` in Nginx).
- **Scheduled Maintenance (Cron)**: Self-hosted modes do not automatically execute `triggers.crons` (hourly cleanup for deleted libraries & GC safety net). Run garbage collection via the UI or `POST /v1/me/gc` as needed.
- **Backups**: Back up the host `./data` directory regularly (all data in all-local mode; SQLite metadata and indexes in S3 hybrid mode).
- **Scope**: Single-node self-hosting is best suited for personal deployments. Wait for Cloudflare's experimental `workerd` multi-machine clustering to mature before running multi-node production clusters.

## Personal Drive & Quota Control

- By default, `SIGNUP = "closed"` (personal drive mode): only the first account can self-register on a fresh deployment, after which public registration closes automatically. To allow open sign-ups, set `SIGNUP = "open"` in the corresponding `wrangler*.jsonc` (or create extra accounts via `POST /v1/admin/users`).
- Default `DEFAULT_QUOTA_BYTES` is 9 GiB for both the R2 and S3 editions (leaving headroom under a 10 GB free tier for deletions/GC; adjust upward for larger buckets like Oracle's 20 GB Always Free tier) and 4 GiB for the DO Blobs fallback (under the 5 GB free DO SQLite cap). Updating this variable applies automatically on redeploy.

## Public Share Links & Image Host (R2 / S3 Only)

Enabled automatically on **R2** and **external S3** backends, and disabled on the **DO Blobs** fallback (creating links/tokens, uploading images, and serving `/s/*` return `403` in DO Blobs mode; existing links/tokens can still be listed and revoked).

- **Share Links (`/s/:token` & `/s/:token/:filename`)**:
  - Create links from any file row (**Share**) or manage them in the topbar **Shares** modal.
  - Supports **1 hour / 1 day / 7 days / 30 days / Permanent** expiration, instant revocation, and `?download=1` attachment downloads.
  - Images render inline with one-click **URL / Markdown / HTML** copy. Revoked/deleted links return `404`; expired links return `410`.
- **Discrete Image Variants & Caching**:
  - Raster images (`jpg`/`jpeg`/`png`/`webp`/`avif`/`bmp`) accept a strict discrete whitelist to prevent cache/quota abuse:
    - Scale (`s`): `25`, `50`, `75`, `200` (percentage of original width; `200` allows upscaling via `fit: "contain"`, capped at `8192px`)
    - Quality (`q`): `75`, `90` (defaults to `75` when only `s` is passed)
    - Omitting `s` and `q` returns the original image directly (no Cache API or `IMAGES` quota used).
    - Values outside the whitelist return `400`; `gif` and `svg` always pass through the original file (`X-Image-Variant: original`).
  - Both `wrangler.jsonc` (R2) and `wrangler.s3.jsonc` (S3) enable the Images binding by default:
    ```jsonc
    "images": { "binding": "IMAGES" }
    ```
  - Generated variants are cached via Cloudflare **Cache API** (`caches.default`) keyed by `sha + s_q`. If `IMAGES` is unbound (e.g., self-hosted `workerd`), Cache API fails, or the Images free quota is hit (`9422`), requests **automatically fall back to the original image** (`X-Image-Variant: original-fallback`).
  - > Note: R2 egress is free and unlimited, while proxied `/s/*` requests still count toward Workers' daily request limit (100,000 req/day on Free) and `caches.default` requires a custom domain on Cloudflare (it is a no-op on `*.workers.dev`).
- **Image Host Upload API & PicGo Setup**:
  - Open **Shares → Image Host & API** in the Web UI to upload images directly (file picker or `Ctrl/Cmd+V` paste) and create dedicated long-lived upload tokens (`cc_img_...`, bound to a target library and optional folder prefix; raw token is shown once and stored only as a SHA-256 hash).
  - Endpoint: `POST /v1/images/upload` (accepts `multipart/form-data` with field `file`/`image`, or raw binary body with `filename` query / `X-Filename` header). Returns `{ ok, url, markdown, html, variants, share, data: { url } }`.
  - **PicGo custom Web uploader** example:
    ```json
    {
      "url": "https://<your-domain>/v1/images/upload",
      "paramName": "file",
      "jsonPath": "url",
      "customHeader": "{\"Authorization\":\"Bearer <YOUR_CC_IMG_TOKEN>\"}"
    }
    ```
