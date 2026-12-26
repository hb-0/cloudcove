# CloudCove 跨平台桌面同步客户端（Rust + GPUI）

[English](README.md) | 简体中文

基于 Rust 与 GPUI 0.3 开发的跨平台原生桌面客户端，支持 **macOS** 与 **Windows**：
- 原生图形界面：登录/注册、新建云端资料库、系统原生文件夹选择器绑定、实时同步状态徽标与同步动态日志。
- 自动双向实时同步：本地原生文件系统监听（macOS FSEvents / Windows ReadDirectoryChangesW，500ms 防抖）+ 远端 WebSocket 实时推送。
- 三方状态合并与安全防丢：冲突时保留远端文件并把本地修改另存为 `.conflict-<设备名>-<时间>` 副本，不静默覆盖任何文件。
- 去重秒传与大文件分块：>32 MiB 自动按 8 MiB 流式分块；支持 `.cloudcoveignore` 自定义忽略规则。

## 下载预编译安装包

可直接前往 [GitHub Releases](https://github.com/hb-0/cloudcove/releases) 下载 macOS（`CloudCove-macos-arm64.dmg`）与 Windows（`CloudCove-windows-x64.zip`）版本。

> **macOS 首次打开提示**：双击 `CloudCove-macos-arm64.dmg` 将 `CloudCove.app` 拖入「应用程序」文件夹。预编译包采用免费本地签名（ad-hoc，未经 Apple 开发者公证），首次打开若被系统安全拦截，在终端执行一次以下命令清除下载隔离标记即可（也可在「系统设置 → 隐私与安全性」底部点击「仍要打开」）：
> ```bash
> xattr -cr /Applications/CloudCove.app
> ```

## 本地运行与构建

### macOS（打包为无终端窗口的 `CloudCove.app` / `.dmg`）
```bash
cd client
./scripts/bundle-macos.sh        # 产物：client/dist/CloudCove.app
./scripts/bundle-macos.sh --dmg  # 产物：client/dist/CloudCove-macos-<arch>.dmg
```
> 注：已通过 `gpui_platform` 的 `runtime_shaders` 特性跳过编译期 Xcode Metal 工具链依赖，仅凭 macOS Command Line Tools 即可构建运行。如在国内访问 `crates.io` 较慢，建议在 `~/.cargo/config.toml` 配置 `rsproxy` 稀疏镜像（`registry = "sparse+https://rsproxy.cn/index/"`）。

### Windows（在 Windows 机器上构建，或通过 GitHub Actions 自动产出）
```powershell
cd client
cargo build --release
# 产物：client\target\release\cloudcove.exe（双击打开无黑框控制台）
```

> 仓库已附带 [client-build.yml](../.github/workflows/client-build.yml)，推送 `v*` 标签或手动触发 GitHub Actions 即可同时编译产出 macOS 与 Windows 两个平台的原生安装包并自动发布 Release。

## 忽略文件配置（可选）
默认自动忽略 `.DS_Store`、`Thumbs.db`、`desktop.ini`、`*.tmp`、`*.swp`、`~$*` 等系统/办公临时文件。
如需排除特定目录（如 `node_modules/`、`target/`），在同步目录根目录下创建 `.cloudcoveignore` 即可，每行一条规则。

## 无头命令行模式（可选，便于脚本或测试）
```bash
cloudcove login http://localhost:8787 alice password123
cloudcove link 工作文档 /path/to/local/folder
cloudcove sync    # 执行一次双向同步
cloudcove watch   # 常驻监听双向同步
```
