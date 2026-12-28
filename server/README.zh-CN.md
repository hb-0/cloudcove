# CloudCove Server

[English](README.md) | 简体中文

基于 Cloudflare **Workers + R2（或外部 S3 兼容存储 / DO Blobs 兜底）+ Durable Objects (SQLite) + D1** 的类 Seafile 同步网盘服务端，统一提供：
- **内置 Web 网盘界面**（`/`）
- **RFC 4918 WebDAV 服务**（`/dav` 及 `/dav/<资料库名>/...`，支持 macOS Finder / Windows / rclone）
- **内容寻址增量同步 API 与 WebSocket 实时推送**（`/v1/*`，供 Rust 客户端使用）

## 本地开发与测试

```bash
cd server
npm install
npm run typecheck
npm test               # 在真实 workerd 运行时测试 R2、DO Blobs 与 S3 三种模式

# 启动本地开发服务（R2 模式）
npm run migrate:local
npm run dev            # 访问 http://localhost:8787 与 http://localhost:8787/dav

# 或启动外部 S3 兼容存储版（需在 .dev.vars 中配置 S3_* 变量）
npm run migrate:local:s3
npm run dev:s3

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
   - **部署命令（Deploy command）**：将默认的 `npx wrangler deploy` 改为 **`npm run deploy`**（R2 版）、**`npm run deploy:s3`**（外部 S3 兼容存储版，需先在控制台配置 `S3_*` Secret）或 **`npm run deploy:do`**（免绑卡 DO Blobs 兜底版）。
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

- **外部 S3 兼容存储版（无需开通 R2，可接 Backblaze B2 / Oracle OCI / AWS S3 / MinIO 等）**：
  > 适合未绑卡开通 R2、希望复用其他免费或自建 S3 兼容对象存储的场景；计算、D1 与 Durable Objects 仍运行在 Cloudflare 免费层。

  ```bash
  cd server
  npm install
  npx wrangler login

  # 配置 4 个必填 Secret（以 Backblaze B2 为例）
  npx wrangler secret put S3_ENDPOINT -c wrangler.s3.jsonc          # 如 https://s3.us-west-004.backblazeb2.com
  npx wrangler secret put S3_BUCKET -c wrangler.s3.jsonc            # 存储桶名称
  npx wrangler secret put S3_ACCESS_KEY_ID -c wrangler.s3.jsonc     # Key ID / Access Key
  npx wrangler secret put S3_SECRET_ACCESS_KEY -c wrangler.s3.jsonc # Application Key / Secret Key

  # 可选（通常 B2 / Oracle / MinIO 需按实际区域设置 S3_REGION）
  npx wrangler secret put S3_REGION -c wrangler.s3.jsonc            # 默认 auto；B2 如 us-west-004，Oracle 如 ap-tokyo-1
  # S3_PREFIX 为必填项，在 wrangler.s3.jsonc 的 vars 中默认设为 cloudcove/（对象将保存在 <prefix>u/<user_id>/o/<sha>）
  # S3_FORCE_PATH_STYLE 默认 true（path-style）；若服务商仅支持 virtual-hosted-style，请设为 false

  npm run deploy:s3
  ```

  | 服务商 | `S3_ENDPOINT` 示例 | `S3_REGION` 示例 | `S3_FORCE_PATH_STYLE` |
  | --- | --- | --- | --- |
  | Backblaze B2（免绑卡 10 GB） | `https://s3.<region>.backblazeb2.com` | 对应区域（如 `us-west-004`） | `true`（默认） |
  | Oracle Cloud（20 GB Always Free） | `https://<namespace>.compat.objectstorage.<region>.oraclecloud.com` | 对应区域（如 `ap-tokyo-1`） | `true`（默认） |
  | Cloudflare R2（S3 接口） | `https://<account_id>.r2.cloudflarestorage.com` | `auto`（默认） | `true`（默认） |
  | 自建 MinIO | `https://minio.example.com` | `us-east-1` | `true`（默认） |

- **免绑卡纯免费版（DO Blobs 兜底，5 GB 免费 DO SQLite 存储）**：
  > 注意：该模式仅适合个人轻量体验，长期/大流量使用请开启 R2 或外部 S3 存储。

  ```bash
  cd server
  npm install
  npx wrangler login
  npm run deploy:do
  ```

