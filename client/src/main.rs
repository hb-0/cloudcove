//! CloudCove cross-platform desktop client (macOS & Windows) powered by GPUI.
//!
//! Launches the native GPUI window by default. Also supports lightweight headless
//! CLI subcommands (`cloudcove sync`, `cloudcove watch`) for automation and server testing.

#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

mod i18n;
mod input;
mod ui;

use anyhow::{Context, Result, bail};
use cloudcove_sync_core::api::ApiClient;
use cloudcove_sync_core::config::{
    AccountConfig, AppConfig, SyncBinding, SyncMode, default_config_dir, default_device_name,
    new_device_id,
};
use cloudcove_sync_core::manager::{ManagerEvent, SyncManager};
use cloudcove_sync_core::sync::sync_once;
use gpui::*;
use i18n::Lang;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::runtime::Runtime;

fn open_main_window(
    rt: Arc<Runtime>,
    config_dir: PathBuf,
    manager: SyncManager,
    cx: &mut App,
) {
    let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("CloudCove".into()),
            appears_transparent: false,
            traffic_light_position: None,
        }),
        window_min_size: Some(size(px(760.), px(500.))),
        focus: true,
        ..Default::default()
    };

    let open = cx.open_window(options, move |window, cx| {
        cx.new(|cx| ui::CloudCoveApp::new(rt, config_dir, manager, window, cx))
    });
    cx.spawn(async move |_| {
        let _ = open.await;
    })
    .detach();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        let config_dir = default_config_dir();
        let lang = AppConfig::load(&config_dir)
            .ok()
            .and_then(|c| c.language)
            .as_deref()
            .map(|s| Lang::resolve(Some(s)))
            .unwrap_or_else(Lang::detect_system);
        if let Err(err) = run_cli(&args, lang) {
            eprintln!("{}: {err:#}", lang.t("Error", "错误"));
            std::process::exit(1);
        }
        return;
    }

    let rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("start tokio runtime"),
    );
    let config_dir = default_config_dir();
    let manager = SyncManager::new(rt.handle().clone());

    let app = gpui_platform::application().with_quit_mode(QuitMode::Explicit);

    let rt_reopen = rt.clone();
    let dir_reopen = config_dir.clone();
    let mgr_reopen = manager.clone();
    app.on_reopen(move |cx| {
        if cx.windows().is_empty() {
            open_main_window(rt_reopen.clone(), dir_reopen.clone(), mgr_reopen.clone(), cx);
        }
    });

    let rt_launch = rt.clone();
    let dir_launch = config_dir.clone();
    let mgr_launch = manager.clone();
    let mgr_quit = manager.clone();
    app.run(move |cx: &mut App| {
        input::bind_keys(cx);

        cx.on_app_quit(move |_| {
            mgr_quit.stop_all();
            async {}
        })
        .detach();

        cx.on_window_closed(|cx, _| {
            // Keep running in background on macOS when closing the window (Cmd+W); quit on Windows/Linux.
            #[cfg(not(target_os = "macos"))]
            if cx.windows().is_empty() {
                cx.quit();
            }
            #[cfg(target_os = "macos")]
            let _ = cx;
        })
        .detach();

        open_main_window(rt_launch.clone(), dir_launch.clone(), mgr_launch.clone(), cx);
        cx.activate(true);
    });
}

