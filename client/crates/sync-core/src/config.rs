//! Persistent configuration and per-binding three-way sync baseline state.
//! Stored outside user sync folders (macOS: `~/Library/Application Support/CloudCove`,
//! Windows: `%APPDATA%\CloudCove`, overridable via `CLOUDCOVE_CONFIG_DIR`).

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum SyncMode {
    #[default]
    Bidirectional,
    UploadOnly,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SyncBinding {
    pub library_id: String,
    pub library_name: String,
    pub local_dir: PathBuf,
    #[serde(default)]
    pub mode: SyncMode,
    #[serde(default)]
    pub paused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AccountConfig {
    pub server_url: String,
    pub username: String,
    pub display_name: String,
    pub token: String,
    pub device_id: String,
    pub device_name: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AppConfig {
    pub account: Option<AccountConfig>,
    #[serde(default)]
    pub bindings: Vec<SyncBinding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_dir: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    #[serde(default)]
    pub mac_display: bool,
}

/// Snapshot entry for one file at the last successful sync.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub sha: String,
    pub size: u64,
    pub mtime_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunks: Option<String>,
}

/// Three-way sync baseline persisted per linked library.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SyncState {
    pub base_commit: Option<String>,
    #[serde(default)]
    pub base_seq: u64,
    #[serde(default)]
    pub files: BTreeMap<String, FileEntry>,
    /// Empty or explicitly tracked directories relative paths (`a/b`).
    #[serde(default)]
    pub dirs: BTreeSet<String>,
    #[serde(default)]
    pub last_sync_ms: u64,
}

pub fn default_config_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("CLOUDCOVE_CONFIG_DIR")
        && !env_dir.trim().is_empty()
    {
        return PathBuf::from(env_dir);
    }
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("CloudCove")
}

pub fn default_device_name() -> String {
    hostname::get()
        .ok()
        .and_then(|s| s.into_string().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if cfg!(target_os = "macos") {
                "Mac".into()
            } else if cfg!(target_os = "windows") {
                "Windows".into()
            } else {
                "Desktop".into()
            }
        })
}

pub fn new_device_id() -> String {
    format!("dev-{}", uuid::Uuid::new_v4().simple())
}

/// Atomic file write via temp file in the same directory + replace.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("create parent dir {}", parent.display()))?;
    }
    let tmp = path.with_file_name(format!(".cloudcove-tmp-{}", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, bytes).with_context(|| format!("write temp file {}", tmp.display()))?;
    #[cfg(windows)]
    if path.exists() {
        let _ = std::fs::remove_file(path);
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("rename into {}", path.display()));
    }
    Ok(())
}

impl AppConfig {
    pub fn load(config_dir: &Path) -> Result<Self> {
        let path = config_dir.join("config.json");
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub fn save(&self, config_dir: &Path) -> Result<()> {
        let path = config_dir.join("config.json");
        let bytes = serde_json::to_vec_pretty(self)?;
        write_atomic(&path, &bytes)
    }
}

impl SyncState {
    fn state_path(config_dir: &Path, library_id: &str) -> PathBuf {
        config_dir.join("state").join(format!("{library_id}.json"))
    }

    pub fn load(config_dir: &Path, library_id: &str) -> Result<Self> {
        let path = Self::state_path(config_dir, library_id);
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read(&path).with_context(|| format!("read {}", path.display()))?;
        Ok(serde_json::from_slice(&raw)?)
    }

    pub fn save(&self, config_dir: &Path, library_id: &str) -> Result<()> {
        let path = Self::state_path(config_dir, library_id);
        let bytes = serde_json::to_vec_pretty(self)?;
        write_atomic(&path, &bytes)
    }

    pub fn remove(config_dir: &Path, library_id: &str) {
        let _ = std::fs::remove_file(Self::state_path(config_dir, library_id));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_config_persists_download_dir_and_stays_backwards_compatible() {
        let dir = tempfile::tempdir().unwrap();
        // Old config without `download_dir`
        std::fs::write(dir.path().join("config.json"), r#"{"account":null,"bindings":[]}"#)
            .unwrap();
        let mut cfg = AppConfig::load(dir.path()).unwrap();
        assert_eq!(cfg.download_dir, None);
        assert_eq!(cfg.language, None);

        cfg.download_dir = Some(PathBuf::from("/tmp/cloudcove-downloads"));
        cfg.language = Some("zh".to_string());
        cfg.save(dir.path()).unwrap();

        let reloaded = AppConfig::load(dir.path()).unwrap();
        assert_eq!(
            reloaded.download_dir,
            Some(PathBuf::from("/tmp/cloudcove-downloads"))
        );
        assert_eq!(reloaded.language.as_deref(), Some("zh"));
    }
}
