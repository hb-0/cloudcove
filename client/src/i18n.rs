//! Lightweight i18n module for CloudCove desktop client & CLI.
//! Defaults to matching OS preferred languages (`zh*` -> Chinese, `en*` -> English),
//! falling back to English when unmatched.

use cloudcove_sync_core::manager::{ManagerLogKind, SyncTriggerKind};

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
            ManagerLogKind::SyncCompleted {
                trigger,
                uploaded,
                downloaded,
                deleted_local,
                deleted_remote,
                conflicts,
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
                match self {
                    Lang::En => {
                        if parts.is_empty() {
                            format!("{reason} complete: up to date")
                        } else {
                            format!("{reason} complete: {}", parts.join(", "))
                        }
                    }
                    Lang::Zh => {
                        if parts.is_empty() {
                            format!("{reason}完成：已是最新")
                        } else {
                            format!("{reason}完成：{}", parts.join("，"))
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
}
