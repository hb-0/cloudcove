//! CloudCove cross-platform desktop UI powered by CPUI (pure CPU rendering).
//! Supports login/register, cloud library management, native OS folder picker
//! binding, real-time bidirectional sync status, cloud file browser with drag & drop,
//! WebDAV URL copy, and live sync log.

use crate::i18n::Lang;
use cloudcove_sync_core::api::{
    ApiClient, AuthResponse, GcResponse, ImageTokenCreatedResponse, ImageTokenInfo,
    ImageTokenListResponse, ImageUploadResponse, LibraryInfo, LibraryStorageInfo, MeResponse,
    SearchItem, ShareCapabilities, ShareLink, ShareListResponse, StorageDetail, Usage,
    join_remote_path, parent_remote_path, picgo_config_json, unique_local_path,
};
use cloudcove_sync_core::config::{
    AccountConfig, AppConfig, SyncBinding, SyncMode, SyncState, default_device_name, new_device_id,
};
use cloudcove_sync_core::manager::{
    BindingStatus, ManagerEvent, ManagerLogKind, SyncFileAction, SyncManager, SyncSpeedStats,
    TransferStats,
};
use cloudcove_sync_core::objects::{Item, ItemKind, valid_name};
use cloudcove_sync_core::sync::{VerifyReport, now_ms, redownload_files, verify_library};
use cpui::{
    App, AppControl, Appearance, Bitmap, Color, CursorIcon, FileDialog, Locale, Options, Rect,
    Sizing, Theme, Tone, Ui, Waker, Window,
};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;
use tokio::runtime::Runtime;

const DLG_NAME: &str = "name-dialog";
const DLG_MOVE: &str = "move-dialog";
const DLG_DOWNLOAD: &str = "download-dialog";
const DLG_STORAGE: &str = "storage-dialog";
const DLG_SETTINGS: &str = "settings-dialog";
const DLG_PASSWORD: &str = "password-dialog";
const DLG_SPEED_STATS: &str = "speed-stats-dialog";
const DLG_VERIFY: &str = "verify-dialog";
const DLG_SHARE: &str = "share-dialog";
const DLG_SHARES_HUB: &str = "shares-hub-dialog";
const FD_BIND_FOLDER: &str = "bind-sync-folder";
const FD_UPLOAD_FILES: &str = "upload-files";
const FD_UPLOAD_FOLDER: &str = "upload-folder";
const FD_PICK_DL_DIR: &str = "pick-download-dir";
const FD_UPLOAD_IMAGE: &str = "upload-image-file";

const SHARE_EXPIRY_PRESETS: [Option<u64>; 5] = [
    Some(3600),
    Some(86_400),
    Some(604_800),
    Some(2_592_000),
    None,
];
const VARIANT_SCALE_OPTIONS: [Option<u32>; 5] = [None, Some(25), Some(50), Some(75), Some(200)];
const VARIANT_QUALITY_OPTIONS: [u32; 2] = [75, 90];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SharesHubTab {
    Links,
    ImageHost,
}

#[derive(Clone, Debug)]
struct ShareModalState {
    lib_id: String,
    path: String,
    filename: String,
    loading: bool,
    busy: bool,
    err: Option<String>,
    caps: Option<ShareCapabilities>,
    shares: Vec<ShareLink>,
    expiry_idx: usize,
    force_download: bool,
    variant_w_idx: usize,
    variant_q_idx: usize,
}

#[derive(Clone, Debug)]
struct SharesHubState {
    tab: SharesHubTab,
    loading: bool,
    uploading: bool,
    creating_token: bool,
    err: Option<String>,
    caps: Option<ShareCapabilities>,
    shares: Vec<ShareLink>,
    tokens: Vec<ImageTokenInfo>,
    last_uploaded: Option<ShareLink>,
    last_token: Option<String>,
    upload_lib_id: String,
    upload_prefix: String,
    upload_expiry_idx: usize,
    tok_name: String,
    tok_lib_id: String,
    tok_prefix: String,
    tok_expiry_idx: usize,
    variant_w_idx: usize,
    variant_q_idx: usize,
}

impl Default for SharesHubState {
    fn default() -> Self {
        Self {
            tab: SharesHubTab::Links,
            loading: false,
            uploading: false,
            creating_token: false,
            err: None,
            caps: None,
            shares: Vec::new(),
            tokens: Vec::new(),
            last_uploaded: None,
            last_token: None,
            upload_lib_id: String::new(),
            upload_prefix: String::new(),
            upload_expiry_idx: 4, // Permanent
            tok_name: "PicGo".to_string(),
            tok_lib_id: String::new(),
            tok_prefix: String::new(),
            tok_expiry_idx: 4, // Permanent
            variant_w_idx: 0,  // Original
            variant_q_idx: 0,  // 75
        }
    }
}

#[derive(Clone, Debug)]
enum LogContent {
    Manager(ManagerLogKind),
    Text(String),
}

#[derive(Clone, Debug)]
struct LogItem {
    time_text: String,
    library_name: String,
    content: LogContent,
    is_error: bool,
}

#[derive(Clone, Debug)]
struct CloudBrowserState {
    library: LibraryInfo,
    path: String,
    items: Vec<SearchItem>,
    search_query: Option<String>,
    search_truncated: bool,
    loading: bool,
    error: Option<String>,
    busy_text: Option<String>,
    renaming_path: Option<String>,
    confirm_delete: Option<(String, String, bool)>,
    last_downloaded_path: Option<PathBuf>,
}

#[derive(Clone, Debug)]
enum DownloadTarget {
    File {
        library_id: String,
        library_name: String,
        remote_path: String,
        name: String,
    },
    Dir {
        library_id: String,
        library_name: String,
        remote_path: String,
        name: String,
    },
}

impl DownloadTarget {
    fn display_name(&self) -> &str {
        match self {
            DownloadTarget::File { name, .. } | DownloadTarget::Dir { name, .. } => name,
        }
    }

