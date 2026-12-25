//! Seafile-inspired GPUI desktop UI for CloudCove.
//! Supports login/register, cloud library management, native OS folder picker
//! binding, real-time bidirectional sync status, WebDAV URL copy, and live sync log.

use crate::input::{InputEvent, TextInput};
use cloudcove_sync_core::api::{ApiClient, LibraryInfo, MeResponse};
use cloudcove_sync_core::config::{
    AccountConfig, AppConfig, SyncBinding, SyncMode, SyncState, default_device_name, new_device_id,
};
use cloudcove_sync_core::manager::{BindingStatus, ManagerEvent, SyncManager};
use gpui::prelude::FluentBuilder;
use gpui::*;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::runtime::Runtime;

#[derive(Clone, Debug)]
struct LogItem {
    time_text: String,
    library_name: String,
    message: String,
    is_error: bool,
}

pub struct CloudCoveApp {
    rt: Arc<Runtime>,
    config_dir: PathBuf,
    config: AppConfig,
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
    new_lib_input: Entity<TextInput>,
    logs: Vec<LogItem>,
    toast: Option<String>,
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

fn fmt_clock(ms: u64) -> String {
    use std::time::{Duration, UNIX_EPOCH};
    let secs = (ms / 1000) as i64;
    let _ = UNIX_EPOCH + Duration::from_millis(ms);
    let dt = chrono::DateTime::from_timestamp(secs, 0)
        .map(|u| u.with_timezone(&chrono::Local))
        .unwrap_or_else(chrono::Local::now);
    dt.format("%H:%M:%S").to_string()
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
        let default_server = config
            .account
            .as_ref()
            .map(|a| a.server_url.clone())
            .unwrap_or_else(|| "http://localhost:8787".to_string());

        let server_input = cx.new(|cx| TextInput::new("http://localhost:8787", false, cx).with_value(default_server));
        let user_input = cx.new(|cx| TextInput::new("用户名", false, cx));
        let pass_input = cx.new(|cx| TextInput::new("密码（至少 6 位）", true, cx));
        let new_lib_input = cx.new(|cx| TextInput::new("输入新资料库名称（例如：工作文档）", false, cx));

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

        cx.subscribe_in(&new_lib_input, window, |this, _, ev: &InputEvent, _window, cx| {
            if *ev == InputEvent::Submit {
                this.create_library(cx);
            }
        })
        .detach();

        let mut app = Self {
            rt,
            config_dir,
            config,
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
            new_lib_input,
            logs: Vec::new(),
            toast: None,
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
                            message,
                            is_error,
                        } => {
                            app.logs.insert(
                                0,
                                LogItem {
                                    time_text: fmt_clock(time_ms),
                                    library_name,
                                    message,
                                    is_error,
                                },
                            );
                            if app.logs.len() > 100 {
                                app.logs.truncate(100);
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

    fn current_api(&self) -> Option<ApiClient> {
        let acct = self.config.account.as_ref()?;
        ApiClient::new(&acct.server_url, Some(acct.token.clone())).ok()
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
            self.auth_error = Some("服务器地址必须以 http:// 或 https:// 开头".into());
            cx.notify();
            return;
        }
        if username.is_empty() || password.len() < 6 {
            self.auth_error = Some("请输入用户名和至少 6 位密码".into());
            cx.notify();
            return;
        }

        self.auth_busy = true;
        self.auth_error = None;
        cx.notify();

        let register_mode = self.register_mode;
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
                ApiClient::register(&srv, &usr, &password, &usr, &dev_id, &dev_name).await
            } else {
                ApiClient::login(&srv, &usr, &password, &dev_id, &dev_name).await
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
                        app.push_toast("登录成功", cx);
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
        cx.notify();
    }

    fn refresh_account_and_libs(&mut self, cx: &mut Context<Self>) {
        let Some(api) = self.current_api() else {
            return;
        };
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
                app.loading_libs = false;
                match res {
                    Ok((me, libs)) => {
                        app.me = Some(me);
                        app.libraries = libs;
                    }
                    Err(err) => {
                        app.push_toast(format!("刷新失败：{err:#}"), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn create_library(&mut self, cx: &mut Context<Self>) {
        let name = self.new_lib_input.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        let Some(api) = self.current_api() else {
            return;
        };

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
                    app.new_lib_input.update(cx, |inp, cx| inp.clear(cx));
                    app.libraries.push(lib);
                    app.push_toast(format!("已创建资料库「{name}」"), cx);
                    cx.notify();
                }
                Err(err) => {
                    app.push_toast(format!("创建失败：{err:#}"), cx);
                }
            });
        })
        .detach();
    }

    fn pick_folder_for_library(&mut self, lib: LibraryInfo, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some(format!("选择「{}」的本地同步文件夹", lib.name).into()),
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
                app.push_toast(
                    format!("已绑定「{}」→ {}，开始自动同步", lib.name, local_dir.display()),
                    cx,
                );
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
        self.push_toast("已解除本地同步绑定（本地与云端文件均已保留）", cx);
        cx.notify();
    }

    fn toggle_global_pause(&mut self, cx: &mut Context<Self>) {
        self.global_paused = !self.global_paused;
        self.apply_watchers();
        self.push_toast(
            if self.global_paused {
                "已全局暂停自动同步"
            } else {
                "已恢复自动同步"
            },
            cx,
        );
        cx.notify();
    }

    fn render_auth(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let is_reg = self.register_mode;
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(0xf4f6f9))
            .child(
                div()
                    .w(px(410.))
                    .p(px(28.))
                    .rounded(px(14.))
                    .bg(rgb(0xffffff))
                    .border_1()
                    .border_color(rgb(0xe4e7ec))
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(22.)).font_weight(FontWeight::BOLD).text_color(rgb(0x101828)).child("CloudCove"))
                            .child(div().text_size(px(13.)).text_color(rgb(0x667085)).child("私有云盘桌面同步客户端（支持 macOS / Windows）")),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("tab-login")
                                    .flex_1()
                                    .h(px(34.))
                                    .rounded(px(8.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .bg(if !is_reg { rgb(0x2563eb) } else { rgb(0xf2f4f7) })
                                    .text_color(if !is_reg { rgb(0xffffff) } else { rgb(0x344054) })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.register_mode = false;
                                        this.auth_error = None;
                                        cx.notify();
                                    }))
                                    .child("登录账号"),
                            )
                            .child(
                                div()
                                    .id("tab-register")
                                    .flex_1()
                                    .h(px(34.))
                                    .rounded(px(8.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .bg(if is_reg { rgb(0x2563eb) } else { rgb(0xf2f4f7) })
                                    .text_color(if is_reg { rgb(0xffffff) } else { rgb(0x344054) })
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.register_mode = true;
                                        this.auth_error = None;
                                        cx.notify();
                                    }))
                                    .child("注册新账号"),
                            ),
                    )
                    .child(field_block("服务器地址", self.server_input.clone()))
                    .child(field_block("用户名", self.user_input.clone()))
                    .child(field_block("密码", self.pass_input.clone()))
                    .when_some(self.auth_error.clone(), |el, err| {
                        el.child(
                            div()
                                .px(px(10.))
                                .py(px(8.))
                                .rounded(px(8.))
                                .bg(rgb(0xfef2f2))
                                .border_1()
                                .border_color(rgb(0xfecaca))
                                .text_size(px(12.5))
                                .text_color(rgb(0xdc2626))
                                .child(err),
                        )
                    })
                    .child(
                        div()
                            .id("btn-auth-submit")
                            .h(px(38.))
                            .rounded(px(8.))
                            .bg(if self.auth_busy { rgb(0x93c5fd) } else { rgb(0x2563eb) })
                            .text_color(rgb(0xffffff))
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, window, cx| this.submit_auth(window, cx)))
                            .child(if self.auth_busy {
                                "正在连接服务器..."
                            } else if is_reg {
                                "注册并登录"
                            } else {
                                "登录"
                            }),
                    ),
            )
    }

    fn render_workspace(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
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

        let mut cards = Vec::new();
        for lib in &self.libraries {
            let binding = bindings_by_id.get(&lib.id).cloned();
            let status = self.statuses.get(&lib.id).cloned();
            cards.push(self.render_library_card(lib.clone(), binding, status, cx));
        }

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0xf4f6f9))
            .text_color(rgb(0x1f2329))
            .relative()
            // Top bar
            .child(
                div()
                    .h(px(56.))
                    .px(px(20.))
                    .bg(rgb(0xffffff))
                    .border_b_1()
                    .border_color(rgb(0xe4e7ec))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(div().text_size(px(16.)).font_weight(FontWeight::BOLD).child("CloudCove"))
                            .child(badge(storage_label, rgb(0xeff6ff), rgb(0x1d4ed8)))
                            .child(div().text_size(px(12.5)).text_color(rgb(0x667085)).child(format!("{} · {}", acct.username, acct.server_url))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(div().text_size(px(12.)).text_color(rgb(0x667085)).child(format!("{} / {}", fmt_bytes(used_bytes), fmt_bytes(quota_bytes))))
                                    .child(
                                        div()
                                            .w(px(84.))
                                            .h(px(6.))
                                            .rounded(px(99.))
                                            .bg(rgb(0xe4e7ec))
                                            .overflow_hidden()
                                            .child(div().h_full().w(px(84. * ratio / 100.0)).bg(rgb(0x2563eb))),
                                    ),
                            )
                            .child(action_btn("btn-copy-dav", "复制 WebDAV", false, cx.listener(move |this, _, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(webdav_url.clone()));
                                this.push_toast("已复制 WebDAV 挂载地址", cx);
                            })))
                            .child(action_btn("btn-refresh", if self.loading_libs { "刷新中..." } else { "刷新" }, false, cx.listener(|this, _, _, cx| {
                                this.refresh_account_and_libs(cx);
                            })))
                            .child(action_btn("btn-logout", "退出", false, cx.listener(|this, _, _, cx| {
                                this.logout(cx);
                            }))),
                    ),
            )
            // Toolbar
            .child(
                div()
                    .px(px(20.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .w(px(380.))
                            .child(self.new_lib_input.clone())
                            .child(action_btn("btn-create-lib", "+ 新建资料库", true, cx.listener(|this, _, _, cx| {
                                this.create_library(cx);
                            }))),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(action_btn("btn-sync-all", "全部立即同步", true, cx.listener(|this, _, _, cx| {
                                this.manager.trigger_all();
                                this.push_toast("已触发全部已绑定资料库同步", cx);
                            })))
                            .child(action_btn(
                                "btn-pause-all",
                                if self.global_paused { "恢复自动同步" } else { "暂停自动同步" },
                                false,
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
                    .gap(px(10.))
                    .child(if cards.is_empty() {
                        div()
                            .p(px(40.))
                            .rounded(px(12.))
                            .bg(rgb(0xffffff))
                            .border_1()
                            .border_color(rgb(0xe4e7ec))
                            .flex()
                            .justify_center()
                            .text_color(rgb(0x667085))
                            .child(if self.loading_libs {
                                "正在加载云端资料库..."
                            } else {
                                "暂无资料库，请在上方输入名称创建一个资料库"
                            })
                            .into_any_element()
                    } else {
                        div().flex().flex_col().gap(px(10.)).children(cards).into_any_element()
                    }),
            )
            // Live activity log panel
            .child(
                div()
                    .h(px(155.))
                    .bg(rgb(0xffffff))
                    .border_t_1()
                    .border_color(rgb(0xe4e7ec))
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(px(20.))
                            .py(px(8.))
                            .border_b_1()
                            .border_color(rgb(0xf2f4f7))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(12.5)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(0x475467)).child("实时同步动态（自动监听本地目录与远端 WebSocket 推送）"))
                            .child(action_btn("btn-clear-log", "清空日志", false, cx.listener(|this, _, _, cx| {
                                this.logs.clear();
                                cx.notify();
                            }))),
                    )
                    .child(
                        div()
                            .id("log-scroll")
                            .flex_1()
                            .overflow_y_scroll()
                            .px(px(20.))
                            .py(px(6.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .children(if self.logs.is_empty() {
                                vec![div()
                                    .text_size(px(12.))
                                    .text_color(rgb(0x98a2b3))
                                    .child("暂无同步记录 — 绑定本地文件夹后，任何增删改都会自动双向同步。")
                                    .into_any_element()]
                            } else {
                                self.logs
                                    .iter()
                                    .map(|log| {
                                        div()
                                            .flex()
                                            .gap(px(8.))
                                            .text_size(px(12.))
                                            .child(div().text_color(rgb(0x98a2b3)).child(format!("[{}]", log.time_text)))
                                            .child(div().font_weight(FontWeight::MEDIUM).text_color(rgb(0x344054)).child(log.library_name.clone()))
                                            .child(
                                                div()
                                                    .text_color(if log.is_error { rgb(0xdc2626) } else { rgb(0x475467) })
                                                    .child(log.message.clone()),
                                            )
                                            .into_any_element()
                                    })
                                    .collect()
                            }),
                    ),
            )
            // Floating toast
            .when_some(self.toast.clone(), |el, msg| {
                el.child(
                    div()
                        .absolute()
                        .right(px(20.))
                        .bottom(px(20.))
                        .px(px(14.))
                        .py(px(9.))
                        .rounded(px(10.))
                        .bg(rgb(0x101828))
                        .text_color(rgb(0xffffff))
                        .text_size(px(12.5))
                        .child(msg),
                )
            })
    }

    fn render_library_card(
        &self,
        lib: LibraryInfo,
        binding: Option<SyncBinding>,
        status: Option<BindingStatus>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (status_label, st_bg, st_fg) = match (&binding, &status) {
            (None, _) => ("未绑定本地目录".to_string(), rgb(0xf2f4f7), rgb(0x667085)),
            (Some(_), Some(BindingStatus::Syncing)) => ("正在同步...".to_string(), rgb(0xeff6ff), rgb(0x2563eb)),
            (Some(_), Some(BindingStatus::Synced { last_sync_ms })) => (
                format!("已同步 {}", fmt_clock(*last_sync_ms)),
                rgb(0xecfdf3),
                rgb(0x027a48),
            ),
            (Some(_), Some(BindingStatus::Paused)) => ("已暂停".to_string(), rgb(0xfffaeb), rgb(0xb54708)),
            (Some(_), Some(BindingStatus::Error(e))) => (
                format!("同步异常: {}", e.chars().take(36).collect::<String>()),
                rgb(0xfef2f2),
                rgb(0xdc2626),
            ),
            (Some(_), _) => ("监听中".to_string(), rgb(0xecfdf3), rgb(0x027a48)),
        };

        let lib_id = lib.id.clone();
        let right_actions = match binding.clone() {
            None => {
                let lib_for_pick = lib.clone();
                div()
                    .child(action_btn(
                        SharedString::from(format!("pick-{lib_id}")),
                        "选择本地文件夹同步",
                        true,
                        cx.listener(move |this, _, _, cx| this.pick_folder_for_library(lib_for_pick.clone(), cx)),
                    ))
                    .into_any_element()
            }
            Some(b) => {
                let open_path = b.local_dir.clone();
                let id_sync = lib_id.clone();
                let id_pause = lib_id.clone();
                let id_unbind = lib_id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(action_btn(
                        SharedString::from(format!("open-{lib_id}")),
                        "打开目录",
                        false,
                        cx.listener(move |_this, _, _, cx| cx.reveal_path(&open_path)),
                    ))
                    .child(action_btn(
                        SharedString::from(format!("sync-{lib_id}")),
                        "立即同步",
                        false,
                        cx.listener(move |this, _, _, cx| {
                            this.manager.trigger_now(&id_sync);
                            this.push_toast("已触发同步", cx);
                        }),
                    ))
                    .child(action_btn(
                        SharedString::from(format!("pause-{lib_id}")),
                        if b.paused { "恢复" } else { "暂停" },
                        false,
                        cx.listener(move |this, _, _, cx| this.toggle_binding_pause(&id_pause, cx)),
                    ))
                    .child(danger_btn(
                        SharedString::from(format!("unbind-{lib_id}")),
                        "解绑",
                        cx.listener(move |this, _, _, cx| this.unbind_library(&id_unbind, cx)),
                    ))
                    .into_any_element()
            }
        };

        div()
            .p(px(14.))
            .rounded(px(12.))
            .bg(rgb(0xffffff))
            .border_1()
            .border_color(rgb(0xe4e7ec))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(lib.name.clone()))
                            .child(badge(&status_label, st_bg, st_fg)),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(0x667085))
                            .child(format!("{} 个文件 · {}", lib.files, fmt_bytes(lib.bytes))),
                    )
                    .when_some(binding, |el, b| {
                        el.child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(0x344054))
                                .child(format!("本地路径：{}", b.local_dir.display())),
                        )
                    }),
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

