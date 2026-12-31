# CloudCove 云端数据存储与清理说明

[English](storage-and-cleanup.md) | 简体中文

本文说明 CloudCove 部署到 Cloudflare 后，数据分别存放在 **D1**、**Durable Objects（DO）**、**R2**（以及可选的外部 S3 兼容存储）里的内容，删除 Worker 会带来什么影响，以及如何彻底删除 D1 和 R2。

## 一、总览

| 位置 | 存什么 | 是否随 Worker 删除 |
| --- | --- | --- |
| **D1** | 账号、登录会话、资料库列表、审计日志、存储后端配置、外链与 API 令牌等全局元数据 | 否，独立资源，需手动删除 |
| **Durable Objects** | 对象索引、提交历史、文件版本、WebDAV 锁、限流状态；免绑卡版还存放文件内容 | **是**，随 Worker 脚本一起被永久清除 |
| **R2** | 文件内容（按 SHA-256 内容寻址的对象，R2 版默认后端） | 否，独立资源，需手动清空并删除 |
| **外部 S3**（可选） | 切换为 S3 后端后存放的文件内容 | 否，需自行到对应服务商删除 |
| **GitHub 仓库** | 一键部署时复制到你账号下的代码仓库 | 否，需到 GitHub 删除 |

> 如果只在 Web 界面里切换过存储后端，文件内容可能在 R2、DO Blobs 或外部 S3 的其中一处，删除前请确认当前生效的后端（D1 的 `storage_settings` 表）。

## 二、D1 里存什么

D1 数据库（默认名 `cloudcove-db`）只存全局元数据与配置，不存文件内容。表结构见 [server/migrations](../server/migrations/)：

- **users**：账号信息——用户名、显示名、密码哈希（不存明文）、角色（`admin`/`user`）、配额、创建时间、软删除标记。
- **sessions**：登录会话与已登录设备；只保存会话 token 的 SHA-256 哈希、设备名、过期与撤销状态。
- **libraries**：资料库列表，包含名称、最新提交 `head`、提交序号、文件数与总字节数等统计。
- **audit**：操作审计日志——用户、事件类型、详情、IP 哈希、时间。
- **storage_profiles**：外部 S3 兼容存储配置——endpoint、bucket、region、access key、secret key、路径前缀。**secret key 为明文存储，请勿泄露数据库导出。**
- **storage_settings**：当前生效的存储后端（`r2`、`s3:<id>` 或 `do`）。
- **storage_jobs / storage_job_users**：存储后端手动迁移或清理任务的进度记录。
- **share_links**：公开外链分享记录——分享的文件路径、过期时间、是否撤销等。
- **api_tokens**：图床 / API 上传令牌，只保存 token 的哈希、名称、所属资料库与权限前缀。

删除 D1 会丢失所有账号与登录状态，之后需要重新注册账号；如果配置过外部 S3，密钥也会丢失。

## 三、Durable Objects 里存什么

每个 Durable Object 都是独立的 SQLite 存储，结构见源码：

- **Account DO**（每个用户一个）：`objects` 表保存内容寻址的对象索引与元数据（`sha`、类型、大小、状态、所属存储后端），并内联保存体积较小的对象数据（文件树、提交记录、分块等）；`blob_copies` 记录对象在各存储后端的副本；`meta`、`jobs`、`gc_*` 保存内部状态与垃圾回收任务。
- **Library DO**（每个资料库一个）：`log` 表保存提交日志（提交号、父提交、时间、设备、消息、文件数、字节数）；`file_versions` 保存每个路径的历史版本索引；`dav_locks` 保存 WebDAV 锁；`meta` 保存资料库归属等内部状态。
- **Limiter DO**：按 IP 的登录/注册/WebDAV 鉴权限流令牌桶，2 分钟无活动后自动清空。
- **Blobs DO**（仅 DO Blobs 免绑卡版使用）：`blobs` 与 `pieces` 表保存**实际文件内容**，大文件按 1 MiB 切片存储；默认配额 4 GiB。

## 四、R2 里存什么

R2 存储桶（默认名 `cloudcove-objects`）保存**文件内容本身**：按内容 SHA-256 寻址的对象（相同内容只存一份），以及大于内联阈值的分块对象。R2 版部署时默认使用它作为存储后端；外链分享和图片直链读取的也是这里（或外部 S3 / DO Blobs）的内容。

R2 桶里不包含账号、密码、索引或提交历史，这些都在 D1 和 DO 中。

## 五、删除 Worker 会发生什么

在 Cloudflare 控制台删除 Worker（或执行 `wrangler delete`）时：

- **会被删除**：Worker 脚本本身、绑定关系、定时触发器，以及它名下的 **Durable Object 类与命名空间**——DO 中的对象索引、提交历史、文件版本、WebDAV 锁、限流状态会被**永久清除**。如果使用的是 DO Blobs 免绑卡版，**文件内容也在 DO 里，会一并丢失**。
- **不会被删除**：D1 数据库、R2 存储桶、外部 S3 中的对象、GitHub 上克隆的仓库。
- **Workers Builds 项目**一般随 Worker 一起移除；如果控制台里仍有残留，请手动删除。
- 若绑定过自定义域名，删除后请到对应域名下检查 DNS 记录是否需要清理。

> 因此，如果只删除 Worker 但保留 D1 和 R2，用相同的绑定名称重新部署后，账号数据仍可继续使用；但资料库的提交历史、版本索引等 DO 数据已无法恢复。

## 六、如何彻底删除 D1 和 R2

建议顺序：确认需要保留的数据 → 删除 Worker → 删除 D1 → 清空并删除 R2 桶 → 清理外部 S3 → 删除 GitHub 上的克隆仓库。

### 删除 D1

控制台方式：

1. 打开 Cloudflare 控制台 → **Storage & Databases → D1 SQL database**。
2. 选中对应数据库（默认 `cloudcove-db`）。
3. 进入 **Settings**，点击 **Delete** 并确认。

命令行方式：

```bash
npx wrangler d1 delete cloudcove-db
```

> 删除后数据不可恢复。若数据库里还有未删除的表，控制台可能要求先确认；`wrangler d1 delete` 会直接删除整个数据库。

### 删除 R2 存储桶

R2 桶必须先清空才能删除：

1. 打开 Cloudflare 控制台 → **R2 Object Storage**。
2. 进入对应存储桶（默认 `cloudcove-objects`）。
3. 选中并删除桶内全部对象（对象较多时可在控制台批量删除，或先用命令行清空）。
4. 回到桶的 **Settings**，点击 **Delete bucket** 并确认。

命令行方式：

```bash
# 桶为空时才允许删除
npx wrangler r2 bucket delete cloudcove-objects
```

### 其他清理项

- **外部 S3**：到对应服务商删除 `cloudcove/` 前缀（或你配置的前缀）下的对象与存储桶。
- **GitHub 仓库**：进入一键部署时创建的仓库（如 `你的账号/cloudcove-server` 或 `你的账号/cloudcove-server-do`）→ **Settings → Danger Zone → Delete this repository**。
- **Cloudflare API Token / GitHub PAT**：不再需要时可一并撤销。