    fn is_dir(&self) -> bool {
        matches!(self, DownloadTarget::Dir { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NameDialogKind {
    CreateLibrary,
    CreateFolder,
}

#[derive(Clone, Debug)]
struct DownloadDialogState {
    target: Option<DownloadTarget>,
    chosen_dir: PathBuf,
    remember_default: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ToastKind {
    Normal,
    Success,
    Danger,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThemeMode {
    Light,
    Dark,
}

impl ThemeMode {
    fn resolve(saved: Option<&str>, system_dark: bool) -> Self {
        match saved {
            Some("dark") => Self::Dark,
            Some("light") => Self::Light,
            _ => {
                if system_dark {
                    Self::Dark
                } else {
                    Self::Light
                }
            }
        }
    }

    fn code(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn toggle(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }

    fn appearance(self) -> Appearance {
        match self {
            Self::Light => Appearance::Light,
            Self::Dark => Appearance::Dark,
        }
    }

    fn palette(self) -> ThemePalette {
        match self {
            Self::Light => ThemePalette::light(),
            Self::Dark => ThemePalette::dark(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ThemePalette {
    bg: Color,
    surface: Color,
    surface_low: Color,
    surface_container: Color,
    hover: Color,
    border: Color,
    muted: Color,
    outline: Color,
    primary: Color,
    primary_c: Color,
    on_primary_c: Color,
    secondary: Color,
    tertiary: Color,
    tertiary_c: Color,
    danger: Color,
    danger_c: Color,
    shadow: Color,
}

impl ThemePalette {
    fn light() -> Self {
        Self {
            bg: Color::hex(0xf5f7fc),
            surface: Color::hex(0xffffff),
            surface_low: Color::hex(0xf7f8fd),
            surface_container: Color::hex(0xeff2fa),
            hover: Color::hex(0xf2f5fc),
            border: Color::hex(0xe2e6f2),
            muted: Color::hex(0x5a5e6e),
            outline: Color::hex(0x727687),
            primary: Color::hex(0x4da6ec),
            primary_c: Color::hex(0xe2f2fd),
            on_primary_c: Color::hex(0x1b77c5),
            secondary: Color::hex(0x3b79b0),
            tertiary: Color::hex(0xa33200),
            tertiary_c: Color::hex(0xffede6),
            danger: Color::hex(0xba1a1a),
            danger_c: Color::hex(0xffdad6),
            shadow: Color::hex(0x0f172a).alpha(0.06),
        }
    }

    fn dark() -> Self {
        Self {
            bg: Color::hex(0x10131c),
            surface: Color::hex(0x171b26),
            surface_low: Color::hex(0x1c212e),
            surface_container: Color::hex(0x222838),
            hover: Color::hex(0x1e2433),
            border: Color::hex(0x2b3347),
            muted: Color::hex(0xa6aec4),
            outline: Color::hex(0x8c93a8),
            primary: Color::hex(0x67b0eb),
            primary_c: Color::hex(0x133857),
            on_primary_c: Color::hex(0xd6ecfc),
            secondary: Color::hex(0x8ec5f0),
            tertiary: Color::hex(0xffb59d),
            tertiary_c: Color::hex(0x4d2518),
            danger: Color::hex(0xffb4ab),
            danger_c: Color::hex(0x4b1518),
            shadow: Color::hex(0x000000).alpha(0.32),
        }
    }
}

fn light_cpui_theme() -> Theme {
    let base = Theme::light().with_accent(Color::hex(0x4da6ec));
    Theme {
        background: Color::hex(0xf5f7fc),
        foreground: Color::hex(0x191b24),
        surface: Color::hex(0xffffff),
        muted: Color::hex(0xeff2fa),
        muted_foreground: Color::hex(0x5a5e6e),
        border: Color::hex(0xe2e6f2),
        border_strong: Color::hex(0xc9d0e2),
        accent: Color::hex(0x4da6ec),
        accent_hover: Color::hex(0x3895e0),
        accent_active: Color::hex(0x2782cc),
        accent_foreground: Color::hex(0xffffff),
        secondary: Color::hex(0xe2f2fd),
        secondary_foreground: Color::hex(0x1b77c5),
        danger: Color::hex(0xba1a1a),
        danger_hover: Color::hex(0x9e1515),
        danger_active: Color::hex(0x841111),
        radius: 10.0,
        radius_lg: 16.0,
        ..base
    }
}

fn dark_cpui_theme() -> Theme {
    let base = Theme::dark().with_accent(Color::hex(0x67b0eb));
    Theme {
        background: Color::hex(0x10131c),
        foreground: Color::hex(0xe6e8f2),
        surface: Color::hex(0x171b26),
        muted: Color::hex(0x222838),
        muted_foreground: Color::hex(0xa6aec4),
        border: Color::hex(0x2b3347),
        border_strong: Color::hex(0x3f4963),
        accent: Color::hex(0x67b0eb),
        accent_hover: Color::hex(0x83c2f5),
        accent_active: Color::hex(0x4da6ec),
        accent_foreground: Color::hex(0x072640),
        secondary: Color::hex(0x133857),
        secondary_foreground: Color::hex(0xd6ecfc),
        radius: 10.0,
        radius_lg: 16.0,
        ..base
    }
}

fn lang_to_locale(lang: Lang) -> Locale {
    match lang {
        Lang::En => Locale::en(),
        Lang::Zh => Locale::zh_cn(),
    }
}

#[derive(Clone)]
struct DragCloudEntry {
    lib_id: String,
    path: String,
    name: String,
    is_dir: bool,
}

#[derive(Clone)]
struct MoveDialogState {
    src_lib_id: String,
    src_lib_name: String,
    src_path: String,
    src_name: String,
    src_is_dir: bool,
    dst_lib_id: String,
    dst_dir: String,
    loading: bool,
    error: Option<String>,
    dirs: Vec<Item>,
}

enum UiEvent {
    Manager(ManagerEvent),
    PeriodicTick,
    AuthDone {
        server_url: String,
        device_id: String,
        device_name: String,
        result: anyhow::Result<AuthResponse>,
    },
    RefreshDone {
        token: String,
        silent: bool,
        result: anyhow::Result<(MeResponse, Vec<LibraryInfo>)>,
    },
    CreateLibraryDone {
        name: String,
        result: anyhow::Result<LibraryInfo>,
    },
    BrowserLoaded {
        lib_id: String,
        path: String,
        query: Option<String>,
        result: anyhow::Result<(Vec<SearchItem>, bool)>,
    },
    CreateFolderDone {
        lib_id: String,
        lib_name: String,
        name: String,
        target: String,
        result: anyhow::Result<()>,
    },
    RenameDone {
        lib_id: String,
        lib_name: String,
        from_path: String,
        to_path: String,
        new_name: String,
        result: anyhow::Result<()>,
    },
    MoveListLoaded {
        dst_lib_id: String,
        dst_dir: String,
        result: anyhow::Result<Vec<Item>>,
    },
    MoveDone {
        src_lib_id: String,
        src_lib_name: String,
        dst_lib_id: String,
        dst_lib_name: String,
        from_path: String,
        to_path: String,
        name: String,
        dst_dir: String,
        result: anyhow::Result<()>,
    },
    DeleteDone {
        lib_id: String,
        lib_name: String,
        full_path: String,
        name: String,
        result: anyhow::Result<()>,
    },
    UploadProgress(String),
    UploadDone {
        lib_id: String,
        lib_name: String,
        remote_dir: String,
        result: anyhow::Result<usize>,
    },
    DownloadProgress(String),
    DownloadDone {
        label_name: String,
        result: anyhow::Result<(String, PathBuf, String)>,
    },
    GcDone {
        label: String,
        clear_history: bool,
        result: anyhow::Result<GcResponse>,
    },
    StorageDetailLoaded(anyhow::Result<StorageDetail>),
    VerifyDone {
        lib_id: String,
        lib_name: String,
        result: anyhow::Result<VerifyReport>,
    },
    RedownloadDone {
        lib_name: String,
        result: anyhow::Result<usize>,
    },
    ChangePasswordDone {
        result: anyhow::Result<()>,
    },
    ShareListLoaded {
        lib_id: String,
        path: String,
        result: anyhow::Result<ShareListResponse>,
    },
    ShareCreated {
        lib_id: String,
        path: String,
        result: anyhow::Result<ShareLink>,
    },
    ShareRevoked {
        id: String,
        result: anyhow::Result<()>,
    },
    SharesHubLoaded {
        result: anyhow::Result<(ShareListResponse, ImageTokenListResponse)>,
    },
    ImageTokenCreated {
        result: anyhow::Result<ImageTokenCreatedResponse>,
    },
    ImageTokenRevoked {
        id: String,
        result: anyhow::Result<()>,
    },
    ImageUploaded {
        lib_id: String,
        result: anyhow::Result<ImageUploadResponse>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct StorageBreakdown {
    current: u64,
    history: u64,
    used: u64,
    quota: u64,
}

impl StorageBreakdown {
    fn from_usage(usage: Option<&Usage>, libraries: &[LibraryInfo]) -> Self {
        let Some(u) = usage else {
            return Self {
                current: 0,
                history: 0,
                used: 0,
                quota: 1,
            };
        };
        let used = u.current.saturating_add(u.history);
        let quota = u.quota.max(1);
        let mut history = u.history.min(used);
        if !libraries.is_empty() {
            let live_sum: u64 = libraries.iter().map(|l| l.bytes).sum();
            let inferred_hist = used.saturating_sub(live_sum);
            history = history.max(inferred_hist).min(used);
        }
        let current = used.saturating_sub(history);
        Self {
            current,
            history,
            used,
            quota,
        }
    }

    fn fractions(self) -> (f32, f32) {
        let cur = (self.current as f64 / self.quota as f64).clamp(0.0, 1.0) as f32;
        let hist = (self.history as f64 / self.quota as f64).clamp(0.0, (1.0 - cur) as f64) as f32;
        (cur, hist)
    }
}

pub struct CloudCoveApp {
    rt: Arc<Runtime>,
    config_dir: PathBuf,
    config: AppConfig,
    lang: Lang,
    saved_theme: Option<ThemeMode>,
    launch_at_login: bool,
    manager: SyncManager,

    // Background -> UI event bridge
    tx: mpsc::Sender<UiEvent>,
    rx: mpsc::Receiver<UiEvent>,
    waker: Arc<Mutex<Option<Waker>>>,
    bg_started: bool,

    // Auth form state
    register_mode: bool,
    auth_busy: bool,
    auth_error: Option<String>,
    server_text: String,
    user_text: String,
    pass_text: String,

    // Main workspace state
    me: Option<MeResponse>,
    libraries: Vec<LibraryInfo>,
    statuses: HashMap<String, BindingStatus>,
    global_paused: bool,
    loading_libs: bool,
    refresh_queued: Option<bool>,
    logs: Vec<LogItem>,
    pending_toasts: Vec<(String, ToastKind)>,

    // Pending native folder picker context
    pending_bind_lib: Option<LibraryInfo>,

    // Cloud file browser & dialog state
    browser: Option<CloudBrowserState>,
    search_text: String,
    rename_text: String,
    name_dialog_kind: NameDialogKind,
    name_dialog_text: String,
    download_dialog: DownloadDialogState,
    move_dialog: Option<MoveDialogState>,
    hovered_drop_target: Option<String>,
    gc_busy: bool,
    loading_storage: bool,
    storage_detail: Option<StorageDetail>,
    speed_stats_dialog: Option<(String, String, SyncSpeedStats)>,
    verifying_lib: Option<String>,
    verify_dialog: Option<(String, String, VerifyReport)>,
    confirm_clear_all_history: bool,
    confirm_clear_lib_history: Option<String>,
    pwd_old: String,
    pwd_new: String,
    pwd_confirm: String,
    pwd_err: Option<String>,
    pwd_busy: bool,

    // Share links & image host dialogs
    share_modal: Option<ShareModalState>,
    shares_hub: SharesHubState,

    // UI sync flags applied on next frame
    pending_appearance: Option<Appearance>,
    pending_locale: Option<Locale>,
    open_name_dialog_next: bool,
    open_move_dialog_next: bool,
    open_download_dialog_next: bool,
    open_storage_dialog_next: bool,
    open_settings_dialog_next: bool,
    open_password_dialog_next: bool,
    close_password_dialog_next: bool,
    open_speed_stats_dialog_next: bool,
    open_verify_dialog_next: bool,
    open_share_dialog_next: bool,
    open_shares_hub_next: bool,
}

fn send_event(tx: &mpsc::Sender<UiEvent>, waker: &Arc<Mutex<Option<Waker>>>, ev: UiEvent) {
    if tx.send(ev).is_ok()
        && let Ok(guard) = waker.lock()
        && let Some(w) = guard.as_ref()
    {
        w.wake();
    }
}

fn fmt_u64_commas(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (idx, ch) in s.chars().enumerate() {
        if idx > 0 && (s.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn fmt_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = n as f64;
    let mut i = 0;
    while val >= 1024.0 && i < UNITS.len() - 1 {
        val /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{val:.1} {}", UNITS[i])
    }
}

fn fmt_bytes_mode(n: u64, mac_mode: bool) -> String {
    if !mac_mode {
        return fmt_bytes(n);
    }
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = n as f64;
    let mut i = 0;
    while val >= 1000.0 && i < UNITS.len() - 1 {
        val /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{val:.2} {}", UNITS[i])
    }
}

fn fmt_speed(bps: u64) -> String {
    format!("{}/s", fmt_bytes(bps))
}

fn format_syncing_badge(lang: Lang, stats: TransferStats) -> String {
    let mut parts = Vec::new();
    if stats.upload_bps > 0 {
        parts.push(format!("↑ {}", fmt_speed(stats.upload_bps)));
    }
    if stats.download_bps > 0 {
        parts.push(format!("↓ {}", fmt_speed(stats.download_bps)));
    }
    if let Some(pct) = stats.progress_percent() {
        parts.push(format!("{pct}%"));
    }
    if parts.is_empty() {
        lang.t("Syncing...", "正在同步...").to_string()
    } else {
        format!("{} · {}", lang.t("Syncing", "同步中"), parts.join(" · "))
    }
}

fn format_global_speed(statuses: &HashMap<String, BindingStatus>) -> Option<String> {
    let mut up = 0u64;
    let mut down = 0u64;
    let mut done = 0u64;
    let mut total = 0u64;
    for st in statuses.values() {
        if let BindingStatus::Syncing { stats: s, .. } = st {
            up = up.saturating_add(s.upload_bps);
            down = down.saturating_add(s.download_bps);
            done = done
                .saturating_add(s.baseline_bytes)
                .saturating_add(s.transferred_bytes());
            total = total
                .saturating_add(s.baseline_bytes)
                .saturating_add(s.total_bytes);
        }
    }
    let mut parts = Vec::new();
    if up > 0 {
        parts.push(format!("↑ {}", fmt_speed(up)));
    }
    if down > 0 {
        parts.push(format!("↓ {}", fmt_speed(down)));
    }
    if total > 0 {
        let pct = (((done as f64 / total as f64) * 100.0).round() as u64).min(100);
        parts.push(format!("{pct}%"));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("  "))
    }
}

fn encode_path_segment(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            use std::fmt::Write;
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

fn library_webdav_url(base: &str, lib_name: &str, rel_path: &str) -> String {
    let mut url = format!(
        "{}/{}",
        base.trim_end_matches('/'),
        encode_path_segment(lib_name)
    );
    for seg in rel_path.split('/').filter(|s| !s.is_empty()) {
        url.push('/');
        url.push_str(&encode_path_segment(seg));
    }
    url
}

fn format_library_stats(lang: Lang, lib: &LibraryInfo, mac_mode: bool) -> String {
    let prefix = if mac_mode {
        "Mac · "
    } else {
        lang.t("Standard · ", "标准 · ")
    };
    format!("{prefix}{}", library_stats_body(lang, lib, mac_mode))
}

fn library_stats_body(lang: Lang, lib: &LibraryInfo, mac_mode: bool) -> String {
    let size = fmt_bytes_mode(lib.bytes, mac_mode);
    if mac_mode {
        let items = lib
            .finder_items
            .unwrap_or_else(|| lib.files.saturating_add(lib.dirs));
        let items_str = fmt_u64_commas(items);
        let exact_bytes = fmt_u64_commas(lib.bytes);
        return match lang {
            Lang::En => format!("{items_str} item(s) · {size} ({exact_bytes} bytes)"),
            Lang::Zh => format!("共 {items_str} 个项目 · {size}（{exact_bytes} 字节）"),
        };
    }
    if lib.dirs > 0 {
        let total = lib.files.saturating_add(lib.dirs);
        match lang {
            Lang::En => format!(
                "{} file(s) · {} folder(s) ({} items) · {}",
                lib.files, lib.dirs, total, size
            ),
            Lang::Zh => format!(
                "{} 个文件 · {} 个文件夹（共 {} 项）· {}",
                lib.files, lib.dirs, total, size
            ),
        }
    } else {
        match lang {
            Lang::En => format!("{} file(s) · {}", lib.files, size),
            Lang::Zh => format!("{} 个文件 · {}", lib.files, size),
        }
    }
}

fn fmt_clock(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let dt = chrono::DateTime::from_timestamp(secs, 0)
        .map(|u| u.with_timezone(&chrono::Local))
        .unwrap_or_else(chrono::Local::now);
    dt.format("%H:%M:%S").to_string()
}

fn fmt_datetime(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    chrono::DateTime::from_timestamp(secs, 0)
        .map(|u| u.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_else(|| "-".to_string())
}

fn fallback_download_dir() -> PathBuf {
    dirs::download_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn reveal_in_file_manager(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if path.is_file() {
            cmd.arg("-R").arg(path);
        } else {
            cmd.arg(path);
        }
        let _ = cmd.spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new("explorer");
        if path.is_file() {
            cmd.arg("/select,").arg(path);
        } else {
            cmd.arg(path);
        }
        let _ = cmd.spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let target = if path.is_file() {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        let _ = std::process::Command::new("xdg-open").arg(target).spawn();
    }
}

fn brand_mark_bitmap() -> &'static Bitmap {
    static BITMAP: OnceLock<Bitmap> = OnceLock::new();
    BITMAP.get_or_init(|| {
        Bitmap::from_png(include_bytes!("../assets/brand-mark.png"))
            .expect("decode embedded brand-mark.png")
    })
}

fn window_icon_bitmap() -> Option<Bitmap> {
    Bitmap::from_png(include_bytes!("../assets/icon.png")).ok()
}

impl CloudCoveApp {
    pub fn new(rt: Arc<Runtime>, config_dir: PathBuf, manager: SyncManager) -> Self {
        let config = AppConfig::load(&config_dir).unwrap_or_default();
        let lang = Lang::resolve(config.language.as_deref());
        let saved_theme = match config.theme.as_deref() {
            Some("dark") => Some(ThemeMode::Dark),
            Some("light") => Some(ThemeMode::Light),
            _ => None,
        };
        let server_text = config
            .account
            .as_ref()
            .map(|a| a.server_url.clone())
            .unwrap_or_else(|| "http://localhost:8787".to_string());

        let (tx, rx) = mpsc::channel();
        let mut statuses = HashMap::new();
        for b in &config.bindings {
            if b.paused {
                statuses.insert(b.library_id.clone(), BindingStatus::Paused);
            } else if let Ok(st) = SyncState::load(&config_dir, &b.library_id)
                && st.last_sync_ms > 0
            {
                statuses.insert(
                    b.library_id.clone(),
                    BindingStatus::Synced {
                        last_sync_ms: st.last_sync_ms,
                    },
                );
            }
        }

        Self {
            rt,
            config_dir,
            config,
            lang,
            saved_theme,
            launch_at_login: crate::autostart::is_enabled(),
            manager,
            tx,
            rx,
            waker: Arc::new(Mutex::new(None)),
            bg_started: false,
            register_mode: false,
            auth_busy: false,
            auth_error: None,
            server_text,
            user_text: String::new(),
            pass_text: String::new(),
            me: None,
            libraries: Vec::new(),
            statuses,
            global_paused: false,
            loading_libs: false,
            refresh_queued: None,
            logs: Vec::new(),
            pending_toasts: Vec::new(),
            pending_bind_lib: None,
            browser: None,
            search_text: String::new(),
            rename_text: String::new(),
            name_dialog_kind: NameDialogKind::CreateLibrary,
            name_dialog_text: String::new(),
            download_dialog: DownloadDialogState {
                target: None,
                chosen_dir: fallback_download_dir(),
                remember_default: false,
            },
            move_dialog: None,
            hovered_drop_target: None,
            gc_busy: false,
            loading_storage: false,
            storage_detail: None,
            speed_stats_dialog: None,
            verifying_lib: None,
            verify_dialog: None,
            confirm_clear_all_history: false,
            confirm_clear_lib_history: None,
            pwd_old: String::new(),
            pwd_new: String::new(),
            pwd_confirm: String::new(),
            pwd_err: None,
            pwd_busy: false,
            share_modal: None,
            shares_hub: SharesHubState::default(),
            pending_appearance: None,
            pending_locale: None,
            open_name_dialog_next: false,
            open_move_dialog_next: false,
            open_download_dialog_next: false,
            open_storage_dialog_next: false,
            open_settings_dialog_next: false,
            open_password_dialog_next: false,
            close_password_dialog_next: false,
            open_speed_stats_dialog_next: false,
            open_verify_dialog_next: false,
            open_share_dialog_next: false,
            open_shares_hub_next: false,
        }
    }

    pub fn window_options(&self) -> Options {
        let appearance = self
            .saved_theme
            .map(ThemeMode::appearance)
            .unwrap_or(Appearance::System);
        let mut opts = Options::new("CloudCove")
            .size(960, 640)
            .min_size(760, 500)
            .centered()
            .themes(light_cpui_theme(), dark_cpui_theme())
            .appearance(appearance)
            .locale(lang_to_locale(self.lang));
        #[cfg(target_os = "macos")]
        {
            opts = opts.integrated_title_bar(true);
        }
        if let Some(icon) = window_icon_bitmap() {
            opts.icon = Some(icon);
        }
        opts
    }

    fn start_background_tasks(&mut self) {
        if self.bg_started {
            return;
        }
        self.bg_started = true;

        // Forward SyncManager broadcast events to the UI event queue
        let mut mgr_rx = self.manager.subscribe();
        let tx_mgr = self.tx.clone();
        let waker_mgr = self.waker.clone();
        self.rt.spawn(async move {
            loop {
                match mgr_rx.recv().await {
                    Ok(ev) => send_event(&tx_mgr, &waker_mgr, UiEvent::Manager(ev)),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });

        // Periodic 60s silent refresh timer
        let tx_tick = self.tx.clone();
        let waker_tick = self.waker.clone();
        self.rt.spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_secs(60));
            interval.tick().await; // skip immediate first tick
            loop {
                interval.tick().await;
                send_event(&tx_tick, &waker_tick, UiEvent::PeriodicTick);
            }
        });

        if self.config.account.is_some() {
            self.refresh_account_and_libs();
            self.apply_watchers();
        }
    }

    fn drain_events(&mut self) {
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                UiEvent::Manager(mev) => match mev {
                    ManagerEvent::StatusChanged { library_id, status } => {
                        self.statuses.insert(library_id, status);
                    }
                    ManagerEvent::Log {
                        time_ms,
                        library_name,
                        kind,
                        is_error,
                    } => {
                        let time_text = fmt_clock(time_ms);
                        let should_refresh =
                            matches!(kind, ManagerLogKind::SyncCompleted { .. });
                        let updated_in_place =
                            if let ManagerLogKind::FileActivity(ref entry) = kind {
                                let matching_active = match entry.action {
                                    SyncFileAction::Downloaded => Some(SyncFileAction::Downloading),
                                    SyncFileAction::Uploaded => Some(SyncFileAction::Uploading),
                                    _ => None,
                                };
                                if let Some(prev_action) = matching_active {
                                    self.logs.iter_mut().find(|item| {
                                        item.library_name == library_name
                                            && matches!(
                                                &item.content,
                                                LogContent::Manager(ManagerLogKind::FileActivity(
                                                    prev
                                                )) if prev.action == prev_action
                                                    && prev.files == entry.files
                                                    && prev.total_files == entry.total_files
                                            )
                                    })
                                    .map(|item| {
                                        item.time_text = time_text.clone();
                                        item.content = LogContent::Manager(kind.clone());
                                        item.is_error = is_error;
                                    })
                                    .is_some()
                                } else {
                                    false
                                }
                            } else {
                                false
                            };
                        if !updated_in_place {
                            self.logs.insert(
                                0,
                                LogItem {
                                    time_text,
                                    library_name,
                                    content: LogContent::Manager(kind),
                                    is_error,
                                },
                            );
                            if self.logs.len() > 100 {
                                self.logs.truncate(100);
                            }
                        }
                        if should_refresh {
                            self.refresh_account_and_libs_inner(true);
                        }
                    }
                },
                UiEvent::PeriodicTick => {
                    if self.config.account.is_some() && !self.loading_libs {
                        self.refresh_account_and_libs_inner(true);
                    }
                }
                UiEvent::AuthDone {
                    server_url,
                    device_id,
                    device_name,
                    result,
                } => {
                    self.auth_busy = false;
                    match result {
                        Ok(auth) => {
                            self.pass_text.clear();
                            self.config.account = Some(AccountConfig {
                                server_url,
                                username: auth.user.username,
                                display_name: auth.user.display_name,
                                token: auth.token,
                                device_id,
                                device_name,
                            });
                            let _ = self.config.save(&self.config_dir);
                            self.refresh_account_and_libs();
                            self.apply_watchers();
                            self.push_toast(
                                self.lang.t("Signed in", "登录成功"),
                                ToastKind::Success,
                            );
                        }
                        Err(err) => {
                            self.auth_error = Some(format!("{err:#}"));
                        }
                    }
                }
                UiEvent::RefreshDone {
                    token,
                    silent,
                    result,
                } => {
                    let same_session = self
                        .config
                        .account
                        .as_ref()
                        .is_some_and(|a| a.token == token);
                    if !same_session {
                        continue;
                    }
                    self.loading_libs = false;
                    match result {
                        Ok((me, libs)) => {
                            self.me = Some(me);
                            if let Some(browser) = self.browser.as_mut()
                                && let Some(updated) =
                                    libs.iter().find(|l| l.id == browser.library.id)
                            {
                                browser.library = updated.clone();
                            }
                            self.libraries = libs;
                        }
                        Err(err) => {
                            if !silent {
                                let msg = match self.lang {
                                    Lang::En => format!("Refresh failed: {err:#}"),
                                    Lang::Zh => format!("刷新失败：{err:#}"),
                                };
                                self.push_toast(msg, ToastKind::Danger);
                            }
                        }
                    }
                    if let Some(next_silent) = self.refresh_queued.take() {
                        self.refresh_account_and_libs_inner(next_silent);
                    }
                }
                UiEvent::CreateLibraryDone { name, result } => match result {
                    Ok(lib) => {
                        self.libraries.push(lib);
                        let msg = match self.lang {
                            Lang::En => format!("Created library \"{name}\""),
                            Lang::Zh => format!("已创建资料库「{name}」"),
                        };
                        self.push_toast(msg, ToastKind::Success);
                    }
                    Err(err) => {
                        let msg = match self.lang {
                            Lang::En => format!("Create failed: {err:#}"),
                            Lang::Zh => format!("创建失败：{err:#}"),
                        };
                        self.push_toast(msg, ToastKind::Danger);
                    }
                },
                UiEvent::BrowserLoaded {
                    lib_id,
                    path,
                    query,
                    result,
                } => {
                    let Some(browser) = self.browser.as_mut() else {
                        continue;
                    };
                    if browser.library.id != lib_id
                        || browser.path != path
                        || browser.search_query != query
                    {
                        continue;
                    }
                    browser.loading = false;
                    match result {
                        Ok((mut items, truncated)) => {
                            items.sort_by(|a, b| {
                                let dir_ord =
                                    (b.kind == ItemKind::Dir).cmp(&(a.kind == ItemKind::Dir));
                                dir_ord
                                    .then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
                            });
                            browser.items = items;
                            browser.search_truncated = truncated;
                        }
                        Err(err) => {
                            browser.error = Some(match self.lang {
                                Lang::En => format!("Failed to load cloud files: {err:#}"),
                                Lang::Zh => format!("加载云端文件失败：{err:#}"),
                            });
                        }
                    }
                }
                UiEvent::CreateFolderDone {
                    lib_id,
                    lib_name,
                    name,
                    target,
                    result,
                } => {
                    if let Some(b) = self.browser.as_mut() {
                        b.busy_text = None;
                    }
                    match result {
                        Ok(()) => {
                            let (log_msg, toast_msg) = match self.lang {
                                Lang::En => (
                                    format!("Created cloud folder: {target}"),
                                    format!("Created folder \"{name}\""),
                                ),
                                Lang::Zh => (
                                    format!("新建云端文件夹：{target}"),
                                    format!("已新建文件夹「{name}」"),
                                ),
                            };
                            self.append_log(&lib_name, log_msg, false);
                            self.push_toast(toast_msg, ToastKind::Success);
                            self.refresh_browser_dir();
                            self.manager.trigger_now(&lib_id);
                        }
                        Err(err) => {
                            let msg = match self.lang {
                                Lang::En => format!("Failed to create folder: {err:#}"),
                                Lang::Zh => format!("新建文件夹失败：{err:#}"),
                            };
                            self.append_log(&lib_name, msg.clone(), true);
                            self.push_toast(msg, ToastKind::Danger);
                        }
                    }
                }
                UiEvent::RenameDone {
                    lib_id,
                    lib_name,
                    from_path,
                    to_path,
                    new_name,
                    result,
                } => {
                    if let Some(b) = self.browser.as_mut() {
                        b.busy_text = None;
                        if result.is_ok() {
                            b.renaming_path = None;
                        }
                    }
                    match result {
                        Ok(()) => {
                            self.rename_text.clear();
                            let (log_msg, toast_msg) = match self.lang {
                                Lang::En => (
                                    format!("Renamed: {from_path} → {to_path}"),
                                    format!("Renamed to \"{new_name}\""),
                                ),
                                Lang::Zh => (
                                    format!("重命名：{from_path} → {to_path}"),
                                    format!("已重命名为「{new_name}」"),
                                ),
                            };
                            self.append_log(&lib_name, log_msg, false);
                            self.push_toast(toast_msg, ToastKind::Success);
                            self.refresh_browser_dir();
                            self.manager.trigger_now(&lib_id);
                        }
                        Err(err) => {
                            let msg = match self.lang {
                                Lang::En => format!("Rename failed: {err:#}"),
                                Lang::Zh => format!("重命名失败：{err:#}"),
                            };
                            self.append_log(&lib_name, msg.clone(), true);
                            self.push_toast(msg, ToastKind::Danger);
                        }
                    }
                }
                UiEvent::MoveListLoaded {
                    dst_lib_id,
                    dst_dir,
                    result,
                } => {
                    if let Some(m) = self.move_dialog.as_mut()
                        && m.dst_lib_id == dst_lib_id
                        && m.dst_dir == dst_dir
                    {
                        m.loading = false;
                        match result {
                            Ok(mut items) => {
                                items.retain(|it| it.kind == ItemKind::Dir);
                                items.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                                m.dirs = items;
                                m.error = None;
                            }
                            Err(err) => {
                                m.dirs.clear();
                                m.error = Some(format!("{err:#}"));
                            }
                        }
                    }
                }
                UiEvent::MoveDone {
                    src_lib_id,
                    src_lib_name,
                    dst_lib_id,
                    dst_lib_name,
                    from_path,
                    to_path,
                    name,
                    dst_dir,
                    result,
                } => {
                    if let Some(b) = self.browser.as_mut() {
                        b.busy_text = None;
                    }
                    match result {
                        Ok(()) => {
                            let dst_label = if dst_dir.is_empty() {
                                "/".to_string()
                            } else {
                                format!("/{dst_dir}")
                            };
                            let cross = src_lib_id != dst_lib_id;
                            let (log_msg, toast_msg) = match (self.lang, cross) {
                                (Lang::En, false) => (
                                    format!("Moved: {from_path} → {to_path}"),
                                    format!("Moved \"{name}\" to {dst_label}"),
                                ),
                                (Lang::En, true) => (
                                    format!("Moved to {dst_lib_name}: {from_path} → {to_path}"),
                                    format!("Moved \"{name}\" to {dst_lib_name} {dst_label}"),
                                ),
                                (Lang::Zh, false) => (
                                    format!("移动：{from_path} → {to_path}"),
                                    format!("已移动「{name}」至 {dst_label}"),
                                ),
                                (Lang::Zh, true) => (
                                    format!("跨库移动至 {dst_lib_name}：{from_path} → {to_path}"),
                                    format!("已移动「{name}」至 {dst_lib_name} {dst_label}"),
                                ),
                            };
                            self.append_log(&src_lib_name, log_msg, false);
                            self.push_toast(toast_msg, ToastKind::Success);
                            self.refresh_browser_dir();
                            self.manager.trigger_now(&src_lib_id);
                            if cross {
                                self.manager.trigger_now(&dst_lib_id);
                                self.refresh_account_and_libs_inner(true);
                            }
                        }
                        Err(err) => {
                            let msg = match self.lang {
                                Lang::En => format!("Move failed: {err:#}"),
                                Lang::Zh => format!("移动失败：{err:#}"),
                            };
                            self.append_log(&src_lib_name, msg.clone(), true);
                            self.push_toast(msg, ToastKind::Danger);
                        }
                    }
                }
                UiEvent::DeleteDone {
                    lib_id,
                    lib_name,
                    full_path,
                    name,
                    result,
                } => {
                    if let Some(b) = self.browser.as_mut() {
                        b.busy_text = None;
                    }
                    match result {
                        Ok(()) => {
                            let (log_msg, toast_msg) = match self.lang {
                                Lang::En => (
                                    format!("Deleted remote: {full_path}"),
                                    format!("Deleted \"{name}\""),
                                ),
                                Lang::Zh => (
                                    format!("已删除云端：{full_path}"),
                                    format!("已删除「{name}」"),
                                ),
                            };
                            self.append_log(&lib_name, log_msg, false);
                            self.push_toast(toast_msg, ToastKind::Success);
                            self.refresh_browser_dir();
                            self.refresh_account_and_libs();
                            self.manager.trigger_now(&lib_id);
                        }
                        Err(err) => {
                            let msg = match self.lang {
                                Lang::En => format!("Delete failed: {err:#}"),
                                Lang::Zh => format!("删除失败：{err:#}"),
                            };
                            self.append_log(&lib_name, msg.clone(), true);
                            self.push_toast(msg, ToastKind::Danger);
                        }
                    }
                }
                UiEvent::UploadProgress(text) => {
                    if let Some(b) = self.browser.as_mut() {
                        b.busy_text = Some(text);
                    }
                }
                UiEvent::UploadDone {
                    lib_id,
                    lib_name,
                    remote_dir,
                    result,
                } => {
                    if let Some(b) = self.browser.as_mut() {
                        b.busy_text = None;
                    }
                    match result {
                        Ok(n) => {
                            let dest_label = if remote_dir.is_empty() {
                                self.lang.t("root", "根目录").to_string()
                            } else {
                                remote_dir
                            };
                            let (log_msg, toast_msg) = match self.lang {
                                Lang::En => (
                                    format!("Uploaded {n} file(s) → {dest_label}"),
                                    format!("Upload complete ({n} file(s))"),
                                ),
                                Lang::Zh => (
                                    format!("上传完成：共 {n} 个文件 → {dest_label}"),
                                    format!("上传完成（共 {n} 个文件）"),
                                ),
                            };
                            self.append_log(&lib_name, log_msg, false);
                            self.push_toast(toast_msg, ToastKind::Success);
                            self.refresh_browser_dir();
                            self.refresh_account_and_libs();
                            self.manager.trigger_now(&lib_id);
                        }
                        Err(err) => {
                            let text = match self.lang {
                                Lang::En => format!("Upload failed: {err:#}"),
                                Lang::Zh => format!("上传失败：{err:#}"),
                            };
                            self.append_log(&lib_name, text.clone(), true);
                            self.push_toast(text, ToastKind::Danger);
                        }
                    }
                }
                UiEvent::DownloadProgress(text) => {
                    if let Some(b) = self.browser.as_mut() {
                        b.busy_text = Some(text);
                    }
                }
                UiEvent::DownloadDone { label_name, result } => {
                    if let Some(b) = self.browser.as_mut() {
                        b.busy_text = None;
                    }
                    match result {
                        Ok((lib_name, saved_path, summary)) => {
                            if let Some(b) = self.browser.as_mut() {
                                b.last_downloaded_path = Some(saved_path);
                            }
                            self.append_log(&lib_name, summary.clone(), false);
                            self.push_toast(summary, ToastKind::Success);
                        }
                        Err(err) => {
                            let (lib_label, text) = match self.lang {
                                Lang::En => (
                                    "Cloud Download",
                                    format!("Failed to download \"{label_name}\": {err:#}"),
                                ),
                                Lang::Zh => (
                                    "云端下载",
                                    format!("下载「{label_name}」失败：{err:#}"),
                                ),
                            };
                            self.append_log(lib_label, text.clone(), true);
                            self.push_toast(text, ToastKind::Danger);
                        }
                    }
                }
                UiEvent::GcDone {
                    label,
                    clear_history,
                    result,
                } => {
                    self.gc_busy = false;
                    self.confirm_clear_all_history = false;
                    self.confirm_clear_lib_history = None;
                    match result {
                        Ok(res) => {
                            if let Some(me) = self.me.as_mut() {
                                me.usage = res.usage;
                            }
                            let freed_str = self.fmt_size(res.freed_bytes);
                            let msg = match (self.lang, clear_history) {
                                (Lang::En, true) => format!(
                                    "Cleared {} old snapshot(s), freed {freed_str}",
                                    res.cleared_commits,
                                ),
                                (Lang::Zh, true) => format!(
                                    "已清理 {} 条历史快照，释放 {freed_str}",
                                    res.cleared_commits,
                                ),
                                (Lang::En, false) => format!(
                                    "Reclaimed {freed_str} ({} object(s))",
                                    res.removed
                                ),
                                (Lang::Zh, false) => format!(
                                    "空间回收完成：释放 {freed_str}（清理 {} 个对象）",
                                    res.removed
                                ),
                            };
                            self.append_log(&label, msg.clone(), false);
                            self.push_toast(msg, ToastKind::Success);
                            self.refresh_account_and_libs_inner(true);
                            self.refresh_storage_detail();
                        }
                        Err(err) => {
                            let msg = match self.lang {
                                Lang::En => format!("Storage cleanup failed: {err:#}"),
                                Lang::Zh => format!("空间清理失败：{err:#}"),
                            };
                            self.append_log(&label, msg.clone(), true);
                            self.push_toast(msg, ToastKind::Danger);
                        }
                    }
                }
                UiEvent::StorageDetailLoaded(result) => {
                    self.loading_storage = false;
                    if let Ok(detail) = result {
                        self.storage_detail = Some(detail);
                    }
                }
                UiEvent::VerifyDone {
                    lib_id,
                    lib_name,
                    result,
                } => {
                    self.verifying_lib = None;
                    match result {
                        Ok(report) => {
                            let msg = match self.lang {
                                Lang::En => format!(
                                    "Verify complete: {} matched, {} mismatched, {} missing locally, {} missing on cloud",
                                    report.matched,
                                    report.mismatched.len(),
                                    report.missing_local.len(),
                                    report.missing_remote.len()
                                ),
                                Lang::Zh => format!(
                                    "核对完成：一致 {} 个，内容不一致 {} 个，本地缺失 {} 个，云端缺失 {} 个",
                                    report.matched,
                                    report.mismatched.len(),
                                    report.missing_local.len(),
                                    report.missing_remote.len()
                                ),
                            };
                            let is_clean = report.is_clean();
                            self.append_log(&lib_name, msg.clone(), !is_clean);
                            self.push_toast(
                                msg,
                                if is_clean {
                                    ToastKind::Success
                                } else {
                                    ToastKind::Normal
                                },
                            );
                            self.verify_dialog = Some((lib_id, lib_name, report));
                            self.open_verify_dialog_next = true;
                        }
                        Err(err) => {
                            let msg = match self.lang {
                                Lang::En => format!("Verify failed: {err:#}"),
                                Lang::Zh => format!("核对失败：{err:#}"),
                            };
                            self.append_log(&lib_name, msg.clone(), true);
                            self.push_toast(msg, ToastKind::Danger);
                        }
                    }
                }
                UiEvent::RedownloadDone { lib_name, result } => {
                    self.verifying_lib = None;
                    match result {
                        Ok(count) => {
                            let msg = match self.lang {
                                Lang::En => format!("Re-downloaded and verified {count} file(s)"),
                                Lang::Zh => format!("已重新下载并校验 {count} 个文件"),
                            };
                            self.append_log(&lib_name, msg.clone(), false);
                            self.push_toast(msg, ToastKind::Success);
                            self.verify_dialog = None;
                        }
                        Err(err) => {
                            let msg = match self.lang {
                                Lang::En => format!("Re-download failed: {err:#}"),
                                Lang::Zh => format!("重下失败：{err:#}"),
                            };
                            self.append_log(&lib_name, msg.clone(), true);
                            self.push_toast(msg, ToastKind::Danger);
                        }
                    }
                }
                UiEvent::ChangePasswordDone { result } => {
                    self.pwd_busy = false;
                    match result {
                        Ok(()) => {
                            self.pwd_old.clear();
                            self.pwd_new.clear();
                            self.pwd_confirm.clear();
                            self.pwd_err = None;
                            self.close_password_dialog_next = true;
                            self.push_toast(
                                self.lang.t(
                                    "Password updated. WebDAV clients must use the new password.",
                                    "密码已修改，WebDAV 客户端需使用新密码",
                                ),
                                ToastKind::Success,
                            );
                        }
                        Err(err) => {
                            self.pwd_err = Some(err.to_string());
                        }
                    }
                }
                UiEvent::ShareListLoaded {
                    lib_id,
                    path,
                    result,
                } => {
                    if let Some(st) = self.share_modal.as_mut()
                        && st.lib_id == lib_id
                        && st.path == path
                    {
                        st.loading = false;
                        match result {
                            Ok(resp) => {
                                st.caps = Some(resp.capabilities);
                                st.shares = resp.shares;
                                st.err = None;
                            }
                            Err(err) => {
                                st.err = Some(err.to_string());
                            }
                        }
                    }
                }
                UiEvent::ShareCreated {
                    lib_id,
                    path,
                    result,
                } => {
                    if let Some(st) = self.share_modal.as_mut()
                        && st.lib_id == lib_id
                        && st.path == path
                    {
                        st.busy = false;
                        match result {
                            Ok(link) => {
                                st.err = None;
                                st.shares.insert(0, link);
                                self.push_toast(
                                    self.lang.t("Share link created", "外链已生成"),
                                    ToastKind::Success,
                                );
                            }
                            Err(err) => {
                                st.err = Some(err.to_string());
                                self.push_toast(err.to_string(), ToastKind::Danger);
                            }
                        }
                    }
                }
                UiEvent::ShareRevoked { id, result } => {
                    if let Some(st) = self.share_modal.as_mut() {
                        st.busy = false;
                    }
                    match result {
                        Ok(()) => {
                            if let Some(st) = self.share_modal.as_mut() {
                                st.shares.retain(|s| s.id != id);
                            }
                            self.shares_hub.shares.retain(|s| s.id != id);
                            if self
                                .shares_hub
                                .last_uploaded
                                .as_ref()
                                .is_some_and(|s| s.id == id)
                            {
                                self.shares_hub.last_uploaded = None;
                            }
                            self.push_toast(
                                self.lang.t("Share link revoked", "外链已撤销"),
                                ToastKind::Success,
                            );
                        }
                        Err(err) => {
                            self.push_toast(err.to_string(), ToastKind::Danger);
                        }
                    }
                }
                UiEvent::SharesHubLoaded { result } => {
                    self.shares_hub.loading = false;
                    match result {
                        Ok((shares_resp, tok_resp)) => {
                            self.shares_hub.caps = Some(shares_resp.capabilities);
                            self.shares_hub.shares = shares_resp.shares;
                            self.shares_hub.tokens = tok_resp.tokens;
                            self.shares_hub.err = None;
                        }
                        Err(err) => {
                            self.shares_hub.err = Some(err.to_string());
                        }
                    }
                }
                UiEvent::ImageTokenCreated { result } => {
                    self.shares_hub.creating_token = false;
                    match result {
                        Ok(created) => {
                            self.shares_hub.last_token = Some(created.token);
                            self.shares_hub.tokens.insert(0, created.token_info);
                            self.shares_hub.err = None;
                            self.push_toast(
                                self.lang.t("Upload token created", "上传令牌已生成"),
                                ToastKind::Success,
                            );
                        }
                        Err(err) => {
                            self.shares_hub.err = Some(err.to_string());
                            self.push_toast(err.to_string(), ToastKind::Danger);
                        }
                    }
                }
                UiEvent::ImageTokenRevoked { id, result } => {
                    match result {
                        Ok(()) => {
                            self.shares_hub.tokens.retain(|tk| tk.id != id);
                            self.push_toast(
                                self.lang.t("Token revoked", "令牌已撤销"),
                                ToastKind::Success,
                            );
                        }
                        Err(err) => {
                            self.push_toast(err.to_string(), ToastKind::Danger);
                        }
                    }
                }
                UiEvent::ImageUploaded { lib_id, result } => {
                    self.shares_hub.uploading = false;
                    match result {
                        Ok(resp) => {
                            self.shares_hub.err = None;
                            self.shares_hub.shares.insert(0, resp.share.clone());
                            self.shares_hub.last_uploaded = Some(resp.share);
                            self.push_toast(
                                self.lang.t("Image uploaded", "图片上传成功"),
                                ToastKind::Success,
                            );
                            if self.browser.as_ref().is_some_and(|b| b.library.id == lib_id) {
                                self.refresh_browser_dir();
                            }
                        }
                        Err(err) => {
                            self.shares_hub.err = Some(err.to_string());
                            self.push_toast(err.to_string(), ToastKind::Danger);
                        }
                    }
                }
            }
        }
    }

    fn push_toast(&mut self, msg: impl Into<String>, kind: ToastKind) {
        self.pending_toasts.push((msg.into(), kind));
    }

    fn effective_theme(&self, ui: &Ui<'_>) -> ThemeMode {
        ThemeMode::resolve(self.saved_theme.map(ThemeMode::code), ui.theme().is_dark())
    }

    fn toggle_language(&mut self) {
        self.set_language(self.lang.toggle());
    }

    fn set_language(&mut self, lang: Lang) {
        if self.lang == lang {
            return;
        }
        self.lang = lang;
        self.config.language = Some(self.lang.code().to_string());
        let _ = self.config.save(&self.config_dir);
        self.pending_locale = Some(lang_to_locale(self.lang));
        self.apply_watchers();
    }

    /// `None` follows the system appearance.
    fn set_theme_choice(&mut self, choice: Option<ThemeMode>) {
        if self.saved_theme == choice {
            return;
        }
        self.saved_theme = choice;
        self.config.theme = choice.map(|m| m.code().to_string());
        let _ = self.config.save(&self.config_dir);
        self.pending_appearance = Some(choice.map_or(Appearance::System, ThemeMode::appearance));
    }

    fn fmt_size(&self, n: u64) -> String {
        fmt_bytes_mode(n, self.config.mac_display)
    }

    fn set_mac_display(&mut self, enabled: bool) {
        if self.config.mac_display == enabled {
            return;
        }
        self.config.mac_display = enabled;
        let _ = self.config.save(&self.config_dir);
    }

    fn set_launch_at_login(&mut self, enabled: bool) {
        if self.launch_at_login == enabled {
            return;
        }
        match crate::autostart::set_enabled(enabled) {
            Ok(()) => {
                self.launch_at_login = enabled;
                let msg = if enabled {
                    self.lang.t(
                        "Launch at login enabled",
                        "已开启开机自动启动",
                    )
                } else {
                    self.lang.t(
                        "Launch at login disabled",
                        "已关闭开机自动启动",
                    )
                };
                self.push_toast(msg, ToastKind::Success);
            }
            Err(err) => {
                self.launch_at_login = crate::autostart::is_enabled();
                let prefix = self.lang.t(
                    "Failed to update launch at login: ",
                    "更新开机自启设置失败：",
                );
                self.push_toast(format!("{prefix}{err:#}"), ToastKind::Danger);
            }
        }
    }

    fn toggle_theme(&mut self, current: ThemeMode) {
        let next = current.toggle();
        self.saved_theme = Some(next);
        self.config.theme = Some(next.code().to_string());
        let _ = self.config.save(&self.config_dir);
        self.pending_appearance = Some(next.appearance());
    }

    fn current_webdav_url(&self) -> String {
        if let Some(m) = &self.me {
            return m.webdav_url.clone();
        }
        let server = self
            .config
            .account
            .as_ref()
            .map(|a| a.server_url.trim_end_matches('/'))
            .unwrap_or("");
        format!("{server}/dav")
    }

    fn current_api(&self) -> Option<ApiClient> {
        let acct = self.config.account.as_ref()?;
        ApiClient::new(&acct.server_url, Some(acct.token.clone()))
            .ok()
            .map(|c| c.with_language(self.lang.accept_language()))
    }

    fn apply_watchers(&self) {
        let Some(acct) = self.config.account.as_ref() else {
            self.manager.stop_all();
            return;
        };
        let Some(api) = self.current_api() else {
            return;
        };
        self.manager.reconcile(
            api,
            self.config_dir.clone(),
            acct.device_id.clone(),
            acct.device_name.clone(),
            &self.config.bindings,
            self.global_paused,
        );
    }

    fn submit_auth(&mut self) {
        if self.auth_busy {
            return;
        }
        let server_url = self.server_text.trim().trim_end_matches('/').to_string();
        let username = self.user_text.trim().to_string();
        let password = self.pass_text.clone();

        if server_url.is_empty()
            || (!server_url.starts_with("http://") && !server_url.starts_with("https://"))
        {
            self.auth_error = Some(
                self.lang
                    .t(
                        "Server URL must start with http:// or https://",
                        "服务器地址必须以 http:// 或 https:// 开头",
                    )
                    .into(),
            );
            return;
        }
        if username.is_empty() || password.len() < 6 {
            self.auth_error = Some(
                self.lang
                    .t(
                        "Please enter a username and a password of at least 6 characters",
                        "请输入用户名和至少 6 位密码",
                    )
                    .into(),
            );
            return;
        }

        self.auth_busy = true;
        self.auth_error = None;

        let register_mode = self.register_mode;
        let accept_lang = self.lang.accept_language().to_string();
        let device_id = new_device_id();
        let device_name = default_device_name();
        let tx = self.tx.clone();
        let waker = self.waker.clone();

        self.rt.spawn(async move {
            let result = if register_mode {
                ApiClient::register_with_lang(
                    &server_url,
                    &username,
                    &password,
                    &username,
                    &device_id,
                    &device_name,
                    Some(&accept_lang),
                )
                .await
            } else {
                ApiClient::login_with_lang(
                    &server_url,
                    &username,
                    &password,
                    &device_id,
                    &device_name,
                    Some(&accept_lang),
                )
                .await
            };
            send_event(
                &tx,
                &waker,
                UiEvent::AuthDone {
                    server_url,
                    device_id,
                    device_name,
                    result,
                },
            );
        });
    }

    fn logout(&mut self, ui: &mut Ui<'_>) {
        self.manager.stop_all();
        if let Some(api) = self.current_api() {
            self.rt.spawn(async move {
                let _ = api.logout().await;
            });
        }
        self.config.account = None;
        let _ = self.config.save(&self.config_dir);
        self.me = None;
        self.libraries.clear();
        self.statuses.clear();
        self.loading_libs = false;
        self.refresh_queued = None;
        self.browser = None;
        self.gc_busy = false;
        self.loading_storage = false;
        self.storage_detail = None;
        self.confirm_clear_all_history = false;
        self.confirm_clear_lib_history = None;
        self.pwd_old.clear();
        self.pwd_new.clear();
        self.pwd_confirm.clear();
        self.pwd_err = None;
        self.pwd_busy = false;
        self.share_modal = None;
        self.shares_hub = SharesHubState::default();
        ui.close_dialog(DLG_NAME);
        ui.close_dialog(DLG_DOWNLOAD);
        ui.close_dialog(DLG_STORAGE);
        ui.close_dialog(DLG_SETTINGS);
        ui.close_dialog(DLG_PASSWORD);
        ui.close_dialog(DLG_SHARE);
        ui.close_dialog(DLG_SHARES_HUB);
    }

    fn append_log(
        &mut self,
        library_name: impl Into<String>,
        message: impl Into<String>,
        is_error: bool,
    ) {
        self.logs.insert(
            0,
            LogItem {
                time_text: fmt_clock(now_ms()),
                library_name: library_name.into(),
                content: LogContent::Text(message.into()),
                is_error,
            },
        );
        if self.logs.len() > 100 {
            self.logs.truncate(100);
        }
    }

    fn refresh_account_and_libs(&mut self) {
        self.refresh_account_and_libs_inner(false);
    }

    fn refresh_account_and_libs_inner(&mut self, silent: bool) {
        let Some(acct) = self.config.account.as_ref() else {
            return;
        };
        let Some(api) = self.current_api() else {
            return;
        };
        if self.loading_libs {
            self.refresh_queued = Some(self.refresh_queued.map_or(silent, |prev| prev && silent));
            return;
        }
        let token = acct.token.clone();
        self.loading_libs = true;

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = async {
                let me = api.me().await?;
                let libs = api.list_libraries().await?;
                Ok::<_, anyhow::Error>((me, libs))
            }
            .await;
            send_event(
                &tx,
                &waker,
                UiEvent::RefreshDone {
                    token,
                    silent,
                    result,
                },
            );
        });
    }

    fn open_name_dialog(&mut self, kind: NameDialogKind) {
        self.name_dialog_kind = kind;
        self.name_dialog_text.clear();
        self.open_name_dialog_next = true;
    }

    fn submit_name_dialog(&mut self, ui: &mut Ui<'_>) {
        match self.name_dialog_kind {
            NameDialogKind::CreateLibrary => self.create_library(ui),
            NameDialogKind::CreateFolder => self.create_remote_folder(ui),
        }
    }

    fn create_library(&mut self, ui: &mut Ui<'_>) {
        let name = self.name_dialog_text.trim().to_string();
        if name.is_empty() {
            self.push_toast(
                self.lang.t("Please enter a library name", "请输入资料库名称"),
                ToastKind::Danger,
            );
            return;
        }
        if !valid_name(&name) {
            self.push_toast(
                self.lang.t(
                    "Invalid library name (cannot contain / \\ or illegal characters)",
                    "资料库名称不合法（不能包含 / \\ 等非法字符）",
                ),
                ToastKind::Danger,
            );
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        ui.close_dialog(DLG_NAME);
        self.name_dialog_text.clear();

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.create_library(&name).await;
            send_event(&tx, &waker, UiEvent::CreateLibraryDone { name, result });
        });
    }

    fn start_pick_folder_for_library(&mut self, lib: LibraryInfo, ui: &mut Ui<'_>) {
        let title = match self.lang {
            Lang::En => format!("Choose a local sync folder for \"{}\"", lib.name),
            Lang::Zh => format!("选择「{}」的本地同步文件夹", lib.name),
        };
        self.pending_bind_lib = Some(lib);
        ui.show_file_dialog(FD_BIND_FOLDER, FileDialog::open_folder().title(title));
    }

    fn bind_library_to_dir(&mut self, lib: LibraryInfo, local_dir: PathBuf) {
        self.config.bindings.retain(|b| b.library_id != lib.id);
        self.config.bindings.push(SyncBinding {
            library_id: lib.id.clone(),
            library_name: lib.name.clone(),
            local_dir: local_dir.clone(),
            mode: SyncMode::Bidirectional,
            paused: false,
        });
        let _ = self.config.save(&self.config_dir);
        self.apply_watchers();
        let msg = match self.lang {
            Lang::En => format!(
                "Linked \"{}\" → {}, starting auto-sync",
                lib.name,
                local_dir.display()
            ),
            Lang::Zh => format!(
                "已绑定「{}」→ {}，开始自动同步",
                lib.name,
                local_dir.display()
            ),
        };
        self.push_toast(msg, ToastKind::Success);
    }

    fn toggle_binding_pause(&mut self, lib_id: &str) {
        if let Some(b) = self.config.bindings.iter_mut().find(|b| b.library_id == lib_id) {
            b.paused = !b.paused;
            let _ = self.config.save(&self.config_dir);
            self.apply_watchers();
        }
    }

    fn unbind_library(&mut self, lib_id: &str) {
        self.config.bindings.retain(|b| b.library_id != lib_id);
        SyncState::remove(&self.config_dir, lib_id);
        self.statuses.remove(lib_id);
        let _ = self.config.save(&self.config_dir);
        self.apply_watchers();
        self.push_toast(
            self.lang.t(
                "Unlinked local sync folder (both local and cloud files are preserved)",
                "已解除本地同步绑定（本地与云端文件均已保留）",
            ),
            ToastKind::Normal,
        );
    }

    fn set_global_auto_sync(&mut self, enabled: bool) {
        let paused = !enabled;
        if self.global_paused == paused {
            return;
        }
        self.global_paused = paused;
        self.apply_watchers();
        let msg = if self.global_paused {
            self.lang.t("Auto-sync paused globally", "已全局暂停自动同步")
        } else {
            self.lang.t("Auto-sync resumed", "已恢复自动同步")
        };
        self.push_toast(msg, ToastKind::Normal);
    }

    fn sync_all_linked(&mut self) {
        if self.config.bindings.is_empty() {
            self.push_toast(
                self.lang.t(
                    "No linked libraries to sync",
                    "暂无已绑定本地目录的资料库",
                ),
                ToastKind::Normal,
            );
            return;
        }
        let mut resumed_any = false;
        for b in &mut self.config.bindings {
            if b.paused {
                b.paused = false;
                resumed_any = true;
            }
        }
        if resumed_any {
            let _ = self.config.save(&self.config_dir);
            self.apply_watchers();
        } else {
            self.manager.trigger_all();
        }
        self.push_toast(
            self.lang.t(
                "Triggered sync for all linked libraries",
                "已触发全部已绑定资料库同步",
            ),
            ToastKind::Normal,
        );
    }

    // ---- Cloud file browser actions ----

    fn open_cloud_browser(&mut self, lib: LibraryInfo, ui: &mut Ui<'_>) {
        ui.close_dialog(DLG_NAME);
        self.search_text.clear();
        self.rename_text.clear();
        self.browser = Some(CloudBrowserState {
            library: lib,
            path: String::new(),
            items: Vec::new(),
            search_query: None,
            search_truncated: false,
            loading: true,
            error: None,
            busy_text: None,
            renaming_path: None,
            confirm_delete: None,
            last_downloaded_path: None,
        });
        self.refresh_browser_dir();
    }

    fn close_cloud_browser(&mut self, ui: &mut Ui<'_>) {
        self.browser = None;
        ui.close_dialog(DLG_NAME);
        self.search_text.clear();
        self.refresh_account_and_libs();
    }

    fn navigate_browser_path(&mut self, path: String) {
        if let Some(browser) = self.browser.as_mut() {
            browser.path = path;
            browser.search_query = None;
            browser.search_truncated = false;
            browser.renaming_path = None;
            browser.confirm_delete = None;
            browser.error = None;
        }
        self.search_text.clear();
        self.refresh_browser_dir();
    }

    fn submit_browser_search(&mut self) {
        let q = self.search_text.trim().to_string();
        if let Some(browser) = self.browser.as_mut() {
            browser.search_query = if q.is_empty() { None } else { Some(q) };
            browser.search_truncated = false;
            browser.renaming_path = None;
            browser.confirm_delete = None;
            browser.error = None;
        }
        self.refresh_browser_dir();
    }

    fn clear_browser_search(&mut self) {
        self.search_text.clear();
        if let Some(browser) = self.browser.as_mut() {
            browser.search_query = None;
            browser.search_truncated = false;
            browser.renaming_path = None;
            browser.confirm_delete = None;
            browser.error = None;
        }
        self.refresh_browser_dir();
    }

    fn refresh_browser_dir(&mut self) {
        let Some(api) = self.current_api() else {
            return;
        };
        let Some(browser) = self.browser.as_mut() else {
            return;
        };
        let lib_id = browser.library.id.clone();
        let req_path = browser.path.clone();
        let req_query = browser.search_query.clone();
        browser.loading = true;
        browser.error = None;

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = match &req_query {
                Some(query) => api
                    .search_entries(&lib_id, &req_path, query, 200)
                    .await
                    .map(|r| (r.items, r.truncated)),
                None => api.list_dir(&lib_id, &req_path).await.map(|r| {
                    let items = r
                        .items
                        .into_iter()
                        .map(|it| SearchItem {
                            path: join_remote_path(&req_path, &it.name),
                            name: it.name,
                            kind: it.kind,
                            sha: it.sha,
                            size: it.size,
                            mtime: it.mtime,
                            chunks: it.chunks,
                        })
                        .collect();
                    (items, false)
                }),
            };
            send_event(
                &tx,
                &waker,
                UiEvent::BrowserLoaded {
                    lib_id,
                    path: req_path,
                    query: req_query,
                    result,
                },
            );
        });
    }

    fn create_remote_folder(&mut self, ui: &mut Ui<'_>) {
        let name = self.name_dialog_text.trim().to_string();
        if name.is_empty() {
            self.push_toast(
                self.lang.t("Please enter a folder name", "请输入文件夹名称"),
                ToastKind::Danger,
            );
            return;
        }
        if !valid_name(&name) {
            self.push_toast(
                self.lang.t(
                    "Invalid folder name (cannot contain / \\ or illegal characters)",
                    "文件夹名称不合法（不能包含 / \\ 等非法字符）",
                ),
                ToastKind::Danger,
            );
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        let lang = self.lang;
        let Some(browser) = self.browser.as_mut() else {
            return;
        };
        if browser.busy_text.is_some() {
            self.push_toast(
                lang.t(
                    "A transfer is in progress, please wait",
                    "当前有传输任务进行中，请稍候",
                ),
                ToastKind::Normal,
            );
            return;
        }
        let lib_id = browser.library.id.clone();
        let lib_name = browser.library.name.clone();
        let target = join_remote_path(&browser.path, &name);
        browser.busy_text = Some(match lang {
            Lang::En => format!("Creating folder \"{name}\"..."),
            Lang::Zh => format!("正在新建文件夹「{name}」..."),
        });
        ui.close_dialog(DLG_NAME);
        self.name_dialog_text.clear();

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.create_dir(&lib_id, &target, false).await.map(|_| ());
            send_event(
                &tx,
                &waker,
                UiEvent::CreateFolderDone {
                    lib_id,
                    lib_name,
                    name,
                    target,
                    result,
                },
            );
        });
    }

    fn start_rename(&mut self, full_path: String, current_name: String) {
        if let Some(browser) = self.browser.as_mut() {
            browser.renaming_path = Some(full_path);
            browser.confirm_delete = None;
        }
        self.rename_text = current_name;
    }

    fn cancel_rename(&mut self) {
        if let Some(browser) = self.browser.as_mut() {
            browser.renaming_path = None;
        }
        self.rename_text.clear();
    }

    fn submit_rename(&mut self) {
        let new_name = self.rename_text.trim().to_string();
        if !valid_name(&new_name) {
            self.push_toast(
                self.lang.t(
                    "Invalid name (cannot be empty or contain / \\ or illegal characters)",
                    "名称不合法（不能为空，不能包含 / \\ 等非法字符）",
                ),
                ToastKind::Danger,
            );
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        let lang = self.lang;
        let Some(browser) = self.browser.as_mut() else {
            return;
        };
        let Some(from_path) = browser.renaming_path.clone() else {
            return;
        };
        let parent = parent_remote_path(&from_path);
        let to_path = join_remote_path(&parent, &new_name);
        if to_path == from_path {
            browser.renaming_path = None;
            return;
        }
        let lib_id = browser.library.id.clone();
        let lib_name = browser.library.name.clone();
        browser.busy_text = Some(match lang {
            Lang::En => format!("Renaming to \"{new_name}\"..."),
            Lang::Zh => format!("正在重命名为「{new_name}」..."),
        });

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api
                .rename_entry(&lib_id, &from_path, &to_path, false)
                .await
                .map(|_| ());
            send_event(
                &tx,
                &waker,
                UiEvent::RenameDone {
                    lib_id,
                    lib_name,
                    from_path,
                    to_path,
                    new_name,
                    result,
                },
            );
        });
    }

    fn is_invalid_move_target(
        src_lib_id: &str,
        src_path: &str,
        src_is_dir: bool,
        dst_lib_id: &str,
        dst_dir: &str,
    ) -> Option<&'static str> {
        if src_lib_id == dst_lib_id {
            if dst_dir == parent_remote_path(src_path) {
                return Some("same");
            }
            if src_is_dir
                && (dst_dir == src_path
                    || dst_dir
                        .strip_prefix(src_path)
                        .is_some_and(|rest| rest.starts_with('/')))
            {
                return Some("self");
            }
        }
        None
    }

    fn open_move_dialog(&mut self, src_path: String, src_name: String, src_is_dir: bool) {
        let Some(b) = self.browser.as_ref() else {
            return;
        };
        let src_lib_id = b.library.id.clone();
        let src_lib_name = b.library.name.clone();
        let initial_dir = parent_remote_path(&src_path);
        self.move_dialog = Some(MoveDialogState {
            src_lib_id: src_lib_id.clone(),
            src_lib_name,
            src_path,
            src_name,
            src_is_dir,
            dst_lib_id: src_lib_id.clone(),
            dst_dir: initial_dir.clone(),
            loading: true,
            error: None,
            dirs: Vec::new(),
        });
        self.open_move_dialog_next = true;
        self.load_move_dialog_dirs(src_lib_id, initial_dir);
    }

    fn load_move_dialog_dirs(&mut self, dst_lib_id: String, dst_dir: String) {
        let Some(api) = self.current_api() else {
            return;
        };
        if let Some(m) = self.move_dialog.as_mut() {
            m.dst_lib_id = dst_lib_id.clone();
            m.dst_dir = dst_dir.clone();
            m.loading = true;
            m.error = None;
            m.dirs.clear();
        }
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.list_dir(&dst_lib_id, &dst_dir).await.map(|r| r.items);
            send_event(
                &tx,
                &waker,
                UiEvent::MoveListLoaded {
                    dst_lib_id,
                    dst_dir,
                    result,
                },
            );
        });
    }

    fn execute_move_entry(
        &mut self,
        src_lib_id: String,
        src_lib_name: String,
        from_path: String,
        name: String,
        is_dir: bool,
        dst_lib_id: String,
        dst_dir: String,
    ) {
        if Self::is_invalid_move_target(&src_lib_id, &from_path, is_dir, &dst_lib_id, &dst_dir)
            .is_some()
        {
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        let lang = self.lang;
        let Some(browser) = self.browser.as_mut() else {
            return;
        };
        if browser.busy_text.is_some() {
            self.push_toast(
                lang.t(
                    "A transfer is in progress, please wait",
                    "当前有传输任务进行中，请稍候",
                ),
                ToastKind::Normal,
            );
            return;
        }
        let to_path = join_remote_path(&dst_dir, &name);
        let dst_lib_name = self
            .libraries
            .iter()
            .find(|l| l.id == dst_lib_id)
            .map(|l| l.name.clone())
            .unwrap_or_else(|| dst_lib_id.clone());
        browser.busy_text = Some(match lang {
            Lang::En => format!("Moving \"{name}\"..."),
            Lang::Zh => format!("正在移动「{name}」..."),
        });

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let opt_dst = if dst_lib_id == src_lib_id {
                None
            } else {
                Some(dst_lib_id.as_str())
            };
            let result = api
                .move_entry(&src_lib_id, &from_path, opt_dst, &to_path, false)
                .await
                .map(|_| ());
            send_event(
                &tx,
                &waker,
                UiEvent::MoveDone {
                    src_lib_id,
                    src_lib_name,
                    dst_lib_id,
                    dst_lib_name,
                    from_path,
                    to_path,
                    name,
                    dst_dir,
                    result,
                },
            );
        });
    }

    fn execute_delete_entry(&mut self, full_path: String, name: String) {
        let Some(api) = self.current_api() else {
            return;
        };
        let lang = self.lang;
        let Some(browser) = self.browser.as_mut() else {
            return;
        };
        if browser.busy_text.is_some() {
            self.push_toast(
                lang.t(
                    "A transfer is in progress, please wait",
                    "当前有传输任务进行中，请稍候",
                ),
                ToastKind::Normal,
            );
            return;
        }
        let lib_id = browser.library.id.clone();
        let lib_name = browser.library.name.clone();
        browser.confirm_delete = None;
        browser.busy_text = Some(match lang {
            Lang::En => format!("Deleting \"{name}\"..."),
            Lang::Zh => format!("正在删除「{name}」..."),
        });

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.delete_entry(&lib_id, &full_path).await.map(|_| ());
            send_event(
                &tx,
                &waker,
                UiEvent::DeleteDone {
                    lib_id,
                    lib_name,
                    full_path,
                    name,
                    result,
                },
            );
        });
    }

