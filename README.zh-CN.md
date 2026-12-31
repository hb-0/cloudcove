# CloudCove

[English](README.md) | 简体中文

轻量级私有同步网盘，由基于 Cloudflare Workers 的无服务器后端与基于 Rust + CPUI 的跨平台原生桌面客户端组成。

**一键部署（R2 完整版，需先开通 R2 订阅）：**

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove-server)

**一键部署（DO Blobs 免绑卡版，无需开通 R2）：**

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove-server-do)

> 提示：点击部署按钮后，打开的页面需要先连接你的 **GitHub 或 GitLab 账号**并完成授权（否则点“部署”会提示 `Connect a Git account to continue.`）；连接后会在该账号下新建独立仓库并复制模板内容，再自动创建 D1 等资源并执行部署。详见 [server 部署说明](server/README.zh-CN.md#部署到-cloudflare)。

## 核心特性

- **无服务器与自托管双部署**：可部署在 Cloudflare Workers（R2 / 外部 S3 兼容存储 / DO Blobs 兜底）+ Durable Objects (SQLite) + D1，也可使用基于官方 `cloudflare/workerd` 预打包的 Docker 镜像一条命令自托管（启动自动建表）。
- **多端统一访问**：内置零构建 Web 网盘（`/`）、RFC 4918 WebDAV 服务（`/dav`，支持 macOS Finder / Windows / rclone）以及内容寻址增量同步 API 与 WebSocket 实时推送（`/v1/*`）。
- **原生桌面同步客户端**：基于 Rust + CPUI 0.4 开发，支持 **macOS** 与 **Windows**（非 Electron、纯 CPU 渲染），可直接从 [GitHub Releases](https://github.com/hb-0/cloudcove/releases) 下载预编译安装包。
- **去重与防丢同步**：内容寻址去重秒传、>32 MiB 自动按 8 MiB 流式分块、三方合并冲突副本保护（不静默覆盖任何文件），并支持资料库快照与单文件版本历史恢复。
- **外链分享与极简图床（仅 R2 / 外部 S3）**：支持生成限时或永久公开外链（`/s/:token/:filename`），一键复制直链 / Markdown / HTML，支持离散图片缩放参数（`?s=25|50|75|200&q=75|90`，支持 200% 放大，通过 Cloudflare `IMAGES` 按需转换并缓存，未绑定或超额自动降级原图），并提供兼容 PicGo 的上传接口（`POST /v1/images/upload`）与专用上传令牌。

## 界面预览

### Web 网盘

![CloudCove Web 网盘](.github/assets/web-drive.jpg)

### 桌面同步客户端

![CloudCove 桌面同步客户端](.github/assets/client-main.jpg)

### 存储后端与迁移管理

![CloudCove 存储后端与迁移管理](.github/assets/web-storage.png)

## 目录结构

- [server/](server/README.zh-CN.md)：Cloudflare Workers 服务端（完全自包含，含 `server/shared/` 协议参数与测试向量）
- [client/](client/README.zh-CN.md)：macOS / Windows 跨平台桌面同步客户端（Rust + CPUI）

## 存储模式与自托管

- **R2 完整版（推荐）**：使用 Cloudflare Workers + R2 + Durable Objects (SQLite) + D1，适合日常与长期使用。
- **外部 S3 兼容存储版**：无需开通 R2，可将大文件存入 **Backblaze B2（免绑卡 10 GB）/ Oracle OCI（20 GB）/ AWS S3 / MinIO** 等任意 S3 兼容存储，计算与元数据仍运行在 Cloudflare 免费层。
- **DO Blobs 免绑卡版**：使用 Durable Objects SQLite 模拟对象存储；**仅适合个人轻量体验，长期/大流量使用请开启 R2 或外部 S3 存储**。
- **Web 页面动态切换与手动迁移**：管理员登录后点击顶栏存储徽章，即可添加/测试 S3 配置并在 `R2`、`S3`、`DO Blobs` 之间即时切换，无需重新部署。切换后立即读写新后端（不自动迁移或双读）；旧后端数据会原样保留，除非手动触发后台迁移或清理旧后端数据（如需切回 R2，部署时需保留 R2 `OBJECTS` 绑定）。
- **云端数据存储与清理**：D1、Durable Objects、R2 各自存放什么，删除 Worker 会对 DO / D1 / R2 产生什么影响，以及如何彻底删除 D1 与 R2，详见 [云端数据存储与清理说明](docs/storage-and-cleanup.zh-CN.md)。
- **Docker 一条命令自托管**：基于官方 `docker.io/cloudflare/workerd` 预打包双架构镜像（`linux/amd64`、`linux/arm64`），免构建、启动自动建表（也支持挂配置切换到 S3 混合模式）：

  ```bash
  mkdir -p data && sudo chown 65532:65532 data
  docker run -d --name cloudcove --restart unless-stopped \
    -p 127.0.0.1:8787:8787 \
    -v $(pwd)/data:/data \
    ghcr.io/hb-0/cloudcove-server:latest
  ```

详细部署、S3 参数配置与构建说明请分别查看 [服务端文档](server/README.zh-CN.md) 与 [客户端文档](client/README.zh-CN.md)。

## 免责声明

本项目为独立开源项目，与 Cloudflare、Seafile 官方无隶属关系。

## 开源协议

本项目采用 MIT 与 Apache-2.0 双许可，你可以任选其一使用：

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)
