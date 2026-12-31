# CloudCove

English | [简体中文](README.zh-CN.md)

A lightweight, self-hosted serverless cloud drive and file sync platform powered by **Cloudflare Workers** and a native **Rust + CPUI** cross-platform desktop client.

**One-Click Deploy (R2 Edition, requires R2 subscription):**

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove-server)

**One-Click Deploy (DO Blobs No-Card Edition, no R2 required):**

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove-server-do)

> Tip: After clicking a deploy button, you must first connect and authorize your **GitHub or GitLab account** on the page that opens (clicking Deploy without one shows `Connect a Git account to continue.`). Once connected, a new standalone repository is created under that account with the template content copied in, then D1 and other resources are provisioned and deployed. See the [server deployment guide](server/README.md#deploy-to-cloudflare) for details.

## Highlights

- **Serverless or Self-Hosted**: Deploy to Cloudflare Workers (R2 / external S3-compatible storage / DO Blobs fallback) + Durable Objects (SQLite) + D1, or self-host in one command with our pre-bundled `cloudflare/workerd` Docker image (auto-initializes schema on first boot).
- **Unified Access**: Built-in zero-build Web Drive UI (`/`), RFC 4918 WebDAV (`/dav` for macOS Finder / Windows / rclone), and content-addressed incremental sync API with WebSocket live push (`/v1/*`).
- **Native Desktop Sync Client**: Built with Rust + CPUI 0.4 for **macOS** and **Windows** (no Electron, pure CPU rendering) — download prebuilt binaries from [GitHub Releases](https://github.com/hb-0/cloudcove/releases).
- **Safe & Deduplicated Sync**: Content-addressed deduplication, automatic 8 MiB chunking for files >32 MiB, three-way merge with conflict-copy protection (never silently overwrites local edits), and full snapshot/file version history.
- **Public Share Links & Image Host (R2 / S3 only)**: Create expiring or permanent public links (`/s/:token/:filename`) with one-click URL / Markdown / HTML copy, discrete image scale parameters (`?s=25|50|75|200&q=75|90`, supporting 200% upscale) via Cloudflare `IMAGES` binding + Cache API caching (gracefully falls back to original), and a PicGo-compatible upload API (`POST /v1/images/upload`) with dedicated upload tokens.

## Screenshots

### Web Drive

![CloudCove Web Drive](.github/assets/web-drive.jpg)

### Desktop Sync Client

![CloudCove Desktop Client](.github/assets/client-main.jpg)

### Storage Backends & Migration

![CloudCove Storage Backends & Migration](.github/assets/web-storage.png)

## Repository Structure

- [server/](server/README.md): Self-contained Cloudflare Workers server (including `server/shared/` protocol constants and cross-language test vectors).
- [client/](client/README.md): Cross-platform macOS & Windows desktop sync client built with Rust + CPUI.

## Storage Modes & Self-Hosting

- **R2 Edition (Recommended)**: Uses Cloudflare Workers + R2 + Durable Objects (SQLite) + D1. Ideal for daily and long-term use.
- **External S3-Compatible Edition**: No R2 required — store large blobs in **Backblaze B2 (10 GB free, no card) / Oracle OCI (20 GB) / AWS S3 / MinIO**, while keeping compute and metadata on Cloudflare's free tier.
- **DO Blobs No-Card Fallback**: Emulates object storage inside Durable Objects SQLite for Cloudflare accounts without R2 enabled. **Intended for lightweight personal testing only — enable R2 or external S3 for long-term or high-traffic usage.**
- **Web UI Switching & Manual Migration**: Admins can click the storage badge in the Web UI to add/test S3 profiles and switch immediately between `R2`, `S3`, and `DO Blobs` without redeploying. Switching takes effect immediately (no auto-migration or dual-read); old data stays untouched unless you manually trigger a background migration or old-backend cleanup (to switch back to R2, keep the R2 `OBJECTS` binding enabled at deploy time).
- **Cloud Data Storage & Cleanup**: What D1, Durable Objects, and R2 each store, the impact of deleting a Worker, and how to fully delete D1 and R2 — see [Cloud Data Storage & Cleanup Guide](docs/storage-and-cleanup.md).
- **One-Command Docker Self-Hosting**: Pre-bundled multi-arch image (`linux/amd64`, `linux/arm64`) built on the official `docker.io/cloudflare/workerd` runtime — no build step, automatic schema setup on first boot (also supports S3 hybrid mode via custom config mount):

  ```bash
  mkdir -p data && sudo chown 65532:65532 data
  docker run -d --name cloudcove --restart unless-stopped \
    -p 127.0.0.1:8787:8787 \
    -v $(pwd)/data:/data \
    ghcr.io/hb-0/cloudcove-server:latest
  ```

See the [Server Guide](server/README.md) (including S3 configuration) and [Client Guide](client/README.md) for full deployment and build instructions.

## Disclaimer

This is an independent open-source project and is not affiliated with or endorsed by Cloudflare or Seafile.

## License

Dual-licensed under either of the following, at your option:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)
