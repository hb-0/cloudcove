# CloudCove Desktop Sync Client (Rust + CPUI)

English | [简体中文](README.zh-CN.md)

Cross-platform native desktop sync client built with Rust and CPUI 0.4 (pure CPU rendering, no GPU required) for **macOS** and **Windows**:

- **Native GUI**: Login/registration, cloud library management, native OS folder picker binding, real-time sync status badges, and live activity logs.
- **Automatic Bidirectional Sync**: Native OS filesystem watcher (macOS FSEvents / Windows ReadDirectoryChangesW, 500ms debounce) + remote WebSocket push notifications.
- **Three-Way Merge & Conflict Protection**: Preserves the remote version on conflict and saves local edits as `.conflict-<device>-<timestamp>` copies — never silently overwrites files.
- **Deduplication & Chunking**: Content-addressed deduplication; files larger than 32 MiB are streamed in 8 MiB chunks; supports custom `.cloudcoveignore` rules.

## Prebuilt Downloads

Download prebuilt macOS (`CloudCove-macos-arm64.dmg`) and Windows (`CloudCove-windows-x64.zip`) packages from [GitHub Releases](https://github.com/hb-0/cloudcove/releases).

> **macOS First-Launch Note**: Open `CloudCove-macos-arm64.dmg` and drag `CloudCove.app` into **Applications**. Prebuilt macOS bundles use free ad-hoc signing (`codesign --sign -`, not Apple Developer notarized). If macOS Gatekeeper blocks the first launch, run once in Terminal (or click **Open Anyway** in **System Settings → Privacy & Security**):
> ```bash
> xattr -cr /Applications/CloudCove.app
> ```

## Building from Source

### macOS (packages into `CloudCove.app` / `.dmg` with no Terminal window)

```bash
cd client
./scripts/bundle-macos.sh        # Output: client/dist/CloudCove.app
./scripts/bundle-macos.sh --dmg  # Output: client/dist/CloudCove-macos-<arch>.dmg
```

> Note: CPUI renders entirely on the CPU without Metal shaders, so only macOS Command Line Tools are required (no full Xcode installation needed).

### Windows (build locally or via GitHub Actions)

```powershell
cd client
cargo build --release
# Output: client\target\release\cloudcove.exe (GUI subsystem, no console window)
```

> See [client-build.yml](../.github/workflows/client-build.yml) — pushing a `v*` tag or triggering the workflow manually automatically builds both macOS and Windows binaries and publishes a GitHub Release.

## Ignore Rules (Optional)

Common OS and editor temporary files (`.DS_Store`, `Thumbs.db`, `desktop.ini`, `*.tmp`, `*.swp`, `~$*`, etc.) are ignored automatically.  
To exclude additional paths (e.g. `node_modules/`, `target/`), place a `.cloudcoveignore` file in the root of your synced folder, one pattern per line.

## Headless CLI Mode (Optional)

```bash
cloudcove login https://your-server.example.com alice password123
cloudcove link Documents /path/to/local/folder
cloudcove sync    # Run a single bidirectional sync pass
cloudcove watch   # Stay running and sync continuously
```
