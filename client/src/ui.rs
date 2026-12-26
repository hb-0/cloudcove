//! Seafile-inspired GPUI desktop UI for CloudCove.
//! Supports login/register, cloud library management, native OS folder picker
//! binding, real-time bidirectional sync status, WebDAV URL copy, and live sync log.

use crate::i18n::Lang;
use crate::input::{InputEvent, TextInput};
use cloudcove_sync_core::api::{
    ApiClient, LibraryInfo, MeResponse, SearchItem, join_remote_path, parent_remote_path,
    unique_local_path,
};
use cloudcove_sync_core::config::{
    AccountConfig, AppConfig, SyncBinding, SyncMode, SyncState, default_device_name, new_device_id,
};
use cloudcove_sync_core::manager::{
    BindingStatus, ManagerEvent, ManagerLogKind, SyncManager, TransferStats,
};
use cloudcove_sync_core::objects::{ItemKind, valid_name};
use cloudcove_sync_core::sync::now_ms;
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use tokio::runtime::Runtime;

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
enum ThemeMode {
    Light,
    Dark,
}

impl ThemeMode {
    fn resolve(saved: Option<&str>, appearance: WindowAppearance) -> Self {
        match saved {
            Some("dark") => Self::Dark,
            Some("light") => Self::Light,
            _ => match appearance {
                WindowAppearance::Dark | WindowAppearance::VibrantDark => Self::Dark,
                _ => Self::Light,
            },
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

    fn is_dark(self) -> bool {
        matches!(self, Self::Dark)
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
    is_dark: bool,
    bg: Rgba,
    surface: Rgba,
    surface_low: Rgba,
    surface_container: Rgba,
    surface_high: Rgba,
    hover: Rgba,
    border: Rgba,
    text: Rgba,
    muted: Rgba,
    outline: Rgba,
    primary: Rgba,
    primary_h: Rgba,
    on_primary: Rgba,
    primary_c: Rgba,
    on_primary_c: Rgba,
    secondary: Rgba,
    tertiary: Rgba,
    tertiary_c: Rgba,
    on_tertiary_c: Rgba,
    success_c: Rgba,
    on_success_c: Rgba,
    danger: Rgba,
    danger_c: Rgba,
    on_danger_c: Rgba,
    backdrop: Rgba,
    toast_bg: Rgba,
    toast_fg: Rgba,
}

impl ThemePalette {
    fn light() -> Self {
        Self {
            is_dark: false,
            bg: rgb(0xf5f7fc),
            surface: rgb(0xffffff),
            surface_low: rgb(0xf7f8fd),
            surface_container: rgb(0xeff2fa),
            surface_high: rgb(0xe6e9f4),
            hover: rgb(0xf2f5fc),
            border: rgb(0xe2e6f2),
            text: rgb(0x191b24),
            muted: rgb(0x5a5e6e),
            outline: rgb(0x727687),
            primary: rgb(0x4da6ec),
            primary_h: rgb(0x3895e0),
            on_primary: rgb(0xffffff),
            primary_c: rgb(0xe2f2fd),
            on_primary_c: rgb(0x1b77c5),
            secondary: rgb(0x3b79b0),
            tertiary: rgb(0xa33200),
            tertiary_c: rgb(0xffede6),
            on_tertiary_c: rgb(0x7a2500),
            success_c: rgb(0xe0f4f1),
            on_success_c: rgb(0x0a4f4a),
            danger: rgb(0xba1a1a),
            danger_c: rgb(0xffdad6),
            on_danger_c: rgb(0x93000a),
            backdrop: rgba(0x10131c66),
            toast_bg: rgb(0x191b24),
            toast_fg: rgb(0xffffff),
        }
    }

    fn dark() -> Self {
        Self {
            is_dark: true,
            bg: rgb(0x10131c),
            surface: rgb(0x171b26),
            surface_low: rgb(0x1c212e),
            surface_container: rgb(0x222838),
            surface_high: rgb(0x2b3245),
            hover: rgb(0x1e2433),
            border: rgb(0x2b3347),
            text: rgb(0xe6e8f2),
            muted: rgb(0xa6aec4),
            outline: rgb(0x8c93a8),
            primary: rgb(0x67b0eb),
            primary_h: rgb(0x83c2f5),
            on_primary: rgb(0x072640),
            primary_c: rgb(0x133857),
            on_primary_c: rgb(0xd6ecfc),
            secondary: rgb(0x8ec5f0),
            tertiary: rgb(0xffb59d),
            tertiary_c: rgb(0x4d2518),
            on_tertiary_c: rgb(0xffdbd0),
            success_c: rgb(0x133a37),
            on_success_c: rgb(0xccfbf1),
            danger: rgb(0xffb4ab),
            danger_c: rgb(0x4b1518),
            on_danger_c: rgb(0xffdad6),
            backdrop: rgba(0x07090eb0),
            toast_bg: rgb(0xe6e8f2),
            toast_fg: rgb(0x10131c),
        }
    }

    fn card_shadow(self) -> Vec<BoxShadow> {
        vec![BoxShadow {
            color: if self.is_dark {
                rgba(0x00000048).into()
            } else {
                rgba(0x0f172a0d).into()
            },
            offset: point(px(0.), px(4.)),
            blur_radius: px(20.),
            spread_radius: px(0.),
            inset: false,
        }]
    }
}

pub struct CloudCoveApp {
    rt: Arc<Runtime>,
    config_dir: PathBuf,
    config: AppConfig,
    lang: Lang,
    theme: ThemeMode,
    manager: SyncManager,

    // Auth form state
    register_mode: bool,
    auth_busy: bool,
    auth_error: Option<String>,
    server_input: Entity<TextInput>,
    user_input: Entity<TextInput>,
    pass_input: Entity<TextInput>,

    // Main workspace state
    me: Option<MeResponse>,
    libraries: Vec<LibraryInfo>,
    statuses: HashMap<String, BindingStatus>,
    global_paused: bool,
    loading_libs: bool,
    refresh_queued: Option<bool>,
    logs: Vec<LogItem>,
    toast: Option<String>,

    // Cloud file browser & modal dialog state
    browser: Option<CloudBrowserState>,
    search_input: Entity<TextInput>,
    rename_input: Entity<TextInput>,
    name_dialog: Option<NameDialogKind>,
    name_dialog_input: Entity<TextInput>,
    download_dialog: Option<DownloadDialogState>,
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
        if let BindingStatus::Syncing(s) = st {
            up = up.saturating_add(s.upload_bps);
            down = down.saturating_add(s.download_bps);
            done = done.saturating_add(s.transferred_bytes());
            total = total.saturating_add(s.total_bytes);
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

fn fmt_clock(ms: u64) -> String {
    use std::time::{Duration, UNIX_EPOCH};
    let secs = (ms / 1000) as i64;
    let _ = UNIX_EPOCH + Duration::from_millis(ms);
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

impl CloudCoveApp {
    pub fn new(
        rt: Arc<Runtime>,
        config_dir: PathBuf,
        manager: SyncManager,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let config = AppConfig::load(&config_dir).unwrap_or_default();
        let lang = Lang::resolve(config.language.as_deref());
        let theme = ThemeMode::resolve(config.theme.as_deref(), window.appearance());
        let is_dark = theme.is_dark();
        let default_server = config
            .account
            .as_ref()
            .map(|a| a.server_url.clone())
            .unwrap_or_else(|| "http://localhost:8787".to_string());

        let server_input = cx.new(|cx| {
            TextInput::new("http://localhost:8787", false, cx)
                .with_value(default_server)
                .with_dark(is_dark)
        });
        let user_input = cx.new(|cx| {
            TextInput::new(lang.t("Username", "用户名"), false, cx).with_dark(is_dark)
        });
        let pass_input = cx.new(|cx| {
            TextInput::new(lang.t("Password (at least 6 chars)", "密码（至少 6 位）"), true, cx)
                .with_dark(is_dark)
        });
        let name_dialog_input = cx.new(|cx| {
            TextInput::new(lang.t("Enter name", "输入名称"), false, cx).with_dark(is_dark)
        });
        let search_input = cx.new(|cx| {
            TextInput::new(lang.t("Search files...", "搜索文件名..."), false, cx)
                .with_dark(is_dark)
                .with_pill(true)
        });
        let rename_input = cx.new(|cx| {
            TextInput::new(lang.t("Enter new name", "输入新名称"), false, cx).with_dark(is_dark)
        });

        // Wire Tab & Enter between login form fields
        let u_clone = user_input.clone();
        cx.subscribe_in(&server_input, window, move |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Tab => {
                let h = u_clone.read(cx).focus_handle(cx);
                window.focus(&h, cx);
            }
            InputEvent::Submit => this.submit_auth(window, cx),
            InputEvent::Changed => {}
        })
        .detach();

        let p_clone = pass_input.clone();
        cx.subscribe_in(&user_input, window, move |this, _, ev: &InputEvent, window, cx| match ev {
            InputEvent::Tab => {
                let h = p_clone.read(cx).focus_handle(cx);
                window.focus(&h, cx);
            }
            InputEvent::Submit => this.submit_auth(window, cx),
            InputEvent::Changed => {}
        })
        .detach();

        cx.subscribe_in(&pass_input, window, |this, _, ev: &InputEvent, window, cx| {
            if *ev == InputEvent::Submit {
                this.submit_auth(window, cx);
            }
        })
        .detach();

        cx.subscribe_in(&name_dialog_input, window, |this, _, ev: &InputEvent, _window, cx| {
            if *ev == InputEvent::Submit {
                this.submit_name_dialog(cx);
            }
        })
        .detach();

        cx.subscribe_in(&search_input, window, |this, _, ev: &InputEvent, _window, cx| {
            if *ev == InputEvent::Submit {
                this.submit_browser_search(cx);
            }
        })
        .detach();

        cx.subscribe_in(&rename_input, window, |this, _, ev: &InputEvent, _window, cx| {
            if *ev == InputEvent::Submit {
                this.submit_rename(cx);
            }
        })
        .detach();

        let mut app = Self {
            rt,
            config_dir,
            config,
            lang,
            theme,
            manager,
            register_mode: false,
            auth_busy: false,
            auth_error: None,
            server_input,
            user_input,
            pass_input,
            me: None,
            libraries: Vec::new(),
            statuses: HashMap::new(),
            global_paused: false,
            loading_libs: false,
            refresh_queued: None,
            logs: Vec::new(),
            toast: None,
            browser: None,
            search_input,
            rename_input,
            name_dialog: None,
            name_dialog_input,
            download_dialog: None,
        };

        // Load initial synced timestamps from saved states
        for b in &app.config.bindings {
            if b.paused {
                app.statuses.insert(b.library_id.clone(), BindingStatus::Paused);
            } else if let Ok(st) = SyncState::load(&app.config_dir, &b.library_id)
                && st.last_sync_ms > 0
            {
                app.statuses.insert(
                    b.library_id.clone(),
                    BindingStatus::Synced {
                        last_sync_ms: st.last_sync_ms,
                    },
                );
            }
        }

        // Subscribe to background SyncManager events via bridge channel
        app.start_event_pump(cx);
        app.start_periodic_refresh(cx);

        if app.config.account.is_some() {
            app.refresh_account_and_libs(cx);
            app.apply_watchers();
        }

        app
    }

    fn start_event_pump(&self, cx: &mut Context<Self>) {
        let mut rx = self.manager.subscribe();
        let (tx, gpui_rx) = async_channel::unbounded::<ManagerEvent>();
        self.rt.spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(ev) => {
                        if tx.send(ev).await.is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(_) => break,
                }
            }
        });

        cx.spawn(async move |this, cx| {
            while let Ok(ev) = gpui_rx.recv().await {
                let ok = this.update(cx, |app, cx| {
                    match ev {
                        ManagerEvent::StatusChanged { library_id, status } => {
                            app.statuses.insert(library_id, status);
                        }
                        ManagerEvent::Log {
                            time_ms,
                            library_name,
                            kind,
                            is_error,
                        } => {
                            let should_refresh =
                                matches!(kind, ManagerLogKind::SyncCompleted { .. });
                            app.logs.insert(
                                0,
                                LogItem {
                                    time_text: fmt_clock(time_ms),
                                    library_name,
                                    content: LogContent::Manager(kind),
                                    is_error,
                                },
                            );
                            if app.logs.len() > 100 {
                                app.logs.truncate(100);
                            }
                            if should_refresh {
                                app.refresh_account_and_libs_inner(true, cx);
                            }
                        }
                    }
                    cx.notify();
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn start_periodic_refresh(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(60))
                    .await;
                let ok = this.update(cx, |app, cx| {
                    if app.config.account.is_some() && !app.loading_libs {
                        app.refresh_account_and_libs_inner(true, cx);
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn push_toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        let msg = msg.into();
        self.toast = Some(msg.clone());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(3))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.toast.as_deref() == Some(msg.as_str()) {
                    app.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_language(&mut self, cx: &mut Context<Self>) {
        self.lang = self.lang.toggle();
        self.config.language = Some(self.lang.code().to_string());
        let _ = self.config.save(&self.config_dir);

        let lang = self.lang;
        self.user_input
            .update(cx, |inp, cx| inp.set_placeholder(lang.t("Username", "用户名"), cx));
        self.pass_input.update(cx, |inp, cx| {
            inp.set_placeholder(lang.t("Password (at least 6 chars)", "密码（至少 6 位）"), cx)
        });
        let name_placeholder = match self.name_dialog {
            Some(NameDialogKind::CreateFolder) => {
                lang.t("New cloud folder name", "输入新建云端文件夹名称")
            }
            _ => lang.t("e.g. Work Docs, Photos", "例如：工作文档、照片备份"),
        };
        self.name_dialog_input
            .update(cx, |inp, cx| inp.set_placeholder(name_placeholder, cx));
        self.search_input.update(cx, |inp, cx| {
            inp.set_placeholder(lang.t("Search files...", "搜索文件名..."), cx)
        });
        self.rename_input.update(cx, |inp, cx| {
            inp.set_placeholder(lang.t("Enter new name", "输入新名称"), cx)
        });

        self.apply_watchers();
        cx.notify();
    }

    fn toggle_theme(&mut self, cx: &mut Context<Self>) {
        self.theme = self.theme.toggle();
        self.config.theme = Some(self.theme.code().to_string());
        let _ = self.config.save(&self.config_dir);

        let dark = self.theme.is_dark();
        for inp in [
            &self.server_input,
            &self.user_input,
            &self.pass_input,
            &self.name_dialog_input,
            &self.search_input,
            &self.rename_input,
        ] {
            inp.update(cx, |i, cx| i.set_dark(dark, cx));
        }
        cx.notify();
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

    fn submit_auth(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.auth_busy {
            return;
        }
        let server_url = self.server_input.read(cx).text().trim().trim_end_matches('/').to_string();
        let username = self.user_input.read(cx).text().trim().to_string();
        let password = self.pass_input.read(cx).text().to_string();

        if server_url.is_empty() || (!server_url.starts_with("http://") && !server_url.starts_with("https://")) {
            self.auth_error = Some(
                self.lang
                    .t(
                        "Server URL must start with http:// or https://",
                        "服务器地址必须以 http:// 或 https:// 开头",
                    )
                    .into(),
            );
            cx.notify();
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
            cx.notify();
            return;
        }

        self.auth_busy = true;
        self.auth_error = None;
        cx.notify();

        let register_mode = self.register_mode;
        let accept_lang = self.lang.accept_language().to_string();
        let device_id = new_device_id();
        let device_name = default_device_name();
        let rt = self.rt.clone();

        let (tx, rx) = async_channel::bounded(1);
        let srv = server_url.clone();
        let usr = username.clone();
        let dev_id = device_id.clone();
        let dev_name = device_name.clone();
        rt.spawn(async move {
            let res = if register_mode {
                ApiClient::register_with_lang(
                    &srv,
                    &usr,
                    &password,
                    &usr,
                    &dev_id,
                    &dev_name,
                    Some(&accept_lang),
                )
                .await
            } else {
                ApiClient::login_with_lang(
                    &srv,
                    &usr,
                    &password,
                    &dev_id,
                    &dev_name,
                    Some(&accept_lang),
                )
                .await
            };
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                app.auth_busy = false;
                match res {
                    Ok(auth) => {
                        app.pass_input.update(cx, |inp, cx| inp.clear(cx));
                        app.config.account = Some(AccountConfig {
                            server_url,
                            username: auth.user.username,
                            display_name: auth.user.display_name,
                            token: auth.token,
                            device_id,
                            device_name,
                        });
                        let _ = app.config.save(&app.config_dir);
                        app.refresh_account_and_libs(cx);
                        app.apply_watchers();
                        let msg = app.lang.t("Signed in", "登录成功");
                        app.push_toast(msg, cx);
                    }
                    Err(err) => {
                        app.auth_error = Some(format!("{err:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn logout(&mut self, cx: &mut Context<Self>) {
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
        self.name_dialog = None;
        self.download_dialog = None;
        cx.notify();
    }

    fn append_log(&mut self, library_name: impl Into<String>, message: impl Into<String>, is_error: bool) {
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

    fn refresh_account_and_libs(&mut self, cx: &mut Context<Self>) {
        self.refresh_account_and_libs_inner(false, cx);
    }

    fn refresh_account_and_libs_inner(&mut self, silent: bool, cx: &mut Context<Self>) {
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
        cx.notify();

        let (tx, rx) = async_channel::bounded(1);
        self.rt.spawn(async move {
            let res = async {
                let me = api.me().await?;
                let libs = api.list_libraries().await?;
                Ok::<_, anyhow::Error>((me, libs))
            }
            .await;
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                let same_session = app
                    .config
                    .account
                    .as_ref()
                    .is_some_and(|a| a.token == token);
                if !same_session {
                    return;
                }
                app.loading_libs = false;
                match res {
                    Ok((me, libs)) => {
                        app.me = Some(me);
                        if let Some(browser) = app.browser.as_mut()
                            && let Some(updated) = libs.iter().find(|l| l.id == browser.library.id)
                        {
                            browser.library = updated.clone();
                        }
                        app.libraries = libs;
                    }
                    Err(err) => {
                        if !silent {
                            let msg = match app.lang {
                                Lang::En => format!("Refresh failed: {err:#}"),
                                Lang::Zh => format!("刷新失败：{err:#}"),
                            };
                            app.push_toast(msg, cx);
                        }
                    }
                }
                if let Some(next_silent) = app.refresh_queued.take() {
                    app.refresh_account_and_libs_inner(next_silent, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_name_dialog(
        &mut self,
        kind: NameDialogKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lang = self.lang;
        let placeholder = match kind {
            NameDialogKind::CreateLibrary => {
                lang.t("e.g. Work Docs, Photos", "例如：工作文档、照片备份")
            }
            NameDialogKind::CreateFolder => {
                lang.t("New cloud folder name", "输入新建云端文件夹名称")
            }
        };
        self.name_dialog_input.update(cx, |inp, cx| {
            inp.clear(cx);
            inp.set_placeholder(placeholder, cx);
        });
        self.name_dialog = Some(kind);
        let focus = self.name_dialog_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn submit_name_dialog(&mut self, cx: &mut Context<Self>) {
        match self.name_dialog {
            Some(NameDialogKind::CreateLibrary) => self.create_library(cx),
            Some(NameDialogKind::CreateFolder) => self.create_remote_folder(cx),
            None => {}
        }
    }

    fn create_library(&mut self, cx: &mut Context<Self>) {
        let name = self.name_dialog_input.read(cx).text().trim().to_string();
        if name.is_empty() {
            let msg = self.lang.t("Please enter a library name", "请输入资料库名称");
            self.push_toast(msg, cx);
            return;
        }
        if !valid_name(&name) {
            let msg = self.lang.t(
                "Invalid library name (cannot contain / \\ or illegal characters)",
                "资料库名称不合法（不能包含 / \\ 等非法字符）",
            );
            self.push_toast(msg, cx);
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };
        self.name_dialog = None;
        self.name_dialog_input.update(cx, |inp, cx| inp.clear(cx));
        cx.notify();

        let (tx, rx) = async_channel::bounded(1);
        let n = name.clone();
        self.rt.spawn(async move {
            let _ = tx.send(api.create_library(&n).await).await;
        });

        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |app, cx| match res {
                Ok(lib) => {
                    app.libraries.push(lib);
                    let msg = match app.lang {
                        Lang::En => format!("Created library \"{name}\""),
                        Lang::Zh => format!("已创建资料库「{name}」"),
                    };
                    app.push_toast(msg, cx);
                    cx.notify();
                }
                Err(err) => {
                    let msg = match app.lang {
                        Lang::En => format!("Create failed: {err:#}"),
                        Lang::Zh => format!("创建失败：{err:#}"),
                    };
                    app.push_toast(msg, cx);
                }
            });
        })
        .detach();
    }

    fn pick_folder_for_library(&mut self, lib: LibraryInfo, cx: &mut Context<Self>) {
        let prompt_text = match self.lang {
            Lang::En => format!("Choose a local sync folder for \"{}\"", lib.name),
            Lang::Zh => format!("选择「{}」的本地同步文件夹", lib.name),
        };
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(prompt_text.into()),
        });

        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            let Some(local_dir) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                // Remove previous binding for this library if any.
                app.config.bindings.retain(|b| b.library_id != lib.id);
                app.config.bindings.push(SyncBinding {
                    library_id: lib.id.clone(),
                    library_name: lib.name.clone(),
                    local_dir: local_dir.clone(),
                    mode: SyncMode::Bidirectional,
                    paused: false,
                });
                let _ = app.config.save(&app.config_dir);
                app.apply_watchers();
                let msg = match app.lang {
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
                app.push_toast(msg, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_binding_pause(&mut self, lib_id: &str, cx: &mut Context<Self>) {
        if let Some(b) = self.config.bindings.iter_mut().find(|b| b.library_id == lib_id) {
            b.paused = !b.paused;
            let _ = self.config.save(&self.config_dir);
            self.apply_watchers();
            cx.notify();
        }
    }

    fn unbind_library(&mut self, lib_id: &str, cx: &mut Context<Self>) {
        self.config.bindings.retain(|b| b.library_id != lib_id);
        SyncState::remove(&self.config_dir, lib_id);
        self.statuses.remove(lib_id);
        let _ = self.config.save(&self.config_dir);
        self.apply_watchers();
        let msg = self.lang.t(
            "Unlinked local sync folder (both local and cloud files are preserved)",
            "已解除本地同步绑定（本地与云端文件均已保留）",
        );
        self.push_toast(msg, cx);
        cx.notify();
    }

    fn toggle_global_pause(&mut self, cx: &mut Context<Self>) {
        self.global_paused = !self.global_paused;
        self.apply_watchers();
        let msg = if self.global_paused {
            self.lang.t("Auto-sync paused globally", "已全局暂停自动同步")
        } else {
            self.lang.t("Auto-sync resumed", "已恢复自动同步")
        };
        self.push_toast(msg, cx);
        cx.notify();
    }

    fn sync_all_linked(&mut self, cx: &mut Context<Self>) {
        if self.config.bindings.is_empty() {
            let msg = self.lang.t(
                "No linked libraries to sync",
                "暂无已绑定本地目录的资料库",
            );
            self.push_toast(msg, cx);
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
            cx.notify();
        } else {
            self.manager.trigger_all();
        }
        let msg = self.lang.t(
            "Triggered sync for all linked libraries",
            "已触发全部已绑定资料库同步",
        );
        self.push_toast(msg, cx);
    }

    // ---- Cloud file browser actions ----

    fn open_cloud_browser(&mut self, lib: LibraryInfo, cx: &mut Context<Self>) {
        self.name_dialog = None;
        self.search_input.update(cx, |inp, cx| inp.clear(cx));
        self.rename_input.update(cx, |inp, cx| inp.clear(cx));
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
        self.refresh_browser_dir(cx);
    }

    fn close_cloud_browser(&mut self, cx: &mut Context<Self>) {
        self.browser = None;
        self.name_dialog = None;
        self.search_input.update(cx, |inp, cx| inp.clear(cx));
        self.refresh_account_and_libs(cx);
        cx.notify();
    }

    fn navigate_browser_path(&mut self, path: String, cx: &mut Context<Self>) {
        if let Some(browser) = self.browser.as_mut() {
            browser.path = path;
            browser.search_query = None;
            browser.search_truncated = false;
            browser.renaming_path = None;
            browser.confirm_delete = None;
            browser.error = None;
        }
        self.search_input.update(cx, |inp, cx| inp.clear(cx));
        self.refresh_browser_dir(cx);
    }

    fn submit_browser_search(&mut self, cx: &mut Context<Self>) {
        let q = self.search_input.read(cx).text().trim().to_string();
        if let Some(browser) = self.browser.as_mut() {
            browser.search_query = if q.is_empty() { None } else { Some(q) };
            browser.search_truncated = false;
            browser.renaming_path = None;
            browser.confirm_delete = None;
            browser.error = None;
        }
        self.refresh_browser_dir(cx);
    }

    fn clear_browser_search(&mut self, cx: &mut Context<Self>) {
        self.search_input.update(cx, |inp, cx| inp.clear(cx));
        if let Some(browser) = self.browser.as_mut() {
            browser.search_query = None;
            browser.search_truncated = false;
            browser.renaming_path = None;
            browser.confirm_delete = None;
            browser.error = None;
        }
        self.refresh_browser_dir(cx);
    }

    fn refresh_browser_dir(&mut self, cx: &mut Context<Self>) {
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
        cx.notify();

        let (tx, rx) = async_channel::bounded::<anyhow::Result<(Vec<SearchItem>, bool)>>(1);
        let lid = lib_id.clone();
        let p = req_path.clone();
        let q = req_query.clone();
        self.rt.spawn(async move {
            let res = match q {
                Some(query) => api
                    .search_entries(&lid, &p, &query, 200)
                    .await
                    .map(|r| (r.items, r.truncated)),
                None => api.list_dir(&lid, &p).await.map(|r| {
                    let items = r
                        .items
                        .into_iter()
                        .map(|it| SearchItem {
                            path: join_remote_path(&p, &it.name),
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
            let _ = tx.send(res).await;
        });

        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                let Some(browser) = app.browser.as_mut() else {
                    return;
                };
                if browser.library.id != lib_id
                    || browser.path != req_path
                    || browser.search_query != req_query
                {
                    return;
                }
                browser.loading = false;
                match res {
                    Ok((mut items, truncated)) => {
                        items.sort_by(|a, b| {
                            let dir_ord = (b.kind == ItemKind::Dir).cmp(&(a.kind == ItemKind::Dir));
                            dir_ord.then_with(|| a.path.to_lowercase().cmp(&b.path.to_lowercase()))
                        });
                        browser.items = items;
                        browser.search_truncated = truncated;
                    }
                    Err(err) => {
                        let lang = app.lang;
                        browser.error = Some(match lang {
                            Lang::En => format!("Failed to load cloud files: {err:#}"),
                            Lang::Zh => format!("加载云端文件失败：{err:#}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create_remote_folder(&mut self, cx: &mut Context<Self>) {
        let name = self.name_dialog_input.read(cx).text().trim().to_string();
        if name.is_empty() {
            let msg = self.lang.t("Please enter a folder name", "请输入文件夹名称");
            self.push_toast(msg, cx);
            return;
        }
        if !valid_name(&name) {
            let msg = self.lang.t(
                "Invalid folder name (cannot contain / \\ or illegal characters)",
                "文件夹名称不合法（不能包含 / \\ 等非法字符）",
            );
            self.push_toast(msg, cx);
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
            let msg = lang.t(
                "A transfer is in progress, please wait",
                "当前有传输任务进行中，请稍候",
            );
            self.push_toast(msg, cx);
            return;
        }
        let lib_id = browser.library.id.clone();
        let lib_name = browser.library.name.clone();
        let target = join_remote_path(&browser.path, &name);
        browser.busy_text = Some(match lang {
            Lang::En => format!("Creating folder \"{name}\"..."),
            Lang::Zh => format!("正在新建文件夹「{name}」..."),
        });
        self.name_dialog = None;
        self.name_dialog_input.update(cx, |inp, cx| inp.clear(cx));
        cx.notify();

        let (tx, rx) = async_channel::bounded(1);
        let t = target.clone();
        let lib_id_bg = lib_id.clone();
        self.rt.spawn(async move {
            let _ = tx.send(api.create_dir(&lib_id_bg, &t, false).await).await;
        });

        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                if let Some(b) = app.browser.as_mut() {
                    b.busy_text = None;
                }
                match res {
                    Ok(_) => {
                        let (log_msg, toast_msg) = match app.lang {
                            Lang::En => (
                                format!("Created cloud folder: {target}"),
                                format!("Created folder \"{name}\""),
                            ),
                            Lang::Zh => (
                                format!("新建云端文件夹：{target}"),
                                format!("已新建文件夹「{name}」"),
                            ),
                        };
                        app.append_log(&lib_name, log_msg, false);
                        app.push_toast(toast_msg, cx);
                        app.refresh_browser_dir(cx);
                        app.manager.trigger_now(&lib_id);
                    }
                    Err(err) => {
                        let msg = match app.lang {
                            Lang::En => format!("Failed to create folder: {err:#}"),
                            Lang::Zh => format!("新建文件夹失败：{err:#}"),
                        };
                        app.append_log(&lib_name, msg.clone(), true);
                        app.push_toast(msg, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_rename(
        &mut self,
        full_path: String,
        current_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(browser) = self.browser.as_mut() {
            browser.renaming_path = Some(full_path);
            browser.confirm_delete = None;
        }
        self.rename_input
            .update(cx, |inp, cx| inp.set_text(current_name, cx));
        let focus = self.rename_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if let Some(browser) = self.browser.as_mut() {
            browser.renaming_path = None;
        }
        self.rename_input.update(cx, |inp, cx| inp.clear(cx));
        cx.notify();
    }

    fn submit_rename(&mut self, cx: &mut Context<Self>) {
        let new_name = self.rename_input.read(cx).text().trim().to_string();
        if !valid_name(&new_name) {
            let msg = self.lang.t(
                "Invalid name (cannot be empty or contain / \\ or illegal characters)",
                "名称不合法（不能为空，不能包含 / \\ 等非法字符）",
            );
            self.push_toast(msg, cx);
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
            cx.notify();
            return;
        }
        let lib_id = browser.library.id.clone();
        let lib_name = browser.library.name.clone();
        browser.busy_text = Some(match lang {
            Lang::En => format!("Renaming to \"{new_name}\"..."),
            Lang::Zh => format!("正在重命名为「{new_name}」..."),
        });
        cx.notify();

        let (tx, rx) = async_channel::bounded(1);
        let f = from_path.clone();
        let t = to_path.clone();
        let lib_id_bg = lib_id.clone();
        self.rt.spawn(async move {
            let _ = tx.send(api.rename_entry(&lib_id_bg, &f, &t, false).await).await;
        });

        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                if let Some(b) = app.browser.as_mut() {
                    b.busy_text = None;
                    if res.is_ok() {
                        b.renaming_path = None;
                    }
                }
                match res {
                    Ok(_) => {
                        app.rename_input.update(cx, |inp, cx| inp.clear(cx));
                        let (log_msg, toast_msg) = match app.lang {
                            Lang::En => (
                                format!("Renamed: {from_path} → {to_path}"),
                                format!("Renamed to \"{new_name}\""),
                            ),
                            Lang::Zh => (
                                format!("重命名：{from_path} → {to_path}"),
                                format!("已重命名为「{new_name}」"),
                            ),
                        };
                        app.append_log(&lib_name, log_msg, false);
                        app.push_toast(toast_msg, cx);
                        app.refresh_browser_dir(cx);
                        app.manager.trigger_now(&lib_id);
                    }
                    Err(err) => {
                        let msg = match app.lang {
                            Lang::En => format!("Rename failed: {err:#}"),
                            Lang::Zh => format!("重命名失败：{err:#}"),
                        };
                        app.append_log(&lib_name, msg.clone(), true);
                        app.push_toast(msg, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_delete_entry(&mut self, full_path: String, name: String, cx: &mut Context<Self>) {
        let Some(api) = self.current_api() else {
            return;
        };
        let lang = self.lang;
        let Some(browser) = self.browser.as_mut() else {
            return;
        };
        if browser.busy_text.is_some() {
            let msg = lang.t(
                "A transfer is in progress, please wait",
                "当前有传输任务进行中，请稍候",
            );
            self.push_toast(msg, cx);
            return;
        }
        let lib_id = browser.library.id.clone();
        let lib_name = browser.library.name.clone();
        browser.confirm_delete = None;
        browser.busy_text = Some(match lang {
            Lang::En => format!("Deleting \"{name}\"..."),
            Lang::Zh => format!("正在删除「{name}」..."),
        });
        cx.notify();

        let (tx, rx) = async_channel::bounded(1);
        let target = full_path.clone();
        let lib_id_bg = lib_id.clone();
        self.rt.spawn(async move {
            let _ = tx.send(api.delete_entry(&lib_id_bg, &target).await).await;
        });

        cx.spawn(async move |this, cx| {
            let Ok(res) = rx.recv().await else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                if let Some(b) = app.browser.as_mut() {
                    b.busy_text = None;
                }
                match res {
                    Ok(_) => {
                        let (log_msg, toast_msg) = match app.lang {
                            Lang::En => (
                                format!("Deleted remote: {full_path}"),
                                format!("Deleted \"{name}\""),
                            ),
                            Lang::Zh => (
                                format!("已删除云端：{full_path}"),
                                format!("已删除「{name}」"),
                            ),
                        };
                        app.append_log(&lib_name, log_msg, false);
                        app.push_toast(toast_msg, cx);
                        app.refresh_browser_dir(cx);
                        app.refresh_account_and_libs(cx);
                        app.manager.trigger_now(&lib_id);
                    }
                    Err(err) => {
                        let msg = match app.lang {
                            Lang::En => format!("Delete failed: {err:#}"),
                            Lang::Zh => format!("删除失败：{err:#}"),
                        };
                        app.append_log(&lib_name, msg.clone(), true);
                        app.push_toast(msg, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn pick_and_upload_files(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(
                self.lang
                    .t(
                        "Choose files to upload to the current cloud folder",
                        "选择要上传到当前云端文件夹的文件",
                    )
                    .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let _ = this.update(cx, |app, cx| app.upload_local_paths(paths, cx));
        })
        .detach();
    }

    fn pick_and_upload_folder(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                self.lang
                    .t(
                        "Choose a local folder to upload to the current cloud location",
                        "选择要上传到当前云端位置的本地文件夹",
                    )
                    .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            if paths.is_empty() {
                return;
            }
            let _ = this.update(cx, |app, cx| app.upload_local_paths(paths, cx));
        })
        .detach();
    }

    fn upload_local_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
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
            let msg = lang.t(
                "An upload or download is already in progress, please wait",
                "当前已有上传或下载任务进行中，请等待完成",
            );
            self.push_toast(msg, cx);
            return;
        }
        let lib_id = browser.library.id.clone();
        let lib_name = browser.library.name.clone();
        let remote_dir = browser.path.clone();
        browser.busy_text = Some(match lang {
            Lang::En => format!("Preparing to upload {} item(s)...", paths.len()),
            Lang::Zh => format!("准备上传 {} 项...", paths.len()),
        });
        cx.notify();

        enum UploadMsg {
            Progress(String),
            Done(anyhow::Result<usize>),
        }
        let (tx, rx) = async_channel::unbounded::<UploadMsg>();
        let tx_bg = tx.clone();
        let remote_dir_bg = remote_dir.clone();
        let lib_id_bg = lib_id.clone();
        self.rt.spawn(async move {
            let res: anyhow::Result<usize> = async {
                let mut total_files = 0usize;
                let count = paths.len();
                for (idx, local_path) in paths.into_iter().enumerate() {
                    let Some(name) = local_path.file_name().and_then(|s| s.to_str()) else {
                        continue;
                    };
                    if !valid_name(name) {
                        continue;
                    }
                    let target = join_remote_path(&remote_dir_bg, name);
                    if local_path.is_dir() {
                        let _ = tx_bg
                            .send(UploadMsg::Progress(match lang {
                                Lang::En => format!(
                                    "Uploading folder {name} ({}/{count})...",
                                    idx + 1
                                ),
                                Lang::Zh => format!(
                                    "正在上传文件夹 {name} ({}/{count})...",
                                    idx + 1
                                ),
                            }))
                            .await;
                        let n = api
                            .upload_dir(&lib_id_bg, &target, &local_path, |rel| {
                                let _ = tx_bg.try_send(UploadMsg::Progress(match lang {
                                    Lang::En => format!("Uploading {rel}..."),
                                    Lang::Zh => format!("正在上传 {rel}..."),
                                }));
                            })
                            .await?;
                        total_files += n;
                    } else if local_path.is_file() {
                        let _ = tx_bg
                            .send(UploadMsg::Progress(match lang {
                                Lang::En => format!("Uploading {name} ({}/{count})...", idx + 1),
                                Lang::Zh => format!("正在上传 {name} ({}/{count})...", idx + 1),
                            }))
                            .await;
                        api.upload_file(&lib_id_bg, &target, &local_path, true).await?;
                        total_files += 1;
                    }
                }
                Ok(total_files)
            }
            .await;
            let _ = tx.send(UploadMsg::Done(res)).await;
        });

        cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let should_break = matches!(msg, UploadMsg::Done(_));
                let _ = this.update(cx, |app, cx| {
                    match msg {
                        UploadMsg::Progress(text) => {
                            if let Some(b) = app.browser.as_mut() {
                                b.busy_text = Some(text);
                            }
                        }
                        UploadMsg::Done(res) => {
                            if let Some(b) = app.browser.as_mut() {
                                b.busy_text = None;
                            }
                            match res {
                                Ok(n) => {
                                    let dest_label = if remote_dir.is_empty() {
                                        app.lang.t("root", "根目录").to_string()
                                    } else {
                                        remote_dir.clone()
                                    };
                                    let (log_msg, toast_msg) = match app.lang {
                                        Lang::En => (
                                            format!("Uploaded {n} file(s) → {dest_label}"),
                                            format!("Upload complete ({n} file(s))"),
                                        ),
                                        Lang::Zh => (
                                            format!("上传完成：共 {n} 个文件 → {dest_label}"),
                                            format!("上传完成（共 {n} 个文件）"),
                                        ),
                                    };
                                    app.append_log(&lib_name, log_msg, false);
                                    app.push_toast(toast_msg, cx);
                                    app.refresh_browser_dir(cx);
                                    app.refresh_account_and_libs(cx);
                                    app.manager.trigger_now(&lib_id);
                                }
                                Err(err) => {
                                    let text = match app.lang {
                                        Lang::En => format!("Upload failed: {err:#}"),
                                        Lang::Zh => format!("上传失败：{err:#}"),
                                    };
                                    app.append_log(&lib_name, text.clone(), true);
                                    app.push_toast(text, cx);
                                }
                            }
                        }
                    }
                    cx.notify();
                });
                if should_break {
                    break;
                }
            }
        })
        .detach();
    }

    // ---- Download directory dialog & download actions ----

    fn request_download(&mut self, target: DownloadTarget, cx: &mut Context<Self>) {
        if let Some(b) = self.browser.as_ref()
            && b.busy_text.is_some()
        {
            let msg = self.lang.t(
                "An upload or download is already in progress, please wait",
                "当前已有上传或下载任务进行中，请等待完成",
            );
            self.push_toast(msg, cx);
            return;
        }
        if let Some(dir) = self.config.download_dir.clone() {
            self.start_download_into(target, dir, cx);
        } else {
            self.download_dialog = Some(DownloadDialogState {
                target: Some(target),
                chosen_dir: fallback_download_dir(),
                remember_default: false,
            });
            cx.notify();
        }
    }

    fn open_download_dir_settings(&mut self, cx: &mut Context<Self>) {
        let initial_dir = self
            .config
            .download_dir
            .clone()
            .unwrap_or_else(fallback_download_dir);
        self.download_dialog = Some(DownloadDialogState {
            target: None,
            chosen_dir: initial_dir,
            remember_default: true,
        });
        cx.notify();
    }

    fn pick_dialog_download_dir(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(
                self.lang
                    .t("Choose local download folder", "选择本地下载保存文件夹")
                    .into(),
            ),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = prompt.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update(cx, |app, cx| {
                if let Some(dlg) = app.download_dialog.as_mut() {
                    dlg.chosen_dir = dir;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn confirm_download_dialog(&mut self, cx: &mut Context<Self>) {
        let Some(dlg) = self.download_dialog.take() else {
            return;
        };
        if dlg.remember_default || dlg.target.is_none() {
            self.config.download_dir = Some(dlg.chosen_dir.clone());
            let _ = self.config.save(&self.config_dir);
            if dlg.target.is_none() {
                let msg = match self.lang {
                    Lang::En => format!("Default download folder set to {}", dlg.chosen_dir.display()),
                    Lang::Zh => format!("已将默认下载目录设为 {}", dlg.chosen_dir.display()),
                };
                self.push_toast(msg, cx);
                cx.notify();
                return;
            }
        }
        if let Some(target) = dlg.target {
            self.start_download_into(target, dlg.chosen_dir, cx);
        }
    }

    fn clear_default_download_dir(&mut self, cx: &mut Context<Self>) {
        self.config.download_dir = None;
        let _ = self.config.save(&self.config_dir);
        self.download_dialog = None;
        let msg = self.lang.t(
            "Reset to ask for save location on every download",
            "已恢复为每次下载时询问保存位置",
        );
        self.push_toast(msg, cx);
        cx.notify();
    }

    fn start_download_into(
        &mut self,
        target: DownloadTarget,
        dest_dir: PathBuf,
        cx: &mut Context<Self>,
    ) {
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
        cx.notify();

        enum DlMsg {
            Progress(String),
            Done(anyhow::Result<(String, PathBuf, String)>),
        }
        let (tx, rx) = async_channel::unbounded::<DlMsg>();
        let tx_bg = tx.clone();

        self.rt.spawn(async move {
            let res: anyhow::Result<(String, PathBuf, String)> = async {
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
                        let count = api
                            .download_dir_to(&library_id, &remote_path, &save_dir, |rel| {
                                let _ = tx_bg.try_send(DlMsg::Progress(match lang {
                                    Lang::En => format!("Downloading {rel}..."),
                                    Lang::Zh => format!("正在下载 {rel}..."),
                                }));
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
            let _ = tx.send(DlMsg::Done(res)).await;
        });

        cx.spawn(async move |this, cx| {
            while let Ok(msg) = rx.recv().await {
                let should_break = matches!(msg, DlMsg::Done(_));
                let _ = this.update(cx, |app, cx| {
                    match msg {
                        DlMsg::Progress(text) => {
                            if let Some(b) = app.browser.as_mut() {
                                b.busy_text = Some(text);
                            }
                        }
                        DlMsg::Done(res) => {
                            if let Some(b) = app.browser.as_mut() {
                                b.busy_text = None;
                            }
                            match res {
                                Ok((lib_name, saved_path, summary)) => {
                                    if let Some(b) = app.browser.as_mut() {
                                        b.last_downloaded_path = Some(saved_path);
                                    }
                                    app.append_log(&lib_name, summary.clone(), false);
                                    app.push_toast(summary, cx);
                                }
                                Err(err) => {
                                    let (lib_label, text) = match app.lang {
                                        Lang::En => (
                                            "Cloud Download",
                                            format!("Failed to download \"{label_name}\": {err:#}"),
                                        ),
                                        Lang::Zh => (
                                            "云端下载",
                                            format!("下载「{label_name}」失败：{err:#}"),
                                        ),
                                    };
                                    app.append_log(lib_label, text.clone(), true);
                                    app.push_toast(text, cx);
                                }
                            }
                        }
                    }
                    cx.notify();
                });
                if should_break {
                    break;
                }
            }
        })
        .detach();
    }

    fn render_auth(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_reg = self.register_mode;
        let lang = self.lang;
        let t = self.theme.palette();
        div()
            .relative()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(t.bg)
            .text_color(t.text)
            .child(
                div()
                    .absolute()
                    .top(px(18.))
                    .right(px(22.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(theme_toggle_btn(
                        "btn-theme-auth",
                        lang,
                        t,
                        cx.listener(|this, _, _, cx| this.toggle_theme(cx)),
                    ))
                    .child(lang_toggle_btn(
                        "btn-lang-auth",
                        lang,
                        t,
                        cx.listener(|this, _, _, cx| this.toggle_language(cx)),
                    )),
            )
            .child(
                div()
                    .w(px(420.))
                    .p(px(32.))
                    .rounded(px(24.))
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.border)
                    .shadow(t.card_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .pb(px(4.))
                            .child(brand_mark(t, true))
                            .child(
                                div()
                                    .text_size(px(22.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.text)
                                    .child("CloudCove"),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(t.muted)
                                    .child(lang.t(
                                        "Private cloud desktop sync client (macOS / Windows)",
                                        "私有云盘桌面同步客户端（支持 macOS / Windows）",
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .p(px(4.))
                            .rounded_full()
                            .bg(t.surface_container)
                            .flex()
                            .gap(px(4.))
                            .child(
                                div()
                                    .id("tab-login")
                                    .flex_1()
                                    .h(px(34.))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .font_weight(if !is_reg {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .bg(if !is_reg { t.surface } else { t.surface_container })
                                    .text_color(if !is_reg { t.primary } else { t.muted })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.register_mode = false;
                                        this.auth_error = None;
                                        cx.notify();
                                    }))
                                    .child(lang.t("Sign in", "登录账号")),
                            )
                            .child(
                                div()
                                    .id("tab-register")
                                    .flex_1()
                                    .h(px(34.))
                                    .rounded_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .font_weight(if is_reg {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .bg(if is_reg { t.surface } else { t.surface_container })
                                    .text_color(if is_reg { t.primary } else { t.muted })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.register_mode = true;
                                        this.auth_error = None;
                                        cx.notify();
                                    }))
                                    .child(lang.t("Register", "注册新账号")),
                            ),
                    )
                    .child(field_block(lang.t("Server URL", "服务器地址"), self.server_input.clone(), t))
                    .child(field_block(lang.t("Username", "用户名"), self.user_input.clone(), t))
                    .child(field_block(lang.t("Password", "密码"), self.pass_input.clone(), t))
                    .when_some(self.auth_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(12.))
                                .py(px(9.))
                                .rounded(px(12.))
                                .bg(t.danger_c)
                                .text_size(px(12.5))
                                .text_color(t.on_danger_c)
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .id("btn-auth-submit")
                            .mt(px(4.))
                            .h(px(40.))
                            .rounded_full()
                            .bg(if self.auth_busy { t.primary_c } else { t.primary })
                            .hover(move |s| s.bg(t.primary_h))
                            .text_color(if self.auth_busy { t.on_primary_c } else { t.on_primary })
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.submit_auth(window, cx)))
                            .child(if self.auth_busy {
                                lang.t("Connecting to server...", "正在连接服务器...")
                            } else if is_reg {
                                lang.t("Register & Sign in", "注册并登录")
                            } else {
                                lang.t("Sign in", "登录")
                            }),
                    ),
            )
    }

    fn render_workspace(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let lang = self.lang;
        let t = self.theme.palette();
        let acct = self.config.account.clone().unwrap();
        let (used_bytes, quota_bytes, storage_label, webdav_url) = match &self.me {
            Some(m) => (
                m.usage.current + m.usage.history,
                m.usage.quota.max(1),
                if m.storage == "r2" { "R2" } else { "DO Blobs" },
                m.webdav_url.clone(),
            ),
            None => (0, 1, "...", format!("{}/dav", acct.server_url)),
        };
        let ratio = ((used_bytes as f64 / quota_bytes as f64) * 100.0).clamp(0.0, 100.0) as f32;

        let bindings_by_id: HashMap<String, SyncBinding> = self
            .config
            .bindings
            .iter()
            .map(|b| (b.library_id.clone(), b.clone()))
            .collect();

        let body = if self.browser.is_some() {
            self.render_cloud_browser(&bindings_by_id, t, cx)
        } else {
            let mut cards = Vec::new();
            for lib in &self.libraries {
                let binding = bindings_by_id.get(&lib.id).cloned();
                let status = self.statuses.get(&lib.id).cloned();
                cards.push(self.render_library_card(lib.clone(), binding, status, t, cx));
            }
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                // Toolbar
                .child(
                    div()
                        .px(px(20.))
                        .py(px(14.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(action_btn(
                                    "btn-create-lib",
                                    lang.t("+ New Library", "+ 新建资料库"),
                                    true,
                                    t,
                                    cx.listener(|this, _, window, cx| {
                                        this.open_name_dialog(NameDialogKind::CreateLibrary, window, cx);
                                    }),
                                )),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .when(!self.global_paused, |el| {
                                    el.child(action_btn(
                                        "btn-sync-all",
                                        lang.t("Sync All", "全部立即同步"),
                                        false,
                                        t,
                                        cx.listener(|this, _, _, cx| this.sync_all_linked(cx)),
                                    ))
                                })
                                .child(switch_toggle(
                                    "btn-pause-all",
                                    lang.t("Auto-sync", "自动同步"),
                                    !self.global_paused,
                                    t,
                                    cx.listener(|this, _, _, cx| this.toggle_global_pause(cx)),
                                )),
                        ),
                )
                // Library list
                .child(
                    div()
                        .id("lib-scroll")
                        .flex_1()
                        .overflow_y_scroll()
                        .px(px(20.))
                        .pb(px(12.))
                        .flex()
                        .flex_col()
                        .gap(px(12.))
                        .child(if cards.is_empty() {
                            div()
                                .p(px(44.))
                                .rounded(px(18.))
                                .bg(t.surface)
                                .border_1()
                                .border_color(t.border)
                                .shadow(t.card_shadow())
                                .flex()
                                .justify_center()
                                .text_color(t.muted)
                                .child(if self.loading_libs {
                                    lang.t("Loading cloud libraries...", "正在加载云端资料库...")
                                } else {
                                    lang.t(
                                        "No libraries yet — click \"+ New Library\" above to create one",
                                        "暂无资料库，点击上方「+ 新建资料库」创建一个资料库",
                                    )
                                })
                                .into_any_element()
                        } else {
                            div().flex().flex_col().gap(px(12.)).children(cards).into_any_element()
                        }),
                )
                .into_any_element()
        };

        let global_speed = format_global_speed(&self.statuses);

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .relative()
            // Top bar
            .child(
                div()
                    .h(px(58.))
                    .px(px(20.))
                    .bg(t.surface)
                    .border_b_1()
                    .border_color(t.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .min_w_0()
                            .child(brand_mark(t, false))
                            .child(
                                div()
                                    .text_size(px(16.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.text)
                                    .child("CloudCove"),
                            )
                            .child(badge(storage_label, t.primary_c, t.on_primary_c))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(t.muted)
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .child(format!("{} · {}", acct.username, acct.server_url)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when_some(global_speed, |el, speed| {
                                el.child(badge(&speed, t.success_c, t.on_success_c))
                            })
                            .child(
                                div()
                                    .h(px(32.))
                                    .px(px(12.))
                                    .rounded_full()
                                    .bg(t.surface_low)
                                    .border_1()
                                    .border_color(t.border)
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(12.))
                                            .text_color(t.muted)
                                            .whitespace_nowrap()
                                            .child(format!(
                                                "{} / {}",
                                                fmt_bytes(used_bytes),
                                                fmt_bytes(quota_bytes)
                                            )),
                                    )
                                    .child(
                                        div()
                                            .w(px(72.))
                                            .h(px(6.))
                                            .rounded_full()
                                            .bg(t.surface_high)
                                            .overflow_hidden()
                                            .child(
                                                div()
                                                    .h_full()
                                                    .rounded_full()
                                                    .w(px(72. * ratio / 100.0))
                                                    .bg(t.primary),
                                            ),
                                    ),
                            )
                            .child(action_btn(
                                "btn-copy-dav",
                                lang.t("Copy WebDAV", "复制 WebDAV"),
                                false,
                                t,
                                cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(webdav_url.clone()));
                                    let msg = this.lang.t("WebDAV URL copied", "已复制 WebDAV 挂载地址");
                                    this.push_toast(msg, cx);
                                }),
                            ))
                            .child(action_btn(
                                "btn-refresh",
                                lang.t("Refresh", "刷新"),
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.refresh_account_and_libs(cx);
                                    if this.browser.is_some() {
                                        this.refresh_browser_dir(cx);
                                    }
                                }),
                            ))
                            .child(theme_toggle_btn(
                                "btn-theme-workspace",
                                lang,
                                t,
                                cx.listener(|this, _, _, cx| this.toggle_theme(cx)),
                            ))
                            .child(lang_toggle_btn(
                                "btn-lang-workspace",
                                lang,
                                t,
                                cx.listener(|this, _, _, cx| this.toggle_language(cx)),
                            ))
                            .child(action_btn(
                                "btn-logout",
                                lang.t("Sign out", "退出"),
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.logout(cx);
                                }),
                            )),
                    ),
            )
            // Main body (either library list or cloud file browser)
            .child(body)
            // Live activity log panel (elevated rounded card)
            .child(
                div()
                    .mx(px(20.))
                    .mb(px(14.))
                    .h(px(142.))
                    .rounded(px(16.))
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.border)
                    .shadow(t.card_shadow())
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(16.))
                            .py(px(8.))
                            .border_b_1()
                            .border_color(t.border)
                            .bg(t.surface_low)
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .child(lang.t(
                                        "Live Activity (Sync & Cloud Transfer Log)",
                                        "实时动态（同步记录与云端上传/下载日志）",
                                    )),
                            )
                            .child(small_btn(
                                "btn-clear-log",
                                lang.t("Clear Log", "清空日志"),
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.logs.clear();
                                    cx.notify();
                                }),
                            )),
                    )
                    .child(
                        div()
                            .id("log-scroll")
                            .flex_1()
                            .overflow_y_scroll()
                            .px(px(16.))
                            .py(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(5.))
                            .children(if self.logs.is_empty() {
                                vec![div()
                                    .text_size(px(12.))
                                    .text_color(t.outline)
                                    .child(lang.t(
                                        "No activity yet — click Browse Cloud to manage/transfer files, or link a local folder for auto bidirectional sync.",
                                        "暂无记录 — 可直接点击「浏览云端」管理/上传/下载文件，或绑定本地目录自动双向同步。",
                                    ))
                                    .into_any_element()]
                            } else {
                                self.logs
                                    .iter()
                                    .map(|log| {
                                        let text = match &log.content {
                                            LogContent::Manager(k) => lang.format_manager_log(k),
                                            LogContent::Text(s) => s.clone(),
                                        };
                                        div()
                                            .flex()
                                            .gap(px(8.))
                                            .text_size(px(12.))
                                            .child(div().text_color(t.outline).child(format!("[{}]", log.time_text)))
                                            .child(div().font_weight(FontWeight::MEDIUM).text_color(t.text).child(log.library_name.clone()))
                                            .child(
                                                div()
                                                    .text_color(if log.is_error { t.danger } else { t.muted })
                                                    .child(text),
                                            )
                                            .into_any_element()
                                    })
                                    .collect()
                            }),
                    ),
            )
            // Create library / folder modal dialog
            .when_some(self.name_dialog, |el, kind| {
                el.child(self.render_name_dialog(kind, t, cx))
            })
            // Download directory modal dialog
            .when_some(self.download_dialog.clone(), |el, dlg| {
                el.child(self.render_download_dialog(dlg, t, cx))
            })
            // Floating toast
            .when_some(self.toast.clone(), |el, msg| {
                el.child(
                    div()
                        .absolute()
                        .right(px(22.))
                        .bottom(px(22.))
                        .px(px(16.))
                        .py(px(9.))
                        .rounded_full()
                        .bg(t.toast_bg)
                        .text_color(t.toast_fg)
                        .shadow(t.card_shadow())
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .child(msg),
                )
            })
    }

    fn render_cloud_browser(
        &self,
        bindings_by_id: &HashMap<String, SyncBinding>,
        t: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.lang;
        let Some(browser) = self.browser.as_ref() else {
            return div().into_any_element();
        };
        let lib = browser.library.clone();
        let cur_path = browser.path.clone();
        let binding = bindings_by_id.get(&lib.id).cloned();

        // Build breadcrumb links
        let mut crumbs: Vec<AnyElement> = Vec::new();
        crumbs.push(
            div()
                .id("crumb-root")
                .cursor_pointer()
                .text_size(px(14.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if cur_path.is_empty() { t.text } else { t.primary })
                .hover(move |s| s.text_color(t.primary_h))
                .on_click(cx.listener(|this, _, _, cx| this.navigate_browser_path(String::new(), cx)))
                .child(lib.name.clone())
                .into_any_element(),
        );
        if !cur_path.is_empty() {
            let mut acc = String::new();
            let segs: Vec<&str> = cur_path.split('/').collect();
            let last_idx = segs.len().saturating_sub(1);
            for (idx, seg) in segs.into_iter().enumerate() {
                acc = join_remote_path(&acc, seg);
                let target = acc.clone();
                crumbs.push(
                    div()
                        .text_size(px(13.))
                        .text_color(t.outline)
                        .child("/")
                        .into_any_element(),
                );
                crumbs.push(
                    div()
                        .id(SharedString::from(format!("crumb-{idx}")))
                        .cursor_pointer()
                        .text_size(px(14.))
                        .font_weight(if idx == last_idx {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if idx == last_idx { t.text } else { t.primary })
                        .hover(move |s| s.text_color(t.primary_h))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.navigate_browser_path(target.clone(), cx);
                        }))
                        .child(seg.to_string())
                        .into_any_element(),
                );
            }
        }

        let download_dir_label = match (&self.config.download_dir, lang) {
            (Some(dir), Lang::En) => format!("Download to: {}", dir.display()),
            (Some(dir), Lang::Zh) => format!("默认下载：{}", dir.display()),
            (None, Lang::En) => "Download folder: Ask every time".to_string(),
            (None, Lang::Zh) => "下载目录：每次询问".to_string(),
        };

        let is_searching = browser.search_query.is_some();

        // Build file/folder rows
        let rows: Vec<AnyElement> = browser
            .items
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                let is_dir = item.kind == ItemKind::Dir;
                let full_path = item.path.clone();
                let item_parent = parent_remote_path(&full_path);
                let is_renaming = browser.renaming_path.as_deref() == Some(full_path.as_str());
                let is_confirm_del = browser
                    .confirm_delete
                    .as_ref()
                    .is_some_and(|(p, _, _)| p == &full_path);

                let name_cell: AnyElement = if is_renaming {
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(file_type_chip(is_dir, &item.name, t))
                        .child(div().w(px(280.)).child(self.rename_input.clone()))
                        .into_any_element()
                } else {
                    let nav_path = full_path.clone();
                    let mut el = div()
                        .id(SharedString::from(format!("row-name-{idx}")))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .overflow_hidden()
                        .child(file_type_chip(is_dir, &item.name, t))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(if is_dir {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(t.text)
                                .whitespace_nowrap()
                                .child(item.name.clone()),
                        )
                        .when(is_searching, |el| {
                            let loc = if item_parent.is_empty() {
                                "/".to_string()
                            } else {
                                format!("/{item_parent}")
                            };
                            el.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(t.outline)
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(loc),
                            )
                        });
                    if is_dir {
                        el = el
                            .cursor_pointer()
                            .hover(move |s| s.text_color(t.primary))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.navigate_browser_path(nav_path.clone(), cx);
                            }));
                    }
                    el.into_any_element()
                };

                let actions_cell: AnyElement = if is_renaming {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(small_btn(
                            SharedString::from(format!("ren-ok-{idx}")),
                            lang.t("Save", "保存"),
                            true,
                            t,
                            cx.listener(|this, _, _, cx| this.submit_rename(cx)),
                        ))
                        .child(small_btn(
                            SharedString::from(format!("ren-cancel-{idx}")),
                            lang.t("Cancel", "取消"),
                            false,
                            t,
                            cx.listener(|this, _, _, cx| this.cancel_rename(cx)),
                        ))
                        .into_any_element()
                } else if is_confirm_del {
                    let del_path = full_path.clone();
                    let del_name = item.name.clone();
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(small_danger_btn(
                            SharedString::from(format!("del-yes-{idx}")),
                            lang.t("Confirm Delete", "确认删除"),
                            t,
                            cx.listener(move |this, _, _, cx| {
                                this.execute_delete_entry(del_path.clone(), del_name.clone(), cx);
                            }),
                        ))
                        .child(small_btn(
                            SharedString::from(format!("del-no-{idx}")),
                            lang.t("Cancel", "取消"),
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                if let Some(b) = this.browser.as_mut() {
                                    b.confirm_delete = None;
                                    cx.notify();
                                }
                            }),
                        ))
                        .into_any_element()
                } else {
                    let dl_target = if is_dir {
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
                    let ren_path = full_path.clone();
                    let ren_name = item.name.clone();
                    let del_path = full_path.clone();
                    let del_name = item.name.clone();

                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(small_soft_btn(
                            SharedString::from(format!("dl-{idx}")),
                            lang.t("Download", "下载"),
                            t,
                            cx.listener(move |this, _, _, cx| {
                                this.request_download(dl_target.clone(), cx);
                            }),
                        ))
                        .child(small_btn(
                            SharedString::from(format!("ren-{idx}")),
                            lang.t("Rename", "重命名"),
                            false,
                            t,
                            cx.listener(move |this, _, window, cx| {
                                this.start_rename(ren_path.clone(), ren_name.clone(), window, cx);
                            }),
                        ))
                        .child(small_danger_btn(
                            SharedString::from(format!("del-{idx}")),
                            lang.t("Delete", "删除"),
                            t,
                            cx.listener(move |this, _, _, cx| {
                                if let Some(b) = this.browser.as_mut() {
                                    b.renaming_path = None;
                                    b.confirm_delete = Some((del_path.clone(), del_name.clone(), is_dir));
                                    cx.notify();
                                }
                            }),
                        ))
                        .into_any_element()
                };

                div()
                    .px(px(16.))
                    .py(px(10.))
                    .border_b_1()
                    .border_color(t.border)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .hover(move |s| s.bg(t.hover))
                    .child(name_cell)
                    .child(
                        div()
                            .w(px(86.))
                            .text_size(px(12.))
                            .text_color(t.muted)
                            .child(if is_dir {
                                "—".to_string()
                            } else {
                                fmt_bytes(item.size.unwrap_or(0))
                            }),
                    )
                    .child(
                        div()
                            .w(px(132.))
                            .text_size(px(12.))
                            .text_color(t.muted)
                            .child(item.mtime.map(fmt_datetime).unwrap_or_else(|| "—".to_string())),
                    )
                    .child(div().w(px(210.)).flex().justify_end().child(actions_cell))
                    .into_any_element()
            })
            .collect();

        let parent_path = parent_remote_path(&cur_path);
        let lib_for_bind = lib.clone();

        div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            // Browser header: back + breadcrumbs + download-dir setting + sync shortcut
            .child(
                div()
                    .px(px(20.))
                    .py(px(10.))
                    .bg(t.surface)
                    .border_b_1()
                    .border_color(t.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .min_w_0()
                            .child(action_btn(
                                "btn-back-libs",
                                lang.t("← Libraries", "← 返回资料库"),
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.close_cloud_browser(cx);
                                }),
                            ))
                            .when(!cur_path.is_empty(), |el| {
                                el.child(action_btn(
                                    "btn-up-dir",
                                    lang.t("Up", "上级目录"),
                                    false,
                                    t,
                                    cx.listener(move |this, _, _, cx| {
                                        this.navigate_browser_path(parent_path.clone(), cx);
                                    }),
                                ))
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .overflow_hidden()
                                    .children(crumbs),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("btn-dl-dir-settings")
                                    .px(px(12.))
                                    .h(px(32.))
                                    .rounded_full()
                                    .bg(t.surface_container)
                                    .hover(move |s| s.bg(t.surface_high))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .max_w(px(230.))
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(12.))
                                    .text_color(t.muted)
                                    .on_click(cx.listener(|this, _, _, cx| this.open_download_dir_settings(cx)))
                                    .child(download_dir_label),
                            )
                            .child(match binding {
                                Some(b) => {
                                    let open_dir = b.local_dir.clone();
                                    action_btn(
                                        "btn-browser-open-local",
                                        lang.t("Open Sync Folder", "打开同步目录"),
                                        false,
                                        t,
                                        cx.listener(move |_, _, _, cx| {
                                            cx.reveal_path(&open_dir);
                                        }),
                                    )
                                    .into_any_element()
                                }
                                None => soft_btn(
                                    "btn-browser-bind",
                                    lang.t("Link Local Sync", "绑定本地同步"),
                                    t,
                                    cx.listener(move |this, _, _, cx| {
                                        this.pick_folder_for_library(lib_for_bind.clone(), cx);
                                    }),
                                )
                                .into_any_element(),
                            }),
                    ),
            )
            // Browser action toolbar: mkdir + search + upload file/folder + reveal last download
            .child(
                div()
                    .px(px(20.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(action_btn(
                                "btn-mkdir",
                                lang.t("+ New Folder", "+ 新建文件夹"),
                                false,
                                t,
                                cx.listener(|this, _, window, cx| {
                                    this.open_name_dialog(NameDialogKind::CreateFolder, window, cx);
                                }),
                            ))
                            .child(div().w(px(220.)).child(self.search_input.clone()))
                            .child(action_btn(
                                "btn-search",
                                lang.t("Search", "搜索"),
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.submit_browser_search(cx);
                                }),
                            ))
                            .when(is_searching, |el| {
                                el.child(action_btn(
                                    "btn-clear-search",
                                    lang.t("Clear", "清除"),
                                    false,
                                    t,
                                    cx.listener(|this, _, _, cx| {
                                        this.clear_browser_search(cx);
                                    }),
                                ))
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when_some(browser.last_downloaded_path.clone(), |el, saved| {
                                el.child(soft_btn(
                                    "btn-reveal-dl",
                                    lang.t("Show Last Download", "打开上次下载位置"),
                                    t,
                                    cx.listener(move |_, _, _, cx| {
                                        cx.reveal_path(&saved);
                                    }),
                                ))
                            })
                            .child(action_btn(
                                "btn-upload-folder",
                                lang.t("Upload Folder", "上传文件夹"),
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.pick_and_upload_folder(cx);
                                }),
                            ))
                            .child(action_btn(
                                "btn-upload-files",
                                lang.t("Upload Files", "上传文件"),
                                true,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.pick_and_upload_files(cx);
                                }),
                            )),
                    ),
            )
            // Search banner
            .when_some(browser.search_query.clone(), |el, q| {
                let count = browser.items.len();
                let summary = match (lang, browser.search_truncated) {
                    (Lang::En, false) => format!("Search results for \"{q}\" ({count})"),
                    (Lang::En, true) => format!("Search results for \"{q}\" (first {count} matches)"),
                    (Lang::Zh, false) => format!("搜索「{q}」的结果（共 {count} 项）"),
                    (Lang::Zh, true) => format!("搜索「{q}」的结果（仅显示前 {count} 项）"),
                };
                el.child(
                    div()
                        .mx(px(20.))
                        .mb(px(8.))
                        .px(px(14.))
                        .py(px(8.))
                        .rounded(px(12.))
                        .bg(t.primary_c)
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.on_primary_c).child(summary))
                        .child(small_btn(
                            "btn-banner-clear-search",
                            lang.t("Clear", "清除"),
                            false,
                            t,
                            cx.listener(|this, _, _, cx| {
                                this.clear_browser_search(cx);
                            }),
                        )),
                )
            })
            // Busy / error banner
            .when_some(browser.busy_text.clone(), |el, text| {
                el.child(
                    div()
                        .mx(px(20.))
                        .mb(px(8.))
                        .px(px(14.))
                        .py(px(8.))
                        .rounded(px(12.))
                        .bg(t.primary_c)
                        .text_size(px(12.5))
                        .text_color(t.on_primary_c)
                        .child(text),
                )
            })
            .when_some(browser.error.clone(), |el, err| {
                el.child(
                    div()
                        .mx(px(20.))
                        .mb(px(8.))
                        .px(px(14.))
                        .py(px(8.))
                        .rounded(px(12.))
                        .bg(t.danger_c)
                        .text_size(px(12.5))
                        .text_color(t.on_danger_c)
                        .child(err),
                )
            })
            // File list card (supports external drag & drop upload)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .px(px(20.))
                    .pb(px(12.))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("cloud-dropzone")
                            .flex_1()
                            .min_h_0()
                            .rounded(px(18.))
                            .bg(t.surface)
                            .border_1()
                            .border_color(t.border)
                            .shadow(t.card_shadow())
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                                this.upload_local_paths(paths.paths().to_vec(), cx);
                            }))
                            // Table header
                            .child(
                                div()
                                    .px(px(16.))
                                    .py(px(10.))
                                    .bg(t.surface_low)
                                    .border_b_1()
                                    .border_color(t.border)
                                    .flex()
                                    .items_center()
                                    .gap(px(12.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.muted)
                                    .child(div().flex_1().child(lang.t(
                                        "Name (drag & drop local files or folders here to upload)",
                                        "名称（支持直接拖入本地文件或文件夹上传）",
                                    )))
                                    .child(div().w(px(86.)).child(lang.t("Size", "大小")))
                                    .child(div().w(px(132.)).child(lang.t("Modified", "修改时间")))
                                    .child(div().w(px(210.)).flex().justify_end().child(lang.t("Actions", "操作"))),
                            )
                            // Table rows
                            .child(
                                div()
                                    .id("cloud-file-scroll")
                                    .flex_1()
                                    .overflow_y_scroll()
                                    .flex()
                                    .flex_col()
                                    .child(if browser.loading && rows.is_empty() {
                                        div()
                                            .p(px(40.))
                                            .flex()
                                            .justify_center()
                                            .text_size(px(13.))
                                            .text_color(t.muted)
                                            .child(lang.t("Loading cloud files...", "正在加载云端文件列表..."))
                                            .into_any_element()
                                    } else if rows.is_empty() {
                                        let empty_msg = match (&browser.search_query, lang) {
                                            (Some(q), Lang::En) => format!("No files or folders matching \"{q}\""),
                                            (Some(q), Lang::Zh) => format!("未找到包含「{q}」的文件或文件夹"),
                                            (None, Lang::En) => "This folder is empty — click Upload Files / Upload Folder above, or drag local files here".to_string(),
                                            (None, Lang::Zh) => "此文件夹为空 — 点击上方「上传文件 / 上传文件夹」，或直接将本地文件拖到此处".to_string(),
                                        };
                                        div()
                                            .p(px(40.))
                                            .flex()
                                            .justify_center()
                                            .text_size(px(13.))
                                            .text_color(t.muted)
                                            .child(empty_msg)
                                            .into_any_element()
                                    } else {
                                        div().flex().flex_col().children(rows).into_any_element()
                                    }),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_name_dialog(
        &self,
        kind: NameDialogKind,
        t: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.lang;
        let (title, subtitle, confirm_label) = match kind {
            NameDialogKind::CreateLibrary => (
                lang.t("New Library", "新建资料库"),
                lang.t("Enter a name for the new cloud library:", "请输入新资料库的名称："),
                lang.t("Create", "创建"),
            ),
            NameDialogKind::CreateFolder => (
                lang.t("New Folder", "新建文件夹"),
                lang.t(
                    "Enter a name for the new folder in the current cloud directory:",
                    "请输入要在当前云端目录下新建的文件夹名称：",
                ),
                lang.t("Create", "创建"),
            ),
        };

        div()
            .id("name-dialog-backdrop")
            .absolute()
            .inset_0()
            .bg(t.backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.name_dialog = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("name-dialog-card")
                    .w(px(430.))
                    .p(px(24.))
                    .rounded(px(20.))
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.border)
                    .shadow(t.card_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(16.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(t.text)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(t.muted)
                                    .child(subtitle),
                            ),
                    )
                    .child(self.name_dialog_input.clone())
                    .child(
                        div()
                            .pt(px(4.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.))
                            .child(action_btn(
                                "btn-name-dlg-cancel",
                                lang.t("Cancel", "取消"),
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.name_dialog = None;
                                    cx.notify();
                                }),
                            ))
                            .child(action_btn(
                                "btn-name-dlg-confirm",
                                confirm_label,
                                true,
                                t,
                                cx.listener(|this, _, _, cx| this.submit_name_dialog(cx)),
                            )),
                    ),
            )
            .into_any_element()
    }

    fn render_download_dialog(
        &self,
        dlg: DownloadDialogState,
        t: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.lang;
        let is_settings_only = dlg.target.is_none();
        let title = if is_settings_only {
            lang.t("Default Download Folder", "默认下载位置设置").to_string()
        } else {
            lang.t("Choose Download Location", "选择下载保存位置").to_string()
        };
        let subtitle = match (&dlg.target, lang) {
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

        div()
            .id("dl-dialog-backdrop")
            .absolute()
            .inset_0()
            .bg(t.backdrop)
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.download_dialog = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("dl-dialog-card")
                    .w(px(470.))
                    .p(px(24.))
                    .rounded(px(20.))
                    .bg(t.surface)
                    .border_1()
                    .border_color(t.border)
                    .shadow(t.card_shadow())
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                        cx.stop_propagation();
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(16.5)).font_weight(FontWeight::BOLD).text_color(t.text).child(title))
                            .child(div().text_size(px(12.5)).text_color(t.muted).child(subtitle)),
                    )
                    // Selected folder path + browse button
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .flex_1()
                                    .h(px(38.))
                                    .px(px(12.))
                                    .rounded(px(12.))
                                    .bg(t.surface_low)
                                    .border_1()
                                    .border_color(t.border)
                                    .flex()
                                    .items_center()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(12.5))
                                    .text_color(t.text)
                                    .child(dlg.chosen_dir.display().to_string()),
                            )
                            .child(action_btn(
                                "btn-dlg-pick-dir",
                                lang.t("Choose Folder...", "选择文件夹..."),
                                false,
                                t,
                                cx.listener(|this, _, _, cx| {
                                    this.pick_dialog_download_dir(cx);
                                }),
                            )),
                    )
                    // Checkbox: remember as default download folder
                    .when(!is_settings_only, |el| {
                        el.child(
                            div()
                                .id("chk-remember-dl-dir")
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    if let Some(d) = this.download_dialog.as_mut() {
                                        d.remember_default = !d.remember_default;
                                        cx.notify();
                                    }
                                }))
                                .child(
                                    div()
                                        .w(px(16.))
                                        .h(px(16.))
                                        .rounded(px(5.))
                                        .border_1()
                                        .border_color(if dlg.remember_default { t.primary } else { t.outline })
                                        .bg(if dlg.remember_default { t.primary } else { t.surface_low })
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_size(px(11.))
                                        .text_color(t.on_primary)
                                        .child(if dlg.remember_default { "✓" } else { "" }),
                                )
                                .child(
                                    div()
                                        .text_size(px(13.))
                                        .text_color(t.text)
                                        .child(lang.t(
                                            "Always download to this folder by default (don't ask again)",
                                            "以后默认下载到此文件夹（不再每次弹窗）",
                                        )),
                                ),
                        )
                    })
                    // Footer actions
                    .child(
                        div()
                            .pt(px(4.))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(if is_settings_only && has_saved_default {
                                danger_btn(
                                    "btn-dlg-clear-default",
                                    lang.t("Ask Every Time", "恢复每次询问"),
                                    t,
                                    cx.listener(|this, _, _, cx| {
                                        this.clear_default_download_dir(cx);
                                    }),
                                )
                                .into_any_element()
                            } else {
                                div().into_any_element()
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(action_btn(
                                        "btn-dlg-cancel",
                                        lang.t("Cancel", "取消"),
                                        false,
                                        t,
                                        cx.listener(|this, _, _, cx| {
                                            this.download_dialog = None;
                                            cx.notify();
                                        }),
                                    ))
                                    .child(action_btn(
                                        "btn-dlg-confirm",
                                        if is_settings_only {
                                            lang.t("Save Default", "保存为默认目录")
                                        } else {
                                            lang.t("Download", "开始下载")
                                        },
                                        true,
                                        t,
                                        cx.listener(|this, _, _, cx| this.confirm_download_dialog(cx)),
                                    )),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_library_card(
        &self,
        lib: LibraryInfo,
        binding: Option<SyncBinding>,
        status: Option<BindingStatus>,
        t: ThemePalette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.lang;
        let (status_label, st_bg, st_fg) = match (&binding, &status) {
            (None, _) => (
                lang.t("Not linked locally", "未绑定本地目录").to_string(),
                t.surface_container,
                t.muted,
            ),
            (Some(_), Some(BindingStatus::Syncing(stats))) => (
                format_syncing_badge(lang, *stats),
                t.primary_c,
                t.on_primary_c,
            ),
            (Some(_), Some(BindingStatus::Synced { last_sync_ms })) => (
                match lang {
                    Lang::En => format!("Synced {}", fmt_clock(*last_sync_ms)),
                    Lang::Zh => format!("已同步 {}", fmt_clock(*last_sync_ms)),
                },
                t.success_c,
                t.on_success_c,
            ),
            (Some(_), Some(BindingStatus::Paused)) => (
                lang.t("Paused", "已暂停").to_string(),
                t.tertiary_c,
                t.on_tertiary_c,
            ),
            (Some(_), Some(BindingStatus::Error(e))) => (
                match lang {
                    Lang::En => format!("Sync error: {}", e.chars().take(36).collect::<String>()),
                    Lang::Zh => format!("同步异常: {}", e.chars().take(36).collect::<String>()),
                },
                t.danger_c,
                t.on_danger_c,
            ),
            (Some(_), _) => (
                lang.t("Watching", "监听中").to_string(),
                t.success_c,
                t.on_success_c,
            ),
        };

        let lib_id = lib.id.clone();
        let lib_for_browse = lib.clone();
        let lib_for_title = lib.clone();
        let right_actions = match binding.clone() {
            None => {
                let lib_for_pick = lib.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(soft_btn(
                        SharedString::from(format!("browse-{lib_id}")),
                        lang.t("Browse Cloud", "浏览云端"),
                        t,
                        cx.listener(move |this, _, _, cx| this.open_cloud_browser(lib_for_browse.clone(), cx)),
                    ))
                    .child(action_btn(
                        SharedString::from(format!("pick-{lib_id}")),
                        lang.t("Link Local Sync", "绑定本地目录"),
                        true,
                        t,
                        cx.listener(move |this, _, _, cx| this.pick_folder_for_library(lib_for_pick.clone(), cx)),
                    ))
                    .into_any_element()
            }
            Some(b) => {
                let open_path = b.local_dir.clone();
                let id_sync = lib_id.clone();
                let id_pause = lib_id.clone();
                let id_unbind = lib_id.clone();
                let show_retry =
                    matches!(status, Some(BindingStatus::Error(_))) && !b.paused && !self.global_paused;
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(soft_btn(
                        SharedString::from(format!("browse-{lib_id}")),
                        lang.t("Browse Cloud", "浏览云端"),
                        t,
                        cx.listener(move |this, _, _, cx| this.open_cloud_browser(lib_for_browse.clone(), cx)),
                    ))
                    .when(show_retry, |el| {
                        el.child(action_btn(
                            SharedString::from(format!("sync-{lib_id}")),
                            lang.t("Retry", "重试"),
                            false,
                            t,
                            cx.listener(move |this, _, _, cx| {
                                this.manager.trigger_now(&id_sync);
                                let msg = this.lang.t("Sync retry triggered", "已触发重试同步");
                                this.push_toast(msg, cx);
                            }),
                        ))
                    })
                    .child(action_btn(
                        SharedString::from(format!("open-{lib_id}")),
                        lang.t("Open Folder", "打开目录"),
                        false,
                        t,
                        cx.listener(move |_this, _, _, cx| cx.reveal_path(&open_path)),
                    ))
                    .child(action_btn(
                        SharedString::from(format!("pause-{lib_id}")),
                        if b.paused {
                            lang.t("Resume Sync", "恢复同步")
                        } else {
                            lang.t("Pause", "暂停同步")
                        },
                        false,
                        t,
                        cx.listener(move |this, _, _, cx| this.toggle_binding_pause(&id_pause, cx)),
                    ))
                    .child(danger_btn(
                        SharedString::from(format!("unbind-{lib_id}")),
                        lang.t("Unlink", "解绑"),
                        t,
                        cx.listener(move |this, _, _, cx| this.unbind_library(&id_unbind, cx)),
                    ))
                    .into_any_element()
            }
        };

        let mode_badge = binding.as_ref().map(|b| {
            let label = match b.mode {
                SyncMode::Bidirectional => lang.t("Bidirectional", "双向同步"),
                SyncMode::UploadOnly => lang.t("Upload only", "仅上传"),
            };
            badge(label, t.surface_container, t.muted)
        });

        div()
            .px(px(18.))
            .py(px(15.))
            .rounded(px(18.))
            .bg(t.surface)
            .border_1()
            .border_color(t.border)
            .shadow(t.card_shadow())
            .flex()
            .items_center()
            .justify_between()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .min_w_0()
                    .child(
                        div()
                            .w(px(40.))
                            .h(px(40.))
                            .rounded(px(12.))
                            .bg(t.primary_c)
                            .text_color(t.primary)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(16.))
                            .font_weight(FontWeight::BOLD)
                            .child("▤"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .id(SharedString::from(format!("lib-title-{lib_id}")))
                                            .cursor_pointer()
                                            .text_size(px(15.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(t.text)
                                            .hover(move |s| s.text_color(t.primary))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.open_cloud_browser(lib_for_title.clone(), cx);
                                            }))
                                            .child(lib.name.clone()),
                                    )
                                    .child(badge(&status_label, st_bg, st_fg))
                                    .when_some(mode_badge, |el, b| el.child(b)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.))
                                    .text_size(px(12.))
                                    .text_color(t.muted)
                                    .child(match lang {
                                        Lang::En => format!("{} file(s) · {}", lib.files, fmt_bytes(lib.bytes)),
                                        Lang::Zh => format!("{} 个文件 · {}", lib.files, fmt_bytes(lib.bytes)),
                                    })
                                    .when_some(binding, |el, b| {
                                        el.child(
                                            div()
                                                .text_color(t.outline)
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(b.local_dir.display().to_string()),
                                        )
                                    }),
                            ),
                    ),
            )
            .child(right_actions)
            .into_any_element()
    }
}

impl Render for CloudCoveApp {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.config.account.is_none() {
            self.render_auth(cx).into_any_element()
        } else {
            self.render_workspace(cx).into_any_element()
        }
    }
}

fn brand_icon_image() -> Arc<Image> {
    static ICON: OnceLock<Arc<Image>> = OnceLock::new();
    ICON.get_or_init(|| {
        Arc::new(Image::from_bytes(
            ImageFormat::Png,
            include_bytes!("../assets/brand-mark.png").to_vec(),
        ))
    })
    .clone()
}

fn brand_mark(_t: ThemePalette, large: bool) -> impl IntoElement {
    let size = if large { px(60.) } else { px(38.) };
    img(brand_icon_image())
        .w(size)
        .h(size)
        .flex_shrink_0()
}

fn file_type_chip(is_dir: bool, name: &str, t: ThemePalette) -> impl IntoElement {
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
            "md" | "txt" | "json" | "xml" | "csv" | "yaml" | "yml" | "js" | "ts" | "rs"
            | "py" | "css" | "html" | "log" | "toml" | "sh" | "doc" | "docx" => {
                (t.surface_container, t.secondary, "DOC")
            }
            _ => (t.surface_container, t.muted, "FILE"),
        }
    };
    let text_sz = if is_dir { px(13.) } else { px(9.5) };
    div()
        .w(px(30.))
        .h(px(30.))
        .rounded(px(9.))
        .bg(bg)
        .text_color(fg)
        .flex()
        .items_center()
        .justify_center()
        .text_size(text_sz)
        .font_weight(FontWeight::BOLD)
        .child(glyph)
}

fn field_block(label: &'static str, input: Entity<TextInput>, t: ThemePalette) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.muted)
                .child(label),
        )
        .child(input)
}

fn badge(text: &str, bg: Rgba, fg: Rgba) -> impl IntoElement {
    div()
        .px(px(10.))
        .py(px(3.))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.5))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .child(text.to_string())
}

fn theme_toggle_btn(
    id: impl Into<ElementId>,
    lang: Lang,
    t: ThemePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let label = if t.is_dark {
        lang.t("☾ Dark", "☾ 深色")
    } else {
        lang.t("☀ Light", "☀ 浅色")
    };
    let bg = if t.is_dark { t.primary_c } else { t.surface };
    let fg = if t.is_dark { t.on_primary_c } else { t.text };
    let border = if t.is_dark { t.primary_c } else { t.border };
    let hover_bg = if t.is_dark { t.surface_high } else { t.hover };
    div()
        .id(id.into())
        .px(px(12.))
        .h(px(32.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .bg(bg)
        .text_color(fg)
        .border_1()
        .border_color(border)
        .hover(move |s| s.bg(hover_bg))
        .on_click(on_click)
        .child(label)
}

fn lang_toggle_btn(
    id: impl Into<ElementId>,
    lang: Lang,
    t: ThemePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let en_active = lang == Lang::En;
    div()
        .id(id.into())
        .px(px(12.))
        .h(px(32.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .cursor_pointer()
        .text_size(px(12.))
        .whitespace_nowrap()
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
        .hover(move |s| s.bg(t.hover))
        .on_click(on_click)
        .child(
            div()
                .font_weight(if en_active {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if en_active { t.primary } else { t.muted })
                .child("EN"),
        )
        .child(div().text_color(t.border).child("/"))
        .child(
            div()
                .font_weight(if !en_active {
                    FontWeight::BOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if !en_active { t.primary } else { t.muted })
                .child("中文"),
        )
}

fn switch_toggle(
    id: impl Into<ElementId>,
    label: &str,
    checked: bool,
    t: ThemePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let track_bg = if checked { t.primary } else { t.surface_high };
    let track_border = if checked { t.primary } else { t.outline };
    let thumb_bg = if checked { t.on_primary } else { t.outline };
    div()
        .id(id.into())
        .px(px(12.))
        .h(px(32.))
        .rounded_full()
        .flex()
        .items_center()
        .gap(px(8.))
        .cursor_pointer()
        .bg(t.surface)
        .border_1()
        .border_color(t.border)
        .hover(move |s| s.bg(t.hover))
        .on_click(on_click)
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if checked { t.text } else { t.muted })
                .whitespace_nowrap()
                .child(label.to_string()),
        )
        .child(
            div()
                .w(px(34.))
                .h(px(20.))
                .px(px(2.))
                .rounded_full()
                .bg(track_bg)
                .border_1()
                .border_color(track_border)
                .flex()
                .items_center()
                .when(checked, |el| el.justify_end())
                .child(div().w(px(14.)).h(px(14.)).rounded_full().bg(thumb_bg)),
        )
}

fn action_btn(
    id: impl Into<ElementId>,
    label: &str,
    primary: bool,
    t: ThemePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px(px(14.))
        .h(px(32.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(if primary {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .whitespace_nowrap()
        .bg(if primary { t.primary } else { t.surface })
        .text_color(if primary { t.on_primary } else { t.text })
        .border_1()
        .border_color(if primary { t.primary } else { t.border })
        .hover(move |s| s.bg(if primary { t.primary_h } else { t.hover }))
        .on_click(on_click)
        .child(label.to_string())
}

fn soft_btn(
    id: impl Into<ElementId>,
    label: &str,
    t: ThemePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px(px(14.))
        .h(px(32.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .bg(t.primary_c)
        .text_color(t.on_primary_c)
        .hover(move |s| s.bg(t.surface_high))
        .on_click(on_click)
        .child(label.to_string())
}

fn danger_btn(
    id: impl Into<ElementId>,
    label: &str,
    t: ThemePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px(px(12.))
        .h(px(32.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .bg(t.surface)
        .text_color(t.danger)
        .border_1()
        .border_color(t.border)
        .hover(move |s| s.bg(t.danger_c).text_color(t.on_danger_c).border_color(t.danger_c))
        .on_click(on_click)
        .child(label.to_string())
}

fn small_btn(
    id: impl Into<ElementId>,
    label: &str,
    primary: bool,
    t: ThemePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px(px(11.))
        .h(px(27.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .bg(if primary { t.primary } else { t.surface })
        .text_color(if primary { t.on_primary } else { t.text })
        .border_1()
        .border_color(if primary { t.primary } else { t.border })
        .hover(move |s| s.bg(if primary { t.primary_h } else { t.hover }))
        .on_click(on_click)
        .child(label.to_string())
}

fn small_soft_btn(
    id: impl Into<ElementId>,
    label: &str,
    t: ThemePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px(px(11.))
        .h(px(27.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .bg(t.primary_c)
        .text_color(t.on_primary_c)
        .hover(move |s| s.bg(t.surface_high))
        .on_click(on_click)
        .child(label.to_string())
}

fn small_danger_btn(
    id: impl Into<ElementId>,
    label: &str,
    t: ThemePalette,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px(px(11.))
        .h(px(27.))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .bg(t.surface)
        .text_color(t.danger)
        .border_1()
        .border_color(t.border)
        .hover(move |s| s.bg(t.danger_c).text_color(t.on_danger_c).border_color(t.danger_c))
        .on_click(on_click)
        .child(label.to_string())
}

#[cfg(test)]
mod tests {
    use super::{
        BindingStatus, HashMap, Lang, ThemeMode, TransferStats, WindowAppearance, fmt_speed,
        format_global_speed, format_syncing_badge,
    };

    #[test]
    fn resolves_and_toggles_theme_mode() {
        assert_eq!(ThemeMode::resolve(Some("dark"), WindowAppearance::Light), ThemeMode::Dark);
        assert_eq!(ThemeMode::resolve(Some("light"), WindowAppearance::Dark), ThemeMode::Light);
        assert_eq!(ThemeMode::resolve(None, WindowAppearance::Dark), ThemeMode::Dark);
        assert_eq!(ThemeMode::resolve(None, WindowAppearance::Light), ThemeMode::Light);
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
        };
        assert_eq!(
            format_syncing_badge(Lang::Zh, both),
            "同步中 · ↑ 512.0 KB/s · ↓ 3.0 MB/s · 25%"
        );

        let mut statuses = HashMap::new();
        statuses.insert("a".into(), BindingStatus::Syncing(up_only));
        statuses.insert("b".into(), BindingStatus::Syncing(both));
        // Total transferred = 500 + 500 = 1000, total needed = 1000 + 2000 = 3000 -> 33%
        assert_eq!(
            format_global_speed(&statuses).as_deref(),
            Some("↑ 2.0 MB/s  ↓ 3.0 MB/s  33%")
        );
    }
}