/// Optional headless CLI mode (`cloudcove login|link|sync|watch`) for scripts & end-to-end verification.
fn run_cli(args: &[String], lang: Lang) -> Result<()> {
    let rt = Runtime::new()?;
    let config_dir = default_config_dir();

    match args[0].as_str() {
        "login" => {
            if args.len() < 4 {
                bail!(
                    "{}",
                    lang.t(
                        "Usage: cloudcove login <server_url> <username> <password>",
                        "用法: cloudcove login <server_url> <username> <password>",
                    )
                );
            }
            let (server_url, username, password) = (&args[1], &args[2], &args[3]);
            let device_id = new_device_id();
            let device_name = default_device_name();
            let auth = rt.block_on(ApiClient::login_with_lang(
                server_url,
                username,
                password,
                &device_id,
                &device_name,
                Some(lang.accept_language()),
            ))?;
            let mut cfg = AppConfig::load(&config_dir)?;
            cfg.account = Some(AccountConfig {
                server_url: server_url.trim_end_matches('/').to_string(),
                username: auth.user.username,
                display_name: auth.user.display_name,
                token: auth.token,
                device_id,
                device_name,
            });
            cfg.save(&config_dir)?;
            match lang {
                Lang::En => println!(
                    "Signed in: {} ({})",
                    cfg.account.as_ref().unwrap().username,
                    server_url
                ),
                Lang::Zh => println!(
                    "登录成功：{} ({})",
                    cfg.account.as_ref().unwrap().username,
                    server_url
                ),
            }
            Ok(())
        }
        "link" => {
            if args.len() < 3 {
                bail!(
                    "{}",
                    lang.t(
                        "Usage: cloudcove link <library_name> <local_dir>",
                        "用法: cloudcove link <library_name> <local_dir>",
                    )
                );
            }
            let lib_name = &args[1];
            let local_dir = PathBuf::from(&args[2]);
            let mut cfg = AppConfig::load(&config_dir)?;
            let acct = cfg
                .account
                .as_ref()
                .context(lang.t("Please sign in first", "请先登录"))?;
            let api = ApiClient::new(&acct.server_url, Some(acct.token.clone()))?
                .with_language(lang.accept_language());
            let libs = rt.block_on(api.list_libraries())?;
            let lib = match libs
                .into_iter()
                .find(|l| l.name.eq_ignore_ascii_case(lib_name) || l.id == *lib_name)
            {
                Some(l) => l,
                None => rt.block_on(api.create_library(lib_name))?,
            };
            cfg.bindings.retain(|b| b.library_id != lib.id);
            cfg.bindings.push(SyncBinding {
                library_id: lib.id.clone(),
                library_name: lib.name.clone(),
                local_dir: local_dir.clone(),
                mode: SyncMode::Bidirectional,
                paused: false,
            });
            cfg.save(&config_dir)?;
            match lang {
                Lang::En => println!(
                    "Linked library \"{}\" ({}) -> {}",
                    lib.name,
                    lib.id,
                    local_dir.display()
                ),
                Lang::Zh => println!(
                    "已绑定资料库「{}」({}) -> {}",
                    lib.name,
                    lib.id,
                    local_dir.display()
                ),
            }
            Ok(())
        }
        "sync" => {
            let cfg = AppConfig::load(&config_dir)?;
            let acct = cfg
                .account
                .as_ref()
                .context(lang.t("Please sign in first", "请先登录"))?;
            let api = ApiClient::new(&acct.server_url, Some(acct.token.clone()))?
                .with_language(lang.accept_language());
            for b in &cfg.bindings {
                if b.paused {
                    continue;
                }
                let s = rt.block_on(sync_once(&api, &config_dir, b, &acct.device_id, &acct.device_name))?;
                match lang {
                    Lang::En => println!(
                        "[{}] uploaded={} downloaded={} local_deleted={} remote_deleted={} conflicts={}",
                        b.library_name,
                        s.uploaded,
                        s.downloaded,
                        s.deleted_local,
                        s.deleted_remote,
                        s.conflicts.len()
                    ),
                    Lang::Zh => println!(
                        "[{}] 上传={} 下载={} 本地删除={} 远端删除={} 冲突={}",
                        b.library_name,
                        s.uploaded,
                        s.downloaded,
                        s.deleted_local,
                        s.deleted_remote,
                        s.conflicts.len()
                    ),
                }
            }
            Ok(())
        }
        "watch" => {
            let cfg = AppConfig::load(&config_dir)?;
            let acct = cfg
                .account
                .as_ref()
                .context(lang.t("Please sign in first", "请先登录"))?;
            let api = ApiClient::new(&acct.server_url, Some(acct.token.clone()))?
                .with_language(lang.accept_language());
            let manager = SyncManager::new(rt.handle().clone());
            let mut rx = manager.subscribe();
            manager.reconcile(
                api,
                config_dir.clone(),
                acct.device_id.clone(),
                acct.device_name.clone(),
                &cfg.bindings,
                false,
            );
            match lang {
                Lang::En => println!(
                    "Watching {} synced folder(s), press Ctrl-C to exit...",
                    cfg.bindings.len()
                ),
                Lang::Zh => println!(
                    "正在监听 {} 个同步目录，按 Ctrl-C 退出...",
                    cfg.bindings.len()
                ),
            }
            rt.block_on(async move {
                loop {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => break,
                        ev = rx.recv() => {
                            if let Ok(ManagerEvent::Log { library_name, kind, .. }) = ev {
                                println!("[{library_name}] {}", lang.format_manager_log(&kind));
                            }
                        }
                    }
                }
            });
            manager.stop_all();
            Ok(())
        }
        "-h" | "--help" | "help" => {
            match lang {
                Lang::En => {
                    println!("CloudCove Desktop Sync Client");
                    println!("  No arguments: launch the GPUI desktop app");
                    println!("  cloudcove login <server_url> <username> <password>");
                    println!("  cloudcove link <library_name> <local_dir>");
                    println!("  cloudcove sync");
                    println!("  cloudcove watch");
                }
                Lang::Zh => {
                    println!("CloudCove 桌面同步客户端");
                    println!("  无参数运行：启动 GPUI 图形界面");
                    println!("  cloudcove login <server_url> <username> <password>");
                    println!("  cloudcove link <library_name> <local_dir>");
                    println!("  cloudcove sync");
                    println!("  cloudcove watch");
                }
            }
            Ok(())
        }
        other => match lang {
            Lang::En => bail!(
                "Unknown subcommand `{other}`. Use --help for usage or run without arguments to launch the GUI."
            ),
            Lang::Zh => bail!(
                "未知子命令 `{other}`，使用 --help 查看帮助或直接无参数启动图形界面"
            ),
        },
    }
}