fn field_block(label: &'static str, input: Entity<TextInput>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(div().text_size(px(12.5)).text_color(rgb(0x475467)).child(label))
        .child(input)
}

fn badge(text: &str, bg: Rgba, fg: Rgba) -> impl IntoElement {
    div()
        .px(px(8.))
        .py(px(2.))
        .rounded(px(99.))
        .bg(bg)
        .text_color(fg)
        .text_size(px(11.5))
        .font_weight(FontWeight::MEDIUM)
        .child(text.to_string())
}

fn action_btn(
    id: impl Into<ElementId>,
    label: &str,
    primary: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px(px(12.))
        .h(px(32.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.5))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .bg(if primary { rgb(0x2563eb) } else { rgb(0xffffff) })
        .text_color(if primary { rgb(0xffffff) } else { rgb(0x344054) })
        .border_1()
        .border_color(if primary { rgb(0x2563eb) } else { rgb(0xd0d5dd) })
        .hover(move |s| s.bg(if primary { rgb(0x1d4ed8) } else { rgb(0xf2f4f7) }))
        .on_click(on_click)
        .child(label.to_string())
}

fn danger_btn(
    id: impl Into<ElementId>,
    label: &str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    div()
        .id(id.into())
        .px(px(10.))
        .h(px(32.))
        .rounded(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(12.5))
        .whitespace_nowrap()
        .bg(rgb(0xffffff))
        .text_color(rgb(0xdc2626))
        .border_1()
        .border_color(rgb(0xfecaca))
        .hover(|s| s.bg(rgb(0xfef2f2)))
        .on_click(on_click)
        .child(label.to_string())
}