    fn upload_local_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        let lang = self.lang;
        let Some(browser) = self.browser.as_mut() else {
            return;
        };
        if browser.busy_text.is_some() {
            self.push_toast(
                lang.t(
                    "An upload or download is already in progress, please wait",
                    "当前已有上传或下载任务进行中，请等待完成",
                ),
                ToastKind::Normal,
            );
            return;
        }
        let lib_id = browser.library.id.clone();
        let lib_name = browser.library.name.clone();
        let remote_dir = browser.path.clone();
        browser.busy_text = Some(match lang {
            Lang::En => format!("Preparing to upload {} item(s)...", paths.len()),
            Lang::Zh => format!("准备上传 {} 项...", paths.len()),
        });

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result: anyhow::Result<usize> = async {
                let mut total_files = 0usize;
                let count = paths.len();
                for (idx, local_path) in paths.into_iter().enumerate() {
                    let Some(name) = local_path.file_name().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    if !valid_name(name) {
                        continue;
                    }
                    let target = join_remote_path(&remote_dir, name);
                    if local_path.is_dir() {
                        send_event(
                            &tx,
                            &waker,
                            UiEvent::UploadProgress(match lang {
                                Lang::En => {
                                    format!("Uploading folder {name} ({}/{count})...", idx + 1)
                                }
                                Lang::Zh => {
                                    format!("正在上传文件夹 {name} ({}/{count})...", idx + 1)
                                }
                            }),
                        );
                        let tx_cb = tx.clone();
                        let waker_cb = waker.clone();
                        let n = api
                            .upload_dir(&lib_id, &target, &local_path, |rel| {
                                send_event(
                                    &tx_cb,
                                    &waker_cb,
                                    UiEvent::UploadProgress(match lang {
                                        Lang::En => format!("Uploading {rel}..."),
                                        Lang::Zh => format!("正在上传 {rel}..."),
                                    }),
                                );
                            })
                            .await?;
                        total_files += n;
                    } else if local_path.is_file() {
                        send_event(
                            &tx,
                            &waker,
                            UiEvent::UploadProgress(match lang {
                                Lang::En => format!("Uploading {name} ({}/{count})...", idx + 1),
                                Lang::Zh => format!("正在上传 {name} ({}/{count})...", idx + 1),
                            }),
                        );
                        api.upload_file(&lib_id, &target, &local_path, true).await?;
                        total_files += 1;
                    }
                }
                Ok(total_files)
            }
            .await;
            send_event(
                &tx,
                &waker,
                UiEvent::UploadDone {
                    lib_id,
                    lib_name,
                    remote_dir,
                    result,
                },
            );
        });
    }

    // ---- Download directory dialog & download actions ----

    fn request_download(&mut self, target: DownloadTarget) {
        if let Some(b) = self.browser.as_ref()
            && b.busy_text.is_some()
        {
            self.push_toast(
                self.lang.t(
                    "An upload or download is already in progress, please wait",
                    "当前已有上传或下载任务进行中，请等待完成",
                ),
                ToastKind::Normal,
            );
            return;
        }
        if let Some(dir) = self.config.download_dir.clone() {
            self.start_download_into(target, dir);
        } else {
            self.download_dialog = DownloadDialogState {
                target: Some(target),
                chosen_dir: fallback_download_dir(),
                remember_default: false,
            };
            self.open_download_dialog_next = true;
        }
    }

    fn open_download_dir_settings(&mut self) {
        let initial_dir = self
            .config
            .download_dir
            .clone()
            .unwrap_or_else(fallback_download_dir);
        self.download_dialog = DownloadDialogState {
            target: None,
            chosen_dir: initial_dir,
            remember_default: true,
        };
        self.open_download_dialog_next = true;
    }

    fn confirm_download_dialog(&mut self, ui: &mut Ui<'_>) {
        let dlg = self.download_dialog.clone();
        ui.close_dialog(DLG_DOWNLOAD);
        if dlg.remember_default || dlg.target.is_none() {
            self.config.download_dir = Some(dlg.chosen_dir.clone());
            let _ = self.config.save(&self.config_dir);
            if dlg.target.is_none() {
                let msg = match self.lang {
                    Lang::En => {
                        format!("Default download folder set to {}", dlg.chosen_dir.display())
                    }
                    Lang::Zh => format!("已将默认下载目录设为 {}", dlg.chosen_dir.display()),
                };
                self.push_toast(msg, ToastKind::Success);
                return;
            }
        }
        if let Some(target) = dlg.target {
            self.start_download_into(target, dlg.chosen_dir);
        }
    }

    fn clear_default_download_dir(&mut self, ui: &mut Ui<'_>) {
        self.config.download_dir = None;
        let _ = self.config.save(&self.config_dir);
        ui.close_dialog(DLG_DOWNLOAD);
        self.push_toast(
            self.lang.t(
                "Reset to ask for save location on every download",
                "已恢复为每次下载时询问保存位置",
            ),
            ToastKind::Normal,
        );
    }

    fn start_download_into(&mut self, target: DownloadTarget, dest_dir: PathBuf) {
        let Some(api) = self.current_api() else {
            return;
        };
        let lang = self.lang;
        let label_name = target.display_name().to_string();
        if let Some(browser) = self.browser.as_mut() {
            browser.busy_text = Some(match lang {
                Lang::En => format!("Downloading \"{label_name}\"..."),
                Lang::Zh => format!("正在下载「{label_name}」..."),
            });
        }

        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result: anyhow::Result<(String, PathBuf, String)> = async {
                match target {
                    DownloadTarget::File {
                        library_id,
                        library_name,
                        remote_path,
                        name,
                    } => {
                        let save_path = unique_local_path(&dest_dir, &name);
                        let bytes = api
                            .download_file_to(&library_id, &remote_path, &save_path)
                            .await?;
                        let summary = match lang {
                            Lang::En => format!(
                                "Downloaded \"{name}\" ({}) → {}",
                                fmt_bytes(bytes),
                                save_path.display()
                            ),
                            Lang::Zh => format!(
                                "已下载「{name}」({}) → {}",
                                fmt_bytes(bytes),
                                save_path.display()
                            ),
                        };
                        Ok((library_name, save_path, summary))
                    }
                    DownloadTarget::Dir {
                        library_id,
                        library_name,
                        remote_path,
                        name,
                    } => {
                        let save_dir = unique_local_path(&dest_dir, &name);
                        let tx_cb = tx.clone();
                        let waker_cb = waker.clone();
                        let count = api
                            .download_dir_to(&library_id, &remote_path, &save_dir, |rel| {
                                send_event(
                                    &tx_cb,
                                    &waker_cb,
                                    UiEvent::DownloadProgress(match lang {
                                        Lang::En => format!("Downloading {rel}..."),
                                        Lang::Zh => format!("正在下载 {rel}..."),
                                    }),
                                );
                            })
                            .await?;
                        let summary = match lang {
                            Lang::En => format!(
                                "Downloaded folder \"{name}\" ({count} file(s)) → {}",
                                save_dir.display()
                            ),
                            Lang::Zh => format!(
                                "已下载文件夹「{name}」（共 {count} 个文件）→ {}",
                                save_dir.display()
                            ),
                        };
                        Ok((library_name, save_dir, summary))
                    }
                }
            }
            .await;
            send_event(&tx, &waker, UiEvent::DownloadDone { label_name, result });
        });
    }

    // ---- Rendering ----

    fn poll_file_dialogs(&mut self, ui: &Ui<'_>) {
        if let Some([dir]) = ui.file_dialog_result(FD_BIND_FOLDER) {
            let dir = dir.clone();
            if let Some(lib) = self.pending_bind_lib.take() {
                self.bind_library_to_dir(lib, dir);
            }
        }
        if let Some(paths) = ui.file_dialog_result(FD_UPLOAD_FILES) {
            self.upload_local_paths(paths.to_vec());
        }
        if let Some(paths) = ui.file_dialog_result(FD_UPLOAD_FOLDER) {
            self.upload_local_paths(paths.to_vec());
        }
        if let Some([dir]) = ui.file_dialog_result(FD_PICK_DL_DIR) {
            self.download_dialog.chosen_dir = dir.clone();
        }
        if let Some(paths) = ui.file_dialog_result(FD_UPLOAD_IMAGE)
            && let Some(first) = paths.first()
        {
            self.start_image_upload(first.clone());
        }
    }

    fn flush_pending_ui_state(&mut self, ui: &mut Ui<'_>) {
        if let Some(appearance) = self.pending_appearance.take() {
            ui.set_appearance(appearance);
        }
        if let Some(locale) = self.pending_locale.take() {
            ui.set_locale(locale);
        }
        if std::mem::take(&mut self.open_name_dialog_next) {
            ui.open_dialog(DLG_NAME);
        }
        if std::mem::take(&mut self.open_move_dialog_next) {
            ui.open_dialog(DLG_MOVE);
        }
        if std::mem::take(&mut self.open_download_dialog_next) {
            ui.open_dialog(DLG_DOWNLOAD);
        }
        if std::mem::take(&mut self.open_storage_dialog_next) {
            ui.open_dialog(DLG_STORAGE);
        }
        if std::mem::take(&mut self.open_settings_dialog_next) {
            self.launch_at_login = crate::autostart::is_enabled();
            ui.open_dialog(DLG_SETTINGS);
        }
        if std::mem::take(&mut self.open_password_dialog_next) {
            ui.open_dialog(DLG_PASSWORD);
        }
        if std::mem::take(&mut self.close_password_dialog_next) {
            ui.close_dialog(DLG_PASSWORD);
        }
        if std::mem::take(&mut self.open_speed_stats_dialog_next) {
            ui.open_dialog(DLG_SPEED_STATS);
        }
        if std::mem::take(&mut self.open_verify_dialog_next) {
            ui.open_dialog(DLG_VERIFY);
        }
        if std::mem::take(&mut self.open_share_dialog_next) {
            ui.open_dialog(DLG_SHARE);
        }
        if std::mem::take(&mut self.open_shares_hub_next) {
            ui.open_dialog(DLG_SHARES_HUB);
        }
        for (msg, kind) in self.pending_toasts.drain(..) {
            let toast = ui.toast(msg).duration(Duration::from_secs(3));
            match kind {
                ToastKind::Normal => drop(toast),
                ToastKind::Success => drop(toast.success()),
                ToastKind::Danger => drop(toast.danger()),
            }
        }
    }

    fn render_theme_and_lang_controls(&mut self, ui: &mut Ui<'_>, current_theme: ThemeMode) {
        let theme_label = if current_theme == ThemeMode::Dark {
            self.lang.t("☾ Dark", "☾ 深色")
        } else {
            self.lang.t("☀ Light", "☀ 浅色")
        };
        if ui.button(theme_label).outline().small().clicked() {
            self.toggle_theme(current_theme);
        }
        let lang_label = match self.lang {
            Lang::En => "EN / 中文",
            Lang::Zh => "中文 / EN",
        };
        if ui.button(lang_label).outline().small().clicked() {
            self.toggle_language();
        }
    }

    fn render_auth(&mut self, ui: &mut Ui<'_>, current_theme: ThemeMode, t: ThemePalette) {
        let lang = self.lang;
        ui.column()
            .fill()
            .bg(t.bg)
            .children(|ui| {
                render_title_bar(ui, t.bg);
                ui.column().fill().p(20).children(|ui| {
                    // Top-right theme, language & settings controls
                    ui.row()
                        .w_fill()
                        .justify_end()
                        .items_center()
                        .gap(8)
                        .children(|ui| {
                            self.render_theme_and_lang_controls(ui, current_theme);
                            if ui
                                .button(lang.t("Settings", "设置"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                self.open_settings_dialog_next = true;
                            }
                        });

                // Centered auth card
                ui.column()
                    .fill()
                    .center()
                    .children(|ui| {
                        ui.column()
                            .w(420)
                            .p(30)
                            .gap(14)
                            .bg(t.surface)
                            .border(1, t.border)
                            .rounded(20)
                            .shadow(18, 4, t.shadow)
                            .children(|ui| {
                                // Brand header
                                ui.column()
                                    .w_fill()
                                    .items_center()
                                    .gap(6)
                                    .pb(4)
                                    .children(|ui| {
                                        ui.image(brand_mark_bitmap()).size(58, 58);
                                        ui.title("CloudCove").text_size(22);
                                        ui.text(lang.t(
                                            "Private cloud desktop sync client (macOS / Windows)",
                                            "私有云盘桌面同步客户端（支持 macOS / Windows）",
                                        ))
                                        .text_sm()
                                        .muted();
                                    });

                                // Login / Register segmented switch
                                let mut mode = self.register_mode;
                                let changed = ui.segmented(&mut mode).w_fill().children(|seg| {
                                    seg.item(false, lang.t("Sign in", "登录账号"));
                                    seg.item(true, lang.t("Register", "注册新账号"));
                                });
                                if changed {
                                    self.register_mode = mode;
                                    self.auth_error = None;
                                }

                                let mut should_submit = false;

                                ui.column().w_fill().gap(6).children(|ui| {
                                    ui.text(lang.t("Server URL", "服务器地址"))
                                        .text_sm()
                                        .font_medium()
                                        .muted();
                                    if ui
                                        .text_input(&mut self.server_text)
                                        .placeholder("http://localhost:8787")
                                        .w_fill()
                                        .submitted()
                                    {
                                        should_submit = true;
                                    }
                                });

                                ui.column().w_fill().gap(6).children(|ui| {
                                    ui.text(lang.t("Username", "用户名"))
                                        .text_sm()
                                        .font_medium()
                                        .muted();
                                    if ui
                                        .text_input(&mut self.user_text)
                                        .placeholder(lang.t("Username", "用户名"))
                                        .w_fill()
                                        .submitted()
                                    {
                                        should_submit = true;
                                    }
                                });

                                ui.column().w_fill().gap(6).children(|ui| {
                                    ui.text(lang.t("Password", "密码"))
                                        .text_sm()
                                        .font_medium()
                                        .muted();
                                    if ui
                                        .text_input(&mut self.pass_text)
                                        .placeholder(lang.t(
                                            "Password (at least 6 chars)",
                                            "密码（至少 6 位）",
                                        ))
                                        .password()
                                        .revealable()
                                        .w_fill()
                                        .submitted()
                                    {
                                        should_submit = true;
                                    }
                                });

                                if let Some(err) = self.auth_error.clone() {
                                    ui.alert(err).danger();
                                }

                                let submit_label = if self.auth_busy {
                                    lang.t("Connecting to server...", "正在连接服务器...")
                                } else if self.register_mode {
                                    lang.t("Register & Sign in", "注册并登录")
                                } else {
                                    lang.t("Sign in", "登录")
                                };
                                if ui
                                    .button(submit_label)
                                    .primary()
                                    .large()
                                    .w_fill()
                                    .loading(self.auth_busy)
                                    .clicked()
                                {
                                    should_submit = true;
                                }

                                if should_submit {
                                    self.submit_auth();
                                }
                            });
                    });
                });
            });
    }

    fn render_workspace(&mut self, ui: &mut Ui<'_>, t: ThemePalette) {
        let lang = self.lang;
        let acct = self.config.account.clone().unwrap();
        let (storage_label, storage_tooltip) = match &self.me {
            Some(m) if m.storage == "r2" => (
                "R2",
                lang.t(
                    "Stores large files in Cloudflare R2 object storage; metadata lives in D1 / Durable Objects",
                    "使用 Cloudflare R2 对象存储保存大文件，元数据存于 D1 / Durable Objects",
                ),
            ),
            Some(m) if m.storage == "s3" => (
                "S3",
                lang.t(
                    "Stores large files in an external S3-compatible object store (e.g. Backblaze B2 / Oracle / MinIO); metadata lives in D1 / Durable Objects",
                    "使用外部 S3 兼容对象存储（如 Backblaze B2 / Oracle / MinIO）保存大文件，元数据存于 D1 / Durable Objects",
                ),
            ),
            Some(_) => (
                "DO Blobs",
                lang.t(
                    "Emulates object storage in Durable Objects SQLite (no-card test mode); enable R2 for long-term or heavy use",
                    "使用 Durable Objects SQLite 模拟对象存储（免绑卡测试模式），长期/大流量使用建议开启 R2",
                ),
            ),
            None => (
                "...",
                lang.t(
                    "Loading server storage backend info...",
                    "正在获取服务端存储后端信息...",
                ),
            ),
        };
        let storage = StorageBreakdown::from_usage(
            self.me.as_ref().map(|m| &m.usage),
            &self.libraries,
        );
        let (cur_frac, hist_frac) = storage.fractions();
        let quota_tooltip = match lang {
            Lang::En => format!(
                "Current files: {} · History & reclaimable: {} / {} (click to manage storage)",
                self.fmt_size(storage.current),
                self.fmt_size(storage.history),
                self.fmt_size(storage.quota),
            ),
            Lang::Zh => format!(
                "当前文件 {} · 历史与待回收 {} / 总配额 {}（点击管理空间）",
                self.fmt_size(storage.current),
                self.fmt_size(storage.history),
                self.fmt_size(storage.quota),
            ),
        };
        let global_speed = format_global_speed(&self.statuses);

        let bindings_by_id: HashMap<String, SyncBinding> = self
            .config
            .bindings
            .iter()
            .map(|b| (b.library_id.clone(), b.clone()))
            .collect();

        ui.column()
            .fill()
            .bg(t.bg)
            .children(|ui| {
                render_title_bar(ui, t.surface);
                // Top bar
                ui.row()
                    .w_fill()
                    .h(56)
                    .px(18)
                    .bg(t.surface)
                    .border(1, t.border)
                    .items_center()
                    .justify_between()
                    .gap(10)
                    .children(|ui| {
                        // Left brand & account summary
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(10)
                            .overflow_hidden()
                            .children(|ui| {
                                ui.image(brand_mark_bitmap()).size(34, 34);
                                ui.badge(storage_label).primary().tooltip(storage_tooltip);
                                ui.text(format!("{} · {}", acct.username, acct.server_url))
                                    .text_sm()
                                    .muted()
                                    .truncate();
                            });

                        // Right quota & actions
                        ui.row()
                            .items_center()
                            .gap(8)
                            .children(|ui| {
                                if let Some(speed) = &global_speed {
                                    ui.badge(speed).success();
                                }

                                // Quota pill (dual-segment bar + hover breakdown + click to manage)
                                let (_, quota_resp) = ui
                                    .row()
                                    .h(28)
                                    .px(10)
                                    .rounded_full()
                                    .bg(t.surface_low)
                                    .border(1, t.border)
                                    .hover(move |s| s.bg(t.hover).border(1, t.primary))
                                    .items_center()
                                    .gap(8)
                                    .children_with_response(|ui| {
                                        ui.text(format!(
                                            "{} / {}",
                                            self.fmt_size(storage.used),
                                            self.fmt_size(storage.quota)
                                        ))
                                        .text_size(11.5)
                                        .muted();
                                        render_storage_bar(ui, 68.0, 6.0, cur_frac, hist_frac, t);
                                    });
                                if quota_resp.hovered() {
                                    ui.set_cursor(CursorIcon::Pointer);
                                }
                                ui.tooltip(&quota_resp, &quota_tooltip);
                                if quota_resp.clicked() {
                                    self.open_storage_dialog();
                                }

                                if ui
                                    .button(lang.t("Shares", "外链与图床"))
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    self.open_shares_hub();
                                }

                                if ui
                                    .button(lang.t("Refresh", "刷新"))
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    self.refresh_account_and_libs();
                                    if self.browser.is_some() {
                                        self.refresh_browser_dir();
                                    }
                                }

                                if ui
                                    .button(lang.t("Settings", "设置"))
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    self.open_settings_dialog_next = true;
                                }
                            });
                    });

                // Main body (library list or cloud file browser)
                if self.browser.is_some() {
                    self.render_cloud_browser(ui, &bindings_by_id, t);
                } else {
                    self.render_libraries_view(ui, &bindings_by_id, t);
                }

                // Bottom live activity log panel
                self.render_log_panel(ui, t);
            });

        // Modals
        self.render_name_dialog(ui);
        self.render_move_dialog(ui, t);
        self.render_storage_dialog(ui, storage, t);
        self.render_speed_stats_dialog(ui, t);
        self.render_verify_dialog(ui, t);
        self.render_share_dialog(ui, t);
        self.render_shares_hub_dialog(ui, t);
    }

    fn render_libraries_view(
        &mut self,
        ui: &mut Ui<'_>,
        bindings_by_id: &HashMap<String, SyncBinding>,
        t: ThemePalette,
    ) {
        let lang = self.lang;
        ui.column()
            .w_fill()
            .h_fill()
            .children(|ui| {
                // Toolbar
                ui.row()
                    .w_fill()
                    .px(20)
                    .py(12)
                    .items_center()
                    .justify_between()
                    .gap(12)
                    .children(|ui| {
                        ui.row().items_center().gap(8).children(|ui| {
                            if ui
                                .button(lang.t("+ New Library", "+ 新建资料库"))
                                .primary()
                                .clicked()
                            {
                                self.open_name_dialog(NameDialogKind::CreateLibrary);
                            }
                        });

                        ui.row().items_center().gap(10).children(|ui| {
                            if !self.global_paused
                                && ui
                                    .button(lang.t("Sync All", "全部立即同步"))
                                    .outline()
                                    .clicked()
                            {
                                self.sync_all_linked();
                            }
                            let mut auto_sync = !self.global_paused;
                            if ui
                                .switch(&mut auto_sync, lang.t("Auto-sync", "自动同步"))
                                .changed()
                            {
                                self.set_global_auto_sync(auto_sync);
                            }
                        });
                    });

                // Scrollable library list
                let libs = self.libraries.clone();
                ui.scroll()
                    .fill()
                    .px(20)
                    .pb(12)
                    .gap(10)
                    .children(|ui| {
                        if libs.is_empty() {
                            ui.column()
                                .w_fill()
                                .p(40)
                                .rounded(16)
                                .bg(t.surface)
                                .border(1, t.border)
                                .shadow(12, 2, t.shadow)
                                .items_center()
                                .children(|ui| {
                                    ui.text(if self.loading_libs {
                                        lang.t(
                                            "Loading cloud libraries...",
                                            "正在加载云端资料库...",
                                        )
                                    } else {
                                        lang.t(
                                            "No libraries yet — click \"+ New Library\" above to create one",
                                            "暂无资料库，点击上方「+ 新建资料库」创建一个资料库",
                                        )
                                    })
                                    .muted();
                                });
                        } else {
                            for lib in libs {
                                let binding = bindings_by_id.get(&lib.id).cloned();
                                let status = self.statuses.get(&lib.id).cloned();
                                ui.key(&lib.id, |ui| {
                                    self.render_library_card(ui, &lib, binding, status, t);
                                });
                            }
                        }
                    });
            });
    }

    fn render_library_card(
        &mut self,
        ui: &mut Ui<'_>,
        lib: &LibraryInfo,
        binding: Option<SyncBinding>,
        status: Option<BindingStatus>,
        t: ThemePalette,
    ) {
        let lang = self.lang;
        let (status_label, status_tone) = match (&binding, &status) {
            (None, _) => (
                lang.t("Not linked locally", "未绑定本地目录").to_string(),
                Tone::Neutral,
            ),
            (Some(_), Some(BindingStatus::Syncing { stats, .. })) => {
                (format_syncing_badge(lang, *stats), Tone::Accent)
            }
            (Some(_), Some(BindingStatus::Synced { last_sync_ms })) => (
                match lang {
                    Lang::En => format!("Synced {}", fmt_clock(*last_sync_ms)),
                    Lang::Zh => format!("已同步 {}", fmt_clock(*last_sync_ms)),
                },
                Tone::Success,
            ),
            (Some(_), Some(BindingStatus::Paused)) => {
                (lang.t("Paused", "已暂停").to_string(), Tone::Warning)
            }
            (Some(_), Some(BindingStatus::Error(e))) => (
                match lang {
                    Lang::En => format!("Sync error: {}", e.chars().take(36).collect::<String>()),
                    Lang::Zh => format!("同步异常: {}", e.chars().take(36).collect::<String>()),
                },
                Tone::Danger,
            ),
            (Some(_), _) => (lang.t("Watching", "监听中").to_string(), Tone::Success),
        };

        let active_transfer_text = match (&binding, &status) {
            (
                Some(_),
                Some(BindingStatus::Syncing {
                    active: Some(active),
                    ..
                }),
            ) => Some(lang.format_active_transfer(active)),
            _ => None,
        };

        let mode_label = binding.as_ref().map(|b| match b.mode {
            SyncMode::Bidirectional => lang.t("Bidirectional", "双向同步"),
            SyncMode::UploadOnly => lang.t("Upload only", "仅上传"),
        });

        ui.row()
            .w_fill()
            .px(18)
            .py(14)
            .rounded(16)
            .bg(t.surface)
            .border(1, t.border)
            .shadow(12, 2, t.shadow)
            .items_center()
            .justify_between()
            .gap(14)
            .children(|ui| {
                // Left icon + metadata
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(12)
                    .overflow_hidden()
                    .children(|ui| {
                        ui.column()
                            .size(38, 38)
                            .rounded(10)
                            .bg(t.primary_c)
                            .center()
                            .children(|ui| {
                                ui.text("▤")
                                    .text_size(15)
                                    .font_bold()
                                    .text_color(t.primary);
                            });

                        ui.column()
                            .w_fill()
                            .gap(4)
                            .children(|ui| {
                                ui.row().items_center().gap(8).children(|ui| {
                                    if ui.button(&lib.name).link().clicked() {
                                        self.open_cloud_browser(lib.clone(), ui);
                                    }
                                    ui.badge(&status_label).tone(status_tone);
                                    if let Some(m) = mode_label {
                                        ui.badge(m);
                                    }
                                });

                                ui.row()
                                    .w_fill()
                                    .items_center()
                                    .gap(10)
                                    .overflow_hidden()
                                    .children(|ui| {
                                        let stats_text = format_library_stats(
                                            lang,
                                            lib,
                                            self.config.mac_display,
                                        );
                                        ui.text(stats_text).text_sm().muted();
                                        if let Some(b) = &binding {
                                            ui.text(b.local_dir.display().to_string())
                                                .text_sm()
                                                .text_color(t.outline)
                                                .truncate();
                                        }
                                    });

                                if let Some(active_text) = active_transfer_text {
                                    ui.text(active_text)
                                        .text_sm()
                                        .text_color(t.primary)
                                        .truncate();
                                }
                            });
                    });

                // Right action buttons
                ui.row().items_center().gap(6).children(|ui| {
                    if ui
                        .button(lang.t("Browse Cloud", "浏览云端"))
                        .primary()
                        .small()
                        .clicked()
                    {
                        self.open_cloud_browser(lib.clone(), ui);
                    }

                    match &binding {
                        None => {
                            if ui
                                .button(lang.t("Link Local Sync", "绑定本地目录"))
                                .primary()
                                .small()
                                .clicked()
                            {
                                self.start_pick_folder_for_library(lib.clone(), ui);
                            }
                        }
                        Some(b) => {
                            let show_retry = matches!(status, Some(BindingStatus::Error(_)))
                                && !b.paused
                                && !self.global_paused;
                            if show_retry
                                && ui.button(lang.t("Retry", "重试")).outline().small().clicked()
                            {
                                self.manager.trigger_now(&lib.id);
                                self.push_toast(
                                    lang.t("Sync retry triggered", "已触发重试同步"),
                                    ToastKind::Normal,
                                );
                            }
                            let is_syncing =
                                matches!(status, Some(BindingStatus::Syncing { .. }));
                            let is_verifying_this =
                                self.verifying_lib.as_deref() == Some(lib.id.as_str());
                            let verify_label = if is_verifying_this {
                                lang.t("Verifying...", "核对中...")
                            } else {
                                lang.t("Verify Files", "核对文件")
                            };
                            if ui
                                .button(verify_label)
                                .outline()
                                .small()
                                .disabled(is_syncing || self.verifying_lib.is_some())
                                .clicked()
                            {
                                self.start_verify_library(b.clone());
                            }
                            if ui
                                .button(lang.t("Open Folder", "打开目录"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                reveal_in_file_manager(&b.local_dir);
                            }
                            let pause_label = if b.paused {
                                lang.t("Resume Sync", "恢复同步")
                            } else {
                                lang.t("Pause", "暂停同步")
                            };
                            if ui.button(pause_label).outline().small().clicked() {
                                self.toggle_binding_pause(&lib.id);
                            }
                            if ui
                                .button(lang.t("Unlink", "解绑"))
                                .danger()
                                .small()
                                .clicked()
                            {
                                self.unbind_library(&lib.id);
                            }
                        }
                    }
                });
            });
    }

    fn render_cloud_browser(
        &mut self,
        ui: &mut Ui<'_>,
        bindings_by_id: &HashMap<String, SyncBinding>,
        t: ThemePalette,
    ) {
        let lang = self.lang;

        // Handle external drag-and-drop uploads when no modal dialog is active
        if !ui.is_dialog_open(DLG_NAME) && !ui.is_dialog_open(DLG_DOWNLOAD) {
            let dropped: Vec<PathBuf> = ui.dropped_files().to_vec();
            if !dropped.is_empty() {
                self.upload_local_paths(dropped);
            }
        }
        let files_hovering = ui.files_hovering();

        let Some(browser_snap) = self.browser.clone() else {
            return;
        };
        let lib = browser_snap.library.clone();
        let cur_path = browser_snap.path.clone();
        let binding = bindings_by_id.get(&lib.id).cloned();
        let is_searching = browser_snap.search_query.is_some();

        ui.column()
            .w_fill()
            .h_fill()
            .children(|ui| {
                // Browser header: back, Web-style breadcrumbs (drop targets), sync folder shortcut
                let prev_hover_target = std::mem::take(&mut self.hovered_drop_target);
                let mut next_hover_target: Option<String> = None;
                let mut drop_move_req: Option<(DragCloudEntry, String)> = None;
                let drag_active_entry = ui.drag_payload::<DragCloudEntry>().cloned();

                ui.row()
                    .w_fill()
                    .px(20)
                    .py(10)
                    .bg(t.surface)
                    .border(1, t.border)
                    .items_center()
                    .justify_between()
                    .gap(10)
                    .children(|ui| {
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(10)
                            .overflow_hidden()
                            .children(|ui| {
                                if ui
                                    .button(lang.t("← Libraries", "← 返回资料库"))
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    self.close_cloud_browser(ui);
                                    return;
                                }

                                // Web-style breadcrumb bar with folder icon chip & drop targets
                                let mut nav_target: Option<String> = None;
                                ui.row()
                                    .px(10)
                                    .py(4)
                                    .rounded(10)
                                    .bg(t.surface_low)
                                    .border(1, t.border)
                                    .items_center()
                                    .gap(4)
                                    .children(|ui| {
                                        render_file_type_chip(ui, true, "", t);
                                        let crumb_key = |p: &str| format!("crumb:{p}");
                                        let render_crumb = |ui: &mut Ui<'_>,
                                                            label: &str,
                                                            target_path: String,
                                                            is_current: bool,
                                                            nav_target: &mut Option<String>,
                                                            next_hover: &mut Option<String>,
                                                            drop_req: &mut Option<(DragCloudEntry, String)>| {
                                            let key = crumb_key(&target_path);
                                            let is_drop_hover = prev_hover_target.as_deref() == Some(key.as_str());
                                            let (_, resp) = ui
                                                .row()
                                                .px(6)
                                                .py(2)
                                                .rounded(8)
                                                .bg(if is_drop_hover {
                                                    t.primary_c
                                                } else {
                                                    t.surface_low
                                                })
                                                .border(
                                                    1,
                                                    if is_drop_hover {
                                                        t.primary
                                                    } else {
                                                        t.surface_low
                                                    },
                                                )
                                                .items_center()
                                                .children_with_response(|ui| {
                                                    if is_current {
                                                        ui.text(label)
                                                            .text_size(14.5)
                                                            .font_semibold();
                                                    } else {
                                                        let btn = ui.button(label).ghost().small().response();
                                                        if btn.clicked() {
                                                            *nav_target = Some(target_path.clone());
                                                        }
                                                    }
                                                });
                                            if !is_current {
                                                let mut dt = ui.drop_target::<DragCloudEntry>(&resp);
                                                let hover_valid = drag_active_entry.as_ref().is_some_and(|e| {
                                                    Self::is_invalid_move_target(
                                                        &e.lib_id,
                                                        &e.path,
                                                        e.is_dir,
                                                        &lib.id,
                                                        &target_path,
                                                    )
                                                    .is_none()
                                                });
                                                if hover_valid && dt.hovered() {
                                                    *next_hover = Some(key);
                                                }
                                                if let Some(payload) = dt.drop()
                                                    && Self::is_invalid_move_target(
                                                        &payload.lib_id,
                                                        &payload.path,
                                                        payload.is_dir,
                                                        &lib.id,
                                                        &target_path,
                                                    )
                                                    .is_none()
                                                {
                                                    *drop_req = Some((payload, target_path));
                                                }
                                            }
                                        };

                                        render_crumb(
                                            ui,
                                            &lib.name,
                                            String::new(),
                                            cur_path.is_empty(),
                                            &mut nav_target,
                                            &mut next_hover_target,
                                            &mut drop_move_req,
                                        );
                                        if !cur_path.is_empty() {
                                            let mut acc = String::new();
                                            let segs: Vec<&str> = cur_path.split('/').collect();
                                            let last_idx = segs.len().saturating_sub(1);
                                            for (idx, seg) in segs.into_iter().enumerate() {
                                                ui.text("/").text_size(14.0).text_color(t.outline);
                                                acc = join_remote_path(&acc, seg);
                                                render_crumb(
                                                    ui,
                                                    seg,
                                                    acc.clone(),
                                                    idx == last_idx,
                                                    &mut nav_target,
                                                    &mut next_hover_target,
                                                    &mut drop_move_req,
                                                );
                                            }
                                        }
                                    });
                                if let Some(target) = nav_target {
                                    self.navigate_browser_path(target);
                                }
                            });

                        ui.row().items_center().gap(8).children(|ui| {
                            let lib_dav_url = library_webdav_url(
                                &self.current_webdav_url(),
                                &lib.name,
                                &cur_path,
                            );
                            let in_subfolder = !cur_path.is_empty();
                            if ui
                                .button(lang.t("Copy WebDAV", "复制 WebDAV"))
                                .outline()
                                .small()
                                .tooltip(if in_subfolder {
                                    lang.t(
                                        "Copy the WebDAV URL for this folder",
                                        "复制当前文件夹的 WebDAV 挂载地址",
                                    )
                                } else {
                                    lang.t(
                                        "Copy the WebDAV URL for this library",
                                        "复制当前资料库的 WebDAV 挂载地址",
                                    )
                                })
                                .clicked()
                            {
                                ui.copy_text(&lib_dav_url);
                                self.push_toast(
                                    if in_subfolder {
                                        lang.t(
                                            "Folder WebDAV URL copied",
                                            "已复制当前文件夹 WebDAV 地址",
                                        )
                                    } else {
                                        lang.t(
                                            "Library WebDAV URL copied",
                                            "已复制当前资料库 WebDAV 地址",
                                        )
                                    },
                                    ToastKind::Success,
                                );
                            }
                            match &binding {
                                Some(b) => {
                                    if ui
                                        .button(lang.t("Open Sync Folder", "打开同步目录"))
                                        .outline()
                                        .small()
                                        .clicked()
                                    {
                                        reveal_in_file_manager(&b.local_dir);
                                    }
                                }
                                None => {
                                    if ui
                                        .button(lang.t("Link Local Sync", "绑定本地同步"))
                                        .small()
                                        .clicked()
                                    {
                                        self.start_pick_folder_for_library(lib.clone(), ui);
                                    }
                                }
                            }
                        });
                    });

                // Action toolbar: mkdir, search, upload files/folder
                ui.row()
                    .w_fill()
                    .px(20)
                    .py(10)
                    .items_center()
                    .justify_between()
                    .gap(10)
                    .children(|ui| {
                        ui.row().items_center().gap(8).children(|ui| {
                            if ui
                                .button(lang.t("+ New Folder", "+ 新建文件夹"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                self.open_name_dialog(NameDialogKind::CreateFolder);
                            }
                            if ui
                                .text_input(&mut self.search_text)
                                .placeholder(lang.t("Search files...", "搜索文件名..."))
                                .small()
                                .clearable()
                                .w(220)
                                .submitted()
                            {
                                self.submit_browser_search();
                            }
                            if ui
                                .button(lang.t("Search", "搜索"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                self.submit_browser_search();
                            }
                            if is_searching
                                && ui
                                    .button(lang.t("Clear", "清除"))
                                    .outline()
                                    .small()
                                    .clicked()
                            {
                                self.clear_browser_search();
                            }
                        });

                        ui.row().items_center().gap(8).children(|ui| {
                            if let Some(saved) = &browser_snap.last_downloaded_path
                                && ui
                                    .button(lang.t("Show Last Download", "打开上次下载位置"))
                                    .small()
                                    .clicked()
                            {
                                reveal_in_file_manager(saved);
                            }
                            if ui
                                .button(lang.t("Upload Folder", "上传文件夹"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                let title = lang.t(
                                    "Choose a local folder to upload to the current cloud location",
                                    "选择要上传到当前云端位置的本地文件夹",
                                );
                                ui.show_file_dialog(
                                    FD_UPLOAD_FOLDER,
                                    FileDialog::open_folder().title(title),
                                );
                            }
                            if ui
                                .button(lang.t("Upload Files", "上传文件"))
                                .primary()
                                .small()
                                .clicked()
                            {
                                let title = lang.t(
                                    "Choose files to upload to the current cloud folder",
                                    "选择要上传到当前云端文件夹的文件",
                                );
                                ui.show_file_dialog(
                                    FD_UPLOAD_FILES,
                                    FileDialog::open_files().title(title),
                                );
                            }
                        });
                    });

                // Search banner
                if let Some(q) = &browser_snap.search_query {
                    let count = browser_snap.items.len();
                    let summary = match (lang, browser_snap.search_truncated) {
                        (Lang::En, false) => format!("Search results for \"{q}\" ({count})"),
                        (Lang::En, true) => {
                            format!("Search results for \"{q}\" (first {count} matches)")
                        }
                        (Lang::Zh, false) => format!("搜索「{q}」的结果（共 {count} 项）"),
                        (Lang::Zh, true) => {
                            format!("搜索「{q}」的结果（仅显示前 {count} 项）")
                        }
                    };
                    ui.row()
                        .w_fill()
                        .px(20)
                        .pb(8)
                        .children(|ui| {
                            ui.row()
                                .w_fill()
                                .px(14)
                                .py(8)
                                .rounded(10)
                                .bg(t.primary_c)
                                .items_center()
                                .justify_between()
                                .children(|ui| {
                                    ui.text(summary)
                                        .text_sm()
                                        .font_medium()
                                        .text_color(t.on_primary_c);
                                    if ui
                                        .button(lang.t("Clear", "清除"))
                                        .outline()
                                        .small()
                                        .clicked()
                                    {
                                        self.clear_browser_search();
                                    }
                                });
                        });
                }

                // Busy banner
                if let Some(text) = &browser_snap.busy_text {
                    ui.row().w_fill().px(20).pb(8).children(|ui| {
                        ui.row()
                            .w_fill()
                            .px(14)
                            .py(8)
                            .rounded(10)
                            .bg(t.primary_c)
                            .items_center()
                            .gap(8)
                            .children(|ui| {
                                ui.spinner().size(14);
                                ui.text(text).text_sm().text_color(t.on_primary_c);
                            });
                    });
                }

                // Error banner
                if let Some(err) = &browser_snap.error {
                    ui.row().w_fill().px(20).pb(8).children(|ui| {
                        ui.alert(err).danger();
                    });
                }

                // File table card (with drag-and-drop highlight)
                ui.column()
                    .w_fill()
                    .h_fill()
                    .px(20)
                    .pb(12)
                    .children(|ui| {
                        let border_color = if files_hovering { t.primary } else { t.border };
                        let border_width = if files_hovering { 2 } else { 1 };
                        ui.column()
                            .fill()
                            .rounded(16)
                            .bg(t.surface)
                            .border(border_width, border_color)
                            .shadow(12, 2, t.shadow)
                            .overflow_hidden()
                            .children(|ui| {
                                // Table header
                                ui.row()
                                    .w_fill()
                                    .px(16)
                                    .py(10)
                                    .bg(if files_hovering {
                                        t.primary_c
                                    } else {
                                        t.surface_low
                                    })
                                    .border(1, t.border)
                                    .items_center()
                                    .gap(12)
                                    .children(|ui| {
                                        let name_hdr = if files_hovering {
                                            lang.t(
                                                "Drop files or folders to upload here",
                                                "松开鼠标即可上传文件或文件夹到当前目录",
                                            )
                                        } else {
                                            lang.t(
                                                "Name (drag & drop local files or folders here to upload)",
                                                "名称（支持直接拖入本地文件或文件夹上传）",
                                            )
                                        };
                                        ui.column().w_fill().children(|ui| {
                                            ui.text(name_hdr)
                                                .text_sm()
                                                .font_semibold()
                                                .text_color(if files_hovering {
                                                    t.on_primary_c
                                                } else {
                                                    t.muted
                                                });
                                        });
                                        ui.column().w(86).children(|ui| {
                                            ui.text(lang.t("Size", "大小"))
                                                .text_sm()
                                                .font_semibold()
                                                .muted();
                                        });
                                        ui.column().w(132).children(|ui| {
                                            ui.text(lang.t("Modified", "修改时间"))
                                                .text_sm()
                                                .font_semibold()
                                                .muted();
                                        });
                                        ui.row().w(336).justify_end().children(|ui| {
                                            ui.text(lang.t("Actions", "操作"))
                                                .text_sm()
                                                .font_semibold()
                                                .muted();
                                        });
                                    });

                                // Table rows
                                ui.scroll().fill().children(|ui| {
                                    if browser_snap.loading && browser_snap.items.is_empty() {
                                        ui.column()
                                            .w_fill()
                                            .p(36)
                                            .items_center()
                                            .gap(8)
                                            .children(|ui| {
                                                ui.spinner();
                                                ui.text(lang.t(
                                                    "Loading cloud files...",
                                                    "正在加载云端文件列表...",
                                                ))
                                                .muted();
                                            });
                                    } else if browser_snap.items.is_empty() {
                                        let empty_msg = match (&browser_snap.search_query, lang) {
                                            (Some(q), Lang::En) => {
                                                format!("No files or folders matching \"{q}\"")
                                            }
                                            (Some(q), Lang::Zh) => {
                                                format!("未找到包含「{q}」的文件或文件夹")
                                            }
                                            (None, Lang::En) => {
                                                "This folder is empty — click Upload Files / Upload Folder above, or drag local files here"
                                                    .to_string()
                                            }
                                            (None, Lang::Zh) => {
                                                "此文件夹为空 — 点击上方「上传文件 / 上传文件夹」，或直接将本地文件拖到此处"
                                                    .to_string()
                                            }
                                        };
                                        ui.column()
                                            .w_fill()
                                            .p(36)
                                            .items_center()
                                            .children(|ui| {
                                                ui.text(empty_msg).muted();
                                            });
                                    } else {
                                        for item in &browser_snap.items {
                                            ui.key(&item.path, |ui| {
                                                self.render_browser_row(
                                                    ui,
                                                    &lib,
                                                    item,
                                                    is_searching,
                                                    browser_snap.renaming_path.as_deref(),
                                                    browser_snap.confirm_delete.as_ref(),
                                                    prev_hover_target.as_deref(),
                                                    &mut next_hover_target,
                                                    &mut drop_move_req,
                                                    t,
                                                );
                                            });
                                        }
                                    }
                                });
                            });
                    });
                // Drag preview overlay & commit drop / hover target
                if let Some(payload) = ui.drag_payload::<DragCloudEntry>() {
                    let preview_name = payload.name.clone();
                    let preview_dir = payload.is_dir;
                    ui.drag_preview(|ui| {
                        ui.row().items_center().gap(6).px(8).py(4).children(|ui| {
                            render_file_type_chip(ui, preview_dir, &preview_name, t);
                            ui.text(preview_name).text_sm().font_medium();
                        });
                    });
                }
                self.hovered_drop_target = next_hover_target;
                if let Some((payload, dst_dir)) = drop_move_req {
                    self.execute_move_entry(
                        payload.lib_id,
                        lib.name.clone(),
                        payload.path,
                        payload.name,
                        payload.is_dir,
                        lib.id.clone(),
                        dst_dir,
                    );
                }
            });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_browser_row(
        &mut self,
        ui: &mut Ui<'_>,
        lib: &LibraryInfo,
        item: &SearchItem,
        is_searching: bool,
        renaming_path: Option<&str>,
        confirm_delete: Option<&(String, String, bool)>,
        prev_hover_target: Option<&str>,
        next_hover_target: &mut Option<String>,
        drop_move_req: &mut Option<(DragCloudEntry, String)>,
        t: ThemePalette,
    ) {
        let lang = self.lang;
        let is_dir = item.kind == ItemKind::Dir;
        let full_path = item.path.clone();
        let item_parent = parent_remote_path(&full_path);
        let is_renaming = renaming_path == Some(full_path.as_str());
        let is_confirm_del = confirm_delete.is_some_and(|(p, _, _)| p == &full_path);
        let drop_key = format!("dir:{full_path}");
        let is_drop_hover = prev_hover_target == Some(drop_key.as_str());
        let mut dir_btn_resp: Option<cpui::Response> = None;

        let (_, row_resp) = ui
            .row()
            .w_fill()
            .px(16)
            .py(8)
            .items_center()
            .gap(12)
            .bg(if is_drop_hover {
                t.primary_c
            } else {
                t.surface
            })
            .border(
                1,
                if is_drop_hover {
                    t.primary
                } else {
                    t.surface
                },
            )
            .hover(move |s| s.bg(if is_drop_hover { t.primary_c } else { t.hover }))
            .children_with_response(|ui| {
                // Name cell
                ui.row()
                    .w_fill()
                    .items_center()
                    .gap(10)
                    .overflow_hidden()
                    .children(|ui| {
                        render_file_type_chip(ui, is_dir, &item.name, t);
                        if is_renaming {
                            if ui
                                .text_input(&mut self.rename_text)
                                .placeholder(lang.t("Enter new name", "输入新名称"))
                                .small()
                                .autofocus()
                                .w(260)
                                .submitted()
                            {
                                self.submit_rename();
                            }
                        } else {
                            if is_dir {
                                let resp = ui.button(&item.name).link().response();
                                if resp.clicked() {
                                    self.navigate_browser_path(full_path.clone());
                                }
                                dir_btn_resp = Some(resp);
                            } else {
                                ui.text(&item.name).font_medium().truncate();
                            }
                            if is_searching {
                                let loc = if item_parent.is_empty() {
                                    "/".to_string()
                                } else {
                                    format!("/{item_parent}")
                                };
                                ui.text(loc)
                                    .text_size(11.5)
                                    .text_color(t.outline)
                                    .truncate();
                            }
                        }
                    });

                // Size cell
                let mac_display = self.config.mac_display;
                ui.column().w(86).children(|ui| {
                    let sz = if is_dir {
                        "—".to_string()
                    } else {
                        fmt_bytes_mode(item.size.unwrap_or(0), mac_display)
                    };
                    ui.text(sz).text_sm().muted();
                });

                // Modified time cell
                ui.column().w(132).children(|ui| {
                    let mt = item
                        .mtime
                        .map(fmt_datetime)
                        .unwrap_or_else(|| "—".to_string());
                    ui.text(mt).text_sm().muted();
                });

                // Actions cell
                ui.row()
                    .w(336)
                    .justify_end()
                    .items_center()
                    .gap(6)
                    .children(|ui| {
                        if is_renaming {
                            if ui
                                .button(lang.t("Save", "保存"))
                                .primary()
                                .small()
                                .clicked()
                            {
                                self.submit_rename();
                            }
                            if ui
                                .button(lang.t("Cancel", "取消"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                self.cancel_rename();
                            }
                        } else if is_confirm_del {
                            if ui
                                .button(lang.t("Confirm Delete", "确认删除"))
                                .danger()
                                .small()
                                .clicked()
                            {
                                self.execute_delete_entry(full_path.clone(), item.name.clone());
                            }
                            if ui
                                .button(lang.t("Cancel", "取消"))
                                .outline()
                                .small()
                                .clicked()
                                && let Some(b) = self.browser.as_mut()
                            {
                                b.confirm_delete = None;
                            }
                        } else {
                            if ui.button(lang.t("Download", "下载")).small().clicked() {
                                let target = if is_dir {
                                    DownloadTarget::Dir {
                                        library_id: lib.id.clone(),
                                        library_name: lib.name.clone(),
                                        remote_path: full_path.clone(),
                                        name: item.name.clone(),
                                    }
                                } else {
                                    DownloadTarget::File {
                                        library_id: lib.id.clone(),
                                        library_name: lib.name.clone(),
                                        remote_path: full_path.clone(),
                                        name: item.name.clone(),
                                    }
                                };
                                self.request_download(target);
                            }
                            if !is_dir
                                && self.shares_enabled()
                                && ui
                                    .button(lang.t("Share", "分享"))
                                    .outline()
                                    .small()
                                    .clicked()
                            {
                                self.open_share_dialog(
                                    lib.id.clone(),
                                    full_path.clone(),
                                    item.name.clone(),
                                );
                            }
                            if ui
                                .button(lang.t("Move", "移动"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                self.open_move_dialog(full_path.clone(), item.name.clone(), is_dir);
                            }
                            if ui
                                .button(lang.t("Rename", "重命名"))
                                .outline()
                                .small()
                                .clicked()
                            {
                                self.start_rename(full_path.clone(), item.name.clone());
                            }
                            if ui
                                .button(lang.t("Delete", "删除"))
                                .danger()
                                .small()
                                .clicked()
                                && let Some(b) = self.browser.as_mut()
                            {
                                b.renaming_path = None;
                                b.confirm_delete =
                                    Some((full_path.clone(), item.name.clone(), is_dir));
                            }
                        }
                    });
            });

        if !is_renaming && !is_confirm_del {
            let make_payload = || DragCloudEntry {
                lib_id: lib.id.clone(),
                path: full_path.clone(),
                name: item.name.clone(),
                is_dir,
            };
            ui.drag_source(&row_resp, make_payload);
            if let Some(ref resp) = dir_btn_resp {
                ui.drag_source(resp, make_payload);
            }
        }
        if is_dir {
            let hover_valid = ui.drag_payload::<DragCloudEntry>().is_some_and(|e| {
                Self::is_invalid_move_target(&e.lib_id, &e.path, e.is_dir, &lib.id, &full_path)
                    .is_none()
            });
            let mut dt = ui.drop_target::<DragCloudEntry>(&row_resp);
            if hover_valid && dt.hovered() {
                *next_hover_target = Some(drop_key);
            }
            if let Some(payload) = dt.drop()
                && Self::is_invalid_move_target(
                    &payload.lib_id,
                    &payload.path,
                    payload.is_dir,
                    &lib.id,
                    &full_path,
                )
                .is_none()
            {
                *drop_move_req = Some((payload, full_path));
            }
        }
        ui.separator();
    }

    fn render_log_panel(&mut self, ui: &mut Ui<'_>, t: ThemePalette) {
        let lang = self.lang;
        ui.column()
            .w_fill()
            .px(20)
            .pb(14)
            .children(|ui| {
                ui.column()
                    .w_fill()
                    .h(140)
                    .rounded(14)
                    .bg(t.surface)
                    .border(1, t.border)
                    .shadow(10, 2, t.shadow)
                    .overflow_hidden()
                    .children(|ui| {
                        ui.row()
                            .w_fill()
                            .px(14)
                            .py(6)
                            .bg(t.surface_low)
                            .border(1, t.border)
                            .items_center()
                            .justify_between()
                            .children(|ui| {
                                ui.text(lang.t(
                                    "Live Activity (Sync & Cloud Transfer Log)",
                                    "实时动态（同步记录与云端上传/下载日志）",
                                ))
                                .text_sm()
                                .font_semibold();

                                if ui
                                    .button(lang.t("Clear Log", "清空日志"))
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    self.logs.clear();
                                }
                            });

                        ui.scroll()
                            .fill()
                            .px(14)
                            .py(8)
                            .gap(4)
                            .children(|ui| {
                                if self.logs.is_empty() {
                                    ui.text(lang.t(
                                        "No activity yet — click Browse Cloud to manage/transfer files, or link a local folder for auto bidirectional sync.",
                                        "暂无记录 — 可直接点击「浏览云端」管理/上传/下载文件，或绑定本地目录自动双向同步。",
                                    ))
                                    .text_sm()
                                    .text_color(t.outline);
                                } else {
                                    let mut open_stats: Option<(String, String, SyncSpeedStats)> =
                                        None;
                                    for log in &self.logs {
                                        let text = match &log.content {
                                            LogContent::Manager(k) => lang.format_manager_log(k),
                                            LogContent::Text(s) => s.clone(),
                                        };
                                        let row_stats = match &log.content {
                                            LogContent::Manager(
                                                ManagerLogKind::SyncCompleted { stats, .. },
                                            ) => Some(stats),
                                            _ => None,
                                        };
                                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                                            ui.text(format!("[{}]", log.time_text))
                                                .text_sm()
                                                .text_color(t.outline);
                                            ui.text(&log.library_name).text_sm().font_medium();
                                            ui.text(text)
                                                .text_sm()
                                                .text_color(if log.is_error {
                                                    t.danger
                                                } else {
                                                    t.muted
                                                })
                                                .truncate();
                                            if let Some(stats) = row_stats
                                                && ui
                                                    .button(lang.t("Stats", "统计"))
                                                    .outline()
                                                    .small()
                                                    .clicked()
                                            {
                                                open_stats = Some((
                                                    log.library_name.clone(),
                                                    log.time_text.clone(),
                                                    stats.clone(),
                                                ));
                                            }
                                        });
                                    }
                                    if let Some(item) = open_stats {
                                        self.speed_stats_dialog = Some(item);
                                        self.open_speed_stats_dialog_next = true;
                                    }
                                }
                            });
                    });
            });
    }

    fn render_name_dialog(&mut self, ui: &mut Ui<'_>) {
        let lang = self.lang;
        let (title, subtitle, placeholder, confirm_label) = match self.name_dialog_kind {
            NameDialogKind::CreateLibrary => (
                lang.t("New Library", "新建资料库"),
                lang.t(
                    "Enter a name for the new cloud library:",
                    "请输入新资料库的名称：",
                ),
                lang.t("e.g. Work Docs, Photos", "例如：工作文档、照片备份"),
                lang.t("Create", "创建"),
            ),
            NameDialogKind::CreateFolder => (
                lang.t("New Folder", "新建文件夹"),
                lang.t(
                    "Enter a name for the new folder in the current cloud directory:",
                    "请输入要在当前云端目录下新建的文件夹名称：",
                ),
                lang.t("New cloud folder name", "输入新建云端文件夹名称"),
                lang.t("Create", "创建"),
            ),
        };

        let mut submit = false;
        ui.dialog(DLG_NAME).title(title).children(|ui| {
            ui.column().w_fill().gap(12).children(|ui| {
                ui.text(subtitle).text_sm().muted();
                if ui
                    .text_input(&mut self.name_dialog_text)
                    .placeholder(placeholder)
                    .autofocus()
                    .w_fill()
                    .submitted()
                {
                    submit = true;
                }
                ui.row()
                    .w_fill()
                    .justify_end()
                    .gap(8)
                    .pt(4)
                    .children(|ui| {
                        if ui.button(lang.t("Cancel", "取消")).outline().clicked() {
                            ui.close_dialog(DLG_NAME);
                        }
                        if ui.button(confirm_label).primary().clicked() {
                            submit = true;
                        }
                    });
            });
        });
        if submit {
            self.submit_name_dialog(ui);
        }
    }

    fn render_move_dialog(&mut self, ui: &mut Ui<'_>, t: ThemePalette) {
        let Some(snap) = self.move_dialog.clone() else {
            return;
        };
        let lang = self.lang;
        let libs = self.libraries.clone();
        let title = match lang {
            Lang::En => format!("Move \"{}\"", snap.src_name),
            Lang::Zh => format!("移动「{}」", snap.src_name),
        };
        let mut pick_lib: Option<String> = None;
        let mut pick_dir: Option<String> = None;
        let mut do_move = false;
        let mut do_close = false;

        ui.dialog(DLG_MOVE).title(title).children(|ui| {
            ui.column().w(500).gap(10).children(|ui| {
                ui.text(lang.t("Target library", "目标资料库"))
                    .text_sm()
                    .muted();
                ui.scroll().w_fill().children(|ui| {
                    ui.row().gap(6).children(|ui| {
                        for lib in &libs {
                            let is_selected = lib.id == snap.dst_lib_id;
                            let label = if lib.id == snap.src_lib_id {
                                format!("{} ★", lib.name)
                            } else {
                                lib.name.clone()
                            };
                            let btn = if is_selected {
                                ui.button(label).primary().small()
                            } else {
                                ui.button(label).outline().small()
                            };
                            if btn.clicked() && !is_selected {
                                pick_lib = Some(lib.id.clone());
                            }
                        }
                    });
                });

                // Breadcrumbs inside move dialog
                let dst_lib_name = libs
                    .iter()
                    .find(|l| l.id == snap.dst_lib_id)
                    .map(|l| l.name.as_str())
                    .unwrap_or("/");
                ui.row()
                    .w_fill()
                    .px(10)
                    .py(6)
                    .rounded(10)
                    .bg(t.surface_container)
                    .items_center()
                    .gap(4)
                    .overflow_hidden()
                    .children(|ui| {
                        render_file_type_chip(ui, true, "", t);
                        if snap.dst_dir.is_empty() {
                            ui.text(dst_lib_name).text_sm().font_semibold();
                        } else {
                            if ui.button(dst_lib_name).ghost().small().clicked() {
                                pick_dir = Some(String::new());
                            }
                            let mut acc = String::new();
                            let segs: Vec<&str> = snap.dst_dir.split('/').collect();
                            let last_idx = segs.len().saturating_sub(1);
                            for (idx, seg) in segs.into_iter().enumerate() {
                                ui.text("/").text_sm().text_color(t.outline);
                                acc = join_remote_path(&acc, seg);
                                if idx == last_idx {
                                    ui.text(seg).text_sm().font_semibold();
                                } else if ui.button(seg).ghost().small().clicked() {
                                    pick_dir = Some(acc.clone());
                                }
                            }
                        }
                    });

                if let Some(err) = &snap.error {
                    ui.alert(err).danger();
                }

                // Folder list
                ui.scroll()
                    .w_fill()
                    .h(220)
                    .rounded(12)
                    .bg(t.surface_low)
                    .border(1, t.border)
                    .children(|ui| {
                        if snap.loading {
                            ui.column()
                                .w_fill()
                                .p(24)
                                .items_center()
                                .gap(6)
                                .children(|ui| {
                                    ui.spinner().size(16);
                                    ui.text(lang.t("Loading folders...", "正在加载目录..."))
                                        .text_sm()
                                        .muted();
                                });
                        } else if snap.dirs.is_empty() {
                            ui.column()
                                .w_fill()
                                .p(24)
                                .items_center()
                                .children(|ui| {
                                    ui.text(lang.t(
                                        "No subfolders here",
                                        "此目录下暂无子文件夹",
                                    ))
                                    .text_sm()
                                    .muted();
                                });
                        } else {
                            for d in &snap.dirs {
                                let d_path = join_remote_path(&snap.dst_dir, &d.name);
                                let blocked = snap.src_lib_id == snap.dst_lib_id
                                    && snap.src_is_dir
                                    && (d_path == snap.src_path
                                        || d_path
                                            .strip_prefix(&snap.src_path)
                                            .is_some_and(|r| r.starts_with('/')));
                                ui.row()
                                    .w_fill()
                                    .px(12)
                                    .py(7)
                                    .items_center()
                                    .justify_between()
                                    .hover(move |s| {
                                        s.bg(if blocked { t.surface_low } else { t.hover })
                                    })
                                    .children(|ui| {
                                        ui.row().items_center().gap(8).children(|ui| {
                                            render_file_type_chip(ui, true, &d.name, t);
                                            if blocked {
                                                ui.text(&d.name).text_sm().muted();
                                            } else if ui.button(&d.name).link().clicked() {
                                                pick_dir = Some(d_path.clone());
                                            }
                                        });
                                    });
                                ui.separator();
                            }
                        }
                    });

                let reason = Self::is_invalid_move_target(
                    &snap.src_lib_id,
                    &snap.src_path,
                    snap.src_is_dir,
                    &snap.dst_lib_id,
                    &snap.dst_dir,
                );
                let hint = match reason {
                    Some("same") => lang.t("Already in this folder", "已在当前目录中"),
                    Some("self") => {
                        lang.t("Cannot move a folder into itself", "不能移动到自身或子目录")
                    }
                    _ => "",
                };
                ui.row()
                    .w_fill()
                    .justify_between()
                    .items_center()
                    .pt(4)
                    .children(|ui| {
                        ui.text(hint).text_sm().muted();
                        ui.row().gap(8).children(|ui| {
                            if ui.button(lang.t("Cancel", "取消")).outline().clicked() {
                                do_close = true;
                            }
                            if ui
                                .button(lang.t("Move Here", "移动到此处"))
                                .primary()
                                .disabled(reason.is_some() || snap.loading)
                                .clicked()
                            {
                                do_move = true;
                            }
                        });
                    });
            });
        });

        if let Some(lib_id) = pick_lib {
            self.load_move_dialog_dirs(lib_id, String::new());
        } else if let Some(dir) = pick_dir {
            self.load_move_dialog_dirs(snap.dst_lib_id.clone(), dir);
        } else if do_move {
            self.execute_move_entry(
                snap.src_lib_id,
                snap.src_lib_name,
                snap.src_path,
                snap.src_name,
                snap.src_is_dir,
                snap.dst_lib_id,
                snap.dst_dir,
            );
            self.move_dialog = None;
            ui.close_dialog(DLG_MOVE);
        } else if do_close {
            self.move_dialog = None;
            ui.close_dialog(DLG_MOVE);
        }
    }

    fn render_download_dialog(&mut self, ui: &mut Ui<'_>, t: ThemePalette) {
        let lang = self.lang;
        let is_settings_only = self.download_dialog.target.is_none();
        let title = if is_settings_only {
            lang.t("Default Download Folder", "默认下载位置设置")
        } else {
            lang.t("Choose Download Location", "选择下载保存位置")
        };
        let subtitle = match (&self.download_dialog.target, lang) {
            (Some(target), Lang::En) => format!(
                "Download {} \"{}\" to local folder:",
                if target.is_dir() { "folder" } else { "file" },
                target.display_name()
            ),
            (Some(target), Lang::Zh) => format!(
                "即将下载{}「{}」到本地文件夹：",
                if target.is_dir() { "文件夹" } else { "文件" },
                target.display_name()
            ),
            (None, Lang::En) => {
                "When a default folder is set, downloads save directly there without asking each time."
                    .to_string()
            }
            (None, Lang::Zh) => {
                "设置默认下载目录后，点击下载将直接保存到该目录，不再每次弹窗询问。".to_string()
            }
        };
        let has_saved_default = self.config.download_dir.is_some();

        let mut action = 0u8; // 1 = confirm, 2 = clear default
        ui.dialog(DLG_DOWNLOAD).title(title).children(|ui| {
            ui.column().w_fill().gap(12).children(|ui| {
                ui.text(&subtitle).text_sm().muted();

                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.row()
                        .w(Sizing::FILL)
                        .h(34)
                        .px(10)
                        .rounded(8)
                        .bg(t.surface_low)
                        .border(1, t.border)
                        .items_center()
                        .overflow_hidden()
                        .children(|ui| {
                            ui.text(self.download_dialog.chosen_dir.display().to_string())
                                .text_sm()
                                .truncate();
                        });
                    if ui
                        .button(lang.t("Choose Folder...", "选择文件夹..."))
                        .outline()
                        .clicked()
                    {
                        let dialog = FileDialog::open_folder()
                            .title(lang.t("Choose local download folder", "选择本地下载保存文件夹"))
                            .directory(self.download_dialog.chosen_dir.clone());
                        ui.show_file_dialog(FD_PICK_DL_DIR, dialog);
                    }
                });

                if !is_settings_only {
                    ui.checkbox(
                        &mut self.download_dialog.remember_default,
                        lang.t(
                            "Always download to this folder by default (don't ask again)",
                            "以后默认下载到此文件夹（不再每次弹窗）",
                        ),
                    );
                }

                ui.row()
                    .w_fill()
                    .justify_between()
                    .items_center()
                    .pt(4)
                    .children(|ui| {
                        if is_settings_only && has_saved_default {
                            if ui
                                .button(lang.t("Ask Every Time", "恢复每次询问"))
                                .danger()
                                .clicked()
                            {
                                action = 2;
                            }
                        } else {
                            ui.spacer();
                        }

                        ui.row().gap(8).children(|ui| {
                            if ui.button(lang.t("Cancel", "取消")).outline().clicked() {
                                ui.close_dialog(DLG_DOWNLOAD);
                            }
                            let confirm_label = if is_settings_only {
                                lang.t("Save Default", "保存为默认目录")
                            } else {
                                lang.t("Download", "开始下载")
                            };
                            if ui.button(confirm_label).primary().clicked() {
                                action = 1;
                            }
                        });
                    });
            });
        });

        match action {
            1 => self.confirm_download_dialog(ui),
            2 => self.clear_default_download_dir(ui),
            _ => {}
        }
    }

    fn render_settings_dialog(&mut self, ui: &mut Ui<'_>) {
        let lang = self.lang;
        let acct = self.config.account.clone();
        let dl_label = match (&self.config.download_dir, lang) {
            (Some(dir), _) => dir.display().to_string(),
            (None, Lang::En) => "Ask every time".to_string(),
            (None, Lang::Zh) => "每次询问".to_string(),
        };
        let webdav_url = self.current_webdav_url();
        let mut theme_choice = self.saved_theme;
        let mut lang_choice = self.lang;
        let mut mac_mode = self.config.mac_display;
        let mut launch_at_login = self.launch_at_login;
        let show_autostart = crate::autostart::is_supported();
        let mut pick_download = false;
        let mut copy_dav = false;
        let mut open_password = false;
        let mut do_logout = false;

        ui.dialog(DLG_SETTINGS)
            .title(lang.t("Settings", "设置"))
            .children(|ui| {
                ui.column().w_fill().children(|ui| {
                    settings_row(
                        ui,
                        lang.t("Theme", "主题"),
                        lang.t(
                            "Follow the system, or force light / dark",
                            "跟随系统，或固定为浅色 / 深色",
                        ),
                        |ui| {
                            let _ = ui.segmented(&mut theme_choice).small().children(|seg| {
                                seg.item(None, lang.t("System", "跟随系统"));
                                seg.item(Some(ThemeMode::Light), lang.t("Light", "浅色"));
                                seg.item(Some(ThemeMode::Dark), lang.t("Dark", "深色"));
                            });
                        },
                    );
                    settings_row(
                        ui,
                        lang.t("Language", "语言"),
                        lang.t("Interface language", "界面显示语言"),
                        |ui| {
                            let _ = ui.segmented(&mut lang_choice).small().children(|seg| {
                                seg.item(Lang::Zh, "中文");
                                seg.item(Lang::En, "English");
                            });
                        },
                    );
                    if show_autostart {
                        settings_row(
                            ui,
                            lang.t("Launch at login", "开机自动启动"),
                            lang.t(
                                "Start CloudCove automatically when you sign in",
                                "登录系统后自动启动 CloudCove",
                            ),
                            |ui| {
                                let _ = ui.switch(&mut launch_at_login, "");
                            },
                        );
                    }
                    settings_row(
                        ui,
                        lang.t("Size & item counting", "统计方式"),
                        lang.t(
                            "Standard: 1024-based sizes, files and folders counted separately. Mac: 1000-based sizes, item count matches Finder Get Info",
                            "标准：1024 进制大小，分别统计文件与文件夹。Mac：1000 进制大小，项目数与 Finder 简介一致",
                        ),
                        |ui| {
                            let _ = ui.segmented(&mut mac_mode).small().children(|seg| {
                                seg.item(false, lang.t("Standard", "标准"));
                                seg.item(true, "Mac");
                            });
                        },
                    );
                    settings_row(
                        ui,
                        lang.t("Default download folder", "默认下载目录"),
                        &dl_label,
                        |ui| {
                            if ui
                                .button(lang.t("Change...", "更改..."))
                                .outline()
                                .small()
                                .clicked()
                            {
                                pick_download = true;
                            }
                        },
                    );
                    if acct.is_some() {
                        settings_row(
                            ui,
                            lang.t("WebDAV URL", "WebDAV 挂载地址"),
                            &webdav_url,
                            |ui| {
                                if ui
                                    .button(lang.t("Copy", "复制"))
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    copy_dav = true;
                                }
                            },
                        );
                        settings_row(
                            ui,
                            lang.t("Password", "登录密码"),
                            lang.t(
                                "WebDAV clients will need the new password after changing",
                                "修改后 WebDAV 客户端需使用新密码",
                            ),
                            |ui| {
                                if ui
                                    .button(lang.t("Change...", "修改密码"))
                                    .outline()
                                    .small()
                                    .clicked()
                                {
                                    open_password = true;
                                }
                            },
                        );
                    }
                    if let Some(a) = &acct {
                        settings_row(
                            ui,
                            &format!("{} {}", lang.t("Account:", "账号："), a.username),
                            &a.server_url,
                            |ui| {
                                if ui
                                    .button(lang.t("Sign out", "退出登录"))
                                    .danger()
                                    .small()
                                    .clicked()
                                {
                                    do_logout = true;
                                }
                            },
                        );
                    }
                    ui.row().w_fill().justify_end().pt(10).children(|ui| {
                        if ui.button(lang.t("Close", "关闭")).outline().clicked() {
                            ui.close_dialog(DLG_SETTINGS);
                        }
                    });
                });
            });

        self.set_theme_choice(theme_choice);
        self.set_language(lang_choice);
        self.set_mac_display(mac_mode);
        if show_autostart {
            self.set_launch_at_login(launch_at_login);
        }
        if pick_download {
            ui.close_dialog(DLG_SETTINGS);
            self.open_download_dir_settings();
        }
        if copy_dav {
            ui.copy_text(&webdav_url);
            self.push_toast(
                lang.t("WebDAV URL copied", "已复制 WebDAV 挂载地址"),
                ToastKind::Success,
            );
        }
        if open_password {
            self.pwd_old.clear();
            self.pwd_new.clear();
            self.pwd_confirm.clear();
            self.pwd_err = None;
            self.pwd_busy = false;
            ui.close_dialog(DLG_SETTINGS);
            self.open_password_dialog_next = true;
        }
        if do_logout {
            self.logout(ui);
        }
    }

    fn submit_password_change(&mut self) {
        if self.pwd_busy {
            return;
        }
        let lang = self.lang;
        if self.pwd_old.is_empty() || self.pwd_new.is_empty() || self.pwd_confirm.is_empty() {
            self.pwd_err = Some(
                lang.t("Please fill in all password fields", "请填写所有密码项")
                    .to_string(),
            );
            return;
        }
        if self.pwd_new.chars().count() < 6 || self.pwd_new.chars().count() > 128 {
            self.pwd_err = Some(
                lang.t(
                    "New password must be 6–128 characters",
                    "新密码长度需在 6-128 个字符之间",
                )
                .to_string(),
            );
            return;
        }
        if self.pwd_new != self.pwd_confirm {
            self.pwd_err = Some(
                lang.t("New passwords do not match", "两次输入的新密码不一致")
                    .to_string(),
            );
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        let old_pwd = self.pwd_old.clone();
        let new_pwd = self.pwd_new.clone();
        self.pwd_err = None;
        self.pwd_busy = true;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.change_password(&old_pwd, &new_pwd).await;
            send_event(&tx, &waker, UiEvent::ChangePasswordDone { result });
        });
    }

    fn render_password_dialog(&mut self, ui: &mut Ui<'_>, t: ThemePalette) {
        let lang = self.lang;
        let busy = self.pwd_busy;
        let err_text = self.pwd_err.clone();
        let mut submit = false;
        let mut cancel = false;

        ui.dialog(DLG_PASSWORD)
            .title(lang.t("Change Password", "修改密码"))
            .children(|ui| {
                ui.column().w_fill().gap(10).children(|ui| {
                    ui.text(lang.t(
                        "After changing your password, WebDAV clients must use the new one.",
                        "修改后，WebDAV 客户端需要使用新密码重新登录。",
                    ))
                    .text_sm()
                    .muted();
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(lang.t("Current password", "原密码")).text_sm();
                        if ui
                            .text_input(&mut self.pwd_old)
                            .password()
                            .placeholder(lang.t("Enter current password", "输入当前密码"))
                            .autofocus()
                            .w_fill()
                            .submitted()
                        {
                            submit = true;
                        }
                    });
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(lang.t("New password", "新密码")).text_sm();
                        if ui
                            .text_input(&mut self.pwd_new)
                            .password()
                            .placeholder(lang.t("6–128 characters", "6-128 个字符"))
                            .w_fill()
                            .submitted()
                        {
                            submit = true;
                        }
                    });
                    ui.column().w_fill().gap(4).children(|ui| {
                        ui.text(lang.t("Confirm new password", "确认新密码"))
                            .text_sm();
                        if ui
                            .text_input(&mut self.pwd_confirm)
                            .password()
                            .placeholder(lang.t("Re-enter new password", "再次输入新密码"))
                            .w_fill()
                            .submitted()
                        {
                            submit = true;
                        }
                    });
                    if let Some(err) = err_text {
                        ui.text(err).text_sm().text_color(t.danger);
                    }
                    ui.row()
                        .w_fill()
                        .justify_end()
                        .gap(8)
                        .pt(4)
                        .children(|ui| {
                            if ui
                                .button(lang.t("Cancel", "取消"))
                                .outline()
                                .disabled(busy)
                                .clicked()
                            {
                                cancel = true;
                            }
                            if ui
                                .button(if busy {
                                    lang.t("Saving...", "保存中...")
                                } else {
                                    lang.t("Update Password", "确认修改")
                                })
                                .primary()
                                .disabled(busy)
                                .clicked()
                            {
                                submit = true;
                            }
                        });
                });
            });

        if cancel {
            self.pwd_old.clear();
            self.pwd_new.clear();
            self.pwd_confirm.clear();
            self.pwd_err = None;
            ui.close_dialog(DLG_PASSWORD);
        } else if submit {
            self.submit_password_change();
        }
    }

    fn open_storage_dialog(&mut self) {
        self.confirm_clear_all_history = false;
        self.confirm_clear_lib_history = None;
        self.open_storage_dialog_next = true;
        self.refresh_storage_detail();
    }

    fn refresh_storage_detail(&mut self) {
        let Some(api) = self.current_api() else {
            return;
        };
        self.loading_storage = true;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.storage_detail().await;
            send_event(&tx, &waker, UiEvent::StorageDetailLoaded(result));
        });
    }

    fn run_storage_cleanup(&mut self, clear_history: bool) {
        if self.gc_busy {
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        self.gc_busy = true;
        let label = self.lang.t("Storage", "存储空间").to_string();
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.run_gc(0, clear_history).await;
            send_event(
                &tx,
                &waker,
                UiEvent::GcDone {
                    label,
                    clear_history,
                    result,
                },
            );
        });
    }

    fn clear_single_library_history(&mut self, lib_id: String, lib_name: String) {
        if self.gc_busy {
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        self.gc_busy = true;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.clear_library_history(&lib_id).await;
            send_event(
                &tx,
                &waker,
                UiEvent::GcDone {
                    label: lib_name,
                    clear_history: true,
                    result,
                },
            );
        });
    }

    fn render_storage_dialog(
        &mut self,
        ui: &mut Ui<'_>,
        storage: StorageBreakdown,
        t: ThemePalette,
    ) {
        let lang = self.lang;
        let detail = self.storage_detail.clone();
        let display_storage = match &detail {
            Some(d) => StorageBreakdown {
                current: d.current,
                history: d.history.saturating_add(d.reclaimable),
                used: d.used,
                quota: d.quota.max(1),
            },
            None => storage,
        };
        let reclaimable = detail.as_ref().map_or(0, |d| d.reclaimable);
        let detail_by_id: HashMap<String, LibraryStorageInfo> = detail
            .as_ref()
            .map(|d| {
                d.libraries
                    .iter()
                    .map(|l| (l.id.clone(), l.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let (cur_frac, hist_frac) = display_storage.fractions();
        let libs = self.libraries.clone();
        let mut run_gc_only = false;
        let mut run_clear_all = false;
        let mut clear_single: Option<(String, String)> = None;

        ui.dialog(DLG_STORAGE)
            .title(lang.t("Storage Management", "存储空间管理"))
            .children(|ui| {
                ui.column().w_fill().gap(12).children(|ui| {
                    // Dual-segment progress bar
                    render_storage_bar(ui, Sizing::FILL, 10.0, cur_frac, hist_frac, t);

                    let mac_mode = self.config.mac_display;
                    // 3-column breakdown stats
                    ui.row().w_fill().gap(8).children(|ui| {
                        render_storage_stat_box(
                            ui,
                            lang.t("Current Files", "当前文件"),
                            fmt_bytes_mode(display_storage.current, mac_mode),
                            Some(t.primary),
                            t,
                        );
                        render_storage_stat_box(
                            ui,
                            lang.t("History & Reclaimable", "历史与待回收"),
                            fmt_bytes_mode(display_storage.history, mac_mode),
                            Some(HISTORY_COLOR),
                            t,
                        );
                        render_storage_stat_box(
                            ui,
                            lang.t("Total / Quota", "已用 / 配额"),
                            format!(
                                "{} / {}",
                                fmt_bytes_mode(display_storage.used, mac_mode),
                                fmt_bytes_mode(display_storage.quota, mac_mode)
                            ),
                            None,
                            t,
                        );
                    });

                    ui.text(lang.t(
                        "CloudCove keeps deleted and overwritten files in snapshot history so you can restore them. Reclaim unreferenced space now, or clear historical snapshots to free space immediately (current files remain untouched).",
                        "为防止误删，CloudCove 默认保留历史快照版本。你可以立即回收无引用残留数据，或清理旧历史快照以立即释放云端空间（当前最新文件不受影响）。",
                    ))
                    .text_sm()
                    .muted();

                    if reclaimable > 0 {
                        let note = match lang {
                            Lang::En => format!(
                                "Additional {} of unreferenced space (deleted libraries or orphan chunks) can be freed via \"Reclaim Space Now\".",
                                fmt_bytes_mode(reclaimable, mac_mode)
                            ),
                            Lang::Zh => format!(
                                "另有 {} 无引用待回收空间（来自已删除资料库或中断上传残留），可点击「立即回收空间」释放。",
                                fmt_bytes_mode(reclaimable, mac_mode)
                            ),
                        };
                        ui.text(note).text_sm().muted();
                    }

                    // Per-library history cleanup list (when there are libraries)
                    if !libs.is_empty() {
                        ui.column()
                            .w_fill()
                            .gap(6)
                            .p(10)
                            .rounded(10)
                            .bg(t.surface_low)
                            .border(1, t.border)
                            .children(|ui| {
                                ui.row().w_fill().items_center().justify_between().children(|ui| {
                                    ui.text(lang.t(
                                        "Clear history by library",
                                        "按资料库清理历史版本",
                                    ))
                                    .text_sm()
                                    .font_medium()
                                    .muted();
                                    if self.loading_storage {
                                        ui.text(lang.t("Calculating...", "统计中..."))
                                            .text_sm()
                                            .muted();
                                    }
                                });

                                for lib in &libs {
                                    let confirming = self
                                        .confirm_clear_lib_history
                                        .as_deref()
                                        == Some(lib.id.as_str());
                                    let lib_info = detail_by_id.get(&lib.id);
                                    let has_history = lib_info
                                        .map(|i| i.history_commits > 0)
                                        .unwrap_or(true);
                                    let meta_text = match lib_info {
                                        Some(info) if info.history_commits > 0 => match lang {
                                            Lang::En => format!(
                                                "History {} · {} old snapshot(s)",
                                                fmt_bytes_mode(info.history_bytes, mac_mode),
                                                info.history_commits
                                            ),
                                            Lang::Zh => format!(
                                                "历史占用 {} · {} 条旧快照",
                                                fmt_bytes_mode(info.history_bytes, mac_mode),
                                                info.history_commits
                                            ),
                                        },
                                        Some(_) => lang
                                            .t("No old snapshots", "无历史版本")
                                            .to_string(),
                                        None if self.loading_storage => lang
                                            .t("Calculating history...", "正在统计历史占用...")
                                            .to_string(),
                                        None => match lang {
                                            Lang::En => {
                                                format!(
                                                    "Current {}",
                                                    fmt_bytes_mode(lib.bytes, mac_mode)
                                                )
                                            }
                                            Lang::Zh => {
                                                format!(
                                                    "当前文件 {}",
                                                    fmt_bytes_mode(lib.bytes, mac_mode)
                                                )
                                            }
                                        },
                                    };
                                    ui.row()
                                        .w_fill()
                                        .items_center()
                                        .justify_between()
                                        .gap(8)
                                        .children(|ui| {
                                            ui.row()
                                                .w_fill()
                                                .items_center()
                                                .gap(8)
                                                .overflow_hidden()
                                                .children(|ui| {
                                                    ui.text(&lib.name)
                                                        .text_sm()
                                                        .font_medium()
                                                        .truncate();
                                                    ui.text(&meta_text)
                                                        .text_sm()
                                                        .muted()
                                                        .truncate();
                                                });
                                            ui.row().items_center().gap(6).children(|ui| {
                                                if confirming {
                                                    if ui
                                                        .button(lang.t("Confirm", "确认清理"))
                                                        .danger()
                                                        .small()
                                                        .disabled(self.gc_busy)
                                                        .clicked()
                                                    {
                                                        clear_single =
                                                            Some((lib.id.clone(), lib.name.clone()));
                                                    }
                                                    if ui
                                                        .button(lang.t("Cancel", "取消"))
                                                        .outline()
                                                        .small()
                                                        .disabled(self.gc_busy)
                                                        .clicked()
                                                    {
                                                        self.confirm_clear_lib_history = None;
                                                    }
                                                } else if ui
                                                    .button(lang.t("Clear History", "清理历史"))
                                                    .outline()
                                                    .small()
                                                    .disabled(self.gc_busy || !has_history)
                                                    .clicked()
                                                {
                                                    self.confirm_clear_all_history = false;
                                                    self.confirm_clear_lib_history =
                                                        Some(lib.id.clone());
                                                }
                                            });
                                        });
                                }
                            });
                    }

                    // Global cleanup actions
                    if self.confirm_clear_all_history {
                        ui.alert(lang.t(
                            "Clear all old snapshots across every library and empty deleted-library trash? Current files will NOT be affected, and history cannot be restored.",
                            "确定清理所有资料库的旧历史快照并清空回收站吗？当前最新文件不受影响，清理后历史版本无法恢复。",
                        ))
                        .warning();
                    }

                    ui.row()
                        .w_fill()
                        .justify_between()
                        .items_center()
                        .gap(8)
                        .pt(4)
                        .children(|ui| {
                            ui.row().items_center().gap(8).children(|ui| {
                                if self.confirm_clear_all_history {
                                    if ui
                                        .button(lang.t(
                                            "Confirm Clear All History",
                                            "确认清理全部历史",
                                        ))
                                        .danger()
                                        .loading(self.gc_busy)
                                        .clicked()
                                    {
                                        run_clear_all = true;
                                    }
                                    if ui
                                        .button(lang.t("Cancel", "取消"))
                                        .outline()
                                        .disabled(self.gc_busy)
                                        .clicked()
                                    {
                                        self.confirm_clear_all_history = false;
                                    }
                                } else {
                                    if ui
                                        .button(lang.t("Reclaim Space Now", "立即回收空间"))
                                        .outline()
                                        .loading(self.gc_busy)
                                        .clicked()
                                    {
                                        run_gc_only = true;
                                    }
                                    if ui
                                        .button(lang.t(
                                            "Clear All History & Reclaim",
                                            "清理全部历史并回收",
                                        ))
                                        .danger()
                                        .disabled(self.gc_busy)
                                        .clicked()
                                    {
                                        self.confirm_clear_lib_history = None;
                                        self.confirm_clear_all_history = true;
                                    }
                                }
                            });

                            if ui
                                .button(lang.t("Close", "关闭"))
                                .outline()
                                .disabled(self.gc_busy)
                                .clicked()
                            {
                                ui.close_dialog(DLG_STORAGE);
                            }
                        });
                });
            });

        if ui.dialog_dismissed(DLG_STORAGE) {
            self.confirm_clear_all_history = false;
            self.confirm_clear_lib_history = None;
        }
        if run_gc_only {
            self.run_storage_cleanup(false);
        } else if run_clear_all {
            self.run_storage_cleanup(true);
        } else if let Some((id, name)) = clear_single {
            self.clear_single_library_history(id, name);
        }
    }

    fn render_speed_stats_dialog(&mut self, ui: &mut Ui<'_>, t: ThemePalette) {
        let lang = self.lang;
        let mac_mode = self.config.mac_display;
        let Some((lib_name, time_text, stats)) = self.speed_stats_dialog.clone() else {
            return;
        };

        ui.dialog(DLG_SPEED_STATS)
            .title(lang.t("Sync Speed Statistics", "同步速度统计"))
            .children(|ui| {
                ui.column().w_fill().gap(10).children(|ui| {
                    ui.text(match lang {
                        Lang::En => format!("{lib_name} · Completed at {time_text}"),
                        Lang::Zh => format!("{lib_name} · 完成于 {time_text}"),
                    })
                    .text_sm()
                    .muted();

                    ui.separator();

                    let stat_row = |ui: &mut Ui<'_>, label: &str, value: String| {
                        ui.row().w_fill().justify_between().items_center().children(|ui| {
                            ui.text(label).text_sm().muted();
                            ui.text(value).text_sm().font_medium();
                        });
                    };

                    stat_row(
                        ui,
                        lang.t("Duration", "持续时间"),
                        lang.format_duration_ms(stats.duration_ms),
                    );
                    stat_row(
                        ui,
                        lang.t("Transferred", "传输总量"),
                        match lang {
                            Lang::En => format!(
                                "{} (↑ {} / ↓ {})",
                                fmt_bytes_mode(stats.total_bytes, mac_mode),
                                fmt_bytes_mode(stats.uploaded_bytes, mac_mode),
                                fmt_bytes_mode(stats.downloaded_bytes, mac_mode)
                            ),
                            Lang::Zh => format!(
                                "{}（↑ {} / ↓ {}）",
                                fmt_bytes_mode(stats.total_bytes, mac_mode),
                                fmt_bytes_mode(stats.uploaded_bytes, mac_mode),
                                fmt_bytes_mode(stats.downloaded_bytes, mac_mode)
                            ),
                        },
                    );
                    stat_row(
                        ui,
                        lang.t("Average Speed", "平均速度"),
                        fmt_speed(stats.avg_bps),
                    );
                    stat_row(
                        ui,
                        lang.t("Peak Speed", "最高速度"),
                        fmt_speed(stats.max_bps),
                    );
                    stat_row(
                        ui,
                        lang.t("Active Samples", "有效采样点"),
                        format!("{}", stats.sample_count),
                    );

                    ui.separator();
                    ui.text(lang.t("Speed Percentiles", "速度百分位"))
                        .text_sm()
                        .font_semibold();

                    if stats.percentiles.is_empty() {
                        ui.text(lang.t(
                            "No network bytes transferred during this sync.",
                            "本次同步无网络字节传输。",
                        ))
                        .text_sm()
                        .text_color(t.outline);
                    } else {
                        let peak = stats.max_bps.max(1) as f32;
                        for (pct, bps) in &stats.percentiles {
                            let frac = (*bps as f32 / peak).clamp(0.0, 1.0);
                            ui.row().w_fill().items_center().gap(10).children(|ui| {
                                ui.text(format!("P{pct}"))
                                    .w(36)
                                    .text_sm()
                                    .font_medium()
                                    .muted();
                                render_storage_bar(ui, Sizing::FILL, 8.0, frac, 0.0, t);
                                ui.text(fmt_speed(*bps)).w(88).text_sm().font_medium();
                            });
                        }
                    }

                    ui.row().w_fill().justify_end().pt(6).children(|ui| {
                        if ui.button(lang.t("Close", "关闭")).outline().clicked() {
                            ui.close_dialog(DLG_SPEED_STATS);
                        }
                    });
                });
            });
    }

    fn start_verify_library(&mut self, binding: SyncBinding) {
        let Some(api) = self.current_api() else {
            return;
        };
        let lib_id = binding.library_id.clone();
        let lib_name = binding.library_name.clone();
        self.verifying_lib = Some(lib_id.clone());
        self.push_toast(
            match self.lang {
                Lang::En => format!("Verifying \"{lib_name}\"..."),
                Lang::Zh => format!("正在全库核对「{lib_name}」..."),
            },
            ToastKind::Normal,
        );
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = verify_library(&api, &binding).await;
            send_event(
                &tx,
                &waker,
                UiEvent::VerifyDone {
                    lib_id,
                    lib_name,
                    result,
                },
            );
        });
    }

    fn start_redownload_files(&mut self, lib_id: String, paths: Vec<String>) {
        if paths.is_empty() {
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        let Some(binding) = self
            .config
            .bindings
            .iter()
            .find(|b| b.library_id == lib_id)
            .cloned()
        else {
            return;
        };
        let lib_name = binding.library_name.clone();
        let config_dir = self.config_dir.clone();
        let count = paths.len();
        self.verifying_lib = Some(lib_id);
        self.push_toast(
            match self.lang {
                Lang::En => format!("Re-downloading {count} file(s)..."),
                Lang::Zh => format!("正在重新下载并校验 {count} 个文件..."),
            },
            ToastKind::Normal,
        );
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = redownload_files(&api, &config_dir, &binding, &paths).await;
            send_event(&tx, &waker, UiEvent::RedownloadDone { lib_name, result });
        });
    }

    fn render_verify_dialog(&mut self, ui: &mut Ui<'_>, t: ThemePalette) {
        let lang = self.lang;
        let Some((lib_id, lib_name, report)) = self.verify_dialog.clone() else {
            return;
        };
        let mut redownload_target: Option<Vec<String>> = None;
        let mut close_dialog = false;

        ui.dialog(DLG_VERIFY)
            .title(lang.t("Full Library Verification", "全库核对结果"))
            .children(|ui| {
                ui.column().w_fill().gap(10).children(|ui| {
                    ui.text(match lang {
                        Lang::En => format!("Library: {lib_name}"),
                        Lang::Zh => format!("资料库：{lib_name}"),
                    })
                    .text_sm()
                    .muted();

                    ui.separator();

                    let summary_row =
                        |ui: &mut Ui<'_>, label: &str, count: usize, color: Color| {
                            ui.row()
                                .w_fill()
                                .justify_between()
                                .items_center()
                                .children(|ui| {
                                    ui.text(label).text_sm().muted();
                                    ui.text(format!("{count}"))
                                        .text_sm()
                                        .font_medium()
                                        .text_color(color);
                                });
                        };

                    summary_row(
                        ui,
                        lang.t("Matched (SHA-256 verified)", "完全一致（SHA-256 核对通过）"),
                        report.matched,
                        t.primary,
                    );
                    summary_row(
                        ui,
                        lang.t("Content mismatched", "内容不一致"),
                        report.mismatched.len(),
                        if report.mismatched.is_empty() {
                            t.muted
                        } else {
                            t.danger
                        },
                    );
                    summary_row(
                        ui,
                        lang.t("Missing locally", "本地缺失"),
                        report.missing_local.len(),
                        if report.missing_local.is_empty() {
                            t.muted
                        } else {
                            HISTORY_COLOR
                        },
                    );
                    summary_row(
                        ui,
                        lang.t("Missing on cloud", "云端缺失（仅本地有）"),
                        report.missing_remote.len(),
                        if report.missing_remote.is_empty() {
                            t.muted
                        } else {
                            t.primary
                        },
                    );

                    if !report.is_clean() {
                        ui.separator();
                        let render_section = |ui: &mut Ui<'_>,
                                              title: &str,
                                              paths: &[String],
                                              color: Color| {
                            if paths.is_empty() {
                                return;
                            }
                            ui.text(title).text_sm().font_semibold().text_color(color);
                            for p in paths.iter().take(50) {
                                ui.text(p).text_sm().muted().truncate();
                            }
                            if paths.len() > 50 {
                                ui.text(match lang {
                                    Lang::En => format!("... and {} more", paths.len() - 50),
                                    Lang::Zh => format!("…… 其余 {} 个未展开", paths.len() - 50),
                                })
                                .text_sm()
                                .text_color(t.outline);
                            }
                        };

                        ui.scroll().w_fill().h(220).gap(4).children(|ui| {
                            render_section(
                                ui,
                                lang.t("Mismatched files", "内容不一致文件"),
                                &report.mismatched,
                                t.danger,
                            );
                            render_section(
                                ui,
                                lang.t("Missing locally", "本地缺失文件"),
                                &report.missing_local,
                                HISTORY_COLOR,
                            );
                            render_section(
                                ui,
                                lang.t("Only on local", "仅本地存在文件"),
                                &report.missing_remote,
                                t.primary,
                            );
                        });
                    }

                    let busy = self.verifying_lib.is_some();
                    ui.row()
                        .w_fill()
                        .justify_end()
                        .gap(8)
                        .pt(6)
                        .children(|ui| {
                            if !report.mismatched.is_empty()
                                && ui
                                    .button(match lang {
                                        Lang::En => format!(
                                            "Re-download Mismatched ({})",
                                            report.mismatched.len()
                                        ),
                                        Lang::Zh => format!(
                                            "重下云端不一致文件 ({})",
                                            report.mismatched.len()
                                        ),
                                    })
                                    .primary()
                                    .disabled(busy)
                                    .clicked()
                            {
                                redownload_target = Some(report.mismatched.clone());
                                close_dialog = true;
                            }
                            if !report.missing_local.is_empty()
                                && ui
                                    .button(match lang {
                                        Lang::En => format!(
                                            "Download Missing ({})",
                                            report.missing_local.len()
                                        ),
                                        Lang::Zh => format!(
                                            "补下本地缺失文件 ({})",
                                            report.missing_local.len()
                                        ),
                                    })
                                    .outline()
                                    .disabled(busy)
                                    .clicked()
                            {
                                redownload_target = Some(report.missing_local.clone());
                                close_dialog = true;
                            }
                            if ui.button(lang.t("Close", "关闭")).outline().clicked() {
                                close_dialog = true;
                            }
                        });

                    if close_dialog {
                        ui.close_dialog(DLG_VERIFY);
                    }
                });
            });

        if let Some(paths) = redownload_target {
            self.start_redownload_files(lib_id, paths);
        }
    }

    // ---- Share Links & Image Host ----

    fn shares_enabled(&self) -> bool {
        self.me
            .as_ref()
            .and_then(|m| m.shares.as_ref())
            .is_some_and(|s| s.enabled)
    }

    fn format_share_expiry(&self, expires_at: Option<u64>) -> String {
        match expires_at {
            None => self.lang.t("Permanent", "永久").to_string(),
            Some(ts) if ts <= now_ms() => self.lang.t("Expired", "已过期").to_string(),
            Some(ts) => match self.lang {
                Lang::En => format!("Expires {}", fmt_datetime(ts)),
                Lang::Zh => format!("到期：{}", fmt_datetime(ts)),
            },
        }
    }

    fn open_share_dialog(&mut self, lib_id: String, path: String, filename: String) {
        let caps = self.me.as_ref().and_then(|m| m.shares.clone());
        self.share_modal = Some(ShareModalState {
            lib_id: lib_id.clone(),
            path: path.clone(),
            filename,
            loading: true,
            busy: false,
            err: None,
            caps,
            shares: Vec::new(),
            expiry_idx: 4, // Permanent
            force_download: false,
            variant_w_idx: 0,
            variant_q_idx: 0,
        });
        self.open_share_dialog_next = true;

        let Some(api) = self.current_api() else {
            return;
        };
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.list_shares(Some(&lib_id), Some(&path)).await;
            send_event(
                &tx,
                &waker,
                UiEvent::ShareListLoaded {
                    lib_id,
                    path,
                    result,
                },
            );
        });
    }

    fn open_shares_hub(&mut self) {
        let default_lib = self
            .browser
            .as_ref()
            .map(|b| b.library.id.clone())
            .or_else(|| self.libraries.first().map(|l| l.id.clone()))
            .unwrap_or_default();
        if self.shares_hub.upload_lib_id.is_empty()
            || !self
                .libraries
                .iter()
                .any(|l| l.id == self.shares_hub.upload_lib_id)
        {
            self.shares_hub.upload_lib_id = default_lib.clone();
        }
        if self.shares_hub.tok_lib_id.is_empty()
            || !self
                .libraries
                .iter()
                .any(|l| l.id == self.shares_hub.tok_lib_id)
        {
            self.shares_hub.tok_lib_id = default_lib;
        }
        self.shares_hub.caps = self.me.as_ref().and_then(|m| m.shares.clone());
        self.shares_hub.last_token = None;
        self.shares_hub.loading = true;
        self.shares_hub.err = None;
        self.open_shares_hub_next = true;
        self.reload_shares_hub();
    }

    fn reload_shares_hub(&mut self) {
        let Some(api) = self.current_api() else {
            return;
        };
        self.shares_hub.loading = true;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = async {
                let s = api.list_shares(None, None).await?;
                let tk = api.list_image_tokens().await?;
                Ok::<_, anyhow::Error>((s, tk))
            }
            .await;
            send_event(&tx, &waker, UiEvent::SharesHubLoaded { result });
        });
    }

    fn start_create_share(&mut self) {
        let Some(api) = self.current_api() else {
            return;
        };
        let Some(st) = self.share_modal.as_mut() else {
            return;
        };
        st.busy = true;
        st.err = None;
        let lib_id = st.lib_id.clone();
        let path = st.path.clone();
        let expires = SHARE_EXPIRY_PRESETS
            .get(st.expiry_idx)
            .copied()
            .flatten();
        let download = st.force_download;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.create_share(&lib_id, &path, expires, download).await;
            send_event(
                &tx,
                &waker,
                UiEvent::ShareCreated {
                    lib_id,
                    path,
                    result,
                },
            );
        });
    }

    fn start_revoke_share(&mut self, id: String) {
        let Some(api) = self.current_api() else {
            return;
        };
        if let Some(st) = self.share_modal.as_mut() {
            st.busy = true;
        }
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.revoke_share(&id).await;
            send_event(&tx, &waker, UiEvent::ShareRevoked { id, result });
        });
    }

    fn start_create_image_token(&mut self) {
        let Some(api) = self.current_api() else {
            return;
        };
        let lib_id = self.shares_hub.tok_lib_id.clone();
        if lib_id.is_empty() {
            self.push_toast(
                self.lang
                    .t("Please create a library first", "请先创建一个资料库"),
                ToastKind::Danger,
            );
            return;
        }
        let name = if self.shares_hub.tok_name.trim().is_empty() {
            "PicGo".to_string()
        } else {
            self.shares_hub.tok_name.trim().to_string()
        };
        let prefix = self.shares_hub.tok_prefix.trim().to_string();
        let expires = SHARE_EXPIRY_PRESETS
            .get(self.shares_hub.tok_expiry_idx)
            .copied()
            .flatten();
        self.shares_hub.creating_token = true;
        self.shares_hub.err = None;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api
                .create_image_token(&name, &lib_id, &prefix, expires)
                .await;
            send_event(&tx, &waker, UiEvent::ImageTokenCreated { result });
        });
    }

    fn start_revoke_image_token(&mut self, id: String) {
        let Some(api) = self.current_api() else {
            return;
        };
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api.revoke_image_token(&id).await;
            send_event(&tx, &waker, UiEvent::ImageTokenRevoked { id, result });
        });
    }

    fn start_image_upload(&mut self, local_path: PathBuf) {
        let Some(api) = self.current_api() else {
            return;
        };
        let lib_id = self.shares_hub.upload_lib_id.clone();
        if lib_id.is_empty() {
            self.push_toast(
                self.lang
                    .t("Please create a library first", "请先创建一个资料库"),
                ToastKind::Danger,
            );
            return;
        }
        let prefix = self.shares_hub.upload_prefix.trim().to_string();
        let expires = SHARE_EXPIRY_PRESETS
            .get(self.shares_hub.upload_expiry_idx)
            .copied()
            .flatten();
        self.shares_hub.uploading = true;
        self.shares_hub.err = None;
        let tx = self.tx.clone();
        let waker = self.waker.clone();
        self.rt.spawn(async move {
            let result = api
                .upload_image_file(&local_path, &lib_id, &prefix, expires)
                .await;
            send_event(&tx, &waker, UiEvent::ImageUploaded { lib_id, result });
        });
    }

    fn share_variant_url(sh: &ShareLink, s_idx: usize, q_idx: usize) -> String {
        if sh.variants.is_none() {
            return sh.url.clone();
        }
        match VARIANT_SCALE_OPTIONS.get(s_idx).copied().flatten() {
            None => sh.url.clone(),
            Some(s) => {
                let q = VARIANT_QUALITY_OPTIONS.get(q_idx).copied().unwrap_or(75);
                format!("{}?s={s}&q={q}", sh.url)
            }
        }
    }

    fn render_share_expiry_selector(ui: &mut Ui<'_>, lang: Lang, idx: &mut usize) {
        let _ = ui.segmented(idx).small().children(|seg| {
            seg.item(0, lang.t("1h", "1小时"));
            seg.item(1, lang.t("1d", "1天"));
            seg.item(2, lang.t("7d", "7天"));
            seg.item(3, lang.t("30d", "30天"));
            seg.item(4, lang.t("Permanent", "永久"));
        });
    }

    fn render_share_card(
        &self,
        ui: &mut Ui<'_>,
        sh: &ShareLink,
        w_idx: usize,
        q_idx: usize,
        t: ThemePalette,
        copy_req: &mut Option<(String, String)>,
        revoke_req: &mut Option<String>,
    ) {
        let lang = self.lang;
        let exp_text = self.format_share_expiry(sh.expires_at);
        let url = Self::share_variant_url(sh, w_idx, q_idx);
        let is_img = sh.kind == "image";
        let md = if is_img {
            format!("![{}]({})", sh.filename, url)
        } else {
            format!("[{}]({})", sh.filename, url)
        };
        let html = if is_img {
            format!(
                "<img src=\"{}\" alt=\"{}\" />",
                url,
                sh.filename.replace('"', "&quot;")
            )
        } else {
            format!("<a href=\"{}\">{}</a>", url, sh.filename)
        };

        ui.column()
            .w_fill()
            .p(10)
            .gap(6)
            .rounded(10)
            .bg(t.surface_low)
            .border(1, t.border)
            .children(|ui| {
                ui.row()
                    .w_fill()
                    .justify_between()
                    .items_center()
                    .gap(8)
                    .children(|ui| {
                        ui.row()
                            .w_fill()
                            .items_center()
                            .gap(6)
                            .children(|ui| {
                                ui.text(&sh.filename).text_sm().font_semibold().truncate();
                                ui.text(format!("· {exp_text}"))
                                    .text_size(11.5)
                                    .muted();
                            });
                        if ui.button(lang.t("Revoke", "撤销")).danger().small().clicked() {
                            *revoke_req = Some(sh.id.clone());
                        }
                    });
                ui.text(format!("/{0}", sh.path))
                    .text_size(11.5)
                    .muted()
                    .truncate();
                ui.text(&url).text_size(11.5).muted().truncate();
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    if ui
                        .button(lang.t("Copy URL", "复制链接"))
                        .outline()
                        .small()
                        .clicked()
                    {
                        *copy_req = Some((
                            url.clone(),
                            lang.t("URL copied", "已复制链接").to_string(),
                        ));
                    }
                    if is_img {
                        if ui
                            .button(lang.t("Copy Markdown", "复制 Markdown"))
                            .outline()
                            .small()
                            .clicked()
                        {
                            *copy_req = Some((
                                md.clone(),
                                lang.t("Markdown copied", "已复制 Markdown").to_string(),
                            ));
                        }
                        if ui
                            .button(lang.t("Copy HTML", "复制 HTML"))
                            .outline()
                            .small()
                            .clicked()
                        {
                            *copy_req = Some((
                                html.clone(),
                                lang.t("HTML copied", "已复制 HTML").to_string(),
                            ));
                        }
                    }
                });
            });
    }

    fn render_share_dialog(&mut self, ui: &mut Ui<'_>, t: ThemePalette) {
        let lang = self.lang;
        let Some(snapshot) = self.share_modal.clone() else {
            return;
        };
        let title = match lang {
            Lang::En => format!("Share · {}", snapshot.filename),
            Lang::Zh => format!("外链分享 · {}", snapshot.filename),
        };
        let mut do_create = false;
        let mut revoke_id: Option<String> = None;
        let mut copy_req: Option<(String, String)> = None;
        let mut close_dlg = false;
        let mut next_exp = snapshot.expiry_idx;
        let mut next_dl = snapshot.force_download;
        let mut next_w = snapshot.variant_w_idx;
        let mut next_q = snapshot.variant_q_idx;

        ui.dialog(DLG_SHARE).title(&title).children(|ui| {
            ui.column().w_fill().gap(10).children(|ui| {
                if let Some(caps) = &snapshot.caps {
                    if !caps.enabled {
                        ui.text(lang.t(
                            "Share links and image hosting are only enabled on R2 or external S3 storage (disabled on DO Blobs).",
                            "外链分享与图床功能仅在 R2 或外部 S3 模式下可用（DO Blobs 模式下已禁用）。",
                        ))
                        .text_sm()
                        .text_color(t.danger);
                    } else {
                        ui.text(if caps.images_binding {
                            lang.t(
                                "On-demand scaling enabled via Cloudflare IMAGES binding (25%/50%/75%/200%, q=75/90).",
                                "已启用 Cloudflare IMAGES 按需缩放与缓存（比例 25%/50%/75%/200%，质量 75/90）。",
                            )
                        } else {
                            lang.t(
                                "Server has no IMAGES binding; scale/quality parameters fall back to original image.",
                                "当前服务端未绑定 IMAGES，缩放/质量参数将自动降级返回原图。",
                            )
                        })
                        .text_size(11.5)
                        .muted();
                    }
                }

                if snapshot.caps.as_ref().is_none_or(|c| c.enabled) {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.text(lang.t("Expiration", "有效期")).text_sm().muted();
                        Self::render_share_expiry_selector(ui, lang, &mut next_exp);
                    });
                    ui.row()
                        .w_fill()
                        .items_center()
                        .justify_between()
                        .gap(8)
                        .children(|ui| {
                            ui.checkbox(
                                &mut next_dl,
                                lang.t("Force attachment download", "强制作为附件下载"),
                            );
                            if ui
                                .button(lang.t("Create Link", "生成外链"))
                                .primary()
                                .small()
                                .disabled(snapshot.busy)
                                .clicked()
                            {
                                do_create = true;
                            }
                        });
                }

                if let Some(err) = &snapshot.err {
                    ui.text(err).text_sm().text_color(t.danger);
                }

                if snapshot.shares.iter().any(|s| s.variants.is_some()) {
                    ui.row().w_fill().items_center().gap(8).children(|ui| {
                        ui.text(lang.t("Scale", "缩放")).text_size(11.5).muted();
                        let _ = ui.segmented(&mut next_w).small().children(|seg| {
                            seg.item(0, lang.t("Orig", "原图"));
                            seg.item(1, "25%");
                            seg.item(2, "50%");
                            seg.item(3, "75%");
                            seg.item(4, "200%");
                        });
                        if next_w != 0 {
                            ui.text(lang.t("Q", "质量")).text_size(11.5).muted();
                            let _ = ui.segmented(&mut next_q).small().children(|seg| {
                                seg.item(0, "75");
                                seg.item(1, "90");
                            });
                        }
                    });
                }

                ui.scroll().w_fill().h(240).gap(8).children(|ui| {
                    if snapshot.loading {
                        ui.text(lang.t("Loading...", "加载中...")).text_sm().muted();
                    } else if snapshot.shares.is_empty() {
                        ui.text(lang.t("No active share links yet.", "暂无有效外链。"))
                            .text_sm()
                            .muted();
                    } else {
                        for sh in &snapshot.shares {
                            self.render_share_card(
                                ui,
                                sh,
                                next_w,
                                next_q,
                                t,
                                &mut copy_req,
                                &mut revoke_id,
                            );
                        }
                    }
                });

                ui.row().w_fill().justify_end().children(|ui| {
                    if ui.button(lang.t("Close", "关闭")).outline().clicked() {
                        close_dlg = true;
                    }
                });
            });
        });

        if let Some(st) = self.share_modal.as_mut() {
            st.expiry_idx = next_exp;
            st.force_download = next_dl;
            st.variant_w_idx = next_w;
            st.variant_q_idx = next_q;
        }
        if let Some((text, msg)) = copy_req {
            ui.copy_text(&text);
            self.push_toast(msg, ToastKind::Success);
        }
        if do_create {
            self.start_create_share();
        }
        if let Some(id) = revoke_id {
            self.start_revoke_share(id);
        }
        if close_dlg {
            ui.close_dialog(DLG_SHARE);
        }
        if ui.dialog_dismissed(DLG_SHARE) {
            self.share_modal = None;
        }
    }

    fn render_shares_hub_dialog(&mut self, ui: &mut Ui<'_>, t: ThemePalette) {
        let lang = self.lang;
        let libs = self.libraries.clone();
        let hub = self.shares_hub.clone();
        let server_url = self
            .config
            .account
            .as_ref()
            .map(|a| a.server_url.trim_end_matches('/').to_string())
            .unwrap_or_default();

        let mut next_tab = hub.tab;
        let mut next_up_lib = hub.upload_lib_id.clone();
        let mut next_up_prefix = hub.upload_prefix.clone();
        let mut next_up_exp = hub.upload_expiry_idx;
        let mut next_tok_name = hub.tok_name.clone();
        let mut next_tok_lib = hub.tok_lib_id.clone();
        let mut next_tok_prefix = hub.tok_prefix.clone();
        let mut next_tok_exp = hub.tok_expiry_idx;
        let mut next_w = hub.variant_w_idx;
        let mut next_q = hub.variant_q_idx;

        let mut pick_image = false;
        let mut create_tok = false;
        let mut revoke_share_id: Option<String> = None;
        let mut revoke_tok_id: Option<String> = None;
        let mut copy_req: Option<(String, String)> = None;
        let mut close_dlg = false;
        let mut do_refresh = false;

        ui.dialog(DLG_SHARES_HUB)
            .title(lang.t("Shares & Image Host", "外链与图床"))
            .children(|ui| {
                ui.column().w_fill().gap(10).children(|ui| {
                    let enabled = hub.caps.as_ref().is_none_or(|c| c.enabled);
                    if !enabled {
                        ui.text(lang.t(
                            "Share links and image hosting are only enabled on R2 or external S3 storage (disabled on DO Blobs).",
                            "外链分享与图床功能仅在 R2 或外部 S3 模式下可用（DO Blobs 模式下已禁用）。",
                        ))
                        .text_sm()
                        .text_color(t.danger);
                    }

                    ui.row()
                        .w_fill()
                        .justify_between()
                        .items_center()
                        .children(|ui| {
                            let _ = ui.segmented(&mut next_tab).small().children(|seg| {
                                seg.item(SharesHubTab::Links, lang.t("Share Links", "外链列表"));
                                seg.item(
                                    SharesHubTab::ImageHost,
                                    lang.t("Image Host & API", "图床与 API"),
                                );
                            });
                            if ui
                                .button(lang.t("Refresh", "刷新"))
                                .outline()
                                .small()
                                .disabled(hub.loading)
                                .clicked()
                            {
                                do_refresh = true;
                            }
                        });

                    if let Some(err) = &hub.err {
                        ui.text(err).text_sm().text_color(t.danger);
                    }

                    if next_tab == SharesHubTab::Links {
                        if hub.shares.iter().any(|s| s.variants.is_some()) {
                            ui.row().w_fill().items_center().gap(8).children(|ui| {
                                ui.text(lang.t("Scale", "缩放")).text_size(11.5).muted();
                                let _ = ui.segmented(&mut next_w).small().children(|seg| {
                                    seg.item(0, lang.t("Orig", "原图"));
                                    seg.item(1, "25%");
                                    seg.item(2, "50%");
                                    seg.item(3, "75%");
                                    seg.item(4, "200%");
                                });
                                if next_w != 0 {
                                    ui.text(lang.t("Q", "质量")).text_size(11.5).muted();
                                    let _ = ui.segmented(&mut next_q).small().children(|seg| {
                                        seg.item(0, "75");
                                        seg.item(1, "90");
                                    });
                                }
                            });
                        }
                        ui.scroll().w_fill().h(260).gap(8).children(|ui| {
                            if hub.loading {
                                ui.text(lang.t("Loading...", "加载中...")).text_sm().muted();
                            } else if hub.shares.is_empty() {
                                ui.text(lang.t("No active share links yet.", "暂无有效外链。"))
                                    .text_sm()
                                    .muted();
                            } else {
                                for sh in &hub.shares {
                                    self.render_share_card(
                                        ui,
                                        sh,
                                        next_w,
                                        next_q,
                                        t,
                                        &mut copy_req,
                                        &mut revoke_share_id,
                                    );
                                }
                            }
                        });
                    } else {
                        ui.scroll().w_fill().h(320).gap(10).children(|ui| {
                            if let Some(caps) = &hub.caps {
                                ui.text(if caps.images_binding {
                                    lang.t(
                                        "On-demand scaling enabled via Cloudflare IMAGES binding (25%/50%/75%/200%, q=75/90).",
                                        "已启用 Cloudflare IMAGES 按需缩放与缓存（比例 25%/50%/75%/200%，质量 75/90）。",
                                    )
                                } else {
                                    lang.t(
                                        "Server has no IMAGES binding; scale/quality parameters fall back to original image.",
                                        "当前服务端未绑定 IMAGES，缩放/质量参数将自动降级返回原图。",
                                    )
                                })
                                .text_size(11.5)
                                .muted();
                            }

                            // Quick image upload
                            ui.column()
                                .w_fill()
                                .p(10)
                                .gap(8)
                                .rounded(10)
                                .bg(t.surface_low)
                                .border(1, t.border)
                                .children(|ui| {
                                    ui.text(lang.t("Quick Image Upload", "快速上传图片"))
                                        .text_sm()
                                        .font_semibold();
                                    if libs.is_empty() {
                                        ui.text(lang.t(
                                            "Create a library first before uploading images.",
                                            "请先创建一个资料库后再上传图片。",
                                        ))
                                        .text_sm()
                                        .muted();
                                    } else if enabled {
                                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                                            ui.text(lang.t("Library", "资料库"))
                                                .text_size(11.5)
                                                .muted();
                                            for lib in &libs {
                                                let selected = next_up_lib == lib.id;
                                                let btn = ui.button(&lib.name).small();
                                                let clicked = if selected {
                                                    btn.primary().clicked()
                                                } else {
                                                    btn.outline().clicked()
                                                };
                                                if clicked {
                                                    next_up_lib = lib.id.clone();
                                                }
                                            }
                                        });
                                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                                            ui.text(lang.t("Expiration", "有效期"))
                                                .text_size(11.5)
                                                .muted();
                                            Self::render_share_expiry_selector(
                                                ui,
                                                lang,
                                                &mut next_up_exp,
                                            );
                                        });
                                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                                            ui.text_input(&mut next_up_prefix)
                                                .placeholder(lang.t(
                                                    "Folder prefix (optional)",
                                                    "目录前缀（可选）",
                                                ))
                                                .small()
                                                .w_fill();
                                            if ui
                                                .button(if hub.uploading {
                                                    lang.t("Uploading...", "上传中...")
                                                } else {
                                                    lang.t("Choose Image", "选择图片上传")
                                                })
                                                .primary()
                                                .small()
                                                .disabled(hub.uploading)
                                                .clicked()
                                            {
                                                pick_image = true;
                                            }
                                        });
                                    }
                                    if let Some(last) = &hub.last_uploaded {
                                        self.render_share_card(
                                            ui,
                                            last,
                                            next_w,
                                            next_q,
                                            t,
                                            &mut copy_req,
                                            &mut revoke_share_id,
                                        );
                                    }
                                });

                            // Upload tokens + PicGo config
                            ui.column()
                                .w_fill()
                                .p(10)
                                .gap(8)
                                .rounded(10)
                                .bg(t.surface_low)
                                .border(1, t.border)
                                .children(|ui| {
                                    ui.text(lang.t(
                                        "Upload Tokens (PicGo / API)",
                                        "上传令牌（PicGo / API）",
                                    ))
                                    .text_sm()
                                    .font_semibold();

                                    if let Some(raw_tok) = &hub.last_token {
                                        ui.column()
                                            .w_fill()
                                            .p(8)
                                            .gap(4)
                                            .rounded(8)
                                            .bg(t.primary_c)
                                            .border(1, t.primary)
                                            .children(|ui| {
                                                ui.text(lang.t(
                                                    "Copy this token now — it will not be shown again.",
                                                    "请立即复制保存该令牌，关闭后将不再显示。",
                                                ))
                                                .text_size(11.5);
                                                ui.row()
                                                    .w_fill()
                                                    .justify_between()
                                                    .items_center()
                                                    .gap(8)
                                                    .children(|ui| {
                                                        ui.text(raw_tok)
                                                            .text_size(11.5)
                                                            .font_semibold()
                                                            .truncate();
                                                        if ui
                                                            .button(lang.t(
                                                                "Copy Token",
                                                                "复制令牌",
                                                            ))
                                                            .primary()
                                                            .small()
                                                            .clicked()
                                                        {
                                                            copy_req = Some((
                                                                raw_tok.clone(),
                                                                lang.t("Token copied", "已复制令牌")
                                                                    .to_string(),
                                                            ));
                                                        }
                                                    });
                                            });
                                    }

                                    if enabled && !libs.is_empty() {
                                        ui.row().w_fill().gap(6).items_center().children(|ui| {
                                            ui.text(lang.t("Library", "资料库"))
                                                .text_size(11.5)
                                                .muted();
                                            for lib in &libs {
                                                let selected = next_tok_lib == lib.id;
                                                let btn = ui.button(&lib.name).small();
                                                let clicked = if selected {
                                                    btn.primary().clicked()
                                                } else {
                                                    btn.outline().clicked()
                                                };
                                                if clicked {
                                                    next_tok_lib = lib.id.clone();
                                                }
                                            }
                                        });
                                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                                            ui.text_input(&mut next_tok_name)
                                                .placeholder(lang.t("Token name", "令牌名称"))
                                                .small()
                                                .w_fill();
                                            ui.text_input(&mut next_tok_prefix)
                                                .placeholder(lang.t("Prefix", "目录前缀"))
                                                .small()
                                                .w_fill();
                                        });
                                        ui.row()
                                            .w_fill()
                                            .justify_between()
                                            .items_center()
                                            .gap(8)
                                            .children(|ui| {
                                                Self::render_share_expiry_selector(
                                                    ui,
                                                    lang,
                                                    &mut next_tok_exp,
                                                );
                                                if ui
                                                    .button(lang.t("Create", "生成"))
                                                    .primary()
                                                    .small()
                                                    .disabled(hub.creating_token)
                                                    .clicked()
                                                {
                                                    create_tok = true;
                                                }
                                            });
                                    }

                                    if hub.tokens.is_empty() {
                                        ui.text(lang.t("No upload tokens yet.", "暂无上传令牌。"))
                                            .text_size(11.5)
                                            .muted();
                                    } else {
                                        for tk in &hub.tokens {
                                            let lib_name = libs
                                                .iter()
                                                .find(|l| l.id == tk.library_id)
                                                .map(|l| l.name.as_str())
                                                .unwrap_or(tk.library_id.as_str());
                                            ui.row()
                                                .w_fill()
                                                .justify_between()
                                                .items_center()
                                                .gap(8)
                                                .children(|ui| {
                                                    ui.text(format!(
                                                        "{} · {}{}",
                                                        tk.name,
                                                        lib_name,
                                                        if tk.prefix.is_empty() {
                                                            String::new()
                                                        } else {
                                                            format!("/{}", tk.prefix)
                                                        }
                                                    ))
                                                    .text_sm()
                                                    .truncate();
                                                    if ui
                                                        .button(lang.t("Revoke", "撤销"))
                                                        .danger()
                                                        .small()
                                                        .clicked()
                                                    {
                                                        revoke_tok_id = Some(tk.id.clone());
                                                    }
                                                });
                                        }
                                    }

                                    let picgo_json = picgo_config_json(
                                        &server_url,
                                        hub.last_token
                                            .as_deref()
                                            .unwrap_or("<YOUR_CC_IMG_TOKEN>"),
                                    );
                                    if ui
                                        .button(lang.t(
                                            "Copy PicGo Config JSON",
                                            "复制 PicGo 配置 JSON",
                                        ))
                                        .outline()
                                        .small()
                                        .clicked()
                                    {
                                        copy_req = Some((
                                            picgo_json,
                                            lang.t("PicGo config copied", "已复制 PicGo 配置")
                                                .to_string(),
                                        ));
                                    }
                                });
                        });
                    }

                    ui.row().w_fill().justify_end().children(|ui| {
                        if ui.button(lang.t("Close", "关闭")).outline().clicked() {
                            close_dlg = true;
                        }
                    });
                });
            });

        self.shares_hub.tab = next_tab;
        self.shares_hub.upload_lib_id = next_up_lib;
        self.shares_hub.upload_prefix = next_up_prefix;
        self.shares_hub.upload_expiry_idx = next_up_exp;
        self.shares_hub.tok_name = next_tok_name;
        self.shares_hub.tok_lib_id = next_tok_lib;
        self.shares_hub.tok_prefix = next_tok_prefix;
        self.shares_hub.tok_expiry_idx = next_tok_exp;
        self.shares_hub.variant_w_idx = next_w;
        self.shares_hub.variant_q_idx = next_q;

        if let Some((text, msg)) = copy_req {
            ui.copy_text(&text);
            self.push_toast(msg, ToastKind::Success);
        }
        if do_refresh {
            self.reload_shares_hub();
        }
        if pick_image {
            ui.show_file_dialog(
                FD_UPLOAD_IMAGE,
                FileDialog::open_files()
                    .title(lang.t("Choose Image to Upload", "选择要上传的图片")),
            );
        }
        if create_tok {
            self.start_create_image_token();
        }
        if let Some(id) = revoke_share_id {
            self.start_revoke_share(id);
        }
        if let Some(id) = revoke_tok_id {
            self.start_revoke_image_token(id);
        }
        if close_dlg {
            ui.close_dialog(DLG_SHARES_HUB);
            self.shares_hub.last_token = None;
        }
        if ui.dialog_dismissed(DLG_SHARES_HUB) {
            self.shares_hub.last_token = None;
        }
    }
}