> 提示：中国大陆无法直连 `*.workers.dev`，请在 Cloudflare 控制台 **Workers & Pages › cloudcove › Settings › Domains & Routes** 为该 Worker 绑定自定义域名。

## 使用 `cloudflare/workerd` 容器自托管（VPS / Docker，一条命令）

我们已经基于 Cloudflare 官方开源镜像 **`docker.io/cloudflare/workerd:latest`** 预打包了服务端镜像（`linux/amd64` 与 `linux/arm64` 双架构），并内置了首次启动**自动建表**逻辑——**无需安装 Node、无需打包源码、无需手写配置、也无需手动跑 SQL 迁移**。

### 一条命令启动（全本地存储模式）

```bash
mkdir -p data && sudo chown 65532:65532 data
docker run -d --name cloudcove --restart unless-stopped \
  -p 127.0.0.1:8787:8787 \
  -v $(pwd)/data:/data \
  ghcr.io/hb-0/cloudcove-server:latest
```

> 说明：`docker.io/cloudflare/workerd` 以 `nonroot`（UID/GID `65532`）运行，因此首次创建 `./data` 目录时需授权给 `65532:65532`。镜像默认监听容器 `8787` 端口，并已内置 `--experimental`（D1 本地绑定所需）与 `--data-dir=/data`。启动后访问 `http://127.0.0.1:8787` 即可初始化第一个管理员账号。

### S3 混合模式（小硬盘 VPS 推荐）

`workerd` 支持通过 `wrangler.jsonc` 的 `"vars"` 或 `--env-file` 注入变量。如需将大文件存入 Backblaze B2 / Oracle / R2 / MinIO 等外部 S3 存储，只需准备一份 `wrangler.jsonc`（从 [wrangler.workerd.jsonc](wrangler.workerd.jsonc) 复制，删掉 `r2_buckets` 并在 `vars` 中填入 `S3_ENDPOINT`、`S3_BUCKET`、`S3_PREFIX`（必填，默认 `cloudcove/`）、`S3_ACCESS_KEY_ID`、`S3_SECRET_ACCESS_KEY` 及可选的 `S3_REGION` / `S3_FORCE_PATH_STYLE`）并覆盖挂载即可：

```bash
docker run -d --name cloudcove --restart unless-stopped \
  -p 127.0.0.1:8787:8787 \
  -v $(pwd)/data:/data \
  -v $(pwd)/wrangler.jsonc:/app/wrangler.jsonc:ro \
  ghcr.io/hb-0/cloudcove-server:latest
```

### 自托管注意事项

- **镜像发布与本地构建**：发布 `v*` 标签（或手动触发 [server-image.yml](../.github/workflows/server-image.yml)）会自动推送镜像到 GHCR；如需自行修改源码构建，在 `server/` 下执行 `docker build -t cloudcove-server .` 即可。
- **HTTPS 与反向代理**：建议只监听 `127.0.0.1:8787`，前置 Caddy 或 Nginx 配置 HTTPS；请确保代理支持 WebSocket 转发（用于 `/v1/*` 实时推送）并调大上传体积限制（如 Nginx 的 `client_max_body_size 64m;`）。
- **定时任务（Cron）**：自托管模式下不会自动按 `triggers.crons` 触发每小时维护任务（已删资料库彻底清理与 GC 兜底），可按需通过界面或 `POST /v1/me/gc` 手动清理。
- **数据备份**：请定期备份宿主机 `./data` 目录（全本地模式备份全部文件；S3 混合模式备份轻量的 SQLite 元数据与索引）。
- **定位说明**：单机自托管适合个人轻量部署；若需多节点高可用集群，建议等 Cloudflare 官方 `workerd` 实验性多机集群能力稳定后再评估。

## 单人私有盘与配额控制

- 默认 `SIGNUP = "closed"`（个人私有盘模式）：首次部署后仅允许创建第一个账号，创建完成后自动关闭公开注册；如需开放多用户注册，可在对应 `wrangler*.jsonc` 中改为 `"open"`（或由首个账号调用 `POST /v1/admin/users` 创建）。
- R2 版与 S3 版默认配额 `DEFAULT_QUOTA_BYTES` 为 9 GiB（低于 10 GB 免费上限，预留删除与 GC 缓冲，使用 Oracle 20 GB 等其他容量时可自行调大）；DO Blobs 兜底版为 4 GiB（低于免费 DO SQLite 5 GB 上限）。修改环境变量后重新部署即可对已有账号生效。
