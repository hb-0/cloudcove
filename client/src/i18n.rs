//! Lightweight i18n module for CloudCove desktop client & CLI.
//! Defaults to matching OS preferred languages (`zh*` -> Chinese, `en*` -> English),
//! falling back to English when unmatched.

use cloudcove_sync_core::manager::{
    ActiveTransfer, ManagerLogKind, SyncFileAction, SyncSpeedStats, SyncTriggerKind,
    TransferDirection,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    En,
    Zh,
}

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Zh => "zh",
        }
    }

    pub fn accept_language(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::Zh => "zh-CN",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Lang::En => Lang::Zh,
            Lang::Zh => Lang::En,
        }
    }

    /// Match a single BCP-47 / POSIX locale tag (e.g. `zh-Hans-CN`, `zh_TW.UTF-8`, `en-US`).
    pub fn from_tag(tag: &str) -> Option<Self> {
        let cleaned = tag.trim().split('.').next()?.split('@').next()?;
        let norm = cleaned.to_ascii_lowercase().replace('_', "-");
        let primary = norm.split('-').next()?;
        match primary {
            "zh" => Some(Lang::Zh),
            "en" => Some(Lang::En),
            _ => None,
        }
    }

    /// Match the first supported language from an ordered locale list, defaulting to English.
    pub fn from_locales<I, S>(locales: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        for loc in locales {
            if let Some(lang) = Self::from_tag(loc.as_ref()) {
                return lang;
            }
        }
        Lang::En
    }

    /// Detect language from the operating system's preferred language list; defaults to English.
    pub fn detect_system() -> Self {
        let locales: Vec<String> = sys_locale::get_locales().collect();
        if !locales.is_empty() {
            return Self::from_locales(locales);
        }
        if let Some(loc) = sys_locale::get_locale() {
            return Self::from_tag(&loc).unwrap_or(Lang::En);
        }
        Lang::En
    }

    /// Resolve effective language: user saved preference > OS language > English.
    pub fn resolve(saved: Option<&str>) -> Self {
        saved
            .and_then(Self::from_tag)
            .unwrap_or_else(Self::detect_system)
    }

    #[inline]
    pub fn t(self, en: &'static str, zh: &'static str) -> &'static str {
        match self {
            Lang::En => en,
            Lang::Zh => zh,
        }
    }

    pub fn format_file_list(self, files: &[String], total_files: usize) -> String {
        if files.is_empty() {
            return String::new();
        }
        if total_files <= 1 {
            return files[0].clone();
        }
        let sep = match self {
            Lang::En => ", ",
            Lang::Zh => "、",
        };
        let joined = files.join(sep);
        if total_files > files.len() {
            match self {
                Lang::En => format!("{joined} and {} more", total_files - files.len()),
                Lang::Zh => format!("{joined} 等 {total_files} 个文件"),
            }
        } else {
            match self {
                Lang::En => format!("{joined} ({total_files} files)"),
                Lang::Zh => format!("{joined}（共 {total_files} 个文件）"),
            }
        }
    }

    pub fn format_active_transfer(self, active: &ActiveTransfer) -> String {
        let list = self.format_file_list(&active.files, active.total_files);
        match (self, active.direction) {
            (Lang::En, TransferDirection::Upload) => format!("↑ Uploading: {list}"),
            (Lang::En, TransferDirection::Download) => format!("↓ Downloading: {list}"),
            (Lang::Zh, TransferDirection::Upload) => format!("↑ 正在上传：{list}"),
            (Lang::Zh, TransferDirection::Download) => format!("↓ 正在下载：{list}"),
        }
    }

    pub fn format_duration_ms(self, ms: u64) -> String {
        if ms < 1000 {
            return format!("{ms} ms");
        }
        let total_secs = ms / 1000;
        if total_secs < 60 {
            let secs = ms as f64 / 1000.0;
            return match self {
                Lang::En => format!("{secs:.1} s"),
                Lang::Zh => format!("{secs:.1} 秒"),
            };
        }
        let mins = total_secs / 60;
        let secs = total_secs % 60;
        if mins < 60 {
            return match self {
                Lang::En => format!("{mins}m {secs:02}s"),
                Lang::Zh => format!("{mins} 分 {secs:02} 秒"),
            };
        }
        let hours = mins / 60;
        let rem_mins = mins % 60;
        match self {
            Lang::En => format!("{hours}h {rem_mins:02}m {secs:02}s"),
            Lang::Zh => format!("{hours} 小时 {rem_mins:02} 分 {secs:02} 秒"),
        }
    }

    pub fn format_speed_summary(self, stats: &SyncSpeedStats) -> String {
        let dur = self.format_duration_ms(stats.duration_ms);
        if stats.total_bytes == 0 {
            return match self {
                Lang::En => format!("took {dur}"),
                Lang::Zh => format!("耗时 {dur}"),
            };
        }
        let avg = fmt_speed_bps(stats.avg_bps);
        let max = fmt_speed_bps(stats.max_bps);
        let p50 = stats.percentile(50).map(fmt_speed_bps);
        match (self, p50) {
            (Lang::En, Some(p)) => format!("took {dur} · avg {avg} · max {max} · P50 {p}"),
            (Lang::En, None) => format!("took {dur} · avg {avg} · max {max}"),
            (Lang::Zh, Some(p)) => format!("耗时 {dur} · 均速 {avg} · 峰值 {max} · P50 {p}"),
            (Lang::Zh, None) => format!("耗时 {dur} · 均速 {avg} · 峰值 {max}"),
        }
    }

    pub fn format_manager_log(self, kind: &ManagerLogKind) -> String {
        match kind {
            ManagerLogKind::WatcherStartFailed(e) => match self {
                Lang::En => format!("Failed to start local watcher (falling back to polling): {e}"),
                Lang::Zh => format!("本地监听启动失败（将退回定时轮询）: {e}"),
            },
            ManagerLogKind::WatcherCreateFailed(e) => match self {
                Lang::En => format!("Failed to create file watcher (falling back to polling): {e}"),
                Lang::Zh => format!("无法创建文件监听器（将退回定时轮询）: {e}"),
            },
            ManagerLogKind::FileActivity(entry) => {
                let list = self.format_file_list(&entry.files, entry.total_files);
                match (self, entry.action) {
                    (Lang::En, SyncFileAction::Uploading) => format!("↑ Uploading: {list}"),
                    (Lang::En, SyncFileAction::Uploaded) => format!("↑ Uploaded: {list}"),
                    (Lang::En, SyncFileAction::Downloading) => format!("↓ Downloading: {list}"),
                    (Lang::En, SyncFileAction::Downloaded) => format!("↓ Downloaded: {list}"),
                    (Lang::En, SyncFileAction::DeletedLocal) => format!("Deleted locally: {list}"),
                    (Lang::En, SyncFileAction::ConflictCopy) => {
                        format!("Kept conflict copy: {list}")
                    }
                    (Lang::Zh, SyncFileAction::Uploading) => format!("↑ 正在上传：{list}"),
                    (Lang::Zh, SyncFileAction::Uploaded) => format!("↑ 已上传：{list}"),
                    (Lang::Zh, SyncFileAction::Downloading) => format!("↓ 正在下载：{list}"),
                    (Lang::Zh, SyncFileAction::Downloaded) => format!("↓ 已下载：{list}"),
                    (Lang::Zh, SyncFileAction::DeletedLocal) => format!("本地已删除：{list}"),
                    (Lang::Zh, SyncFileAction::ConflictCopy) => format!("保留冲突副本：{list}"),
                }
            }
            ManagerLogKind::SyncCompleted {
                trigger,
                uploaded,
                downloaded,
                deleted_local,
                deleted_remote,
                conflicts,
                stats,
            } => {
                let reason = match (self, trigger) {
                    (Lang::En, SyncTriggerKind::Manual) => "Manual sync",
                    (Lang::En, SyncTriggerKind::RemotePush) => "Remote push sync",
                    (Lang::En, SyncTriggerKind::LocalChange) => "Local change sync",
                    (Lang::En, SyncTriggerKind::Periodic) => "Periodic check",
                    (Lang::Zh, SyncTriggerKind::Manual) => "手动同步",
                    (Lang::Zh, SyncTriggerKind::RemotePush) => "远端推送同步",
                    (Lang::Zh, SyncTriggerKind::LocalChange) => "本地变更同步",
                    (Lang::Zh, SyncTriggerKind::Periodic) => "定时检查",
                };
                let mut parts = Vec::new();
                if *uploaded > 0 {
                    parts.push(match self {
                        Lang::En => format!("uploaded {uploaded}"),
                        Lang::Zh => format!("上传 {uploaded}"),
                    });
                }
                if *downloaded > 0 {
                    parts.push(match self {
                        Lang::En => format!("downloaded {downloaded}"),
                        Lang::Zh => format!("下载 {downloaded}"),
                    });
                }
                if *deleted_local > 0 {
                    parts.push(match self {
                        Lang::En => format!("local deleted {deleted_local}"),
                        Lang::Zh => format!("本地删除 {deleted_local}"),
                    });
                }
                if *deleted_remote > 0 {
                    parts.push(match self {
                        Lang::En => format!("remote deleted {deleted_remote}"),
                        Lang::Zh => format!("远端删除 {deleted_remote}"),
                    });
                }
                if *conflicts > 0 {
                    parts.push(match self {
                        Lang::En => format!("{conflicts} conflict copy(ies) kept"),
                        Lang::Zh => format!("保留冲突副本 {conflicts} 个"),
                    });
                }
                let speed_summary = self.format_speed_summary(stats);
                match self {
                    Lang::En => {
                        if parts.is_empty() {
                            format!("{reason} complete: up to date · {speed_summary}")
                        } else {
                            format!(
                                "{reason} complete: {} · {speed_summary}",
                                parts.join(", ")
                            )
                        }
                    }
                    Lang::Zh => {
                        if parts.is_empty() {
                            format!("{reason}完成：已是最新 · {speed_summary}")
                        } else {
                            format!(
                                "{reason}完成：{} · {speed_summary}",
                                parts.join("，")
                            )
                        }
                    }
                }
            }
            ManagerLogKind::SyncFailed(msg) => match self {
                Lang::En => format!("Sync failed: {msg}"),
                Lang::Zh => format!("同步失败：{msg}"),
            },
        }
    }
}