impl App for CloudCoveApp {
    fn update(&mut self, app: &mut AppControl<'_>) {
        if let Ok(mut guard) = self.waker.lock() {
            *guard = Some(app.waker());
        }
        self.start_background_tasks();
        self.drain_events();

        // macOS: keep syncing in background when window is closed, and reopen when clicking Dock icon.
        #[cfg(target_os = "macos")]
        {
            if app.reopened() && app.windows().is_empty() {
                app.open_window(Window::MAIN, self.window_options());
            }
        }
        // Windows / Linux: quit when the main window closes.
        #[cfg(not(target_os = "macos"))]
        {
            if app.windows().is_empty() {
                self.manager.stop_all();
                app.quit();
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.poll_file_dialogs(ui);
        self.flush_pending_ui_state(ui);

        let current_theme = self.effective_theme(ui);
        let t = current_theme.palette();

        if self.config.account.is_none() {
            self.render_auth(ui, current_theme, t);
        } else {
            self.render_workspace(ui, t);
        }
        // Global dialogs accessible both before and after sign-in.
        self.render_download_dialog(ui, t);
        self.render_settings_dialog(ui);
        self.render_password_dialog(ui, t);
    }
}

const HISTORY_COLOR: Color = Color::hex(0xf59e0b);

fn render_title_bar(ui: &mut Ui<'_>, bg: Color) {
    let bar = ui.title_bar_insets();
    if bar.height <= 0.0 {
        return;
    }
    ui.row()
        .w_fill()
        .h(bar.height)
        .bg(bg)
        .drag_window()
        .center()
        .children(|ui| {
            ui.text("CloudCove").text_size(13).font_semibold().muted();
        });
}

fn settings_row(ui: &mut Ui<'_>, label: &str, desc: &str, control: impl FnOnce(&mut Ui<'_>)) {
    ui.row()
        .w_fill()
        .items_center()
        .justify_between()
        .gap(16)
        .py(10)
        .children(|ui| {
            ui.column().w_fill().gap(2).children(|ui| {
                ui.text(label).font_medium();
                ui.text(desc).text_sm().muted();
            });
            control(ui);
        });
    ui.separator();
}

fn render_storage_bar(
    ui: &mut Ui<'_>,
    width: impl Into<Sizing>,
    height: f32,
    cur_frac: f32,
    hist_frac: f32,
    t: ThemePalette,
) {
    let track = t.surface_container;
    let cur_col = t.primary;
    let r = height * 0.5;
    ui.canvas(width, height).paint(move |p| {
        let (w, h) = p.size();
        p.rounded(Rect::new(0.0, 0.0, w, h), r, track);
        let cur_w = (w * cur_frac).clamp(0.0, w);
        let hist_w = (w * hist_frac).clamp(0.0, w - cur_w);
        if cur_w > 0.0 {
            let draw_w = cur_w.max(h.min(w));
            p.rounded(Rect::new(0.0, 0.0, draw_w, h), r, cur_col);
        }
        if hist_w > 0.0 {
            let start_x = cur_w.min(w);
            let draw_w = hist_w.max(h.min(w - start_x));
            p.rounded(Rect::new(start_x, 0.0, draw_w, h), r, HISTORY_COLOR);
        }
    });
}

fn render_storage_stat_box(
    ui: &mut Ui<'_>,
    label: &str,
    value: String,
    dot_color: Option<Color>,
    t: ThemePalette,
) {
    ui.column()
        .w_fill()
        .p(10)
        .gap(4)
        .rounded(10)
        .bg(t.surface_low)
        .border(1, t.border)
        .children(|ui| {
            ui.row().items_center().gap(6).children(|ui| {
                if let Some(col) = dot_color {
                    ui.column().size(8, 8).rounded_full().bg(col).children(|_| {});
                }
                ui.text(label).text_size(11.5).muted();
            });
            ui.text(value).font_semibold();
        });
}

fn render_file_type_chip(ui: &mut Ui<'_>, is_dir: bool, name: &str, t: ThemePalette) {
    let (bg, fg, glyph) = if is_dir {
        (t.primary_c, t.primary, "▤")
    } else {
        let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        match ext.as_str() {
            "pdf" => (t.danger_c, t.danger, "PDF"),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" | "heic" | "avif" => {
                (t.primary_c, t.primary, "IMG")
            }
            "zip" | "tar" | "gz" | "tgz" | "rar" | "7z" | "bz2" | "xz" => {
                (t.tertiary_c, t.tertiary, "ZIP")
            }
            "md" | "txt" | "json" | "xml" | "csv" | "yaml" | "yml" | "js" | "ts" | "rs" | "py"
            | "css" | "html" | "log" | "toml" | "sh" | "doc" | "docx" => {
                (t.surface_container, t.secondary, "DOC")
            }
            _ => (t.surface_container, t.muted, "FILE"),
        }
    };
    let text_sz = if is_dir { 13.0 } else { 9.0 };
    ui.column()
        .size(30, 30)
        .rounded(8)
        .bg(bg)
        .center()
        .children(|ui| {
            ui.text(glyph).text_size(text_sz).font_bold().text_color(fg);
        });
}

