//! Three-way bidirectional sync engine (Base / Local / Remote).
//!
//! Safety guarantees:
//! - Never silently overwrites concurrent changes: conflicts keep the remote file
//!   at the original path and save local changes as `<stem>.conflict-<device>-<ts>.<ext>`.
//! - Atomic local file writes via same-directory temp file + rename.
//! - Content-addressed deduplication via `/v1/objects/missing` before uploading.
//! - Automatic merge & retry when another device advances the remote head (`409 head_moved`).

use crate::api::{ApiClient, Head, MoveOutcome, SyncFileAction, TransferDirection};
use crate::config::{FileEntry, SyncBinding, SyncMode, SyncState, write_atomic};
use crate::objects::{
    BlobHasher, CHUNK_SIZE, CHUNK_THRESHOLD, Commit, Item, ItemKind, Kind, OBJECT_VERSION,
    decode_chunks, decode_commit, decode_tree, empty_tree_bytes, empty_tree_sha, encode_chunks,
    encode_commit, encode_tree, object_sha,
};
use crate::scanner::{LocalScan, mtime_ms, scan_local, scan_local_with_limits};
use anyhow::{Context, Result, anyhow, bail};
use chrono::Local;
use futures_util::stream::{FuturesUnordered, StreamExt};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const TRANSFER_CONCURRENCY: usize = 4;
const PREFETCH_MAX_ITEMS: usize = 16;
const PREFETCH_MAX_BYTES: u64 = 4 * 1024 * 1024;
const PREFETCH_MAX_FILE_BYTES: u64 = 512 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapFile {
    pub sha: String,
    pub size: u64,
    pub mtime_ms: u64,
    pub chunks: Option<String>,
}

