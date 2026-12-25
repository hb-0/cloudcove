# CloudCove

轻量级私有同步网盘，由基于 Cloudflare Workers 的无服务器后端与基于 Rust + GPUI 的跨平台原生桌面客户端组成。

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove/tree/main/server)

## 目录结构

- [server/](server/README.md)：Cloudflare Workers 服务端（完全自包含，含 `server/shared/` 协议参数与测试向量，提供内置 Web 网盘、RFC 4918 WebDAV、内容寻址增量同步 API 与 WebSocket 实时推送）
- [client/](client/README.md)：macOS / Windows 跨平台桌面同步客户端（Rust + GPUI，支持本地实时监听、三方合并冲突保护、去重秒传与大文件分块）

## 存储模式说明

- **R2 完整版（推荐）**：使用 Cloudflare Workers + R2 + Durable Objects (SQLite) + D1，适合日常与长期使用。
- **DO Blobs 免绑卡版**：使用 Durable Objects SQLite 模拟对象存储；**仅适合个人轻量体验，长期/大流量使用请开启 R2**。

详细部署与构建说明请分别查看 [服务端文档](server/README.md) 与 [客户端文档](client/README.md)。

## 免责声明

本项目为独立开源项目，与 Cloudflare、Seafile 官方无隶属关系。

## 开源协议

本项目采用 MIT 与 Apache-2.0 双许可，你可以任选其一使用：

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)