#[cfg(test)]
mod tests {
    use super::{
        AccountConfig, Arc, BindingStatus, CloudBrowserState, CloudCoveApp, HashMap, ItemKind,
        Lang, LibraryInfo, PathBuf, Runtime, SearchItem, StorageBreakdown, SyncManager, ThemeMode,
        TransferStats, Usage, dark_cpui_theme, fmt_bytes_mode, fmt_speed, fmt_u64_commas,
        format_global_speed, format_library_stats, format_syncing_badge, library_webdav_url,
        light_cpui_theme,
    };

    #[test]
    fn builds_library_webdav_urls_with_encoding() {
        assert_eq!(
            library_webdav_url("https://pan.example.com/dav", "myfile", ""),
            "https://pan.example.com/dav/myfile"
        );
        assert_eq!(
            library_webdav_url("https://pan.example.com/dav/", "Work Docs", ""),
            "https://pan.example.com/dav/Work%20Docs"
        );
        assert_eq!(
            library_webdav_url("https://pan.example.com/dav", "工作文档", ""),
            "https://pan.example.com/dav/%E5%B7%A5%E4%BD%9C%E6%96%87%E6%A1%A3"
        );
        assert_eq!(
            library_webdav_url("https://pan.example.com/dav", "myfile", "konode"),
            "https://pan.example.com/dav/myfile/konode"
        );
        assert_eq!(
            library_webdav_url(
                "https://pan.example.com/dav/",
                "myfile",
                "/项目 A/笔记/"
            ),
            "https://pan.example.com/dav/myfile/%E9%A1%B9%E7%9B%AE%20A/%E7%AC%94%E8%AE%B0"
        );
    }