impl From<&FileEntry> for SnapFile {
    fn from(e: &FileEntry) -> Self {
        Self {
            sha: e.sha.clone(),
            size: e.size,
            mtime_ms: e.mtime_ms,
            chunks: e.chunks.clone(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub files: BTreeMap<String, SnapFile>,
    pub dirs: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictAction {
    pub orig_path: String,
    pub copy_path: String,
    pub remote_file: SnapFile,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MergePlan {
    pub downloads: Vec<(String, SnapFile)>,
    pub local_deletes: Vec<String>,
    pub local_mkdirs: Vec<String>,
    pub local_rmdirs: Vec<String>,
    pub conflicts: Vec<ConflictAction>,
    pub final_files: BTreeMap<String, SnapFile>,
    pub final_dirs: BTreeSet<String>,
    pub uploaded_count: usize,
    pub deleted_remote_count: usize,
    pub need_push: bool,
}

#[derive(Clone, Debug, Default)]
pub struct SyncSummary {
    pub uploaded: usize,
    pub downloaded: usize,
    pub deleted_local: usize,
    pub deleted_remote: usize,
    pub conflicts: Vec<String>,
    pub head: Option<Head>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyReport {
    pub matched: usize,
    pub mismatched: Vec<String>,
    pub missing_local: Vec<String>,
    pub missing_remote: Vec<String>,
}

impl VerifyReport {
    pub fn is_clean(&self) -> bool {
        self.mismatched.is_empty()
            && self.missing_local.is_empty()
            && self.missing_remote.is_empty()
    }
}

pub fn diff_snapshots(local: &Snapshot, remote: &Snapshot) -> VerifyReport {
    let mut report = VerifyReport::default();
    let mut all_paths: BTreeSet<&str> = BTreeSet::new();
    for k in local.files.keys() {
        all_paths.insert(k.as_str());
    }
    for k in remote.files.keys() {
        all_paths.insert(k.as_str());
    }
    for path in all_paths {
        match (local.files.get(path), remote.files.get(path)) {
            (Some(l), Some(r)) => {
                if l.sha == r.sha && l.size == r.size {
                    report.matched += 1;
                } else {
                    report.mismatched.push(path.to_string());
                }
            }
            (None, Some(_)) => report.missing_local.push(path.to_string()),
            (Some(_), None) => report.missing_remote.push(path.to_string()),
            (None, None) => {}
        }
    }
    report
}

/// Full-library read-only integrity check: re-hashes every local file (bypassing mtime cache)
/// and compares size + SHA-256 against the authoritative remote tree snapshot.
pub async fn verify_library(api: &ApiClient, binding: &SyncBinding) -> Result<VerifyReport> {
    let remote_head = api.get_head(&binding.library_id).await?;
    let mut obj_cache: HashMap<String, (Kind, Vec<u8>)> = HashMap::new();
    let remote_snap = load_remote_snapshot(
        api,
        &binding.library_id,
        remote_head.commit.as_deref(),
        &SyncState::default(),
        &mut obj_cache,
    )
    .await?;

    let local_dir = binding.local_dir.clone();
    let local_scan = tokio::task::spawn_blocking(move || {
        scan_local_with_limits(&local_dir, &BTreeMap::new(), CHUNK_THRESHOLD, CHUNK_SIZE)
    })
    .await
    .context("verify scan task panicked")??;

    let local_snap = Snapshot {
        files: local_scan
            .files
            .into_iter()
            .map(|(k, v)| (k, SnapFile::from(&v.entry)))
            .collect(),
        dirs: local_scan.dirs,
    };
    Ok(diff_snapshots(&local_snap, &remote_snap))
}

/// Re-download specific paths from the authoritative remote snapshot with SHA-256 + size
/// verification, atomically replacing local copies and refreshing their baseline entries.
pub async fn redownload_files(
    api: &ApiClient,
    config_dir: &Path,
    binding: &SyncBinding,
    paths: &[String],
) -> Result<usize> {
    if paths.is_empty() {
        return Ok(0);
    }
    let remote_head = api.get_head(&binding.library_id).await?;
    let mut obj_cache: HashMap<String, (Kind, Vec<u8>)> = HashMap::new();
    let remote_snap = load_remote_snapshot(
        api,
        &binding.library_id,
        remote_head.commit.as_deref(),
        &SyncState::default(),
        &mut obj_cache,
    )
    .await?;

    let mut targets: Vec<(String, SnapFile)> = Vec::new();
    for rel in paths {
        if let Some(rf) = remote_snap.files.get(rel) {
            targets.push((rel.clone(), rf.clone()));
        }
    }
    if targets.is_empty() {
        return Ok(0);
    }

    let refs: Vec<&(String, SnapFile)> = targets.iter().collect();
    let count = download_large_concurrently(api, &binding.local_dir, &refs, &obj_cache).await?;

    if let Ok(mut state) = SyncState::load(config_dir, &binding.library_id) {
        for (rel, rf) in &targets {
            let abs = rel_to_abs(&binding.local_dir, rel);
            let disk_mtime = std::fs::metadata(&abs)
                .map(|m| mtime_ms(&m))
                .unwrap_or(rf.mtime_ms);
            state.files.insert(
                rel.clone(),
                FileEntry {
                    sha: rf.sha.clone(),
                    size: rf.size,
                    mtime_ms: disk_mtime,
                    chunks: rf.chunks.clone(),
                },
            );
        }
        let _ = state.save(config_dir, &binding.library_id);
    }
    Ok(count)
}

impl SyncSummary {
    pub fn has_changes(&self) -> bool {
        self.uploaded > 0
            || self.downloaded > 0
            || self.deleted_local > 0
            || self.deleted_remote > 0
            || !self.conflicts.is_empty()
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn sanitize_device_tag(device_name: &str) -> String {
    let cleaned: String = device_name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('-');
    if trimmed.is_empty() {
        "device".to_string()
    } else {
        trimmed.chars().take(24).collect()
    }
}

pub fn make_conflict_path(orig_path: &str, device_name: &str, stamp: &str) -> String {
    let tag = sanitize_device_tag(device_name);
    let (parent, name) = match orig_path.rsplit_once('/') {
        Some((p, n)) => (Some(p), n),
        None => (None, orig_path),
    };
    let conflict_name = match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}.conflict-{tag}-{stamp}.{ext}"),
        _ => format!("{name}.conflict-{tag}-{stamp}"),
    };
    match parent {
        Some(p) => format!("{p}/{conflict_name}"),
        None => conflict_name,
    }
}

fn same_content(a: Option<&SnapFile>, b: Option<&SnapFile>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => x.sha == y.sha && x.size == y.size,
        (None, None) => true,
        _ => false,
    }
}

/// Pure three-way merge planner (unit-tested across all conflict & delete branches).
pub fn plan_three_way(
    base: &Snapshot,
    local: &Snapshot,
    remote: &Snapshot,
    mode: SyncMode,
    device_name: &str,
    conflict_stamp: &str,
) -> MergePlan {
    let mut plan = MergePlan::default();
    let mut all_paths: BTreeSet<&str> = BTreeSet::new();
    for k in base.files.keys() {
        all_paths.insert(k.as_str());
    }
    for k in local.files.keys() {
        all_paths.insert(k.as_str());
    }
    for k in remote.files.keys() {
        all_paths.insert(k.as_str());
    }

    for path in all_paths {
        let b = base.files.get(path);
        let l = local.files.get(path);
        let r = remote.files.get(path);

        if same_content(l, r) {
            if let Some(f) = l.or(r) {
                // Prefer remote chunks info if identical content already stored there.
                let mut merged = f.clone();
                if let Some(rf) = r
                    && merged.chunks.is_none()
                {
                    merged.chunks = rf.chunks.clone();
                }
                plan.final_files.insert(path.to_string(), merged);
            }
            continue;
        }

        if mode == SyncMode::UploadOnly {
            match (l, r) {
                (Some(lf), _) => {
                    plan.final_files.insert(path.to_string(), lf.clone());
                    plan.uploaded_count += 1;
                }
                (None, Some(_)) if b.is_some() => {
                    plan.deleted_remote_count += 1;
                }
                (None, Some(rf)) => {
                    plan.final_files.insert(path.to_string(), rf.clone());
                }
                (None, None) => {}
            }
            continue;
        }

        let local_changed = !same_content(l, b);
        let remote_changed = !same_content(r, b);

        match (local_changed, remote_changed) {
            (false, true) => {
                // Remote changed, local untouched -> apply remote to local.
                match r {
                    Some(rf) => {
                        plan.downloads.push((path.to_string(), rf.clone()));
                        plan.final_files.insert(path.to_string(), rf.clone());
                    }
                    None => {
                        plan.local_deletes.push(path.to_string());
                    }
                }
            }
            (true, false) => {
                // Local changed, remote untouched -> push local to remote.
                match l {
                    Some(lf) => {
                        plan.final_files.insert(path.to_string(), lf.clone());
                        plan.uploaded_count += 1;
                    }
                    None => {
                        plan.deleted_remote_count += 1;
                    }
                }
            }
            (true, true) => {
                // Both sides diverged!
                match (l, r) {
                    (Some(lf), Some(rf)) => {
                        // Modify/modify conflict: keep remote at original path, preserve local as conflict copy.
                        let mut copy_path = make_conflict_path(path, device_name, conflict_stamp);
                        while plan.final_files.contains_key(&copy_path)
                            || local.files.contains_key(&copy_path)
                            || remote.files.contains_key(&copy_path)
                        {
                            copy_path = make_conflict_path(&copy_path, device_name, conflict_stamp);
                        }
                        plan.conflicts.push(ConflictAction {
                            orig_path: path.to_string(),
                            copy_path: copy_path.clone(),
                            remote_file: rf.clone(),
                        });
                        plan.final_files.insert(path.to_string(), rf.clone());
                        plan.final_files.insert(copy_path, lf.clone());
                        plan.uploaded_count += 1;
                    }
                    (Some(lf), None) => {
                        // Local modified, remote deleted -> keep local modification (no data loss).
                        plan.final_files.insert(path.to_string(), lf.clone());
                        plan.uploaded_count += 1;
                    }
                    (None, Some(rf)) => {
                        // Local deleted, remote modified -> keep remote modification (no data loss).
                        plan.downloads.push((path.to_string(), rf.clone()));
                        plan.final_files.insert(path.to_string(), rf.clone());
                    }
                    (None, None) => {}
                }
            }
            (false, false) => {
                if let Some(f) = r.or(l) {
                    plan.final_files.insert(path.to_string(), f.clone());
                }
            }
        }
    }

    // Merge directories (preserves empty directories while respecting deletions).
    let mut all_dirs: BTreeSet<&str> = BTreeSet::new();
    for d in &base.dirs {
        all_dirs.insert(d.as_str());
    }
    for d in &local.dirs {
        all_dirs.insert(d.as_str());
    }
    for d in &remote.dirs {
        all_dirs.insert(d.as_str());
    }
    // Any ancestor directory of a surviving file must exist.
    let mut needed_parents: BTreeSet<String> = BTreeSet::new();
    for path in plan.final_files.keys() {
        let mut cur = path.as_str();
        while let Some((parent, _)) = cur.rsplit_once('/') {
            needed_parents.insert(parent.to_string());
            cur = parent;
        }
    }

    for d in all_dirs {
        if needed_parents.contains(d) {
            plan.final_dirs.insert(d.to_string());
            if !local.dirs.contains(d) && mode != SyncMode::UploadOnly {
                plan.local_mkdirs.push(d.to_string());
            }
            continue;
        }
        let in_b = base.dirs.contains(d);
        let in_l = local.dirs.contains(d);
        let in_r = remote.dirs.contains(d);
        if mode == SyncMode::UploadOnly {
            if in_l {
                plan.final_dirs.insert(d.to_string());
            }
            continue;
        }
        match (in_b, in_l, in_r) {
            (_, true, true) => {
                plan.final_dirs.insert(d.to_string());
            }
            (false, true, false) => {
                plan.final_dirs.insert(d.to_string());
            }
            (false, false, true) => {
                plan.final_dirs.insert(d.to_string());
                plan.local_mkdirs.push(d.to_string());
            }
            (true, true, false) => {
                plan.local_rmdirs.push(d.to_string());
            }
            (true, false, true) => {
                // Local deleted empty dir -> remove remotely
            }
            _ => {}
        }
    }
    for p in needed_parents {
        plan.final_dirs.insert(p);
    }
    // Remove deepest dirs first so parents become empty cleanly.
    plan.local_rmdirs
        .sort_by(|a, b| b.matches('/').count().cmp(&a.matches('/').count()).then_with(|| b.cmp(a)));

    // Check if final snapshot differs from remote snapshot (need a new commit).
    plan.need_push = !snapshots_equal(&plan.final_files, &plan.final_dirs, &remote.files, &remote.dirs);
    plan
}

fn snapshots_equal(
    f1: &BTreeMap<String, SnapFile>,
    d1: &BTreeSet<String>,
    f2: &BTreeMap<String, SnapFile>,
    d2: &BTreeSet<String>,
) -> bool {
    if f1.len() != f2.len() || d1 != d2 {
        return false;
    }
    f1.iter()
        .all(|(k, v)| f2.get(k).is_some_and(|w| w.sha == v.sha && w.size == v.size))
}

/// Convert a flat `(files, dirs)` snapshot into canonical nested CAS `tree` objects.
fn build_trees(
    files: &BTreeMap<String, SnapFile>,
    dirs: &BTreeSet<String>,
) -> (String, HashMap<String, Vec<u8>>) {
    let mut tree_objs: HashMap<String, Vec<u8>> = HashMap::new();
    let mut child_dirs: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut dir_files: BTreeMap<String, Vec<Item>> = BTreeMap::new();

    for d in dirs {
        let mut cur = d.as_str();
        loop {
            let (parent, name) = match cur.rsplit_once('/') {
                Some((p, n)) => (p.to_string(), n.to_string()),
                None => (String::new(), cur.to_string()),
            };
            child_dirs.entry(parent.clone()).or_default().insert(name);
            if parent.is_empty() {
                break;
            }
            cur = d.rsplit_once('/').map(|(p, _)| p).unwrap_or("");
            if cur.is_empty() {
                break;
            }
            // Walk remaining ancestors cleanly
            let mut anc = parent;
            while let Some((gp, gn)) = anc.rsplit_once('/') {
                child_dirs.entry(gp.to_string()).or_default().insert(gn.to_string());
                anc = gp.to_string();
            }
            if !anc.is_empty() {
                child_dirs.entry(String::new()).or_default().insert(anc);
            }
            break;
        }
    }

    for (path, f) in files {
        let (parent, name) = match path.rsplit_once('/') {
            Some((p, n)) => (p.to_string(), n.to_string()),
            None => (String::new(), path.clone()),
        };
        if !parent.is_empty() {
            let mut anc = parent.as_str();
            loop {
                let (gp, gn) = match anc.rsplit_once('/') {
                    Some((p, n)) => (p.to_string(), n.to_string()),
                    None => (String::new(), anc.to_string()),
                };
                child_dirs.entry(gp.clone()).or_default().insert(gn);
                if gp.is_empty() {
                    break;
                }
                anc = match anc.rsplit_once('/') {
                    Some((p, _)) => p,
                    None => break,
                };
            }
        }
        dir_files.entry(parent).or_default().push(Item {
            name,
            kind: ItemKind::File,
            sha: f.sha.clone(),
            size: Some(f.size),
            mtime: Some(f.mtime_ms),
            chunks: f.chunks.clone(),
        });
    }

    fn build_dir(
        prefix: &str,
        child_dirs: &BTreeMap<String, BTreeSet<String>>,
        dir_files: &BTreeMap<String, Vec<Item>>,
        tree_objs: &mut HashMap<String, Vec<u8>>,
    ) -> String {
        let mut items = dir_files.get(prefix).cloned().unwrap_or_default();
        if let Some(subs) = child_dirs.get(prefix) {
            for name in subs {
                let sub_path = if prefix.is_empty() {
                    name.clone()
                } else {
                    format!("{prefix}/{name}")
                };
                let sha = build_dir(&sub_path, child_dirs, dir_files, tree_objs);
                items.push(Item {
                    name: name.clone(),
                    kind: ItemKind::Dir,
                    sha,
                    size: None,
                    mtime: None,
                    chunks: None,
                });
            }
        }
        let bytes = encode_tree(&items);
        let sha = object_sha(Kind::Tree, &bytes);
        tree_objs.insert(sha.clone(), bytes);
        sha
    }

    let root_sha = build_dir("", &child_dirs, &dir_files, &mut tree_objs);
    if root_sha == empty_tree_sha() {
        tree_objs.entry(root_sha.clone()).or_insert_with(empty_tree_bytes);
    }
    (root_sha, tree_objs)
}

async fn load_remote_snapshot(
    api: &ApiClient,
    library_id: &str,
    head_commit: Option<&str>,
    base_state: &SyncState,
    cache: &mut HashMap<String, (Kind, Vec<u8>)>,
) -> Result<Snapshot> {
    let Some(commit_sha) = head_commit else {
        return Ok(Snapshot::default());
    };

    // Fast path: remote head matches our last synced baseline.
    if base_state.base_commit.as_deref() == Some(commit_sha) {
        return Ok(Snapshot {
            files: base_state
                .files
                .iter()
                .map(|(k, v)| (k.clone(), SnapFile::from(v)))
                .collect(),
            dirs: base_state.dirs.clone(),
        });
    }

    // Seed cache with /changes (fetches new commit, trees, and inlined small blobs in one RTT).
    if let Ok((_, objs)) = api
        .pull_changes(library_id, base_state.base_commit.as_deref(), Some(commit_sha))
        .await
    {
        for (sha, kind, bytes) in objs {
            cache.insert(sha, (kind, bytes));
        }
    }

    let commit_bytes = fetch_obj(api, commit_sha, cache).await?;
    let commit = decode_commit(&commit_bytes)?;

    let mut snap = Snapshot::default();
    // BFS level-by-level so missing trees are fetched in batches.
    let mut frontier: Vec<(String, String)> = vec![(String::new(), commit.tree)];
    while !frontier.is_empty() {
        let missing: Vec<String> = frontier
            .iter()
            .map(|(_, sha)| sha.clone())
            .filter(|sha| !cache.contains_key(sha))
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        if !missing.is_empty() {
            for chunk in missing.chunks(200) {
                for (s, k, b) in api.batch_download(chunk).await? {
                    cache.insert(s, (k, b));
                }
            }
        }
        let mut next = Vec::new();
        for (prefix, tree_sha) in frontier {
            let tree_bytes = fetch_obj(api, &tree_sha, cache).await?;
            let items = decode_tree(&tree_bytes)?;
            for it in items {
                let rel = if prefix.is_empty() {
                    it.name
                } else {
                    format!("{prefix}/{}", it.name)
                };
                match it.kind {
                    ItemKind::Dir => {
                        snap.dirs.insert(rel.clone());
                        next.push((rel, it.sha));
                    }
                    ItemKind::File => {
                        snap.files.insert(
                            rel,
                            SnapFile {
                                sha: it.sha,
                                size: it.size.unwrap_or(0),
                                mtime_ms: it.mtime.unwrap_or(commit.time),
                                chunks: it.chunks,
                            },
                        );
                    }
                }
            }
        }
        frontier = next;
    }
    Ok(snap)
}

async fn fetch_obj(
    api: &ApiClient,
    sha: &str,
    cache: &mut HashMap<String, (Kind, Vec<u8>)>,
) -> Result<Vec<u8>> {
    if let Some((_, b)) = cache.get(sha) {
        return Ok(b.clone());
    }
    let (k, b) = api.get_object(sha).await?;
    cache.insert(sha.to_string(), (k, b.clone()));
    Ok(b)
}

fn rel_to_abs(root: &Path, rel: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for seg in rel.split('/') {
        p.push(seg);
    }
    p
}

async fn download_file_to_disk(
    api: &ApiClient,
    local_root: &Path,
    rel_path: &str,
    file: &SnapFile,
    cache: &HashMap<String, (Kind, Vec<u8>)>,
) -> Result<()> {
    let dst = rel_to_abs(local_root, rel_path);
    if let Some(parent) = dst.parent() {
        std::fs::create_dir_all(parent)?;
    }

    if let Some(chunks_sha) = &file.chunks {
        let manifest_bytes = if let Some((_, b)) = cache.get(chunks_sha) {
            b.clone()
        } else {
            let (_, b) = api.get_object(chunks_sha).await?;
            b
        };
        let manifest = decode_chunks(&manifest_bytes)?;
        let tmp = dst.with_file_name(format!(".cloudcove-tmp-{}", uuid::Uuid::new_v4().simple()));
        let mut out = File::create(&tmp)?;
        let mut hasher = BlobHasher::new();
        let mut written = 0u64;
        for chunk_sha in &manifest.chunks {
            let chunk_bytes = if let Some((_, b)) = cache.get(chunk_sha) {
                b.clone()
            } else {
                let (_, b) = api.get_object(chunk_sha).await?;
                b
            };
            hasher.update(&chunk_bytes);
            written += chunk_bytes.len() as u64;
            if let Err(err) = out.write_all(&chunk_bytes) {
                drop(out);
                let _ = std::fs::remove_file(&tmp);
                return Err(err.into());
            }
        }
        out.flush()?;
        drop(out);
        let actual_sha = hasher.finalize();
        if written != file.size || actual_sha != file.sha {
            let _ = std::fs::remove_file(&tmp);
            bail!(
                "下载文件校验失败 ({rel_path}): size {written}/{} sha {actual_sha}/{}",
                file.size,
                file.sha
            );
        }
        #[cfg(windows)]
        if dst.exists() {
            let _ = std::fs::remove_file(&dst);
        }
        if let Err(err) = std::fs::rename(&tmp, &dst) {
            let _ = std::fs::remove_file(&tmp);
            return Err(err.into());
        }
    } else if let Some((_, bytes)) = cache.get(&file.sha) {
        if bytes.len() as u64 != file.size || object_sha(Kind::Blob, bytes) != file.sha {
            bail!("下载文件校验失败 ({rel_path})");
        }
        write_atomic(&dst, bytes)?;
    } else {
        let (_, bytes) = api.get_object(&file.sha).await?;
        if bytes.len() as u64 != file.size || object_sha(Kind::Blob, &bytes) != file.sha {
            bail!("下载文件校验失败 ({rel_path})");
        }
        write_atomic(&dst, &bytes)?;
    }
    Ok(())
}

fn in_flight_start(
    counter: Option<&Arc<crate::api::TransferCounter>>,
    in_flight: &Mutex<HashMap<String, usize>>,
    direction: TransferDirection,
    paths: &[&str],
) {
    let Some(c) = counter else {
        return;
    };
    let preview: Vec<String> = {
        let mut map = in_flight.lock().unwrap();
        for p in paths {
            if !p.is_empty() {
                *map.entry((*p).to_string()).or_insert(0) += 1;
            }
        }
        map.keys().cloned().collect()
    };
    c.set_active_preview(direction, &preview);
    let action = match direction {
        TransferDirection::Upload => SyncFileAction::Uploading,
        TransferDirection::Download => SyncFileAction::Downloading,
    };
    c.push_file_log(action, paths);
}

fn in_flight_done(
    counter: Option<&Arc<crate::api::TransferCounter>>,
    in_flight: &Mutex<HashMap<String, usize>>,
    direction: TransferDirection,
    paths: &[&str],
) {
    let Some(c) = counter else {
        return;
    };
    let preview: Vec<String> = {
        let mut map = in_flight.lock().unwrap();
        for p in paths {
            if let Some(count) = map.get_mut(*p) {
                if *count <= 1 {
                    map.remove(*p);
                } else {
                    *count -= 1;
                }
            }
        }
        map.keys().cloned().collect()
    };
    c.set_active_preview(direction, &preview);
    let action = match direction {
        TransferDirection::Upload => SyncFileAction::Uploaded,
        TransferDirection::Download => SyncFileAction::Downloaded,
    };
    c.push_file_log(action, paths);
}

async fn download_large_concurrently(
    api: &ApiClient,
    local_root: &Path,
    items: &[&(String, SnapFile)],
    cache: &HashMap<String, (Kind, Vec<u8>)>,
) -> Result<usize> {
    if items.is_empty() {
        return Ok(0);
    }
    let counter = api.transfer_counter();
    let in_flight = Mutex::new(HashMap::new());
    let mut done = 0usize;
    let mut futs = FuturesUnordered::new();
    let mut iter = items.iter().copied();
    loop {
        while futs.len() < TRANSFER_CONCURRENCY {
            let Some((rel, file)) = iter.next() else {
                break;
            };
            let in_flight_ref = &in_flight;
            futs.push(async move {
                in_flight_start(
                    counter,
                    in_flight_ref,
                    TransferDirection::Download,
                    &[rel.as_str()],
                );
                let res = download_file_to_disk(api, local_root, rel, file, cache).await;
                in_flight_done(
                    counter,
                    in_flight_ref,
                    TransferDirection::Download,
                    &[rel.as_str()],
                );
                res?;
                Ok::<(), anyhow::Error>(())
            });
        }
        let Some(res) = futs.next().await else {
            break;
        };
        res?;
        done += 1;
    }
    Ok(done)
}

/// Run one full bidirectional (or upload-only) sync cycle for a single library binding.
pub async fn sync_once(
    api: &ApiClient,
    config_dir: &Path,
    binding: &SyncBinding,
    device_id: &str,
    device_name: &str,
) -> Result<SyncSummary> {
    std::fs::create_dir_all(&binding.local_dir)
        .with_context(|| format!("ensure local dir {}", binding.local_dir.display()))?;

    let mut summary = SyncSummary::default();

    for attempt in 0..4 {
        let base_state = SyncState::load(config_dir, &binding.library_id)?;
        let local_scan: LocalScan = scan_local(&binding.local_dir, &base_state.files)?;

        let base_snap = Snapshot {
            files: base_state
                .files
                .iter()
                .map(|(k, v)| (k.clone(), SnapFile::from(v)))
                .collect(),
            dirs: base_state.dirs.clone(),
        };
        let local_snap = Snapshot {
            files: local_scan
                .files
                .iter()
                .map(|(k, v)| (k.clone(), SnapFile::from(&v.entry)))
                .collect(),
            dirs: local_scan.dirs.clone(),
        };

        let remote_head = api.get_head(&binding.library_id).await?;
        let mut obj_cache: HashMap<String, (Kind, Vec<u8>)> = HashMap::new();
        let remote_snap = load_remote_snapshot(
            api,
            &binding.library_id,
            remote_head.commit.as_deref(),
            &base_state,
            &mut obj_cache,
        )
        .await?;

        let stamp = Local::now().format("%Y%m%d-%H%M%S").to_string();
        let plan = plan_three_way(
            &base_snap,
            &local_snap,
            &remote_snap,
            binding.mode,
            device_name,
            &stamp,
        );

        // Track mapping from final file path -> local disk path (needed for conflict copies).
        let mut disk_source: HashMap<String, PathBuf> = HashMap::new();
        let mut extra_manifests: HashMap<String, crate::objects::Chunks> = HashMap::new();
        for (rel, lf) in &local_scan.files {
            disk_source.insert(rel.clone(), rel_to_abs(&binding.local_dir, rel));
            if let Some(m) = &lf.chunks_manifest {
                extra_manifests.insert(lf.entry.chunks.clone().unwrap_or_default(), m.clone());
            }
        }

        // 1. Resolve conflicts: copy/move local file to conflict copy path before pulling remote.
        for c in &plan.conflicts {
            let orig_abs = rel_to_abs(&binding.local_dir, &c.orig_path);
            let copy_abs = rel_to_abs(&binding.local_dir, &c.copy_path);
            if let Some(parent) = copy_abs.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::copy(&orig_abs, &copy_abs)
                .with_context(|| format!("save conflict copy {}", copy_abs.display()))?;
            if let Some(counter) = api.transfer_counter() {
                counter.push_file_log(SyncFileAction::ConflictCopy, &[c.copy_path.as_str()]);
            }
            disk_source.insert(c.copy_path.clone(), copy_abs);
            summary.conflicts.push(c.copy_path.clone());
        }

        // 2. Apply local mkdirs, downloads (including conflict remote versions), deletes and rmdirs.
        for d in &plan.local_mkdirs {
            std::fs::create_dir_all(rel_to_abs(&binding.local_dir, d))?;
        }

        let mut to_download: Vec<(String, SnapFile)> = plan.downloads.clone();
        for c in &plan.conflicts {
            to_download.push((c.orig_path.clone(), c.remote_file.clone()));
        }

        if let Some(counter) = api.transfer_counter() {
            let download_need: u64 = to_download
                .iter()
                .filter(|(_, f)| f.chunks.is_some() || !obj_cache.contains_key(&f.sha))
                .map(|(_, f)| f.size)
                .sum();
            let upload_need: u64 = if plan.need_push {
                plan.final_files
                    .iter()
                    .filter(|(rel, f)| {
                        !remote_snap
                            .files
                            .get(*rel)
                            .is_some_and(|rf| rf.sha == f.sha && rf.chunks == f.chunks)
                    })
                    .map(|(_, f)| f.size)
                    .sum()
            } else {
                0
            };
            let download_targets: HashSet<String> =
                to_download.iter().map(|(rel, _)| rel.clone()).collect();
            let mut known_local_sizes: HashMap<String, u64> = local_scan
                .files
                .iter()
                .map(|(rel, lf)| (rel.clone(), lf.entry.size))
                .collect();
            for c in &plan.conflicts {
                if let Some(f) = plan.final_files.get(&c.copy_path) {
                    known_local_sizes.insert(c.copy_path.clone(), f.size);
                }
            }
            let baseline_bytes: u64 = plan
                .final_files
                .iter()
                .filter(|(rel, f)| {
                    !base_snap.files.contains_key(*rel)
                        && local_snap
                            .files
                            .get(*rel)
                            .is_some_and(|lf| lf.sha == f.sha && lf.chunks == f.chunks)
                        && remote_snap
                            .files
                            .get(*rel)
                            .is_some_and(|rf| rf.sha == f.sha && rf.chunks == f.chunks)
                })
                .map(|(_, f)| f.size)
                .sum();
            counter.set_pass_plan(upload_need, download_need, download_targets, known_local_sizes);
            counter.set_pass_baseline(baseline_bytes);
        }

        // 1) Write already-cached hits immediately; 2) fetch small files (< 512 KiB) in bounded
        // batches (<= 16 unique blobs & <= 4 MiB); 3) stream larger/chunked files with 4-way concurrency.
        let mut small_downloads: Vec<&(String, SnapFile)> = Vec::new();
        let mut direct_downloads: Vec<&(String, SnapFile)> = Vec::new();
        for item in &to_download {
            let (rel, file) = item;
            if file.chunks.is_none() && let Some((_, bytes)) = obj_cache.get(&file.sha) {
                let dst = rel_to_abs(&binding.local_dir, rel);
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                write_atomic(&dst, bytes)?;
                if let Some(counter) = api.transfer_counter() {
                    counter.push_file_log(SyncFileAction::Downloaded, &[rel.as_str()]);
                }
                summary.downloaded += 1;
            } else if file.chunks.is_some() || file.size > PREFETCH_MAX_FILE_BYTES {
                direct_downloads.push(item);
            } else {
                small_downloads.push(item);
            }
        }

        let mut i = 0;
        while i < small_downloads.len() {
            let start = i;
            let mut batch_shas: Vec<String> = Vec::new();
            let mut seen_shas: HashSet<String> = HashSet::new();
            let mut batch_bytes = 0u64;
            while i < small_downloads.len() {
                let (_, f) = small_downloads[i];
                let is_new_sha = !seen_shas.contains(&f.sha);
                let next_bytes = if is_new_sha {
                    batch_bytes.saturating_add(f.size)
                } else {
                    batch_bytes
                };
                if i > start
                    && ((is_new_sha && batch_shas.len() >= PREFETCH_MAX_ITEMS)
                        || next_bytes > PREFETCH_MAX_BYTES)
                {
                    break;
                }
                if is_new_sha {
                    seen_shas.insert(f.sha.clone());
                    batch_shas.push(f.sha.clone());
                    batch_bytes = next_bytes;
                }
                i += 1;
            }

            let batch_rels: Vec<&str> = small_downloads[start..i]
                .iter()
                .map(|(rel, _)| rel.as_str())
                .collect();
            if let Some(counter) = api.transfer_counter() {
                counter.set_active_transfer(TransferDirection::Download, &batch_rels);
            }

            let mut batch_cache: HashMap<String, (Kind, Vec<u8>)> = HashMap::new();
            match api.batch_download(&batch_shas).await {
                Ok(objs) => {
                    for (s, k, b) in objs {
                        batch_cache.insert(s, (k, b));
                    }
                }
                Err(err) => {
                    let msg = err.to_string();
                    if msg.contains("Download stalled") || msg.contains("下载超时") {
                        return Err(err);
                    }
                }
            }
            for (rel, file) in &small_downloads[start..i] {
                if let Some((_, bytes)) = batch_cache.get(&file.sha) {
                    let dst = rel_to_abs(&binding.local_dir, rel);
                    if let Some(parent) = dst.parent() {
                        std::fs::create_dir_all(parent)?;
                    }
                    write_atomic(&dst, bytes)?;
                } else {
                    download_file_to_disk(api, &binding.local_dir, rel, file, &obj_cache).await?;
                }
                summary.downloaded += 1;
            }
            if let Some(counter) = api.transfer_counter() {
                counter.push_file_log(SyncFileAction::Downloaded, &batch_rels);
            }
            // `batch_cache` is dropped here, releasing batch blob memory immediately.
        }
        summary.downloaded +=
            download_large_concurrently(api, &binding.local_dir, &direct_downloads, &obj_cache)
                .await?;
        if let Some(counter) = api.transfer_counter() {
            counter.clear_active_transfer();
        }

        let mut deleted_local_paths: Vec<&str> = Vec::new();
        for rel in &plan.local_deletes {
            let abs = rel_to_abs(&binding.local_dir, rel);
            if abs.exists() {
                let _ = std::fs::remove_file(&abs);
                summary.deleted_local += 1;
                deleted_local_paths.push(rel.as_str());
            }
        }
        if !deleted_local_paths.is_empty()
            && let Some(counter) = api.transfer_counter()
        {
            counter.push_file_log(SyncFileAction::DeletedLocal, &deleted_local_paths);
        }

        for d in &plan.local_rmdirs {
            let abs = rel_to_abs(&binding.local_dir, d);
            // Only remove if actually empty (safe guard against newly added local files).
            let _ = std::fs::remove_dir(&abs);
        }

        // 3. Push new commit if final tree differs from remote.
        let mut final_head = remote_head.clone();
        if plan.need_push {
            let (root_tree_sha, tree_objs) = build_trees(&plan.final_files, &plan.final_dirs);
            let msg = build_commit_message(plan.uploaded_count, plan.deleted_remote_count, !plan.conflicts.is_empty());
            let commit_obj = Commit {
                v: OBJECT_VERSION,
                tree: root_tree_sha,
                parent: remote_head.commit.clone(),
                device: device_id.to_string(),
                device_name: device_name.to_string(),
                time: now_ms(),
                message: msg,
                source: "sync".to_string(),
            };
            let commit_bytes = encode_commit(&commit_obj);
            let commit_sha = object_sha(Kind::Commit, &commit_bytes);

            // Collect candidate objects to check via /v1/objects/missing.
            let mut candidate_shas: Vec<String> = Vec::new();
            let mut small_payloads: HashMap<String, (Kind, Vec<u8>)> = HashMap::new();
            // Maps blob sha -> (abs_path, size_bytes, optional (offset, len) for chunked blobs)
            let mut file_blob_sources: HashMap<String, (PathBuf, u64, Option<(u64, usize)>)> = HashMap::new();
            // Maps blob/chunk sha -> relative file paths for live transfer reporting.
            let mut sha_to_paths: HashMap<String, Vec<String>> = HashMap::new();

            for (sha, bytes) in tree_objs {
                candidate_shas.push(sha.clone());
                small_payloads.insert(sha, (Kind::Tree, bytes));
            }
            candidate_shas.push(commit_sha.clone());
            small_payloads.insert(commit_sha.clone(), (Kind::Commit, commit_bytes));

            for (rel, f) in &plan.final_files {
                // Skip blobs already present in remote snapshot
                if remote_snap
                    .files
                    .get(rel)
                    .is_some_and(|rf| rf.sha == f.sha && rf.chunks == f.chunks)
                {
                    continue;
                }
                let abs = disk_source
                    .get(rel)
                    .cloned()
                    .unwrap_or_else(|| rel_to_abs(&binding.local_dir, rel));
                if let Some(chunks_sha) = &f.chunks {
                    candidate_shas.push(chunks_sha.clone());
                    let manifest = if let Some(m) = extra_manifests.get(chunks_sha) {
                        m.clone()
                    } else if let Some((_, b)) = obj_cache.get(chunks_sha) {
                        decode_chunks(b)?
                    } else {
                        // Re-hash on demand if baseline had chunks sha
                        let meta = std::fs::metadata(&abs)?;
                        let rescanned = crate::scanner::hash_file(
                            &abs,
                            meta.len(),
                            mtime_ms(&meta),
                            crate::objects::CHUNK_THRESHOLD,
                            CHUNK_SIZE,
                        )?;
                        rescanned
                            .chunks_manifest
                            .ok_or_else(|| anyhow!("missing chunk manifest for {rel}"))?
                    };
                    let csize = manifest.chunk_size.unwrap_or(CHUNK_SIZE);
                    small_payloads.insert(chunks_sha.clone(), (Kind::Chunks, encode_chunks(&manifest)));
                    for (idx, csha) in manifest.chunks.iter().enumerate() {
                        candidate_shas.push(csha.clone());
                        let offset = (idx as u64) * (csize as u64);
                        let len = ((manifest.size - offset).min(csize as u64)) as usize;
                        file_blob_sources
                            .insert(csha.clone(), (abs.clone(), len as u64, Some((offset, len))));
                        sha_to_paths
                            .entry(csha.clone())
                            .or_default()
                            .push(rel.clone());
                    }
                } else {
                    candidate_shas.push(f.sha.clone());
                    file_blob_sources.insert(f.sha.clone(), (abs, f.size, None));
                    sha_to_paths
                        .entry(f.sha.clone())
                        .or_default()
                        .push(rel.clone());
                }
            }

            candidate_shas.sort();
            candidate_shas.dedup();
            let missing = api.missing_objects(&candidate_shas).await?;

            if let Some(counter) = api.transfer_counter() {
                let exact_upload: u64 = missing
                    .iter()
                    .map(|sha| {
                        if let Some((_, bytes)) = small_payloads.get(sha) {
                            bytes.len() as u64
                        } else if let Some((_, size, _)) = file_blob_sources.get(sha) {
                            *size
                        } else {
                            0
                        }
                    })
                    .sum();
                counter.set_pass_upload_exact(exact_upload);
            }

            // Small commits (<= 16 objects & <= 4 MiB) use the single-RTT framed /commit fast path.
            let mut single_frame: Vec<(String, Kind, Vec<u8>)> = Vec::new();
            let mut frame_bytes = 0usize;
            let mut can_single = missing.len() <= PREFETCH_MAX_ITEMS;

            if can_single {
                for sha in &missing {
                    let (kind, bytes) = load_upload_object(sha, &small_payloads, &file_blob_sources)?;
                    if frame_bytes as u64 + bytes.len() as u64 > PREFETCH_MAX_BYTES {
                        can_single = false;
                        break;
                    }
                    frame_bytes += bytes.len();
                    single_frame.push((sha.clone(), kind, bytes));
                }
            }

            let outcome = if can_single {
                let paths = collect_paths_for_shas(
                    single_frame.iter().map(|(s, _, _)| s.as_str()),
                    &sha_to_paths,
                );
                if let Some(counter) = api.transfer_counter() {
                    counter.set_active_transfer(TransferDirection::Upload, &paths);
                }
                let out = api
                    .push_commit_framed(
                        &binding.library_id,
                        remote_head.commit.as_deref(),
                        &commit_sha,
                        &single_frame,
                    )
                    .await?;
                if let Some(counter) = api.transfer_counter() {
                    counter.push_file_log(SyncFileAction::Uploaded, &paths);
                    counter.clear_active_transfer();
                }
                out
            } else {
                // Split into small batched uploads (<= 512 KiB) and 4-way concurrent direct PUTs (> 512 KiB).
                let mut small_uploads: Vec<&String> = Vec::new();
                let mut direct_uploads: Vec<&String> = Vec::new();
                for sha in &missing {
                    let obj_size = if let Some((_, bytes)) = small_payloads.get(sha) {
                        bytes.len() as u64
                    } else if let Some((_, size, _)) = file_blob_sources.get(sha) {
                        *size
                    } else {
                        0
                    };
                    if obj_size > PREFETCH_MAX_FILE_BYTES {
                        direct_uploads.push(sha);
                    } else {
                        small_uploads.push(sha);
                    }
                }

                let mut batch: Vec<(String, Kind, Vec<u8>)> = Vec::new();
                let mut batch_bytes = 0u64;
                for sha in small_uploads {
                    let (kind, bytes) = load_upload_object(sha, &small_payloads, &file_blob_sources)?;
                    if !batch.is_empty()
                        && (batch.len() >= PREFETCH_MAX_ITEMS
                            || batch_bytes + bytes.len() as u64 > PREFETCH_MAX_BYTES)
                    {
                        let paths = collect_paths_for_shas(
                            batch.iter().map(|(s, _, _)| s.as_str()),
                            &sha_to_paths,
                        );
                        if let Some(counter) = api.transfer_counter() {
                            counter.set_active_transfer(TransferDirection::Upload, &paths);
                        }
                        api.upload_batch(&batch).await?;
                        if let Some(counter) = api.transfer_counter() {
                            counter.push_file_log(SyncFileAction::Uploaded, &paths);
                        }
                        batch.clear();
                        batch_bytes = 0;
                    }
                    batch_bytes += bytes.len() as u64;
                    batch.push((sha.clone(), kind, bytes));
                }
                if !batch.is_empty() {
                    let paths = collect_paths_for_shas(
                        batch.iter().map(|(s, _, _)| s.as_str()),
                        &sha_to_paths,
                    );
                    if let Some(counter) = api.transfer_counter() {
                        counter.set_active_transfer(TransferDirection::Upload, &paths);
                    }
                    api.upload_batch(&batch).await?;
                    if let Some(counter) = api.transfer_counter() {
                        counter.push_file_log(SyncFileAction::Uploaded, &paths);
                    }
                }

                if !direct_uploads.is_empty() {
                    let counter = api.transfer_counter();
                    let in_flight = Mutex::new(HashMap::new());
                    let small_ref = &small_payloads;
                    let files_ref = &file_blob_sources;
                    let sha_paths_ref = &sha_to_paths;
                    let tasks: Vec<(String, Vec<String>)> = direct_uploads
                        .into_iter()
                        .map(|sha| {
                            let paths = collect_paths_for_shas(
                                std::iter::once(sha.as_str()),
                                sha_paths_ref,
                            )
                            .into_iter()
                            .map(str::to_string)
                            .collect();
                            (sha.clone(), paths)
                        })
                        .collect();
                    let mut futs = FuturesUnordered::new();
                    let mut iter = tasks.into_iter();
                    loop {
                        while futs.len() < TRANSFER_CONCURRENCY {
                            let Some((sha, paths)) = iter.next() else {
                                break;
                            };
                            let in_flight_ref = &in_flight;
                            futs.push(async move {
                                let (kind, bytes) =
                                    load_upload_object(&sha, small_ref, files_ref)?;
                                {
                                    let path_refs: Vec<&str> =
                                        paths.iter().map(String::as_str).collect();
                                    in_flight_start(
                                        counter,
                                        in_flight_ref,
                                        TransferDirection::Upload,
                                        &path_refs,
                                    );
                                }
                                let res = api.put_object(&sha, kind, bytes).await;
                                {
                                    let path_refs: Vec<&str> =
                                        paths.iter().map(String::as_str).collect();
                                    in_flight_done(
                                        counter,
                                        in_flight_ref,
                                        TransferDirection::Upload,
                                        &path_refs,
                                    );
                                }
                                res?;
                                Ok::<(), anyhow::Error>(())
                            });
                        }
                        let Some(res) = futs.next().await else {
                            break;
                        };
                        res?;
                    }
                }

                if let Some(counter) = api.transfer_counter() {
                    counter.clear_active_transfer();
                }
                api.move_head(&binding.library_id, remote_head.commit.as_deref(), &commit_sha)
                    .await?
            };

            match outcome {
                MoveOutcome::Moved(new_head) => {
                    final_head = new_head;
                    summary.uploaded += plan.uploaded_count;
                    summary.deleted_remote += plan.deleted_remote_count;
                }
                MoveOutcome::HeadMoved(_) => {
                    if attempt < 3 {
                        continue;
                    }
                    bail!("远端持续并发写入，同步冲突重试次数已达上限");
                }
            }
        }

        // 4. Persist refreshed baseline using actual local disk mtimes to avoid echo loops.
        let mut next_files: BTreeMap<String, FileEntry> = BTreeMap::new();
        for (rel, f) in &plan.final_files {
            let abs = rel_to_abs(&binding.local_dir, rel);
            let disk_mtime = std::fs::metadata(&abs).map(|m| mtime_ms(&m)).unwrap_or(f.mtime_ms);
            next_files.insert(
                rel.clone(),
                FileEntry {
                    sha: f.sha.clone(),
                    size: f.size,
                    mtime_ms: disk_mtime,
                    chunks: f.chunks.clone(),
                },
            );
        }
        let next_state = SyncState {
            base_commit: final_head.commit.clone(),
            base_seq: final_head.seq,
            files: next_files,
            dirs: plan.final_dirs,
            last_sync_ms: now_ms(),
        };
        next_state.save(config_dir, &binding.library_id)?;
        summary.head = Some(final_head);
        return Ok(summary);
    }

    bail!("同步重试失败")
}

fn collect_paths_for_shas<'a, 'b>(
    shas: impl IntoIterator<Item = &'a str>,
    sha_to_paths: &'b HashMap<String, Vec<String>>,
) -> Vec<&'b str> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    for sha in shas {
        if let Some(paths) = sha_to_paths.get(sha) {
            for p in paths {
                if seen.insert(p.as_str()) {
                    out.push(p.as_str());
                }
            }
        }
    }
    out
}

fn load_upload_object(
    sha: &str,
    small: &HashMap<String, (Kind, Vec<u8>)>,
    files: &HashMap<String, (PathBuf, u64, Option<(u64, usize)>)>,
) -> Result<(Kind, Vec<u8>)> {
    if let Some((kind, bytes)) = small.get(sha) {
        return Ok((*kind, bytes.clone()));
    }
    let Some((path, _, slice)) = files.get(sha) else {
        bail!("找不到待上传对象 {sha} 的本地来源");
    };
    let bytes = match slice {
        None => std::fs::read(path).with_context(|| format!("read {}", path.display()))?,
        Some((offset, len)) => {
            let mut f = File::open(path).with_context(|| format!("open {}", path.display()))?;
            f.seek(SeekFrom::Start(*offset))?;
            let mut buf = vec![0u8; *len];
            f.read_exact(&mut buf)?;
            buf
        }
    };
    Ok((Kind::Blob, bytes))
}

fn build_commit_message(uploaded: usize, deleted: usize, has_conflict: bool) -> String {
    let mut parts = Vec::new();
    if uploaded > 0 {
        parts.push(format!("更新 {uploaded} 个文件"));
    }
    if deleted > 0 {
        parts.push(format!("删除 {deleted} 个文件"));
    }
    if has_conflict {
        parts.push("保留冲突副本".to_string());
    }
    if parts.is_empty() {
        "同步目录结构".to_string()
    } else {
        parts.join("，")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sf(s: &str) -> SnapFile {
        SnapFile {
            sha: object_sha(Kind::Blob, s.as_bytes()),
            size: s.len() as u64,
            mtime_ms: 1000,
            chunks: None,
        }
    }

    fn snap(files: &[(&str, &str)], dirs: &[&str]) -> Snapshot {
        Snapshot {
            files: files.iter().map(|(k, v)| ((*k).to_string(), sf(v))).collect(),
            dirs: dirs.iter().map(|d| (*d).to_string()).collect(),
        }
    }

    #[test]
    fn three_way_handles_push_pull_delete_and_conflict_copy() {
        let base = snap(
            &[
                ("unchanged.txt", "same"),
                ("local_edit.txt", "v1"),
                ("remote_edit.txt", "v1"),
                ("local_del.txt", "bye"),
                ("remote_del.txt", "gone"),
                ("both_edit.txt", "base"),
                ("del_vs_mod.txt", "v1"),
            ],
            &["empty_keep"],
        );
        let local = snap(
            &[
                ("unchanged.txt", "same"),
                ("local_edit.txt", "v2-local"),
                ("remote_edit.txt", "v1"),
                ("remote_del.txt", "gone"),
                ("both_edit.txt", "local-branch"),
                ("local_new.txt", "new"),
            ],
            &["empty_keep", "local_empty"],
        );
        let remote = snap(
            &[
                ("unchanged.txt", "same"),
                ("local_edit.txt", "v1"),
                ("remote_edit.txt", "v2-remote"),
                ("local_del.txt", "bye"),
                ("both_edit.txt", "remote-branch"),
                ("del_vs_mod.txt", "remote-kept"),
                ("remote_new.txt", "from-web"),
            ],
            &["empty_keep", "remote_empty"],
        );

        let plan = plan_three_way(&base, &local, &remote, SyncMode::Bidirectional, "MacBook", "20261225-231000");

        // Downloads: remote_edit, remote_new, del_vs_mod (remote modification wins over local delete)
        let dl_paths: BTreeSet<&str> = plan.downloads.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(dl_paths, BTreeSet::from(["remote_edit.txt", "remote_new.txt", "del_vs_mod.txt"]));

        // Local delete: remote_del
        assert_eq!(plan.local_deletes, vec!["remote_del.txt"]);

        // Conflict: both_edit.txt produces a conflict copy keeping local-branch while keeping remote-branch at orig path
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].orig_path, "both_edit.txt");
        assert_eq!(plan.conflicts[0].copy_path, "both_edit.conflict-MacBook-20261225-231000.txt");
        assert_eq!(plan.final_files["both_edit.txt"].sha, sf("remote-branch").sha);
        assert_eq!(
            plan.final_files["both_edit.conflict-MacBook-20261225-231000.txt"].sha,
            sf("local-branch").sha
        );

        // Local push includes local_edit, local_new, and conflict copy; local_del removed from final
        assert!(!plan.final_files.contains_key("local_del.txt"));
        assert_eq!(plan.final_files["local_edit.txt"].sha, sf("v2-local").sha);
        assert_eq!(plan.final_files["local_new.txt"].sha, sf("new").sha);
        assert!(plan.final_dirs.contains("local_empty"));
        assert!(plan.final_dirs.contains("remote_empty"));
        assert!(plan.local_mkdirs.contains(&"remote_empty".to_string()));
        assert!(plan.need_push);
    }

    #[test]
    fn collect_paths_for_shas_dedups_and_preserves_order() {
        let mut map = HashMap::new();
        map.insert("s1".to_string(), vec!["a.bin".to_string(), "dup.bin".to_string()]);
        map.insert("s2".to_string(), vec!["a.bin".to_string(), "b.bin".to_string()]);
        assert_eq!(
            collect_paths_for_shas(["s1", "missing", "s2"], &map),
            vec!["a.bin", "dup.bin", "b.bin"]
        );
    }

    #[tokio::test]
    async fn download_large_concurrently_runs_requests_in_parallel() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let current = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));
        let c_clone = current.clone();
        let m_clone = max_seen.clone();

        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let (stream, _) = listener.accept().await.unwrap();
                let c = c_clone.clone();
                let m = m_clone.clone();
                tokio::spawn(async move {
                    let mut reader = BufReader::new(stream);
                    let mut req_line = String::new();
                    reader.read_line(&mut req_line).await.unwrap();
                    loop {
                        let mut line = String::new();
                        reader.read_line(&mut line).await.unwrap();
                        if line == "\r\n" || line.is_empty() {
                            break;
                        }
                    }
                    let active = c.fetch_add(1, Ordering::SeqCst) + 1;
                    m.fetch_max(active, Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                    c.fetch_sub(1, Ordering::SeqCst);

                    let body = b"hello";
                    let mut stream = reader.into_inner();
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nCloudCove-Object: blob\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).await.unwrap();
                    stream.write_all(body).await.unwrap();
                });
            }
        });

        let dir = tempfile::tempdir().unwrap();
        let api = ApiClient::new(&format!("http://{addr}"), Some("tok".into())).unwrap();
        let sha = object_sha(Kind::Blob, b"hello");
        let owned: Vec<(String, SnapFile)> = (0..4)
            .map(|i| {
                (
                    format!("file_{i}.jpg"),
                    SnapFile {
                        sha: sha.clone(),
                        size: 5,
                        mtime_ms: 0,
                        chunks: None,
                    },
                )
            })
            .collect();
        let refs: Vec<&(String, SnapFile)> = owned.iter().collect();
        let cache = HashMap::new();
        let count = download_large_concurrently(&api, dir.path(), &refs, &cache)
            .await
            .unwrap();
        assert_eq!(count, 4);
        assert!(max_seen.load(Ordering::SeqCst) >= 2, "expected parallel downloads");
        for i in 0..4 {
            assert_eq!(
                std::fs::read(dir.path().join(format!("file_{i}.jpg"))).unwrap(),
                b"hello"
            );
        }
        server.await.unwrap();
    }

    #[test]
    fn diff_snapshots_classifies_matched_mismatched_and_missing() {
        let local = snap(
            &[
                ("same.txt", "abc"),
                ("bad.txt", "corrupted"),
                ("only_local.txt", "extra"),
            ],
            &[],
        );
        let remote = snap(
            &[
                ("same.txt", "abc"),
                ("bad.txt", "original"),
                ("only_remote.txt", "cloud"),
            ],
            &[],
        );
        let report = diff_snapshots(&local, &remote);
        assert_eq!(report.matched, 1);
        assert_eq!(report.mismatched, vec!["bad.txt"]);
        assert_eq!(report.missing_local, vec!["only_remote.txt"]);
        assert_eq!(report.missing_remote, vec!["only_local.txt"]);
        assert!(!report.is_clean());
    }
}
