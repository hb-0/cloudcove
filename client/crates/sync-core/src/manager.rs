//! Multi-folder file-system watcher + WebSocket live push coordinator.
//! Shared by both the GPUI desktop UI and headless CLI mode.

pub use crate::api::{ActiveTransfer, SyncFileAction, SyncFileLog, TransferDirection};
use crate::api::{ApiClient, TransferCounter};
use crate::config::{SyncBinding, SyncState};
use crate::ignore::IgnoreRules;
use crate::live::run_live_listener;
use crate::sync::{SyncSummary, now_ms, sync_once};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::{broadcast, mpsc, watch};

const DEBOUNCE_MS: u64 = 500;
const FALLBACK_POLL_CONNECTED_SECS: u64 = 60;
const FALLBACK_POLL_DISCONNECTED_SECS: u64 = 10;
const SPEED_SAMPLE_MS: u64 = 500;
const MAX_FOLLOWUP_PASSES: usize = 16;
pub const SPEED_PERCENTILES: [u8; 9] = [10, 20, 30, 40, 50, 60, 70, 80, 90];
// ponytail: cap retained active speed samples at 4,096 (~34 min at 500ms); halve-fold pairs when full.
const MAX_SPEED_SAMPLES: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncSpeedStats {
    pub duration_ms: u64,
    pub uploaded_bytes: u64,
    pub downloaded_bytes: u64,
    pub total_bytes: u64,
    pub sample_count: usize,
    pub avg_bps: u64,
    pub max_bps: u64,
    pub percentiles: Vec<(u8, u64)>,
}

impl SyncSpeedStats {
    pub fn percentile(&self, pct: u8) -> Option<u64> {
        self.percentiles
            .iter()
            .find(|(p, _)| *p == pct)
            .map(|(_, v)| *v)
    }
}

fn percentile_bps(sorted: &[u64], pct: u8) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    if sorted.len() == 1 {
        return sorted[0];
    }
    let rank = (pct as f64 / 100.0) * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    if lo == hi {
        sorted[lo]
    } else {
        let frac = rank - lo as f64;
        let v = sorted[lo] as f64 + (sorted[hi] as f64 - sorted[lo] as f64) * frac;
        v.round() as u64
    }
}

#[derive(Debug)]
struct SpeedStatsCollector {
    started_at: Instant,
    samples: Vec<u64>,
    max_bps: u64,
}

impl SpeedStatsCollector {
    fn new() -> Self {
        Self {
            started_at: Instant::now(),
            samples: Vec::new(),
            max_bps: 0,
        }
    }

    fn record(&mut self, bps: u64) {
        if bps == 0 {
            return;
        }
        if bps > self.max_bps {
            self.max_bps = bps;
        }
        if self.samples.len() >= MAX_SPEED_SAMPLES {
            let mut folded = Vec::with_capacity(self.samples.len() / 2 + 1);
            let mut iter = self.samples.drain(..);
            while let Some(a) = iter.next() {
                if let Some(b) = iter.next() {
                    folded.push((a.saturating_add(b)) / 2);
                } else {
                    folded.push(a);
                }
            }
            drop(iter);
            self.samples = folded;
        }
        self.samples.push(bps);
    }