    #[test]
    fn formats_library_stats_in_standard_and_mac_modes() {
        assert_eq!(fmt_u64_commas(0), "0");
        assert_eq!(fmt_u64_commas(2_171), "2,171");
        assert_eq!(fmt_u64_commas(2_709_328_604), "2,709,328,604");
        assert_eq!(fmt_bytes_mode(2_709_328_604, false), "2.5 GB");
        assert_eq!(fmt_bytes_mode(2_709_328_604, true), "2.71 GB");

        let mut lib = LibraryInfo {
            id: "l1".into(),
            name: "myfile".into(),
            head: None,
            seq: 1,
            bytes: 2_709_328_604,
            files: 1972,
            dirs: 0,
            finder_items: Some(2171),
            created: 0,
            updated: 0,
        };
        assert_eq!(
            format_library_stats(Lang::Zh, &lib, false),
            "标准 · 1972 个文件 · 2.5 GB"
        );
        assert_eq!(
            format_library_stats(Lang::En, &lib, false),
            "Standard · 1972 file(s) · 2.5 GB"
        );

        lib.dirs = 221;
        assert_eq!(
            format_library_stats(Lang::Zh, &lib, false),
            "标准 · 1972 个文件 · 221 个文件夹（共 2193 项）· 2.5 GB"
        );
        assert_eq!(
            format_library_stats(Lang::En, &lib, false),
            "Standard · 1972 file(s) · 221 folder(s) (2193 items) · 2.5 GB"
        );
        assert_eq!(
            format_library_stats(Lang::Zh, &lib, true),
            "Mac · 共 2,171 个项目 · 2.71 GB（2,709,328,604 字节）"
        );
        assert_eq!(
            format_library_stats(Lang::En, &lib, true),
            "Mac · 2,171 item(s) · 2.71 GB (2,709,328,604 bytes)"
        );
    }

