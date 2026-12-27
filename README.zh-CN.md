# CloudCove

[English](README.md) | 简体中文

轻量级私有同步网盘，由基于 Cloudflare Workers 的无服务器后端与基于 Rust + CPUI 的跨平台原生桌面客户端组成。

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove/tree/main/server)

## 核心特性

- **无服务器部署**：运行在 Cloudflare Workers + R2（或 DO Blobs 兜底）+ Durable Objects (SQLite) + D1 上，零服务器运维。
- **多端统一访问**：内置零构建 Web 网盘（`/`）、RFC 4918 WebDAV 服务（`/dav`，支持 macOS Finder / Windows / rclone）以及内容寻址增量同步 API 与 WebSocket 实时推送（`/v1/*`）。
- **原生桌面同步客户端**：基于 Rust + CPUI 0.4 开发，支持 **macOS** 与 **Windows**（非 Electron、纯 CPU 渲染），可直接从 [GitHub Releases](https://github.com/hb-0/cloudcove/releases) 下载预编译安装包。
- **去重与防丢同步**：内容寻址去重秒传、>32 MiB 自动按 8 MiB 流式分块、三方合并冲突副本保护（不静默覆盖任何文件），并支持资料库快照与单文件版本历史恢复。

## 目录结构

- [server/](server/README.zh-CN.md)：Cloudflare Workers 服务端（完全自包含，含 `server/shared/` 协议参数与测试向量）
- [client/](client/README.zh-CN.md)：macOS / Windows 跨平台桌面同步客户端（Rust + CPUI）

## 存储模式说明

- **R2 完整版（推荐）**：使用 Cloudflare Workers + R2 + Durable Objects (SQLite) + D1，适合日常与长期使用。
- **DO Blobs 免绑卡版**：使用 Durable Objects SQLite 模拟对象存储；**仅适合个人轻量体验，长期/大流量使用请开启 R2**。

详细部署与构建说明请分别查看 [服务端文档](server/README.zh-CN.md) 与 [客户端文档](client/README.zh-CN.md)。

## 免责声明

本项目为独立开源项目，与 Cloudflare、Seafile 官方无隶属关系。

## 开源协议

本项目采用 MIT 与 Apache-2.0 双许可，你可以任选其一使用：

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)
