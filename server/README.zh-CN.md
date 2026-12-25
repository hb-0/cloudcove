# CloudCove Server

[English](README.md) | 简体中文

基于 Cloudflare **Workers + R2 + Durable Objects (SQLite) + D1** 的类 Seafile 同步网盘服务端，统一提供：
- **内置 Web 网盘界面**（`/`）
- **RFC 4918 WebDAV 服务**（`/dav` 及 `/dav/<资料库名>/...`，支持 macOS Finder / Windows / rclone）
- **内容寻址增量同步 API 与 WebSocket 实时推送**（`/v1/*`，供 Rust 客户端使用）

## 本地开发与测试

```bash
cd server
npm install
npm run typecheck
npm test               # 在真实 workerd 运行时测试 R2 与 DO Blobs 双模式

# 启动本地开发服务（R2 模式）
npm run migrate:local
npm run dev            # 访问 http://localhost:8787 与 http://localhost:8787/dav

# 或启动无 R2 兜底版（DO Blobs 模式）
npm run migrate:local:do
npm run dev:do
```

## 部署到 Cloudflare

### 一键部署（推荐，自动创建 D1 与 R2 并执行迁移）

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove/tree/main/server)

> 点击按钮后 Cloudflare 会自动将 `server/` 导入你的 GitHub 仓库、创建所需的 D1 数据库与 R2 存储桶并完成部署。也可直接在 Cloudflare 控制台通过 **Workers & Pages → 连接 Git** 导入本仓库（将 **Root directory** 设为 `server`）。

### 手动部署 — 方式一：R2 完整版（10 GB 免费存储 + 下载零出站流量费）

```bash
cd server
npx wrangler login
npx wrangler d1 create cloudcove-db
npx wrangler r2 bucket create cloudcove-objects
# 将 d1 create 返回的 database_id 填入 server/wrangler.jsonc
npm run deploy
```

### 手动部署 — 方式二：免绑卡纯免费版（DO Blobs 兜底，5 GB 免费 DO SQLite 存储）

> 注意：该模式仅适合个人轻量体验，长期/大流量使用请开启 R2。

```bash
cd server
npx wrangler login
npx wrangler d1 create cloudcove-db
# 将 database_id 填入 server/wrangler.do.jsonc
npm run deploy:do
```

> 提示：中国大陆无法直连 `*.workers.dev`，请在 Cloudflare 控制台 **Workers & Pages › cloudcove › Settings › Domains & Routes** 为该 Worker 绑定自定义域名。

## 注册与多用户控制

- 默认 `SIGNUP = "open"` 允许用户注册；第一个注册的账号自动成为管理员（`admin`）。
- 个人或小团队私有部署可在 `wrangler.jsonc` 中将 `SIGNUP` 改为 `"closed"`：仅允许首位管理员注册，后续由管理员调用 `POST /v1/admin/users` 创建用户。
