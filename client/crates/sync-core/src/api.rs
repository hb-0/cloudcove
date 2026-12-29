//! HTTP API client for CloudCove Server (`/v1/*`).

use crate::framing::{decode_batch, decode_framed, encode_batch, encode_framed};
use crate::objects::{
    BlobHasher, CHUNK_SIZE, CHUNK_THRESHOLD, Chunks, Item, ItemKind, Kind, encode_chunks,
    object_sha, valid_name,
};
use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use reqwest::{Client, Method, StatusCode};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

pub const HEADER_OBJECT: &str = "CloudCove-Object";
const UPLOAD_CHUNK_BYTES: usize = 64 * 1024;
const DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_ACTIVE_FILES: usize = 3;
// ponytail: cap queued per-batch file logs so fast huge syncs cannot grow memory unboundedly.
const MAX_PENDING_FILE_LOGS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferDirection {
    Upload,
    Download,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActiveTransfer {
    pub direction: TransferDirection,
    pub files: Vec<String>,
    pub total_files: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncFileAction {
    Uploading,
    Uploaded,
    Downloading,
    Downloaded,
    DeletedLocal,
    ConflictCopy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncFileLog {
    pub time_ms: u64,
    pub action: SyncFileAction,
    pub files: Vec<String>,
    pub total_files: usize,
}

fn summarize_paths<S: AsRef<str>>(paths: &[S]) -> (Vec<String>, usize) {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut preview = Vec::new();
    let mut total = 0usize;
    for p in paths {
        let s = p.as_ref();
        if s.is_empty() || !seen.insert(s) {
            continue;
        }
        if preview.len() < MAX_ACTIVE_FILES {
            preview.push(s.to_string());
        }
        total += 1;
    }
    (preview, total)
}

#[derive(Debug, Default)]
struct TransferPlanState {
    /// Bytes already transferred in completed earlier passes of the same sync session.
    session_base_bytes: u64,
    /// Planned upload bytes for the current pass (refined after `/objects/missing`).
    pass_upload_bytes: u64,
    /// Planned download bytes for the current pass.
    pass_download_bytes: u64,
    /// Already-matching bytes absent from `base` (e.g. files written before an interrupted initial sync).
    pass_baseline_bytes: u64,
    /// Extra bytes carried over from the previous pass until the new pass publishes its plan.
    carryover_bytes: u64,
    /// Relative paths being written by our own remote downloads in this pass (ignored as local additions).
    download_targets: HashSet<String>,
    /// Relative path -> file size already accounted for in the current pass's local scan.
    known_local_sizes: HashMap<String, u64>,
    /// Relative path -> file size for files newly added or modified locally while syncing.
    extra_local_files: HashMap<String, u64>,
    /// Currently active upload/download file preview for live UI display.
    active: Option<ActiveTransfer>,
    /// Completed file/batch activity logs waiting to be flushed to the UI log panel.
    pending_logs: VecDeque<SyncFileLog>,
}

/// Lock-free cumulative byte counter + progress denominator tracker attached to [`ApiClient`].
#[derive(Debug, Default)]
pub struct TransferCounter {
    uploaded: AtomicU64,
    downloaded: AtomicU64,
    plan: Mutex<TransferPlanState>,
}

impl TransferCounter {
    pub fn add_uploaded(&self, n: u64) {
        self.uploaded.fetch_add(n, Ordering::Relaxed);
    }

    pub fn add_downloaded(&self, n: u64) {
        self.downloaded.fetch_add(n, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> (u64, u64) {
        (
            self.uploaded.load(Ordering::Relaxed),
            self.downloaded.load(Ordering::Relaxed),
        )
    }

    /// Record the planned upload/download bytes and scanned local files for the current sync pass.
    pub fn set_pass_plan(
        &self,
        upload_bytes: u64,
        download_bytes: u64,
        download_targets: HashSet<String>,
        known_local_sizes: HashMap<String, u64>,
    ) {
        let mut p = self.plan.lock().unwrap();
        p.pass_upload_bytes = upload_bytes;
        p.pass_download_bytes = download_bytes;
        p.carryover_bytes = 0;
        p.download_targets = download_targets;
        // Drop any extra files that are now included with the same size in this pass's scan.
        p.extra_local_files
            .retain(|rel, sz| known_local_sizes.get(rel).copied() != Some(*sz));
        p.known_local_sizes = known_local_sizes;
    }

    /// Record already-matching bytes outside the baseline so interrupted initial syncs resume smoothly.
    pub fn set_pass_baseline(&self, baseline_bytes: u64) {
        self.plan.lock().unwrap().pass_baseline_bytes = baseline_bytes;
    }

    pub fn baseline_bytes(&self) -> u64 {
        self.plan.lock().unwrap().pass_baseline_bytes
    }

    /// Refine the current pass's upload denominator once `/v1/objects/missing` returns exact missing sizes.
    pub fn set_pass_upload_exact(&self, exact_upload_bytes: u64) {
        let mut p = self.plan.lock().unwrap();
        p.pass_upload_bytes = exact_upload_bytes;
    }

    /// Record a newly added, modified, or removed local file observed during an active sync.
    /// Returns `true` if the extra-file set changed.
    pub fn record_local_file(&self, rel: String, size: Option<u64>) -> bool {
        let mut p = self.plan.lock().unwrap();
        if p.download_targets.contains(&rel) {
            return false;
        }
        match size {
            Some(sz) => {
                if p.known_local_sizes.get(&rel).copied() == Some(sz) {
                    return p.extra_local_files.remove(&rel).is_some();
                }
                p.extra_local_files.insert(rel, sz) != Some(sz)
            }
            None => p.extra_local_files.remove(&rel).is_some(),
        }
    }

    /// Whether any local file was added/modified during the current pass and needs a follow-up pass.
    pub fn has_pending_extra(&self) -> bool {
        !self.plan.lock().unwrap().extra_local_files.is_empty()
    }

    /// Transition seamlessly into a follow-up pass within the same sync session without resetting progress.
    pub fn advance_pass(&self) {
        let (up, down) = self.snapshot();
        let mut p = self.plan.lock().unwrap();
        let pending_extra: u64 = p.extra_local_files.values().copied().sum();
        p.session_base_bytes = up.saturating_add(down);
        p.pass_upload_bytes = 0;
        p.pass_download_bytes = 0;
        p.pass_baseline_bytes = 0;
        p.carryover_bytes = pending_extra;
        p.download_targets.clear();
        p.extra_local_files.clear();
    }

    /// Total bytes expected to be transferred across the current sync session.
    pub fn total_bytes(&self) -> u64 {
        let p = self.plan.lock().unwrap();
        let extra: u64 = p.extra_local_files.values().copied().sum();
        p.session_base_bytes
            .saturating_add(p.pass_upload_bytes)
            .saturating_add(p.pass_download_bytes)
            .saturating_add(p.carryover_bytes)
            .saturating_add(extra)
    }

    pub fn set_active_preview<S: AsRef<str>>(&self, direction: TransferDirection, paths: &[S]) {
        let (files, total_files) = summarize_paths(paths);
        let mut p = self.plan.lock().unwrap();
        p.active = if total_files == 0 {
            None
        } else {
            Some(ActiveTransfer {
                direction,
                files,
                total_files,
            })
        };
    }

    pub fn set_active_transfer<S: AsRef<str>>(&self, direction: TransferDirection, paths: &[S]) {
        let (files, total_files) = summarize_paths(paths);
        let mut p = self.plan.lock().unwrap();
        if total_files == 0 {
            p.active = None;
            return;
        }
        p.active = Some(ActiveTransfer {
            direction,
            files: files.clone(),
            total_files,
        });
        let action = match direction {
            TransferDirection::Upload => SyncFileAction::Uploading,
            TransferDirection::Download => SyncFileAction::Downloading,
        };
        if p.pending_logs.len() >= MAX_PENDING_FILE_LOGS {
            p.pending_logs.pop_front();
        }
        p.pending_logs.push_back(SyncFileLog {
            time_ms: crate::sync::now_ms(),
            action,
            files,
            total_files,
        });
    }

    pub fn clear_active_transfer(&self) {
        self.plan.lock().unwrap().active = None;
    }

    pub fn active_transfer(&self) -> Option<ActiveTransfer> {
        self.plan.lock().unwrap().active.clone()
    }

    pub fn push_file_log<S: AsRef<str>>(&self, action: SyncFileAction, paths: &[S]) {
        let (files, total_files) = summarize_paths(paths);
        if total_files == 0 {
            return;
        }
        let mut p = self.plan.lock().unwrap();
        if p.pending_logs.len() >= MAX_PENDING_FILE_LOGS {
            p.pending_logs.pop_front();
        }
        p.pending_logs.push_back(SyncFileLog {
            time_ms: crate::sync::now_ms(),
            action,
            files,
            total_files,
        });
    }

    pub fn drain_file_logs(&self) -> Vec<SyncFileLog> {
        self.plan.lock().unwrap().pending_logs.drain(..).collect()
    }
}

fn metered_body(bytes: Vec<u8>, counter: Option<&Arc<TransferCounter>>) -> (u64, reqwest::Body) {
    let total = bytes.len() as u64;
    let Some(counter) = counter.cloned() else {
        return (total, reqwest::Body::from(bytes));
    };
    if bytes.is_empty() {
        return (0, reqwest::Body::from(bytes));
    }
    let stream = futures_util::stream::unfold(
        (bytes, 0usize, counter),
        |(buf, pos, counter)| async move {
            if pos >= buf.len() {
                return None;
            }
            let end = (pos + UPLOAD_CHUNK_BYTES).min(buf.len());
            let chunk = buf[pos..end].to_vec();
            counter.add_uploaded(chunk.len() as u64);
            Some((Ok::<Vec<u8>, std::io::Error>(chunk), (buf, end, counter)))
        },
    );
    (total, reqwest::Body::wrap_stream(stream))
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Head {
    pub commit: Option<String>,
    pub seq: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct UserInfo {
    pub id: String,
    pub username: String,
    pub display_name: String,
    pub role: String,
    pub quota_bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Usage {
    pub current: u64,
    pub history: u64,
    pub quota: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct GcResponse {
    pub ok: bool,
    #[serde(default)]
    pub removed: u64,
    #[serde(default, rename = "freedBytes")]
    pub freed_bytes: u64,
    #[serde(default, rename = "clearedCommits")]
    pub cleared_commits: u64,
    #[serde(default, rename = "purgedLibraries")]
    pub purged_libraries: u64,
    pub usage: Usage,
}

#[derive(Clone, Debug, Deserialize)]
pub struct LibraryStorageInfo {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub current_bytes: u64,
    #[serde(default)]
    pub history_bytes: u64,
    #[serde(default)]
    pub history_commits: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct StorageDetail {
    pub current: u64,
    pub history: u64,
    #[serde(default)]
    pub reclaimable: u64,
    pub used: u64,
    pub quota: u64,
    #[serde(default)]
    pub libraries: Vec<LibraryStorageInfo>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShareCapabilities {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub backend: String,
    #[serde(default)]
    pub images_binding: bool,
    #[serde(default)]
    pub scales: Vec<u32>,
    #[serde(default)]
    pub qualities: Vec<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShareLink {
    pub id: String,
    pub library_id: String,
    pub path: String,
    pub kind: String,
    pub filename: String,
    pub content_type: String,
    #[serde(default)]
    pub download: bool,
    pub created_at: u64,
    pub expires_at: Option<u64>,
    pub revoked_at: Option<u64>,
    #[serde(default)]
    pub active: bool,
    pub url: String,
    pub markdown: String,
    pub html: String,
    #[serde(default)]
    pub variants: Option<HashMap<String, String>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ShareListResponse {
    pub capabilities: ShareCapabilities,
    #[serde(default)]
    pub shares: Vec<ShareLink>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ShareSingleResponse {
    pub share: ShareLink,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ImageTokenInfo {
    pub id: String,
    pub name: String,
    pub library_id: String,
    #[serde(default)]
    pub prefix: String,
    pub created_at: u64,
    pub expires_at: Option<u64>,
    pub last_used_at: Option<u64>,
    #[serde(default)]
    pub active: bool,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ImageTokenListResponse {
    pub capabilities: ShareCapabilities,
    #[serde(default)]
    pub tokens: Vec<ImageTokenInfo>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ImageTokenCreatedResponse {
    pub token: String,
    pub token_info: ImageTokenInfo,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ImageUploadResponse {
    pub ok: bool,
    pub url: String,
    pub markdown: String,
    pub html: String,
    pub share: ShareLink,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MeResponse {
    pub user: UserInfo,
    pub usage: Usage,
    pub storage: String,
    #[serde(default)]
    pub shares: Option<ShareCapabilities>,
    pub webdav_url: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AuthResponse {
    pub token: String,
    pub user: UserInfo,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LibraryInfo {
    pub id: String,
    pub name: String,
    pub head: Option<String>,
    pub seq: u64,
    pub bytes: u64,
    pub files: u64,
    #[serde(default)]
    pub dirs: u64,
    #[serde(default)]
    pub finder_items: Option<u64>,
    pub created: u64,
    pub updated: u64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChangedFile {
    pub path: String,
    pub before: Option<String>,
    pub sha: Option<String>,
    pub size: u64,
    pub mtime: Option<u64>,
    pub chunks: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ChangesHead {
    pub head: Head,
    pub to: Option<String>,
    pub changes: Option<Vec<ChangedFile>>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct DirListResponse {
    pub path: String,
    pub head: Head,
    pub items: Vec<Item>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SearchItem {
    pub path: String,
    pub name: String,
    pub kind: ItemKind,
    pub sha: String,
    pub size: Option<u64>,
    pub mtime: Option<u64>,
    pub chunks: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct SearchResponse {
    pub path: String,
    pub query: String,
    pub head: Head,
    pub items: Vec<SearchItem>,
    #[serde(default)]
    pub truncated: bool,
}

/// Join a cloud folder path (`""` for root) and an entry name using `/`.
pub fn join_remote_path(dir: &str, name: &str) -> String {
    let dir = dir.trim_matches('/');
    let name = name.trim_matches('/');
    if dir.is_empty() {
        name.to_string()
    } else if name.is_empty() {
        dir.to_string()
    } else {
        format!("{dir}/{name}")
    }
}

/// Return the parent directory of a cloud path, or `""` for root-level entries.
pub fn parent_remote_path(path: &str) -> String {
    match path.trim_matches('/').rsplit_once('/') {
        Some((parent, _)) => parent.to_string(),
        None => String::new(),
    }
}

/// Pick a non-colliding local path inside `dir` (e.g. `report (1).pdf`) so downloads
/// never silently overwrite an existing file in the user's download folder.
pub fn unique_local_path(dir: &Path, name: &str) -> PathBuf {
    let candidate = dir.join(name);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (name, None),
    };
    for i in 1..10_000u32 {
        let next_name = match ext {
            Some(e) => format!("{stem} ({i}).{e}"),
            None => format!("{stem} ({i})"),
        };
        let next = dir.join(next_name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{name}-{}", uuid::Uuid::new_v4().simple()))
}

fn is_ignored_upload_name(name: &str) -> bool {
    name == ".DS_Store" || name == "Thumbs.db" || name.starts_with(".cloudcove-tmp-")
}

#[derive(Debug)]
pub enum MoveOutcome {
    Moved(Head),
    HeadMoved(Head),
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    error: ApiErrBody,
}

#[derive(Deserialize)]
struct ApiErrBody {
    code: String,
    message: String,
    head: Option<Head>,
}

#[derive(Clone)]
pub struct ApiClient {
    http: Client,
    transfer_http: Client,
    base_url: String,
    token: Option<String>,
    accept_language: Option<String>,
    transfer_counter: Option<Arc<TransferCounter>>,
}

impl ApiClient {
    pub fn new(base_url: &str, token: Option<String>) -> Result<Self> {
        let http = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(120))
            .build()?;
        let transfer_http = Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .build()?;
        Ok(Self {
            http,
            transfer_http,
            base_url: base_url.trim_end_matches('/').to_string(),
            token,
            accept_language: None,
            transfer_counter: None,
        })
    }

    pub fn with_language(mut self, lang: impl Into<String>) -> Self {
        let l = lang.into();
        self.accept_language = if l.trim().is_empty() { None } else { Some(l) };
        self
    }

    pub fn with_transfer_counter(mut self, counter: Arc<TransferCounter>) -> Self {
        self.transfer_counter = Some(counter);
        self
    }

    pub fn transfer_counter(&self) -> Option<&Arc<TransferCounter>> {
        self.transfer_counter.as_ref()
    }

    async fn send_download_with_timeout(
        &self,
        req: reqwest::RequestBuilder,
        timeout: Duration,
    ) -> Result<reqwest::Response> {
        let resp = tokio::time::timeout(timeout, req.send())
            .await
            .map_err(|_| {
                anyhow!(self.msg(
                    "Download stalled (no response headers for 60s)",
                    "下载超时（等待服务器响应超过 60 秒）",
                ))
            })??;
        Ok(resp)
    }

    async fn send_download(&self, req: reqwest::RequestBuilder) -> Result<reqwest::Response> {
        self.send_download_with_timeout(req, DOWNLOAD_IDLE_TIMEOUT)
            .await
    }

    async fn read_metered_bytes(&self, resp: reqwest::Response) -> Result<Vec<u8>> {
        let expected_len = resp.content_length();
        let mut out = match expected_len {
            Some(len) if len <= 64 * 1024 * 1024 => Vec::with_capacity(len as usize),
            _ => Vec::new(),
        };
        let mut stream = resp.bytes_stream();
        while let Some(chunk) = tokio::time::timeout(DOWNLOAD_IDLE_TIMEOUT, stream.next())
            .await
            .map_err(|_| anyhow!(self.msg("Download stalled (no data received for 60s)", "下载超时（连续 60 秒未收到数据）")))?
        {
            let bytes = chunk?;
            if let Some(counter) = &self.transfer_counter {
                counter.add_downloaded(bytes.len() as u64);
            }
            out.extend_from_slice(&bytes);
        }
        if let Some(len) = expected_len
            && out.len() as u64 != len
        {
            bail!(
                "{} ({} != {})",
                self.msg("Download length mismatch", "下载内容长度不一致"),
                out.len(),
                len
            );
        }
        Ok(out)
    }

    fn verify_object(&self, sha: &str, kind: Kind, bytes: &[u8]) -> Result<()> {
        let actual = object_sha(kind, bytes);
        if actual != sha {
            bail!(
                "{} (expected {sha}, got {actual})",
                self.msg("Downloaded object checksum mismatch", "下载对象校验失败（SHA-256 不一致）")
            );
        }
        Ok(())
    }

    fn is_zh(&self) -> bool {
        self.accept_language
            .as_deref()
            .map(|s| s.to_ascii_lowercase().starts_with("zh"))
            .unwrap_or(false)
    }

    fn msg(&self, en: &'static str, zh: &'static str) -> &'static str {
        if self.is_zh() { zh } else { en }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    fn req(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self.http.request(method, format!("{}{path}", self.base_url));
        if let Some(tok) = &self.token {
            r = r.bearer_auth(tok);
        }
        if let Some(lang) = &self.accept_language {
            r = r.header(reqwest::header::ACCEPT_LANGUAGE, lang);
        }
        r
    }

    fn transfer_req(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self
            .transfer_http
            .request(method, format!("{}{path}", self.base_url));
        if let Some(tok) = &self.token {
            r = r.bearer_auth(tok);
        }
        if let Some(lang) = &self.accept_language {
            r = r.header(reqwest::header::ACCEPT_LANGUAGE, lang);
        }
        r
    }

    async fn parse_error(resp: reqwest::Response) -> anyhow::Error {
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if let Ok(env) = serde_json::from_str::<ErrorEnvelope>(&text) {
            return anyhow!("{} ({}): {}", env.error.code, status.as_u16(), env.error.message);
        }
        anyhow!("HTTP {}: {}", status.as_u16(), text)
    }

    pub async fn login(
        base_url: &str,
        username: &str,
        password: &str,
        device_id: &str,
        device_name: &str,
    ) -> Result<AuthResponse> {
        Self::login_with_lang(base_url, username, password, device_id, device_name, None).await
    }

    pub async fn login_with_lang(
        base_url: &str,
        username: &str,
        password: &str,
        device_id: &str,
        device_name: &str,
        accept_language: Option<&str>,
    ) -> Result<AuthResponse> {
        let mut client = Self::new(base_url, None)?;
        if let Some(lang) = accept_language {
            client = client.with_language(lang);
        }
        let resp = client
            .req(Method::POST, "/v1/auth/login")
            .json(&serde_json::json!({
                "username": username,
                "password": password,
                "kind": "client",
                "device_id": device_id,
                "device_name": device_name,
            }))
            .send()
            .await
            .context(client.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn register(
        base_url: &str,
        username: &str,
        password: &str,
        display_name: &str,
        device_id: &str,
        device_name: &str,
    ) -> Result<AuthResponse> {
        Self::register_with_lang(
            base_url,
            username,
            password,
            display_name,
            device_id,
            device_name,
            None,
        )
        .await
    }

    pub async fn register_with_lang(
        base_url: &str,
        username: &str,
        password: &str,
        display_name: &str,
        device_id: &str,
        device_name: &str,
        accept_language: Option<&str>,
    ) -> Result<AuthResponse> {
        let mut client = Self::new(base_url, None)?;
        if let Some(lang) = accept_language {
            client = client.with_language(lang);
        }
        let resp = client
            .req(Method::POST, "/v1/auth/register")
            .json(&serde_json::json!({
                "username": username,
                "password": password,
                "display_name": display_name,
                "kind": "client",
                "device_id": device_id,
                "device_name": device_name,
            }))
            .send()
            .await
            .context(client.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn logout(&self) -> Result<()> {
        let _ = self.req(Method::POST, "/v1/auth/logout").send().await;
        Ok(())
    }

    pub async fn change_password(&self, old_password: &str, new_password: &str) -> Result<()> {
        let resp = self
            .req(Method::POST, "/v1/auth/password")
            .json(&serde_json::json!({
                "old_password": old_password,
                "new_password": new_password,
            }))
            .send()
            .await
            .context(self.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(())
    }

    pub async fn list_shares(
        &self,
        library_id: Option<&str>,
        path: Option<&str>,
    ) -> Result<ShareListResponse> {
        let mut req = self.req(Method::GET, "/v1/shares");
        if let (Some(lib), Some(p)) = (library_id, path) {
            req = req.query(&[("library_id", lib), ("path", p)]);
        }
        let resp = req
            .send()
            .await
            .context(self.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn create_share(
        &self,
        library_id: &str,
        path: &str,
        expires_in_seconds: Option<u64>,
        download: bool,
    ) -> Result<ShareLink> {
        let resp = self
            .req(Method::POST, "/v1/shares")
            .json(&serde_json::json!({
                "library_id": library_id,
                "path": path,
                "expires_in_seconds": expires_in_seconds,
                "download": download,
            }))
            .send()
            .await
            .context(self.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        let out: ShareSingleResponse = resp.json().await?;
        Ok(out.share)
    }

    pub async fn revoke_share(&self, id: &str) -> Result<()> {
        let resp = self
            .req(Method::DELETE, &format!("/v1/shares/{id}"))
            .send()
            .await
            .context(self.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(())
    }

    pub async fn list_image_tokens(&self) -> Result<ImageTokenListResponse> {
        let resp = self
            .req(Method::GET, "/v1/image-tokens")
            .send()
            .await
            .context(self.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn create_image_token(
        &self,
        name: &str,
        library_id: &str,
        prefix: &str,
        expires_in_seconds: Option<u64>,
    ) -> Result<ImageTokenCreatedResponse> {
        let resp = self
            .req(Method::POST, "/v1/image-tokens")
            .json(&serde_json::json!({
                "name": name,
                "library_id": library_id,
                "prefix": prefix,
                "expires_in_seconds": expires_in_seconds,
            }))
            .send()
            .await
            .context(self.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn revoke_image_token(&self, id: &str) -> Result<()> {
        let resp = self
            .req(Method::DELETE, &format!("/v1/image-tokens/{id}"))
            .send()
            .await
            .context(self.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(())
    }

    pub async fn upload_image_file(
        &self,
        local_path: &Path,
        library_id: &str,
        prefix: &str,
        expires_in_seconds: Option<u64>,
    ) -> Result<ImageUploadResponse> {
        let bytes = tokio::fs::read(local_path).await.with_context(|| {
            format!(
                "{}: {}",
                self.msg("Failed to read image file", "读取图片文件失败"),
                local_path.display()
            )
        })?;
        let filename = local_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("image.png")
            .to_string();
        let mime = image_mime_for_filename(&filename);
        let mut query: Vec<(&str, String)> = vec![
            ("library_id", library_id.to_string()),
            ("filename", filename),
        ];
        if !prefix.trim().is_empty() {
            query.push(("prefix", prefix.trim().to_string()));
        }
        if let Some(secs) = expires_in_seconds {
            query.push(("expires_in_seconds", secs.to_string()));
        }
        let resp = self
            .req(Method::POST, "/v1/images/upload")
            .query(&query)
            .header(reqwest::header::CONTENT_TYPE, mime)
            .body(bytes)
            .send()
            .await
            .context(self.msg("Failed to connect to server", "连接服务器失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn me(&self) -> Result<MeResponse> {
        let resp = self.req(Method::GET, "/v1/me").send().await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn storage_detail(&self) -> Result<StorageDetail> {
        let resp = self.req(Method::GET, "/v1/me/storage").send().await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn run_gc(&self, grace_ms: u64, clear_history: bool) -> Result<GcResponse> {
        let resp = self
            .req(Method::POST, "/v1/me/gc")
            .json(&serde_json::json!({
                "grace_ms": grace_ms,
                "clear_history": clear_history,
            }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn clear_library_history(&self, library_id: &str) -> Result<GcResponse> {
        let resp = self
            .req(Method::POST, &format!("/v1/libraries/{library_id}/history/clear"))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn list_libraries(&self) -> Result<Vec<LibraryInfo>> {
        #[derive(Deserialize)]
        struct Wrap {
            libraries: Vec<LibraryInfo>,
        }
        let resp = self.req(Method::GET, "/v1/libraries").send().await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json::<Wrap>().await?.libraries)
    }

    pub async fn create_library(&self, name: &str) -> Result<LibraryInfo> {
        let resp = self
            .req(Method::POST, "/v1/libraries")
            .json(&serde_json::json!({ "name": name }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn get_head(&self, library_id: &str) -> Result<Head> {
        let resp = self
            .req(Method::GET, &format!("/v1/libraries/{library_id}/head"))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn missing_objects(&self, shas: &[String]) -> Result<Vec<String>> {
        #[derive(Deserialize)]
        struct Resp {
            missing: Vec<String>,
        }
        let mut all = Vec::new();
        for chunk in shas.chunks(900) {
            let resp = self
                .req(Method::POST, "/v1/objects/missing")
                .json(&serde_json::json!({ "shas": chunk }))
                .send()
                .await?;
            if !resp.status().is_success() {
                return Err(Self::parse_error(resp).await);
            }
            all.extend(resp.json::<Resp>().await?.missing);
        }
        Ok(all)
    }

    pub async fn put_object(&self, sha: &str, kind: Kind, bytes: Vec<u8>) -> Result<()> {
        let (len, body) = metered_body(bytes, self.transfer_counter.as_ref());
        let resp = self
            .transfer_req(Method::PUT, &format!("/v1/objects/{sha}"))
            .header(HEADER_OBJECT, kind.as_str())
            .header("Content-Type", "application/octet-stream")
            .header(reqwest::header::CONTENT_LENGTH, len)
            .body(body)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(())
    }

    pub async fn get_object(&self, sha: &str) -> Result<(Kind, Vec<u8>)> {
        let resp = self
            .send_download(self.transfer_req(Method::GET, &format!("/v1/objects/{sha}")))
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        let kind = resp
            .headers()
            .get(HEADER_OBJECT)
            .and_then(|v| v.to_str().ok())
            .and_then(Kind::parse)
            .unwrap_or(Kind::Blob);
        let bytes = self.read_metered_bytes(resp).await?;
        self.verify_object(sha, kind, &bytes)?;
        Ok((kind, bytes))
    }

    pub async fn upload_batch(&self, objects: &[(String, Kind, Vec<u8>)]) -> Result<()> {
        if objects.is_empty() {
            return Ok(());
        }
        let (len, body) = metered_body(encode_batch(objects), self.transfer_counter.as_ref());
        let resp = self
            .transfer_req(Method::POST, "/v1/objects/upload")
            .header("Content-Type", "application/octet-stream")
            .header(reqwest::header::CONTENT_LENGTH, len)
            .body(body)
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(())
    }

    pub async fn batch_download(&self, shas: &[String]) -> Result<Vec<(String, Kind, Vec<u8>)>> {
        if shas.is_empty() {
            return Ok(Vec::new());
        }
        let resp = self
            .send_download(
                self.transfer_req(Method::POST, "/v1/objects/batch")
                    .json(&serde_json::json!({ "shas": shas })),
            )
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        let bytes = self.read_metered_bytes(resp).await?;
        let objs = decode_batch(&bytes)?;
        for (sha, kind, data) in &objs {
            self.verify_object(sha, *kind, data)?;
        }
        Ok(objs)
    }

    pub async fn move_head(
        &self,
        library_id: &str,
        expect: Option<&str>,
        commit: &str,
    ) -> Result<MoveOutcome> {
        let resp = self
            .req(Method::POST, &format!("/v1/libraries/{library_id}/head"))
            .json(&serde_json::json!({ "expect": expect, "commit": commit }))
            .send()
            .await?;
        Self::parse_move_response(resp).await
    }

    pub async fn push_commit_framed(
        &self,
        library_id: &str,
        expect: Option<&str>,
        commit: &str,
        objects: &[(String, Kind, Vec<u8>)],
    ) -> Result<MoveOutcome> {
        #[derive(Serialize)]
        struct PushHead<'a> {
            expect: Option<&'a str>,
            commit: &'a str,
        }
        let (len, body) = metered_body(
            encode_framed(&PushHead { expect, commit }, objects),
            self.transfer_counter.as_ref(),
        );
        let resp = self
            .transfer_req(Method::POST, &format!("/v1/libraries/{library_id}/commit"))
            .header("Content-Type", "application/octet-stream")
            .header(reqwest::header::CONTENT_LENGTH, len)
            .body(body)
            .send()
            .await?;
        Self::parse_move_response(resp).await
    }

    async fn parse_move_response(resp: reqwest::Response) -> Result<MoveOutcome> {
        if resp.status().is_success() {
            return Ok(MoveOutcome::Moved(resp.json().await?));
        }
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if status == StatusCode::CONFLICT
            && let Ok(env) = serde_json::from_str::<ErrorEnvelope>(&text)
            && env.error.code == "head_moved"
            && let Some(head) = env.error.head
        {
            return Ok(MoveOutcome::HeadMoved(head));
        }
        if let Ok(env) = serde_json::from_str::<ErrorEnvelope>(&text) {
            bail!("{} ({}): {}", env.error.code, status.as_u16(), env.error.message);
        }
        bail!("HTTP {}: {}", status.as_u16(), text)
    }

    pub async fn pull_changes(
        &self,
        library_id: &str,
        from: Option<&str>,
        to: Option<&str>,
    ) -> Result<(ChangesHead, Vec<(String, Kind, Vec<u8>)>)> {
        let resp = self
            .transfer_req(Method::POST, &format!("/v1/libraries/{library_id}/changes"))
            .json(&serde_json::json!({ "from": from, "to": to }))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        let bytes = self.read_metered_bytes(resp).await?;
        decode_framed(&bytes)
    }

    // ---- Cloud drive browsing, download, upload, rename & delete (`/v1/libraries/:id/fs/*`) ----

    pub async fn list_dir(&self, library_id: &str, path: &str) -> Result<DirListResponse> {
        let resp = self
            .req(Method::GET, &format!("/v1/libraries/{library_id}/fs/list"))
            .query(&[("path", path)])
            .send()
            .await
            .context(self.msg("Failed to list remote directory", "请求云端目录失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn search_entries(
        &self,
        library_id: &str,
        path: &str,
        query: &str,
        limit: usize,
    ) -> Result<SearchResponse> {
        let limit_str = limit.to_string();
        let resp = self
            .req(Method::GET, &format!("/v1/libraries/{library_id}/fs/search"))
            .query(&[("q", query), ("path", path), ("limit", &limit_str)])
            .send()
            .await
            .context(self.msg("Failed to search cloud files", "搜索云端文件失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json().await?)
    }

    pub async fn create_dir(&self, library_id: &str, path: &str, recursive: bool) -> Result<Head> {
        #[derive(Deserialize)]
        struct Resp {
            head: Head,
        }
        let resp = self
            .req(Method::POST, &format!("/v1/libraries/{library_id}/fs/mkdir"))
            .json(&serde_json::json!({ "path": path, "recursive": recursive }))
            .send()
            .await
            .context(self.msg("Failed to create remote directory", "创建云端目录失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json::<Resp>().await?.head)
    }

    pub async fn rename_entry(
        &self,
        library_id: &str,
        from: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<Head> {
        self.move_entry(library_id, from, None, to, overwrite).await
    }

    pub async fn move_entry(
        &self,
        library_id: &str,
        from: &str,
        to_library_id: Option<&str>,
        to: &str,
        overwrite: bool,
    ) -> Result<Head> {
        #[derive(Deserialize)]
        struct Resp {
            head: Head,
        }
        let mut body = serde_json::json!({ "from": from, "to": to, "overwrite": overwrite });
        if let Some(dst_lib) = to_library_id
            && dst_lib != library_id
        {
            body["to_library"] = serde_json::json!(dst_lib);
        }
        let resp = self
            .req(Method::POST, &format!("/v1/libraries/{library_id}/fs/move"))
            .json(&body)
            .send()
            .await
            .context(self.msg("Failed to move remote entry", "移动云端条目失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json::<Resp>().await?.head)
    }

    pub async fn delete_entry(&self, library_id: &str, path: &str) -> Result<Head> {
        #[derive(Deserialize)]
        struct Resp {
            head: Head,
        }
        let resp = self
            .req(Method::DELETE, &format!("/v1/libraries/{library_id}/fs/entry"))
            .query(&[("path", path)])
            .send()
            .await
            .context(self.msg("Failed to delete remote entry", "删除云端条目失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json::<Resp>().await?.head)
    }

    /// Stream a single remote file to `local_dest` atomically via a same-directory temp file.
    pub async fn download_file_to(
        &self,
        library_id: &str,
        remote_path: &str,
        local_dest: &Path,
    ) -> Result<u64> {
        if let Some(parent) = local_dest.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .with_context(|| format!("{}: {}", self.msg("Failed to create local directory", "创建本地目录失败"), parent.display()))?;
        }
        let resp = self
            .send_download(
                self.transfer_req(Method::GET, &format!("/v1/libraries/{library_id}/fs/file"))
                    .query(&[("path", remote_path), ("download", "1")]),
            )
            .await
            .context(self.msg("Failed to start file download", "发起文件下载失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }

        let tmp = local_dest.with_file_name(format!(
            ".cloudcove-tmp-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let write_res: Result<u64> = async {
            let mut file = tokio::fs::File::create(&tmp)
                .await
                .with_context(|| format!("{}: {}", self.msg("Failed to create temp file", "创建临时文件失败"), tmp.display()))?;
            let mut stream = resp.bytes_stream();
            let mut written = 0u64;
            while let Some(chunk) = tokio::time::timeout(DOWNLOAD_IDLE_TIMEOUT, stream.next())
                .await
                .map_err(|_| {
                    anyhow!(self.msg(
                        "Download stalled (no data received for 60s)",
                        "下载超时（连续 60 秒未收到数据）",
                    ))
                })?
            {
                let bytes = chunk.context(self.msg("Failed to read download stream", "读取下载数据流失败"))?;
                file.write_all(&bytes)
                    .await
                    .context(self.msg("Failed to write local file", "写入本地文件失败"))?;
                written += bytes.len() as u64;
            }
            file.flush()
                .await
                .context(self.msg("Failed to flush local file", "刷新本地文件缓冲失败"))?;
            Ok(written)
        }
        .await;

        match write_res {
            Ok(written) => {
                #[cfg(windows)]
                if local_dest.exists() {
                    let _ = tokio::fs::remove_file(local_dest).await;
                }
                if let Err(err) = tokio::fs::rename(&tmp, local_dest).await {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return Err(err).with_context(|| {
                        format!(
                            "{}: {}",
                            self.msg("Failed to save file", "保存文件失败"),
                            local_dest.display()
                        )
                    });
                }
                Ok(written)
            }
            Err(err) => {
                let _ = tokio::fs::remove_file(&tmp).await;
                Err(err)
            }
        }
    }

    /// Recursively download a remote directory into `local_dest_dir`, preserving subfolders.
    pub async fn download_dir_to<F>(
        &self,
        library_id: &str,
        remote_dir: &str,
        local_dest_dir: &Path,
        mut on_progress: F,
    ) -> Result<usize>
    where
        F: FnMut(&str),
    {
        tokio::fs::create_dir_all(local_dest_dir)
            .await
            .with_context(|| {
                format!(
                    "{}: {}",
                    self.msg("Failed to create local directory", "创建本地目录失败"),
                    local_dest_dir.display()
                )
            })?;

        let mut queue = VecDeque::new();
        queue.push_back((remote_dir.trim_matches('/').to_string(), local_dest_dir.to_path_buf()));
        let mut downloaded_files = 0usize;

        while let Some((cur_remote, cur_local)) = queue.pop_front() {
            let listing = self.list_dir(library_id, &cur_remote).await?;
            for item in listing.items {
                if !valid_name(&item.name) {
                    continue;
                }
                let child_remote = join_remote_path(&cur_remote, &item.name);
                let child_local = cur_local.join(&item.name);
                match item.kind {
                    ItemKind::Dir => {
                        tokio::fs::create_dir_all(&child_local).await?;
                        queue.push_back((child_remote, child_local));
                    }
                    ItemKind::File => {
                        on_progress(&child_remote);
                        self.download_file_to(library_id, &child_remote, &child_local)
                            .await?;
                        downloaded_files += 1;
                    }
                }
            }
        }
        Ok(downloaded_files)
    }

    /// Upload a local file to `remote_path`.
    /// Files <= 32 MiB use `PUT /fs/file`; larger files are automatically sliced into 8 MiB
    /// content-addressed chunks with server deduplication and committed via `POST /fs/file`.
    pub async fn upload_file(
        &self,
        library_id: &str,
        remote_path: &str,
        local_path: &Path,
        create_parents: bool,
    ) -> Result<Head> {
        #[derive(Deserialize)]
        struct Resp {
            head: Head,
        }

        let meta = tokio::fs::metadata(local_path)
            .await
            .with_context(|| {
                format!(
                    "{}: {}",
                    self.msg("Failed to read file metadata", "无法读取文件信息"),
                    local_path.display()
                )
            })?;
        if !meta.is_file() {
            bail!(
                "{}: {}",
                self.msg("Target is not a regular file", "目标不是普通文件"),
                local_path.display()
            );
        }
        let size = meta.len();

        if size <= CHUNK_THRESHOLD {
            let bytes = tokio::fs::read(local_path)
                .await
                .with_context(|| {
                    format!(
                        "{}: {}",
                        self.msg("Failed to read local file", "读取本地文件失败"),
                        local_path.display()
                    )
                })?;
            let mut query = vec![("path", remote_path)];
            if create_parents {
                query.push(("parents", "1"));
            }
            let resp = self
                .transfer_req(Method::PUT, &format!("/v1/libraries/{library_id}/fs/file"))
                .query(&query)
                .header("Content-Type", "application/octet-stream")
                .body(bytes)
                .send()
                .await
                .context(self.msg("Failed to upload file", "上传文件失败"))?;
            if !resp.status().is_success() {
                return Err(Self::parse_error(resp).await);
            }
            return Ok(resp.json::<Resp>().await?.head);
        }

        // Large file (> 32 MiB): stream-hash into 8 MiB chunks, deduplicate via `/objects/missing`,
        // upload only missing chunks + manifest, then commit with `POST /fs/file`.
        let mut file = tokio::fs::File::open(local_path)
            .await
            .with_context(|| {
                format!(
                    "{}: {}",
                    self.msg("Failed to open local file", "打开本地文件失败"),
                    local_path.display()
                )
            })?;
        let mut whole = BlobHasher::new();
        let mut chunk_shas = Vec::new();
        let mut offset_by_sha: HashMap<String, (u64, usize)> = HashMap::new();
        let mut buf = vec![0u8; CHUNK_SIZE];
        let mut offset = 0u64;

        loop {
            let mut filled = 0usize;
            while filled < CHUNK_SIZE {
                let n = file.read(&mut buf[filled..]).await?;
                if n == 0 {
                    break;
                }
                filled += n;
            }
            if filled == 0 {
                break;
            }
            let slice = &buf[..filled];
            whole.update(slice);
            let sha = object_sha(Kind::Blob, slice);
            chunk_shas.push(sha.clone());
            offset_by_sha.entry(sha).or_insert((offset, filled));
            offset += filled as u64;
        }

        let unique_shas: Vec<String> = offset_by_sha.keys().cloned().collect();
        let missing: HashSet<String> = self.missing_objects(&unique_shas).await?.into_iter().collect();

        for sha in missing {
            let Some(&(pos, len)) = offset_by_sha.get(&sha) else {
                continue;
            };
            file.seek(std::io::SeekFrom::Start(pos)).await?;
            let mut chunk_buf = vec![0u8; len];
            file.read_exact(&mut chunk_buf).await?;
            self.put_object(&sha, Kind::Blob, chunk_buf).await?;
        }

        let manifest = Chunks {
            size,
            sha: whole.finalize(),
            chunks: chunk_shas,
            chunk_size: None,
        };
        let manifest_bytes = encode_chunks(&manifest);
        let manifest_sha = object_sha(Kind::Chunks, &manifest_bytes);
        self.put_object(&manifest_sha, Kind::Chunks, manifest_bytes).await?;

        let resp = self
            .req(Method::POST, &format!("/v1/libraries/{library_id}/fs/file"))
            .json(&serde_json::json!({
                "path": remote_path,
                "chunks": manifest_sha,
                "parents": create_parents,
            }))
            .send()
            .await
            .context(self.msg("Failed to commit chunked file", "提交分块文件失败"))?;
        if !resp.status().is_success() {
            return Err(Self::parse_error(resp).await);
        }
        Ok(resp.json::<Resp>().await?.head)
    }

    /// Recursively upload a local directory into `remote_dir` (creating `remote_dir` itself).
    pub async fn upload_dir<F>(
        &self,
        library_id: &str,
        remote_dir: &str,
        local_dir: &Path,
        mut on_progress: F,
    ) -> Result<usize>
    where
        F: FnMut(&str),
    {
        if !local_dir.is_dir() {
            bail!(
                "{}: {}",
                self.msg("Target is not a directory", "目标不是文件夹"),
                local_dir.display()
            );
        }
        let remote_root = remote_dir.trim_matches('/').to_string();
        if !remote_root.is_empty() {
            self.create_dir(library_id, &remote_root, true).await?;
        }

        let mut queue = VecDeque::new();
        queue.push_back((local_dir.to_path_buf(), remote_root));
        let mut uploaded_files = 0usize;

        while let Some((cur_local, cur_remote)) = queue.pop_front() {
            let mut rd = tokio::fs::read_dir(&cur_local)
                .await
                .with_context(|| {
                    format!(
                        "{}: {}",
                        self.msg("Failed to read local directory", "读取本地目录失败"),
                        cur_local.display()
                    )
                })?;
            let mut entries = Vec::new();
            while let Some(entry) = rd.next_entry().await? {
                entries.push(entry);
            }
            entries.sort_by_key(|e| e.file_name());

            for entry in entries {
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if !valid_name(&name) || is_ignored_upload_name(&name) {
                    continue;
                }
                let Ok(ft) = entry.file_type().await else {
                    continue;
                };
                if ft.is_symlink() {
                    continue;
                }
                let child_remote = join_remote_path(&cur_remote, &name);
                if ft.is_dir() {
                    self.create_dir(library_id, &child_remote, true).await?;
                    queue.push_back((entry.path(), child_remote));
                } else if ft.is_file() {
                    on_progress(&child_remote);
                    self.upload_file(library_id, &child_remote, &entry.path(), true)
                        .await?;
                    uploaded_files += 1;
                }
            }
        }
        Ok(uploaded_files)
    }
}

pub fn picgo_config_json(server_url: &str, token: &str) -> String {
    let base = server_url.trim_end_matches('/');
    let custom_header = serde_json::json!({
        "Authorization": format!("Bearer {token}"),
    })
    .to_string();
    serde_json::to_string_pretty(&serde_json::json!({
        "url": format!("{base}/v1/images/upload"),
        "paramName": "file",
        "jsonPath": "url",
        "customHeader": custom_header,
    }))
    .unwrap_or_default()
}

pub fn image_mime_for_filename(filename: &str) -> &'static str {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_path_helpers() {
        assert_eq!(join_remote_path("", "docs"), "docs");
        assert_eq!(join_remote_path("docs", "a.txt"), "docs/a.txt");
        assert_eq!(join_remote_path("/docs/2026/", "/a.txt/"), "docs/2026/a.txt");
        assert_eq!(parent_remote_path("a.txt"), "");
        assert_eq!(parent_remote_path("docs/2026/a.txt"), "docs/2026");
        assert_eq!(parent_remote_path(""), "");
    }

    #[test]
    fn unique_local_path_avoids_overwrite() {
        let dir = tempfile::tempdir().unwrap();
        let p0 = unique_local_path(dir.path(), "report.pdf");
        assert_eq!(p0, dir.path().join("report.pdf"));

        std::fs::write(&p0, b"first").unwrap();
        let p1 = unique_local_path(dir.path(), "report.pdf");
        assert_eq!(p1, dir.path().join("report (1).pdf"));

        std::fs::write(&p1, b"second").unwrap();
        let p2 = unique_local_path(dir.path(), "report.pdf");
        assert_eq!(p2, dir.path().join("report (2).pdf"));

        let no_ext = dir.path().join("README");
        std::fs::write(&no_ext, b"x").unwrap();
        assert_eq!(
            unique_local_path(dir.path(), "README"),
            dir.path().join("README (1)")
        );
    }

    #[tokio::test]
    async fn cloud_fs_endpoints_roundtrip() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            for _ in 0..5 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut req_line = String::new();
                reader.read_line(&mut req_line).await.unwrap();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body).await.unwrap();
                }

                let (status, ctype, resp_body): (&str, &str, Vec<u8>) =
                    if req_line.starts_with("GET /v1/libraries/l_1/fs/list?") {
                        (
                            "200 OK",
                            "application/json",
                            serde_json::json!({
                                "path": "docs",
                                "head": { "commit": null, "seq": 1 },
                                "items": [{
                                    "name": "hello.txt",
                                    "kind": "file",
                                    "sha": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                                    "size": 5,
                                    "mtime": 1700000000000u64
                                }]
                            })
                            .to_string()
                            .into_bytes(),
                        )
                    } else if req_line.starts_with("PUT /v1/libraries/l_1/fs/file?") {
                        assert_eq!(body, b"hello cloud");
                        (
                            "201 Created",
                            "application/json",
                            serde_json::json!({ "ok": true, "head": { "commit": null, "seq": 2 } })
                                .to_string()
                                .into_bytes(),
                        )
                    } else if req_line.starts_with("POST /v1/libraries/l_1/fs/move ") {
                        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
                        assert_eq!(parsed["from"], "docs/hello.txt");
                        assert_eq!(parsed["to"], "docs/renamed.txt");
                        assert_eq!(parsed["overwrite"], false);
                        (
                            "200 OK",
                            "application/json",
                            serde_json::json!({ "ok": true, "head": { "commit": null, "seq": 3 } })
                                .to_string()
                                .into_bytes(),
                        )
                    } else if req_line.starts_with("GET /v1/libraries/l_1/fs/file?") {
                        (
                            "200 OK",
                            "application/octet-stream",
                            b"hello cloud".to_vec(),
                        )
                    } else if req_line.starts_with("DELETE /v1/libraries/l_1/fs/entry?") {
                        (
                            "200 OK",
                            "application/json",
                            serde_json::json!({ "ok": true, "head": { "commit": null, "seq": 4 } })
                                .to_string()
                                .into_bytes(),
                        )
                    } else {
                        panic!("unexpected request: {req_line}");
                    };

                let mut stream = reader.into_inner();
                let header = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    resp_body.len()
                );
                stream.write_all(header.as_bytes()).await.unwrap();
                stream.write_all(&resp_body).await.unwrap();
            }
        });

        let api = ApiClient::new(&format!("http://{addr}"), Some("tok".into())).unwrap();

        // 1. list_dir
        let list = api.list_dir("l_1", "docs").await.unwrap();
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].name, "hello.txt");

        // 2. upload_file
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src.txt");
        std::fs::write(&src, b"hello cloud").unwrap();
        let h2 = api.upload_file("l_1", "docs/hello.txt", &src, true).await.unwrap();
        assert_eq!(h2.seq, 2);

        // 3. rename_entry
        let h3 = api
            .rename_entry("l_1", "docs/hello.txt", "docs/renamed.txt", false)
            .await
            .unwrap();
        assert_eq!(h3.seq, 3);

        // 4. download_file_to
        let dst = tmp.path().join("downloads").join("renamed.txt");
        let n = api.download_file_to("l_1", "docs/renamed.txt", &dst).await.unwrap();
        assert_eq!(n, 11);
        assert_eq!(std::fs::read(&dst).unwrap(), b"hello cloud");

        // 5. delete_entry
        let h4 = api.delete_entry("l_1", "docs/renamed.txt").await.unwrap();
        assert_eq!(h4.seq, 4);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn metered_put_and_get_object_update_transfer_counter() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let payload = vec![b'x'; 150 * 1024]; // > 64 KiB to exercise multi-chunk metered_body
        let expected = payload.clone();

        let server = tokio::spawn(async move {
            for _ in 0..2 {
                let (stream, _) = listener.accept().await.unwrap();
                let mut reader = BufReader::new(stream);
                let mut req_line = String::new();
                reader.read_line(&mut req_line).await.unwrap();
                let mut content_len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).await.unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some((k, v)) = line.split_once(':')
                        && k.eq_ignore_ascii_case("content-length")
                    {
                        content_len = v.trim().parse().unwrap_or(0);
                    }
                }
                let mut body = vec![0u8; content_len];
                if content_len > 0 {
                    reader.read_exact(&mut body).await.unwrap();
                }

                let mut stream = reader.into_inner();
                if req_line.starts_with("PUT /v1/objects/") {
                    assert_eq!(body.len(), expected.len());
                    let resp = "HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}";
                    stream.write_all(resp.as_bytes()).await.unwrap();
                } else if req_line.starts_with("GET /v1/objects/") {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nCloudCove-Object: blob\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        expected.len()
                    );
                    stream.write_all(header.as_bytes()).await.unwrap();
                    stream.write_all(&expected).await.unwrap();
                } else {
                    panic!("unexpected request: {req_line}");
                }
            }
        });

        let counter = Arc::new(TransferCounter::default());
        let api = ApiClient::new(&format!("http://{addr}"), Some("tok".into()))
            .unwrap()
            .with_transfer_counter(counter.clone());

        let sha = object_sha(Kind::Blob, &payload);
        api.put_object(&sha, Kind::Blob, payload.clone())
            .await
            .unwrap();
        let (kind, downloaded) = api.get_object(&sha).await.unwrap();
        assert_eq!(kind, Kind::Blob);
        assert_eq!(downloaded.len(), payload.len());

        let (up, down) = counter.snapshot();
        assert_eq!(up, payload.len() as u64);
        assert_eq!(down, payload.len() as u64);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn search_entries_queries_fs_search_endpoint() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(stream);
            let mut req_line = String::new();
            reader.read_line(&mut req_line).await.unwrap();
            assert!(req_line.starts_with("GET /v1/libraries/l_1/fs/search?"));
            assert!(req_line.contains("q=report"));
            assert!(req_line.contains("path=docs"));
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
            }
            let body = serde_json::json!({
                "path": "docs",
                "query": "report",
                "head": { "commit": null, "seq": 1 },
                "items": [{
                    "path": "docs/2026/Report.pdf",
                    "name": "Report.pdf",
                    "kind": "file",
                    "sha": "a".repeat(64),
                    "size": 42,
                    "mtime": 1000
                }],
                "truncated": false
            })
            .to_string();
            let mut stream = reader.into_inner();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
        });

        let api = ApiClient::new(&format!("http://{addr}"), Some("tok".into())).unwrap();
        let res = api.search_entries("l_1", "docs", "report", 50).await.unwrap();
        assert_eq!(res.items.len(), 1);
        assert_eq!(res.items[0].path, "docs/2026/Report.pdf");
        assert!(!res.truncated);

        server.await.unwrap();
    }

    #[tokio::test]
    async fn send_download_times_out_when_server_never_sends_headers() {
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let _server = tokio::spawn(async move {
            // Accept TCP connection and intentionally hold it open without responding.
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(5)).await;
        });

        let api = ApiClient::new(&format!("http://{addr}"), Some("tok".into()))
            .unwrap()
            .with_language("zh-CN");
        let req = api.transfer_req(Method::GET, "/v1/objects/test");
        let err = api
            .send_download_with_timeout(req, Duration::from_millis(120))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("下载超时"), "unexpected error: {err}");
    }

    #[tokio::test]
    async fn get_object_rejects_corrupted_sha() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let expected_sha = object_sha(Kind::Blob, b"good data");

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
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
            let body = b"bad! data";
            let mut stream = reader.into_inner();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nCloudCove-Object: blob\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(resp.as_bytes()).await.unwrap();
            stream.write_all(body).await.unwrap();
        });

        let api = ApiClient::new(&format!("http://{addr}"), Some("tok".into()))
            .unwrap()
            .with_language("zh-CN");
        let err = api.get_object(&expected_sha).await.unwrap_err();
        assert!(err.to_string().contains("SHA-256"), "unexpected error: {err}");
        server.await.unwrap();
    }
}