    fn finish(&self, uploaded_bytes: u64, downloaded_bytes: u64) -> SyncSpeedStats {
        let duration_ms = self.started_at.elapsed().as_millis() as u64;
        let total_bytes = uploaded_bytes.saturating_add(downloaded_bytes);
        let avg_bps = if total_bytes == 0 {
            0
        } else {
            let secs = (duration_ms.max(1) as f64) / 1000.0;
            ((total_bytes as f64) / secs).round() as u64
        };
        let mut sorted = self.samples.clone();
        if sorted.is_empty() && total_bytes > 0 {
            sorted.push(avg_bps);
        }
        sorted.sort_unstable();
        let max_bps = self.max_bps.max(sorted.last().copied().unwrap_or(0));
        let percentiles = if sorted.is_empty() {
            Vec::new()
        } else {
            SPEED_PERCENTILES
                .into_iter()
                .map(|p| (p, percentile_bps(&sorted, p)))
                .collect()
        };
        SyncSpeedStats {
            duration_ms,
            uploaded_bytes,
            downloaded_bytes,
            total_bytes,
            sample_count: sorted.len(),
            avg_bps,
            max_bps,
            percentiles,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransferStats {
    pub upload_bps: u64,
    pub download_bps: u64,
    pub uploaded_bytes: u64,
    pub downloaded_bytes: u64,
    pub baseline_bytes: u64,
    pub total_bytes: u64,
}

impl TransferStats {
    pub fn transferred_bytes(&self) -> u64 {
        self.uploaded_bytes.saturating_add(self.downloaded_bytes)
    }

    pub fn progress_percent(&self) -> Option<u8> {
        let total = self.baseline_bytes.saturating_add(self.total_bytes);
        if total == 0 {
            return None;
        }
        let done = self.baseline_bytes.saturating_add(self.transferred_bytes());
        let pct = ((done as f64 / total as f64) * 100.0).round() as u64;
        Some(pct.min(100) as u8)
    }

    pub fn has_activity(&self) -> bool {
        self.upload_bps > 0
            || self.download_bps > 0
            || self.uploaded_bytes > 0
            || self.downloaded_bytes > 0
            || self.total_bytes > 0
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingStatus {
    Idle,
    Syncing {
        stats: TransferStats,
        active: Option<ActiveTransfer>,
    },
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
    FileActivity(SyncFileLog),
    SyncCompleted {
        trigger: SyncTriggerKind,
        uploaded: usize,
        downloaded: usize,
        deleted_local: usize,
        deleted_remote: usize,
        conflicts: usize,
        stats: SyncSpeedStats,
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
    LocalChange(Vec<PathBuf>),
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

fn smooth_bps(prev: u64, inst: u64) -> u64 {
    if inst == 0 {
        let decayed = prev / 2;
        if decayed < 1024 { 0 } else { decayed }
    } else if prev == 0 {
        inst
    } else {
        (prev.saturating_mul(3) + inst.saturating_mul(7)) / 10
    }
}

#[derive(Debug, Default)]
struct SpeedMeter {
    prev_up: u64,
    prev_down: u64,
    up_bps: u64,
    down_bps: u64,
    inst_total_bps: u64,
}

impl SpeedMeter {
    fn sample(
        &mut self,
        total_up: u64,
        total_down: u64,
        baseline_bytes: u64,
        total_bytes: u64,
        elapsed_secs: f64,
    ) -> TransferStats {
        let dt = elapsed_secs.max(0.05);
        let d_up = total_up.saturating_sub(self.prev_up);
        let d_down = total_down.saturating_sub(self.prev_down);
        self.prev_up = total_up;
        self.prev_down = total_down;

        let inst_up = (d_up as f64 / dt).round() as u64;
        let inst_down = (d_down as f64 / dt).round() as u64;
        self.inst_total_bps = inst_up.saturating_add(inst_down);
        self.up_bps = smooth_bps(self.up_bps, inst_up);
        self.down_bps = smooth_bps(self.down_bps, inst_down);

        TransferStats {
            upload_bps: self.up_bps,
            download_bps: self.down_bps,
            uploaded_bytes: total_up,
            downloaded_bytes: total_down,
            baseline_bytes,
            total_bytes,
        }
    }

    fn current(
        &self,
        total_up: u64,
        total_down: u64,
        baseline_bytes: u64,
        total_bytes: u64,
    ) -> TransferStats {
        TransferStats {
            upload_bps: self.up_bps,
            download_bps: self.down_bps,
            uploaded_bytes: total_up,
            downloaded_bytes: total_down,
            baseline_bytes,
            total_bytes,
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

fn to_rel_forward(root: &Path, canon_root: &Path, path: &Path) -> Option<String> {
    let rel = path
        .strip_prefix(canon_root)
        .or_else(|_| path.strip_prefix(root))
        .ok()
        .map(Path::to_path_buf)
        .or_else(|| {
            std::fs::canonicalize(path)
                .ok()
                .and_then(|cp| cp.strip_prefix(canon_root).ok().map(Path::to_path_buf))
        })?;
    let mut segs = Vec::new();
    for comp in rel.components() {
        let s = comp.as_os_str().to_str()?;
        if !s.is_empty() {
            segs.push(s);
        }
    }
    if segs.is_empty() {
        None
    } else {
        Some(segs.join("/"))
    }
}

fn is_ignored_path(ignore: &IgnoreRules, rel: &str, is_dir: bool) -> bool {
    // Check ancestor directories first (e.g. `node_modules/`).
    let mut acc = String::new();
    let parts: Vec<&str> = rel.split('/').collect();
    for (idx, part) in parts.iter().enumerate() {
        if idx > 0 {
            acc.push('/');
        }
        acc.push_str(part);
        let seg_is_dir = if idx + 1 < parts.len() { true } else { is_dir };
        if ignore.is_ignored(&acc, seg_is_dir) {
            return true;
        }
    }
    false
}

fn record_fs_paths(
    root: &Path,
    canon_root: &Path,
    ignore: &IgnoreRules,
    counter: &TransferCounter,
    paths: &[PathBuf],
) -> bool {
    let mut changed = false;
    let mut stack: Vec<PathBuf> = paths.to_vec();
    while let Some(path) = stack.pop() {
        let Some(rel) = to_rel_forward(root, canon_root, &path) else {
            continue;
        };
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    continue;
                }
                if meta.is_dir() {
                    if is_ignored_path(ignore, &rel, true) {
                        continue;
                    }
                    if let Ok(rd) = std::fs::read_dir(&path) {
                        for entry in rd.flatten() {
                            stack.push(entry.path());
                        }
                    }
                } else if meta.is_file() {
                    if is_ignored_path(ignore, &rel, false) {
                        continue;
                    }
                    if counter.record_local_file(rel, Some(meta.len())) {
                        changed = true;
                    }
                }
            }
            Err(_) => {
                if counter.record_local_file(rel, None) {
                    changed = true;
                }
            }
        }
    }
    changed
}

fn flush_file_logs(
    counter: &TransferCounter,
    events_tx: &broadcast::Sender<ManagerEvent>,
    lib_name: &str,
) {
    for entry in counter.drain_file_logs() {
        let _ = events_tx.send(ManagerEvent::Log {
            time_ms: entry.time_ms,
            library_name: lib_name.to_string(),
            kind: ManagerLogKind::FileActivity(entry),
            is_error: false,
        });
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_sync_session(
    api: &ApiClient,
    config_dir: &Path,
    binding: &SyncBinding,
    device_id: &str,
    device_name: &str,
    trigger: SyncTriggerKind,
    trigger_rx: &mut mpsc::UnboundedReceiver<Trigger>,
    ws_wake_rx: &mut mpsc::UnboundedReceiver<()>,
    stop_rx: &mut watch::Receiver<bool>,
    events_tx: &broadcast::Sender<ManagerEvent>,
) {
    let lib_id = binding.library_id.clone();
    let lib_name = binding.library_name.clone();
    let canon_root = std::fs::canonicalize(&binding.local_dir)
        .unwrap_or_else(|_| binding.local_dir.clone());

    let counter = Arc::new(TransferCounter::default());
    let metered_api = api.clone().with_transfer_counter(counter.clone());
    let mut meter = SpeedMeter::default();
    let mut stats_collector = SpeedStatsCollector::new();
    let mut last_tick = Instant::now();
    let mut last_stats = TransferStats::default();
    let mut last_active: Option<ActiveTransfer> = None;
    let _ = events_tx.send(ManagerEvent::StatusChanged {
        library_id: lib_id.clone(),
        status: BindingStatus::Syncing {
            stats: last_stats,
            active: None,
        },
    });

    let mut total_summary = SyncSummary::default();
    let mut pending_remote = false;

    for _pass in 0..MAX_FOLLOWUP_PASSES {
        let ignore = IgnoreRules::load(&binding.local_dir);
        let sync_fut = sync_once(&metered_api, config_dir, binding, device_id, device_name);
        tokio::pin!(sync_fut);

        let mut sample_interval = tokio::time::interval(Duration::from_millis(SPEED_SAMPLE_MS));
        sample_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        sample_interval.tick().await;

        let pass_res = loop {
            tokio::select! {
                _ = stop_rx.changed() => {
                    if *stop_rx.borrow() {
                        return;
                    }
                }
                res = &mut sync_fut => break res,
                _ = sample_interval.tick() => {
                    let now = Instant::now();
                    let elapsed = now.duration_since(last_tick).as_secs_f64();
                    last_tick = now;
                    flush_file_logs(&counter, events_tx, &lib_name);
                    let (up, down) = counter.snapshot();
                    let stats = meter.sample(
                        up,
                        down,
                        counter.baseline_bytes(),
                        counter.total_bytes(),
                        elapsed,
                    );
                    stats_collector.record(meter.inst_total_bps);
                    let active = counter.active_transfer();
                    if stats != last_stats || active != last_active {
                        last_stats = stats;
                        last_active = active.clone();
                        let _ = events_tx.send(ManagerEvent::StatusChanged {
                            library_id: lib_id.clone(),
                            status: BindingStatus::Syncing { stats, active },
                        });
                    }
                }
                Some(trig) = trigger_rx.recv() => {
                    match trig {
                        Trigger::LocalChange(paths) => {
                            if record_fs_paths(&binding.local_dir, &canon_root, &ignore, &counter, &paths) {
                                let (up, down) = counter.snapshot();
                                let stats = meter.current(
                                    up,
                                    down,
                                    counter.baseline_bytes(),
                                    counter.total_bytes(),
                                );
                                let active = counter.active_transfer();
                                if stats != last_stats || active != last_active {
                                    last_stats = stats;
                                    last_active = active.clone();
                                    let _ = events_tx.send(ManagerEvent::StatusChanged {
                                        library_id: lib_id.clone(),
                                        status: BindingStatus::Syncing { stats, active },
                                    });
                                }
                            }
                        }
                        Trigger::Immediate => {
                            pending_remote = true;
                        }
                    }
                }
                Some(()) = ws_wake_rx.recv() => {
                    pending_remote = true;
                }
            }
        };

        flush_file_logs(&counter, events_tx, &lib_name);
        match pass_res {
            Ok(summary) => {
                total_summary.uploaded += summary.uploaded;
                total_summary.downloaded += summary.downloaded;
                total_summary.deleted_local += summary.deleted_local;
                total_summary.deleted_remote += summary.deleted_remote;
                total_summary.conflicts.extend(summary.conflicts);
                total_summary.head = summary.head;

                // Inspect any queued FS events so newly added files are picked up,
                // while echo events from our own downloads are filtered by `download_targets`.
                while let Ok(trig) = trigger_rx.try_recv() {
                    match trig {
                        Trigger::LocalChange(paths) => {
                            record_fs_paths(
                                &binding.local_dir,
                                &canon_root,
                                &ignore,
                                &counter,
                                &paths,
                            );
                        }
                        Trigger::Immediate => {
                            pending_remote = true;
                        }
                    }
                }
                while ws_wake_rx.try_recv().is_ok() {
                    pending_remote = true;
                }

                if counter.has_pending_extra() || pending_remote {
                    pending_remote = false;
                    counter.advance_pass();
                    counter.clear_active_transfer();
                    let (up, down) = counter.snapshot();
                    let stats = meter.current(
                        up,
                        down,
                        counter.baseline_bytes(),
                        counter.total_bytes(),
                    );
                    if stats != last_stats || last_active.is_some() {
                        last_stats = stats;
                        last_active = None;
                        let _ = events_tx.send(ManagerEvent::StatusChanged {
                            library_id: lib_id.clone(),
                            status: BindingStatus::Syncing {
                                stats,
                                active: None,
                            },
                        });
                    }
                    continue;
                }

                counter.clear_active_transfer();
                let last_sync_ms = SyncState::load(config_dir, &lib_id)
                    .map(|s| s.last_sync_ms)
                    .unwrap_or_else(|_| now_ms());
                let _ = events_tx.send(ManagerEvent::StatusChanged {
                    library_id: lib_id.clone(),
                    status: BindingStatus::Synced { last_sync_ms },
                });
                if total_summary.has_changes() || trigger == SyncTriggerKind::Manual {
                    let now = Instant::now();
                    let elapsed = now.duration_since(last_tick).as_secs_f64();
                    let (up, down) = counter.snapshot();
                    let _ = meter.sample(
                        up,
                        down,
                        counter.baseline_bytes(),
                        counter.total_bytes(),
                        elapsed,
                    );
                    stats_collector.record(meter.inst_total_bps);
                    let speed_stats = stats_collector.finish(up, down);
                    let _ = events_tx.send(ManagerEvent::Log {
                        time_ms: now_ms(),
                        library_name: lib_name,
                        kind: ManagerLogKind::SyncCompleted {
                            trigger,
                            uploaded: total_summary.uploaded,
                            downloaded: total_summary.downloaded,
                            deleted_local: total_summary.deleted_local,
                            deleted_remote: total_summary.deleted_remote,
                            conflicts: total_summary.conflicts.len(),
                            stats: speed_stats,
                        },
                        is_error: false,
                    });
                }
                return;
            }
            Err(err) => {
                counter.clear_active_transfer();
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
                return;
            }
        }
    }

    // Fallback completion after MAX_FOLLOWUP_PASSES continuous passes.
    let last_sync_ms = SyncState::load(config_dir, &lib_id)
        .map(|s| s.last_sync_ms)
        .unwrap_or_else(|_| now_ms());
    let _ = events_tx.send(ManagerEvent::StatusChanged {
        library_id: lib_id,
        status: BindingStatus::Synced { last_sync_ms },
    });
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
    let watcher_res: notify::Result<RecommendedWatcher> =
        notify::recommended_watcher(move |res: notify::Result<Event>| {
            if let Ok(event) = res
                && is_relevant_fs_event(&event)
            {
                let _ = fs_tx.send(Trigger::LocalChange(event.paths));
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
    let ws_connected = Arc::new(AtomicBool::new(false));
    if let Some(tok) = api.token() {
        let base = api.base_url().to_string();
        let token = tok.to_string();
        let lid = lib_id.clone();
        let ws_stop = stop_rx.clone();
        let ws_conn = ws_connected.clone();
        tokio::spawn(async move {
            run_live_listener(base, token, lid, ws_wake_tx, ws_conn, ws_stop).await;
        });
    }

    // 3. Kick off an immediate initial sync on startup.
    let _ = trigger_tx.send(Trigger::Immediate);

    let mut poll_interval = tokio::time::interval(Duration::from_secs(FALLBACK_POLL_DISCONNECTED_SECS));
    poll_interval.tick().await;
    let mut last_sync_at = Instant::now();

    let mut pending_local = false;
    let debounce_sleep = tokio::time::sleep(Duration::from_secs(3600));
    tokio::pin!(debounce_sleep);

    loop {
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
            Some(trig) = trigger_rx.recv() => {
                match trig {
                    Trigger::LocalChange(_) => {
                        pending_local = true;
                        debounce_sleep.as_mut().reset(tokio::time::Instant::now() + Duration::from_millis(DEBOUNCE_MS));
                    }
                    Trigger::Immediate => {
                        pending_local = false;
                        run_sync_session(
                            &api,
                            &config_dir,
                            &binding,
                            &device_id,
                            &device_name,
                            SyncTriggerKind::Manual,
                            &mut trigger_rx,
                            &mut ws_wake_rx,
                            &mut stop_rx,
                            &events_tx,
                        )
                        .await;
                        last_sync_at = Instant::now();
                    }
                }
            }
            Some(()) = ws_wake_rx.recv() => {
                pending_local = false;
                run_sync_session(
                    &api,
                    &config_dir,
                    &binding,
                    &device_id,
                    &device_name,
                    SyncTriggerKind::RemotePush,
                    &mut trigger_rx,
                    &mut ws_wake_rx,
                    &mut stop_rx,
                    &events_tx,
                )
                .await;
                last_sync_at = Instant::now();
            }
            _ = &mut debounce_sleep, if pending_local => {
                pending_local = false;
                run_sync_session(
                    &api,
                    &config_dir,
                    &binding,
                    &device_id,
                    &device_name,
                    SyncTriggerKind::LocalChange,
                    &mut trigger_rx,
                    &mut ws_wake_rx,
                    &mut stop_rx,
                    &events_tx,
                )
                .await;
                last_sync_at = Instant::now();
            }
            _ = poll_interval.tick() => {
                let required = if ws_connected.load(Ordering::Relaxed) {
                    Duration::from_secs(FALLBACK_POLL_CONNECTED_SECS)
                } else {
                    Duration::from_secs(FALLBACK_POLL_DISCONNECTED_SECS)
                };
                if !pending_local && last_sync_at.elapsed() >= required {
                    run_sync_session(
                        &api,
                        &config_dir,
                        &binding,
                        &device_id,
                        &device_name,
                        SyncTriggerKind::Periodic,
                        &mut trigger_rx,
                        &mut ws_wake_rx,
                        &mut stop_rx,
                        &events_tx,
                    )
                    .await;
                    last_sync_at = Instant::now();
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn speed_meter_tracks_upload_download_progress_and_decays_to_zero() {
        let mut meter = SpeedMeter::default();
        let total = 4 * 1024 * 1024;

        // First 0.5s: 512 KiB uploaded, 1 MiB downloaded -> 1 MiB/s up, 2 MiB/s down, 38% (1.5 / 4)
        let s1 = meter.sample(512 * 1024, 1024 * 1024, 0, total, 0.5);
        assert_eq!(s1.upload_bps, 1024 * 1024);
        assert_eq!(s1.download_bps, 2 * 1024 * 1024);
        assert_eq!(s1.uploaded_bytes, 512 * 1024);
        assert_eq!(s1.downloaded_bytes, 1024 * 1024);
        assert_eq!(s1.progress_percent(), Some(38));
        assert!(s1.has_activity());

        // Next 0.5s: 1 MiB uploaded + 1 MiB downloaded = 2 MiB / 4 MiB = 50%
        let s2 = meter.sample(1024 * 1024, 1024 * 1024, 0, total, 0.5);
        assert_eq!(s2.upload_bps, 1024 * 1024);
        assert_eq!(s2.download_bps, 1024 * 1024);
        assert_eq!(s2.progress_percent(), Some(50));

        // Idle ticks decay speed to zero cleanly while keeping progress intact
        let mut last = s2;
        for _ in 0..16 {
            last = meter.sample(1024 * 1024, 1024 * 1024, 0, total, 0.5);
        }
        assert_eq!(last.upload_bps, 0);
        assert_eq!(last.download_bps, 0);
        assert_eq!(last.progress_percent(), Some(50));
    }

    #[test]
    fn adding_new_file_mid_sync_updates_total_and_recalculates_percentage() {
        let counter = TransferCounter::default();
        let mut known = HashMap::new();
        known.insert("a.bin".to_string(), 100);
        let mut dl_targets = HashSet::new();
        dl_targets.insert("remote.bin".to_string());

        // Pass 1 starts with 100 B to upload
        counter.set_pass_plan(100, 0, dl_targets, known);
        counter.add_uploaded(50);

        let mut meter = SpeedMeter::default();
        let s1 = meter.sample(50, 0, counter.baseline_bytes(), counter.total_bytes(), 1.0);
        assert_eq!(s1.total_bytes, 100);
        assert_eq!(s1.progress_percent(), Some(50));

        // Self-downloaded file event is ignored
        assert!(!counter.record_local_file("remote.bin".to_string(), Some(200)));
        assert_eq!(counter.total_bytes(), 100);

        // User drops a new 100 B file `b.bin` mid-sync -> total becomes 200 B, progress drops to 25%
        assert!(counter.record_local_file("b.bin".to_string(), Some(100)));
        assert!(counter.has_pending_extra());
        let s2 = meter.current(50, 0, counter.baseline_bytes(), counter.total_bytes());
        assert_eq!(s2.total_bytes, 200);
        assert_eq!(s2.progress_percent(), Some(25));

        // Pass 1 finishes uploading `a.bin` (100/200 = 50%), then seamlessly advances to Pass 2
        counter.add_uploaded(50);
        counter.advance_pass();
        assert_eq!(counter.total_bytes(), 200);
        let s3 = meter.current(100, 0, counter.baseline_bytes(), counter.total_bytes());
        assert_eq!(s3.progress_percent(), Some(50));

        // Pass 2 scans both `a.bin` and `b.bin`, plans 100 B upload for `b.bin`
        let mut known2 = HashMap::new();
        known2.insert("a.bin".to_string(), 100);
        known2.insert("b.bin".to_string(), 100);
        counter.set_pass_plan(100, 0, HashSet::new(), known2);
        assert_eq!(counter.total_bytes(), 200);

        // Pass 2 uploads 50 B -> 150/200 = 75%, then remaining 50 B -> 200/200 = 100%
        counter.add_uploaded(50);
        assert_eq!(
            meter
                .current(150, 0, counter.baseline_bytes(), counter.total_bytes())
                .progress_percent(),
            Some(75)
        );
        counter.add_uploaded(50);
        assert_eq!(
            meter
                .current(200, 0, counter.baseline_bytes(), counter.total_bytes())
                .progress_percent(),
            Some(100)
        );
    }

    #[test]
    fn resumed_initial_download_counts_baseline_without_spiking_speed() {
        let counter = TransferCounter::default();
        // 2,370 MB already on disk, 340 MB still to download (total 2,710 MB).
        let baseline = 2_370_000_000u64;
        let remaining = 340_000_000u64;
        counter.set_pass_plan(0, remaining, HashSet::new(), HashMap::new());
        counter.set_pass_baseline(baseline);

        // Only 10 MB downloaded so far in this resumed session over 1 second.
        let ten_mb = 10_000_000u64;
        counter.add_downloaded(ten_mb);

        let mut meter = SpeedMeter::default();
        let s = meter.sample(0, ten_mb, counter.baseline_bytes(), counter.total_bytes(), 1.0);
        // Progress reflects overall completion (~88%), not 10 / 340 (~3%).
        assert_eq!(s.progress_percent(), Some(88));
        // Speed reflects only actual network bytes (10 MB/s), not the 2.37 GB baseline.
        assert_eq!(s.download_bps, ten_mb);
    }

    #[test]
    fn active_transfer_and_file_logs_dedup_and_truncate() {
        let counter = TransferCounter::default();
        counter.set_active_transfer(
            TransferDirection::Download,
            &["a.txt", "b.txt", "a.txt", "c.txt", "d.txt"],
        );
        let active = counter.active_transfer().unwrap();
        assert_eq!(active.direction, TransferDirection::Download);
        assert_eq!(active.files, vec!["a.txt", "b.txt", "c.txt"]);
        assert_eq!(active.total_files, 4);

        counter.clear_active_transfer();
        assert!(counter.active_transfer().is_none());

        counter.push_file_log(SyncFileAction::Uploaded, &["x.bin", "y.bin", "x.bin"]);
        let logs = counter.drain_file_logs();
        assert_eq!(logs.len(), 2);
        assert_eq!(logs[0].action, SyncFileAction::Downloading);
        assert_eq!(logs[0].files, vec!["a.txt", "b.txt", "c.txt"]);
        assert_eq!(logs[0].total_files, 4);
        assert_eq!(logs[1].action, SyncFileAction::Uploaded);
        assert_eq!(logs[1].files, vec!["x.bin", "y.bin"]);
        assert_eq!(logs[1].total_files, 2);
        assert!(counter.drain_file_logs().is_empty());
    }

    #[test]
    fn speed_stats_collector_computes_percentiles_and_handles_empty_or_short_runs() {
        let empty = SpeedStatsCollector::new().finish(0, 0);
        assert_eq!(empty.total_bytes, 0);
        assert_eq!(empty.avg_bps, 0);
        assert_eq!(empty.max_bps, 0);
        assert!(empty.percentiles.is_empty());

        let short = SpeedStatsCollector::new().finish(1024, 1024);
        assert_eq!(short.total_bytes, 2048);
        assert_eq!(short.sample_count, 1);
        assert_eq!(short.percentile(10), Some(short.avg_bps));
        assert_eq!(short.percentile(50), Some(short.avg_bps));
        assert_eq!(short.percentile(90), Some(short.avg_bps));

        let mut c = SpeedStatsCollector::new();
        // Zero-traffic idle ticks are ignored so they do not pull P50 down to 0.
        c.record(0);
        for v in 1u64..=100 {
            c.record(v * 100);
        }
        c.record(0);
        let stats = c.finish(5000, 5000);
        assert_eq!(stats.sample_count, 100);
        assert_eq!(stats.max_bps, 10_000);
        assert_eq!(stats.percentile(10), Some(1090));
        assert_eq!(stats.percentile(20), Some(2080));
        assert_eq!(stats.percentile(30), Some(3070));
        assert_eq!(stats.percentile(40), Some(4060));
        assert_eq!(stats.percentile(50), Some(5050));
        assert_eq!(stats.percentile(60), Some(6040));
        assert_eq!(stats.percentile(70), Some(7030));
        assert_eq!(stats.percentile(80), Some(8020));
        assert_eq!(stats.percentile(90), Some(9010));
        assert_eq!(stats.percentile(95), None);
    }
}
