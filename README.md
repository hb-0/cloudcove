# CloudCove

English | [简体中文](README.zh-CN.md)

A lightweight, self-hosted serverless cloud drive and file sync platform powered by **Cloudflare Workers** and a native **Rust + CPUI** cross-platform desktop client.

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove/tree/main/server)

## Highlights

- **Serverless Backend**: Runs on Cloudflare Workers + R2 (or Durable Objects fallback) + Durable Objects (SQLite) + D1 — zero servers to maintain.
- **Unified Access**: Built-in zero-build Web Drive UI (`/`), RFC 4918 WebDAV (`/dav` for macOS Finder / Windows / rclone), and content-addressed incremental sync API with WebSocket live push (`/v1/*`).
- **Native Desktop Sync Client**: Built with Rust + CPUI 0.4 for **macOS** and **Windows** (no Electron, pure CPU rendering) — download prebuilt binaries from [GitHub Releases](https://github.com/hb-0/cloudcove/releases).
- **Safe & Deduplicated Sync**: Content-addressed deduplication, automatic 8 MiB chunking for files >32 MiB, three-way merge with conflict-copy protection (never silently overwrites local edits), and full snapshot/file version history.

## Repository Structure

- [server/](server/README.md): Self-contained Cloudflare Workers server (including `server/shared/` protocol constants and cross-language test vectors).
- [client/](client/README.md): Cross-platform macOS & Windows desktop sync client built with Rust + CPUI.

## Storage Modes

- **R2 Edition (Recommended)**: Uses Cloudflare Workers + R2 + Durable Objects (SQLite) + D1. Ideal for daily and long-term use.
- **DO Blobs No-Card Fallback**: Emulates object storage inside Durable Objects SQLite for Cloudflare accounts without R2 enabled. **Intended for lightweight personal testing only — enable R2 for long-term or high-traffic usage.**

See the [Server Guide](server/README.md) and [Client Guide](client/README.md) for deployment and build instructions.

## Disclaimer

This is an independent open-source project and is not affiliated with or endorsed by Cloudflare or Seafile.

## License

Dual-licensed under either of the following, at your option:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)
