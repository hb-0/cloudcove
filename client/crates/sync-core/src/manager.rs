//! Multi-folder file-system watcher + WebSocket live push coordinator.
//! Shared by both the GPUI desktop UI and headless CLI mode.

use crate::api::ApiClient;
use crate::config::{SyncBinding, SyncState};
use crate::live::run_live_listener;
use crate::sync::{now_ms, sync_once};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, watch};

const DEBOUNCE_MS: u64 = 500;
const FALLBACK_POLL_SECS: u64 = 60;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingStatus {
    Idle,
    Syncing,
    Synced { last_sync_ms: u64 },
    Paused,
    Error(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncTriggerKind {
    Manual,
    RemotePush,
    LocalChange,
    Periodic,
}

#[derive(Clone, Debug)]
pub enum ManagerLogKind {
    WatcherStartFailed(String),
    WatcherCreateFailed(String),
    SyncCompleted {
        trigger: SyncTriggerKind,
        uploaded: usize,
        downloaded: usize,
        deleted_local: usize,
        deleted_remote: usize,
        conflicts: usize,
    },
    SyncFailed(String),
}

#[derive(Clone, Debug)]
pub enum ManagerEvent {
    StatusChanged {
        library_id: String,
        status: BindingStatus,
    },
    Log {
        time_ms: u64,
        library_name: String,
        kind: ManagerLogKind,
        is_error: bool,
    },
}

struct WorkerHandle {
    stop_tx: watch::Sender<bool>,
    trigger_tx: mpsc::UnboundedSender<Trigger>,
}

enum Trigger {
    LocalChange,
    Immediate,
}

#[derive(Clone)]
pub struct SyncManager {
    rt: Handle,
    workers: Arc<Mutex<HashMap<String, WorkerHandle>>>,
    events_tx: broadcast::Sender<ManagerEvent>,
}

impl SyncManager {
    pub fn new(rt: Handle) -> Self {
        let (events_tx, _) = broadcast::channel(256);
        Self {
            rt,
            workers: Arc::new(Mutex::new(HashMap::new())),
            events_tx,
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<ManagerEvent> {
        self.events_tx.subscribe()
    }

    pub fn stop_all(&self) {
        let mut map = self.workers.lock().unwrap();
        for (_, h) in map.drain() {
            let _ = h.stop_tx.send(true);
        }
    }

    /// Reconcile running folder watchers with the current bindings list.
    pub fn reconcile(
        &self,
        api: ApiClient,
        config_dir: PathBuf,
        device_id: String,
        device_name: String,
        bindings: &[SyncBinding],
        global_paused: bool,
    ) {
        self.stop_all();
        let mut map = self.workers.lock().unwrap();
        for b in bindings {
            if global_paused || b.paused {
                let _ = self.events_tx.send(ManagerEvent::StatusChanged {
                    library_id: b.library_id.clone(),
                    status: BindingStatus::Paused,
                });
                continue;
            }
            let (stop_tx, stop_rx) = watch::channel(false);
            let (trigger_tx, trigger_rx) = mpsc::unbounded_channel();
            let handle = WorkerHandle {
                stop_tx,
                trigger_tx: trigger_tx.clone(),
            };
            map.insert(b.library_id.clone(), handle);

            let binding = b.clone();
            let api_clone = api.clone();
            let cfg_dir = config_dir.clone();
            let dev_id = device_id.clone();
            let dev_name = device_name.clone();
            let events_tx = self.events_tx.clone();

            self.rt.spawn(async move {
                run_binding_worker(
                    api_clone,
                    cfg_dir,
                    binding,
                    dev_id,
                    dev_name,
                    trigger_tx,
                    trigger_rx,
                    stop_rx,
                    events_tx,
                )
                .await;
            });
        }
    }

    pub fn trigger_now(&self, library_id: &str) {
        let map = self.workers.lock().unwrap();
        if let Some(h) = map.get(library_id) {
            let _ = h.trigger_tx.send(Trigger::Immediate);
        }
    }

    pub fn trigger_all(&self) {
        let map = self.workers.lock().unwrap();
        for h in map.values() {
            let _ = h.trigger_tx.send(Trigger::Immediate);
        }
    }
}

fn is_relevant_fs_event(event: &Event) -> bool {
    if matches!(event.kind, EventKind::Access(_)) {
        return false;
    }
    if event.paths.is_empty() {
        return true;
    }
    event.paths.iter().any(|p| {
        let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
        !name.starts_with(".cloudcove-tmp-") && name != ".DS_Store" && name != "Thumbs.db"
    })
}

#[allow(clippy::too_many_arguments)]
async fn run_binding_worker(
    api: ApiClient,
    config_dir: PathBuf,
    binding: SyncBinding,
    device_id: String,
    device_name: String,
    trigger_tx: mpsc::UnboundedSender<Trigger>,
    mut trigger_rx: mpsc::UnboundedReceiver<Trigger>,
    mut stop_rx: watch::Receiver<bool>,
    events_tx: broadcast::Sender<ManagerEvent>,
) {
    let lib_id = binding.library_id.clone();
    let lib_name = binding.library_name.clone();

    if let Err(e) = std::fs::create_dir_all(&binding.local_dir) {
        let _ = events_tx.send(ManagerEvent::StatusChanged {
            library_id: lib_id.clone(),
            status: BindingStatus::Error(format!("create local directory: {e}")),
        });
        return;
    }

    // 1. Start OS-native recursive directory watcher (FSEvents on macOS, ReadDirectoryChangesW on Windows).
    let fs_tx = trigger_tx.clone();
    let watcher_res: notify::Result<RecommendedWatcher> = notify::recommended_watcher(move |res: notify::Result<Event>| {
        if let Ok(event) = res
            && is_relevant_fs_event(&event)
        {
            let _ = fs_tx.send(Trigger::LocalChange);
        }
    });
    let mut _watcher = match watcher_res {
        Ok(mut w) => {
            if let Err(e) = w.watch(&binding.local_dir, RecursiveMode::Recursive) {
                let _ = events_tx.send(ManagerEvent::Log {
                    time_ms: now_ms(),
                    library_name: lib_name.clone(),
                    kind: ManagerLogKind::WatcherStartFailed(e.to_string()),
                    is_error: true,
                });
                None
            } else {
                Some(w)
            }
        }
        Err(e) => {
            let _ = events_tx.send(ManagerEvent::Log {
                time_ms: now_ms(),
                library_name: lib_name.clone(),
                kind: ManagerLogKind::WatcherCreateFailed(e.to_string()),
                is_error: true,
            });
            None
        }
    };

    // 2. Start remote WebSocket live feed task.
    let (ws_wake_tx, mut ws_wake_rx) = mpsc::unbounded_channel();
    if let Some(tok) = api.token() {
        let base = api.base_url().to_string();
        let token = tok.to_string();
        let lid = lib_id.clone();
        let ws_stop = stop_rx.clone();
        tokio::spawn(async move {
            run_live_listener(base, token, lid, ws_wake_tx, ws_stop).await;
        });
    }

    // 3. Kick off an immediate initial sync on startup.
    let _ = trigger_tx.send(Trigger::Immediate);

    let mut poll_interval = tokio::time::interval(Duration::from_secs(FALLBACK_POLL_SECS));
    poll_interval.tick().await;

    let mut pending_local = false;
    let debounce_sleep = tokio::time::sleep(Duration::from_secs(3600));
    tokio::pin!(debounce_sleep);

    let run_sync = |trigger: SyncTriggerKind| {
        let api = api.clone();
        let config_dir = config_dir.clone();
        let binding = binding.clone();
        let device_id = device_id.clone();
        let device_name = device_name.clone();
        let events_tx = events_tx.clone();
        let lib_id = lib_id.clone();
        let lib_name = lib_name.clone();
        async move {
            let _ = events_tx.send(ManagerEvent::StatusChanged {
                library_id: lib_id.clone(),
                status: BindingStatus::Syncing,
            });
            match sync_once(&api, &config_dir, &binding, &device_id, &device_name).await {
                Ok(summary) => {
                    let last_sync_ms = SyncState::load(&config_dir, &lib_id)
                        .map(|s| s.last_sync_ms)
                        .unwrap_or_else(|_| now_ms());
                    let _ = events_tx.send(ManagerEvent::StatusChanged {
                        library_id: lib_id.clone(),
                        status: BindingStatus::Synced { last_sync_ms },
                    });
                    if summary.has_changes() || trigger == SyncTriggerKind::Manual {
                        let _ = events_tx.send(ManagerEvent::Log {
                            time_ms: now_ms(),
                            library_name: lib_name,
                            kind: ManagerLogKind::SyncCompleted {
                                trigger,
                                uploaded: summary.uploaded,
                                downloaded: summary.downloaded,
                                deleted_local: summary.deleted_local,
                                deleted_remote: summary.deleted_remote,
                                conflicts: summary.conflicts.len(),
                            },
                            is_error: false,
                        });
                    }
                }
                Err(err) => {
                    let msg = format!("{err:#}");
                    let _ = events_tx.send(ManagerEvent::StatusChanged {
                        library_id: lib_id.clone(),
                        status: BindingStatus::Error(msg.clone()),
                    });
                    let _ = events_tx.send(ManagerEvent::Log {
                        time_ms: now_ms(),
                        library_name: lib_name,
                        kind: ManagerLogKind::SyncFailed(msg),
                        is_error: true,
                    });
                }
            }
        }
    };

    loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
            Some(trig) = trigger_rx.recv() => {
                match trig {
                    Trigger::LocalChange => {
                        pending_local = true;
                        debounce_sleep.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(DEBOUNCE_MS));
                    }
                    Trigger::Immediate => {
                        pending_local = false;
                        run_sync(SyncTriggerKind::Manual).await;
                        // Drain any echo events generated by our own downloads during sync.
                        while trigger_rx.try_recv().is_ok() {}
                    }
                }
            }
            Some(()) = ws_wake_rx.recv() => {
                pending_local = false;
                run_sync(SyncTriggerKind::RemotePush).await;
                while trigger_rx.try_recv().is_ok() {}
            }
            _ = &mut debounce_sleep, if pending_local => {
                pending_local = false;
                run_sync(SyncTriggerKind::LocalChange).await;
                while trigger_rx.try_recv().is_ok() {}
            }
            _ = poll_interval.tick() => {
                if !pending_local {
                    run_sync(SyncTriggerKind::Periodic).await;
                    while trigger_rx.try_recv().is_ok() {}
                }
            }
        }
    }
}