    #[test]
    fn computes_storage_breakdown_with_inferred_history() {
        let empty_lib = LibraryInfo {
            id: "l1".into(),
            name: "myfile".into(),
            head: None,
            seq: 2,
            bytes: 0,
            files: 0,
            dirs: 0,
            finder_items: None,
            created: 0,
            updated: 0,
        };
        // Even before GC updates server `history`, deleting all files from libraries infers history/reclaimable space.
        let pre_gc = Usage {
            current: 678 * 1024 * 1024,
            history: 0,
            quota: 9 * 1024 * 1024 * 1024,
        };
        let bd = StorageBreakdown::from_usage(Some(&pre_gc), &[empty_lib]);
        assert_eq!(bd.current, 0);
        assert_eq!(bd.history, 678 * 1024 * 1024);
        assert_eq!(bd.used, 678 * 1024 * 1024);

        // With active files + explicit server history
        let active_lib = LibraryInfo {
            id: "l2".into(),
            name: "docs".into(),
            head: None,
            seq: 3,
            bytes: 200,
            files: 1,
            dirs: 0,
            finder_items: None,
            created: 0,
            updated: 0,
        };
        let post_gc = Usage {
            current: 200,
            history: 300,
            quota: 1000,
        };
        let bd2 = StorageBreakdown::from_usage(Some(&post_gc), &[active_lib]);
        assert_eq!(bd2.current, 200);
        assert_eq!(bd2.history, 300);
        assert_eq!(bd2.fractions(), (0.2, 0.3));
    }

