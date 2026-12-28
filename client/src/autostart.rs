//! Cross-platform launch-at-login support (macOS LaunchAgents & Windows Run registry key).
//!
//! The OS configuration itself is the single source of truth so toggling the entry in
//! macOS System Settings or Windows Task Manager stays reflected in the UI.

use anyhow::{Context, Result};
#[cfg(any(target_os = "macos", target_os = "windows"))]
use std::path::Path;
#[cfg(target_os = "macos")]
use std::path::PathBuf;

#[cfg(target_os = "macos")]
const MAC_LABEL: &str = "io.github.hb-0.cloudcove";
#[cfg(target_os = "windows")]
const WIN_RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const WIN_VALUE_NAME: &str = "CloudCove";
#[cfg(target_os = "windows")]
const HRESULT_FILE_NOT_FOUND: i32 = 0x80070002_u32 as i32;

pub fn is_supported() -> bool {
    cfg!(any(target_os = "macos", target_os = "windows"))
}

pub fn is_enabled() -> bool {
    #[cfg(target_os = "macos")]
    {
        return mac_plist_path().is_some_and(|p| p.is_file());
    }
    #[cfg(target_os = "windows")]
    {
        return win_is_enabled();
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        false
    }
}

pub fn set_enabled(enabled: bool) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let plist_path =
            mac_plist_path().context("无法确定用户主目录（HOME）")?;
        if enabled {
            let exe = std::env::current_exe().context("获取当前可执行文件路径失败")?;
            return mac_enable_at(&plist_path, &exe);
        } else {
            return mac_disable_at(&plist_path);
        }
    }
    #[cfg(target_os = "windows")]
    {
        if enabled {
            let exe = std::env::current_exe().context("获取当前可执行文件路径失败")?;
            return win_enable(&exe);
        } else {
            return win_disable();
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = enabled;
        anyhow::bail!("当前操作系统暂不支持开机自启")
    }
}

#[cfg(target_os = "macos")]
fn mac_plist_path() -> Option<PathBuf> {
    dirs::home_dir().map(|h| {
        h.join("Library")
            .join("LaunchAgents")
            .join(format!("{MAC_LABEL}.plist"))
    })
}

#[cfg(any(target_os = "macos", test))]
fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

#[cfg(any(target_os = "macos", test))]
fn build_macos_plist(label: &str, exe: &Path) -> String {
    let escaped_label = xml_escape(label);
    let escaped_exe = xml_escape(&exe.to_string_lossy());
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{escaped_label}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{escaped_exe}</string>
  </array>
  <key>RunAtLoad</key>
  <true/>
  <key>ProcessType</key>
  <string>Interactive</string>
</dict>
</plist>
"#
    )
}

#[cfg(any(target_os = "macos", test))]
fn mac_enable_at(plist_path: &Path, exe: &Path) -> Result<()> {
    let content = build_macos_plist("io.github.hb-0.cloudcove", exe);
    // Avoid `launchctl load` because RunAtLoad would immediately launch a duplicate instance.
    cloudcove_sync_core::config::write_atomic(plist_path, content.as_bytes())
        .with_context(|| format!("写入启动项文件失败：{}", plist_path.display()))
}

#[cfg(any(target_os = "macos", test))]
fn mac_disable_at(plist_path: &Path) -> Result<()> {
    match std::fs::remove_file(plist_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err).with_context(|| format!("删除启动项文件失败：{}", plist_path.display())),
    }
}

#[cfg(any(target_os = "windows", test))]
fn format_windows_command(exe: &str) -> String {
    let clean = if let Some(rest) = exe.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = exe.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        exe.to_string()
    };
    format!("\"{clean}\"")
}

#[cfg(target_os = "windows")]
fn win_is_enabled() -> bool {
    windows_registry::CURRENT_USER
        .open(WIN_RUN_KEY)
        .and_then(|key| key.get_string(WIN_VALUE_NAME))
        .is_ok_and(|s| !s.trim().is_empty())
}

#[cfg(target_os = "windows")]
fn win_enable(exe: &Path) -> Result<()> {
    let cmd = format_windows_command(&exe.to_string_lossy());
    let key = windows_registry::CURRENT_USER
        .create(WIN_RUN_KEY)
        .map_err(|e| anyhow::anyhow!("打开注册表启动项失败：{e}"))?;
    key.set_string(WIN_VALUE_NAME, &cmd)
        .map_err(|e| anyhow::anyhow!("写入注册表启动项失败：{e}"))
}

#[cfg(target_os = "windows")]
fn win_disable() -> Result<()> {
    let key = match windows_registry::CURRENT_USER
        .options()
        .write()
        .open(WIN_RUN_KEY)
    {
        Ok(k) => k,
        Err(e) if e.code().0 == HRESULT_FILE_NOT_FOUND => return Ok(()),
        Err(e) => anyhow::bail!("打开注册表启动项失败：{e}"),
    };
    match key.remove_value(WIN_VALUE_NAME) {
        Ok(()) => Ok(()),
        Err(e) if e.code().0 == HRESULT_FILE_NOT_FOUND => Ok(()),
        Err(e) => anyhow::bail!("删除注册表启动项失败：{e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_plist_escapes_xml_and_sets_launch_at_login() {
        let plist = build_macos_plist(
            "io.github.hb-0.cloudcove",
            Path::new("/Applications/A & B's <CloudCove>.app/Contents/MacOS/cloudcove"),
        );
        assert!(plist.contains("<string>io.github.hb-0.cloudcove</string>"));
        assert!(plist.contains(
            "<string>/Applications/A &amp; B&apos;s &lt;CloudCove&gt;.app/Contents/MacOS/cloudcove</string>"
        ));
        assert!(plist.contains("<key>RunAtLoad</key>\n  <true/>"));
        assert!(plist.contains("<key>ProcessType</key>\n  <string>Interactive</string>"));
    }

    #[test]
    fn macos_enable_and_disable_are_idempotent() {
        let dir = std::env::temp_dir().join(format!(
            "cloudcove-autostart-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let plist = dir.join("Library/LaunchAgents/io.github.hb-0.cloudcove.plist");
        let exe = Path::new("/Applications/CloudCove.app/Contents/MacOS/cloudcove");

        mac_enable_at(&plist, exe).unwrap();
        assert!(plist.is_file());
        mac_enable_at(&plist, exe).unwrap();
        assert!(plist.is_file());

        mac_disable_at(&plist).unwrap();
        assert!(!plist.exists());
        mac_disable_at(&plist).unwrap();
        assert!(!plist.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_command_strips_verbatim_prefix_and_quotes() {
        assert_eq!(
            format_windows_command(r"C:\Program Files\CloudCove\cloudcove.exe"),
            r#""C:\Program Files\CloudCove\cloudcove.exe""#
        );
        assert_eq!(
            format_windows_command(r"\\?\C:\Users\中文\cloudcove.exe"),
            r#""C:\Users\中文\cloudcove.exe""#
        );
        assert_eq!(
            format_windows_command(r"\\?\UNC\server\share\cloudcove.exe"),
            r#""\\server\share\cloudcove.exe""#
        );
    }
}
