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

### 方式一：一键部署（最快上手，自动创建 D1/R2 并执行建表迁移）

[![Deploy to Cloudflare](https://deploy.workers.cloudflare.com/button)](https://deploy.workers.cloudflare.com/?url=https://github.com/hb-0/cloudcove/tree/main/server)

> 点击按钮后，Cloudflare 会将 `server/` 复制到你的 GitHub 账号下创建独立仓库，自动创建 D1 数据库与 R2 存储桶，并自动执行 `server/package.json` 中的 `deploy` 脚本（已包含 D1 迁移建表）。

### 方式二：Fork 后在 Cloudflare 控制台导入 Git 仓库（推荐长期自用，便于 `Sync fork` 一键升级）

1. 在 GitHub 上 **Fork** 本仓库。
2. 打开 Cloudflare 控制台 **Workers & Pages → 创建 → 导入现有 Git 存储库**，选择你 Fork 的仓库。
3. 修改构建配置：
   - **根目录（Root directory）**：填写 **`server`**
   - **部署命令（Deploy command）**：将默认的 `npx wrangler deploy` 改为 **`npm run deploy`**（R2 版）或 **`npm run deploy:do`**（免绑卡 DO Blobs 兜底版）。
     > **为什么要改？** 默认的 `npx wrangler deploy` 只会部署代码并创建空 D1 数据库，**不会执行建表 SQL**；改用 `npm run deploy` 会执行 `wrangler deploy && wrangler d1 migrations apply DB --remote`，首次部署自动建表，后续更新自动迁移。
   - **构建监视路径（Build watch paths，可选）**：填写 `server/**`（避免修改 `client/` 触发服务端重新部署）。
4. 后续需要升级时，只需在自己 Fork 的仓库点一次 GitHub 的 **Sync fork → Update branch**，Cloudflare 就会自动部署并同步表结构。

### 方式三：本地命令行手动部署

Wrangler 4 首次部署时会自动创建所需的 D1 数据库与 R2 存储桶并执行表迁移：

- **R2 完整版（推荐，10 GB 免费存储 + 下载零出站流量费）**：
  ```bash
  cd server
  npm install
  npx wrangler login
  npm run deploy
  ```

- **免绑卡纯免费版（DO Blobs 兜底，5 GB 免费 DO SQLite 存储）**：
  > 注意：该模式仅适合个人轻量体验，长期/大流量使用请开启 R2。

  ```bash
  cd server
  npm install
  npx wrangler login
  npm run deploy:do
  ```

> 提示：中国大陆无法直连 `*.workers.dev`，请在 Cloudflare 控制台 **Workers & Pages › cloudcove › Settings › Domains & Routes** 为该 Worker 绑定自定义域名。

## 单人私有盘与配额控制

- 默认 `SIGNUP = "closed"`（个人私有盘模式）：首次部署后仅允许创建第一个账号，创建完成后自动关闭公开注册；如需开放多用户注册，可在 `wrangler.jsonc` 中改为 `"open"`（或由首个账号调用 `POST /v1/admin/users` 创建）。
- R2 版默认配额 `DEFAULT_QUOTA_BYTES` 为 9 GiB（低于 R2 免费 10 GB 上限，预留删除与 GC 缓冲）；DO Blobs 兜底版为 4 GiB（低于免费 DO SQLite 5 GB 上限）。修改环境变量后重新部署即可对已有账号生效。