    #[test]
    fn renders_auth_workspace_and_browser_offscreen() {
        let rt = Arc::new(Runtime::new().unwrap());
        let dir = std::env::temp_dir().join("cloudcove-cpui-render-test");
        let manager = SyncManager::new(rt.handle().clone());
        let mut app = CloudCoveApp::new(rt, dir, manager);
        app.config.account = None;

        let mut target = cpui::Offscreen::new(960.0, 640.0, 1.0).unwrap();
        let mut ctx = cpui::Context::new(light_cpui_theme());

        // 1. Auth screen (light)
        ctx.frame(&mut target, &mut app);
        let snap = target.snapshot();
        assert_eq!((snap.width, snap.height), (960, 640));
        assert!(snap.pixels.iter().any(|&p| p != snap.pixels[0]));

        // 2. Workspace library list (dark)
        app.config.account = Some(AccountConfig {
            server_url: "http://localhost:8787".into(),
            username: "alice".into(),
            display_name: "Alice".into(),
            token: "tok".into(),
            device_id: "dev1".into(),
            device_name: "Mac".into(),
        });
        let lib = LibraryInfo {
            id: "lib-1".into(),
            name: "Documents".into(),
            head: None,
            seq: 1,
            files: 3,
            dirs: 1,
            finder_items: Some(4),
            bytes: 4096,
            created: 0,
            updated: 0,
        };
        app.libraries = vec![lib.clone()];
        let mut dark_ctx = cpui::Context::new(dark_cpui_theme());
        dark_ctx.frame(&mut target, &mut app);
        assert_eq!(target.snapshot().pixels.len(), 960 * 640);

        // 3. Cloud file browser
        app.browser = Some(CloudBrowserState {
            library: lib,
            path: "work/reports".into(),
            items: vec![
                SearchItem {
                    path: "work/reports/2026".into(),
                    name: "2026".into(),
                    kind: ItemKind::Dir,
                    sha: String::new(),
                    size: None,
                    mtime: Some(1_700_000_000_000),
                    chunks: None,
                },
                SearchItem {
                    path: "work/reports/summary.pdf".into(),
                    name: "summary.pdf".into(),
                    kind: ItemKind::File,
                    sha: "abc".into(),
                    size: Some(2048),
                    mtime: Some(1_700_000_000_000),
                    chunks: None,
                },
            ],
            search_query: None,
            search_truncated: false,
            loading: false,
            error: None,
            busy_text: None,
            renaming_path: None,
            confirm_delete: None,
            last_downloaded_path: Some(PathBuf::from("/tmp/summary.pdf")),
        });
        dark_ctx.frame(&mut target, &mut app);
        let browser_pixels = target.snapshot().pixels.clone();
        assert_eq!(browser_pixels.len(), 960 * 640);

        // 4. Settings dialog open
        app.open_settings_dialog_next = true;
        dark_ctx.frame(&mut target, &mut app);
        let settings_pixels = target.snapshot().pixels.clone();
        assert_eq!(settings_pixels.len(), 960 * 640);
        assert_ne!(browser_pixels, settings_pixels);

        // 5. Shares Hub dialog open with long percent-encoded URL (light theme)
        app.lang = Lang::Zh;
        let mut hub_target = cpui::Offscreen::new(960.0, 640.0, 1.0).unwrap();
        let mut hub_ctx = cpui::Context::new(light_cpui_theme());
        app.shares_hub = super::SharesHubState {
            tab: super::SharesHubTab::ImageHost,
            caps: Some(cloudcove_sync_core::api::ShareCapabilities {
                enabled: true,
                backend: "r2".into(),
                images_binding: true,
                scales: vec![25, 50, 75, 200],
                qualities: vec![75, 90],
            }),
            upload_lib_id: "lib1".into(),
            tok_lib_id: "lib1".into(),
            tokens: vec![cloudcove_sync_core::api::ImageTokenInfo {
                id: "t_1".into(),
                name: "PicGo".into(),
                library_id: "lib1".into(),
                prefix: "blog/".into(),
                created_at: 1_700_000_000_000,
                expires_at: None,
                last_used_at: None,
                active: true,
            }],
            shares: vec![cloudcove_sync_core::api::ShareLink {
                id: "s_eipn5hbjfmrdsxvmsuu5wdkw24".into(),
                library_id: "lib1".into(),
                path: "2026/12/abcd_剩男.jpg".into(),
                kind: "image".into(),
                filename: "剩男.jpg".into(),
                content_type: "image/jpeg".into(),
                download: false,
                created_at: 1_700_000_000_000,
                expires_at: None,
                revoked_at: None,
                active: true,
                url: "https://pan.lst.loc.cc/s/s_eipn5hbjfmrdsxvmsuu5wdkw24/%E5%89%A9%E7%94%B7.jpg".into(),
                markdown: "![剩男.jpg](https://pan.lst.loc.cc/s/s_eipn5hbjfmrdsxvmsuu5wdkw24/%E5%89%A9%E7%94%B7.jpg)".into(),
                html: "<img src=\"https://pan.lst.loc.cc/s/s_eipn5hbjfmrdsxvmsuu5wdkw24/%E5%89%A9%E7%94%B7.jpg\" alt=\"剩男.jpg\" />".into(),
                variants: Some(HashMap::new()),
            }],
            ..Default::default()
        };
        app.open_shares_hub_next = true;
        for _ in 0..2 {
            hub_ctx.frame(&mut hub_target, &mut app);
        }
        let snap = hub_target.snapshot();
        assert_eq!((snap.width, snap.height), (960, 640));
    }

    #[test]
    fn resolves_and_toggles_theme_mode() {
        assert_eq!(ThemeMode::resolve(Some("dark"), false), ThemeMode::Dark);
        assert_eq!(ThemeMode::resolve(Some("light"), true), ThemeMode::Light);
        assert_eq!(ThemeMode::resolve(None, true), ThemeMode::Dark);
        assert_eq!(ThemeMode::resolve(None, false), ThemeMode::Light);
        assert_eq!(ThemeMode::Light.toggle(), ThemeMode::Dark);
        assert_eq!(ThemeMode::Dark.toggle(), ThemeMode::Light);
        assert_eq!(ThemeMode::Dark.code(), "dark");
    }

    #[test]
    fn formats_sync_speed_badges_in_en_and_zh() {
        assert_eq!(fmt_speed(0), "0 B/s");
        assert_eq!(fmt_speed(2 * 1024 * 1024), "2.0 MB/s");

        let idle = TransferStats::default();
        assert_eq!(format_syncing_badge(Lang::En, idle), "Syncing...");
        assert_eq!(format_syncing_badge(Lang::Zh, idle), "正在同步...");

        let up_only = TransferStats {
            upload_bps: 1536 * 1024,
            uploaded_bytes: 500,
            total_bytes: 1000,
            ..Default::default()
        };
        assert_eq!(
            format_syncing_badge(Lang::En, up_only),
            "Syncing · ↑ 1.5 MB/s · 50%"
        );
        assert_eq!(
            format_syncing_badge(Lang::Zh, up_only),
            "同步中 · ↑ 1.5 MB/s · 50%"
        );

        let both = TransferStats {
            upload_bps: 512 * 1024,
            download_bps: 3 * 1024 * 1024,
            uploaded_bytes: 250,
            downloaded_bytes: 250,
            total_bytes: 2000,
            ..Default::default()
        };
        assert_eq!(
            format_syncing_badge(Lang::Zh, both),
            "同步中 · ↑ 512.0 KB/s · ↓ 3.0 MB/s · 25%"
        );

        let mut statuses = HashMap::new();
        statuses.insert(
            "a".into(),
            BindingStatus::Syncing {
                stats: up_only,
                active: None,
            },
        );
        statuses.insert(
            "b".into(),
            BindingStatus::Syncing {
                stats: both,
                active: None,
            },
        );
        // Total transferred = 500 + 500 = 1000, total needed = 1000 + 2000 = 3000 -> 33%
        assert_eq!(
            format_global_speed(&statuses).as_deref(),
            Some("↑ 2.0 MB/s  ↓ 3.0 MB/s  33%")
        );
    }

    #[test]
    fn open_shares_hub_clears_last_token() {
        let rt = Arc::new(Runtime::new().unwrap());
        let dir = std::env::temp_dir().join(format!(
            "cloudcove-shares-hub-token-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let manager = SyncManager::new(rt.handle().clone());
        let mut app = CloudCoveApp::new(rt, dir.clone(), manager);
        app.config.account = None;
        app.shares_hub.last_token = Some("cc_img_secret".into());

        app.open_shares_hub();

        assert!(app.shares_hub.last_token.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