fn fmt_speed_bps(bps: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut val = bps as f64;
    let mut i = 0;
    while val >= 1024.0 && i < UNITS.len() - 1 {
        val /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{bps} B/s")
    } else {
        format!("{val:.1} {}/s", UNITS[i])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_zh_and_en_variants_and_defaults_to_en() {
        assert_eq!(Lang::from_tag("zh"), Some(Lang::Zh));
        assert_eq!(Lang::from_tag("zh-CN"), Some(Lang::Zh));
        assert_eq!(Lang::from_tag("zh-Hans-CN"), Some(Lang::Zh));
        assert_eq!(Lang::from_tag("zh_TW.UTF-8"), Some(Lang::Zh));
        assert_eq!(Lang::from_tag("en"), Some(Lang::En));
        assert_eq!(Lang::from_tag("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_tag("en_GB.UTF-8"), Some(Lang::En));
        assert_eq!(Lang::from_tag("ja-JP"), None);
        assert_eq!(Lang::from_tag("fr-FR"), None);

        assert_eq!(Lang::from_locales(["fr-FR", "zh-Hans", "en-US"]), Lang::Zh);
        assert_eq!(Lang::from_locales(["ja-JP", "de-DE"]), Lang::En);
        assert_eq!(Lang::from_locales(Vec::<&str>::new()), Lang::En);

        assert_eq!(Lang::resolve(Some("zh")), Lang::Zh);
        assert_eq!(Lang::resolve(Some("en")), Lang::En);
        assert_eq!(Lang::En.toggle(), Lang::Zh);
        assert_eq!(Lang::Zh.toggle(), Lang::En);
    }

    #[test]
    fn formats_active_transfer_and_file_logs() {
        let single = ActiveTransfer {
            direction: TransferDirection::Download,
            files: vec!["docs/a.pdf".into()],
            total_files: 1,
        };
        assert_eq!(
            Lang::Zh.format_active_transfer(&single),
            "↓ 正在下载：docs/a.pdf"
        );
        assert_eq!(
            Lang::En.format_active_transfer(&single),
            "↓ Downloading: docs/a.pdf"
        );

        let batch = ActiveTransfer {
            direction: TransferDirection::Upload,
            files: vec!["a.png".into(), "b.png".into(), "c.png".into()],
            total_files: 12,
        };
        assert_eq!(
            Lang::Zh.format_active_transfer(&batch),
            "↑ 正在上传：a.png、b.png、c.png 等 12 个文件"
        );
        assert_eq!(
            Lang::En.format_active_transfer(&batch),
            "↑ Uploading: a.png, b.png, c.png and 9 more"
        );
    }

    #[test]
    fn formats_duration_and_speed_summary() {
        assert_eq!(Lang::Zh.format_duration_ms(450), "450 ms");
        assert_eq!(Lang::Zh.format_duration_ms(12_300), "12.3 秒");
        assert_eq!(Lang::En.format_duration_ms(12_300), "12.3 s");
        assert_eq!(Lang::Zh.format_duration_ms(135_000), "2 分 15 秒");
        assert_eq!(Lang::En.format_duration_ms(135_000), "2m 15s");

        let stats = SyncSpeedStats {
            duration_ms: 10_000,
            uploaded_bytes: 0,
            downloaded_bytes: 20 * 1024 * 1024,
            total_bytes: 20 * 1024 * 1024,
            sample_count: 20,
            avg_bps: 2 * 1024 * 1024,
            max_bps: 5 * 1024 * 1024,
            percentiles: vec![(50, 2 * 1024 * 1024)],
        };
        assert_eq!(
            Lang::Zh.format_speed_summary(&stats),
            "耗时 10.0 秒 · 均速 2.0 MB/s · 峰值 5.0 MB/s · P50 2.0 MB/s"
        );
    }
}
