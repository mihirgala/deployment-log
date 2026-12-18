//! Start Deployment Log at login, straight into the tray (`--hidden`).
//!
//! Windows writes the per-user Run key, macOS a LaunchAgent and Linux an XDG
//! autostart entry. Release builds register themselves on every launch so the
//! stored path follows the installed executable; development builds never do.

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

#[allow(dead_code)]
const NAME: &str = "DeploymentLog";
#[allow(dead_code)]
const LABEL: &str = "com.mihirgala.deployment-log";

/// Enable or disable starting at login.
pub fn set(enabled: bool) -> Result<()> {
    let exe = std::env::current_exe().context("Could not locate the running executable.")?;
    apply(&exe, enabled)
}

#[cfg(windows)]
fn apply(exe: &Path, enabled: bool) -> Result<()> {
    use windows_registry::CURRENT_USER;
    let key = CURRENT_USER
        .create(r"Software\Microsoft\Windows\CurrentVersion\Run")
        .context("Could not open the Windows startup list.")?;
    if enabled {
        key.set_string(NAME, run_command(exe))
            .context("Could not add Deployment Log to Windows startup.")?;
    } else {
        let _ = key.remove_value(NAME);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn apply(exe: &Path, enabled: bool) -> Result<()> {
    let path = entry_path().context("Could not locate ~/Library/LaunchAgents.")?;
    if enabled {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, launch_agent(exe))?;
    } else if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn apply(exe: &Path, enabled: bool) -> Result<()> {
    let path = entry_path().context("Could not locate the autostart folder.")?;
    if enabled {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&path, desktop_entry(exe))?;
    } else if path.exists() {
        std::fs::remove_file(&path)?;
    }
    Ok(())
}

#[cfg(not(any(windows, unix)))]
fn apply(_exe: &Path, _enabled: bool) -> Result<()> {
    Ok(())
}

#[allow(dead_code)]
fn entry_path() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        dirs::home_dir().map(|home| {
            home.join("Library/LaunchAgents")
                .join(format!("{LABEL}.plist"))
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs::config_dir().map(|dir| dir.join("autostart/deployment-log.desktop"))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

#[allow(dead_code)]
fn run_command(exe: &Path) -> String {
    format!("\"{}\" --hidden", exe.display())
}

#[allow(dead_code)]
fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[allow(dead_code)]
fn launch_agent(exe: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>{LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>{}</string>
    <string>--hidden</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>ProcessType</key><string>Interactive</string>
</dict>
</plist>
"#,
        xml_escape(&exe.display().to_string())
    )
}

#[allow(dead_code)]
fn desktop_entry(exe: &Path) -> String {
    // Exec values are double-quoted; backslash, quote, backtick and dollar are escaped.
    let quoted: String = exe
        .display()
        .to_string()
        .chars()
        .flat_map(|c| match c {
            '\\' | '"' | '`' | '$' => vec!['\\', c],
            _ => vec![c],
        })
        .collect();
    format!(
        "[Desktop Entry]\nType=Application\nName=Deployment Log\nComment=Deployment request log and deployer notifications\nExec=\"{quoted}\" --hidden\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_key_command_quotes_the_path_and_starts_hidden() {
        let command = run_command(Path::new(r"C:\Program Files\Deployment Log\app.exe"));
        assert_eq!(
            command,
            r#""C:\Program Files\Deployment Log\app.exe" --hidden"#
        );
    }

    #[test]
    fn launch_agent_escapes_xml_and_runs_at_load() {
        let plist = launch_agent(Path::new("/Applications/A&B/deployment-log"));
        assert!(plist.contains("<string>/Applications/A&amp;B/deployment-log</string>"));
        assert!(plist.contains("<string>--hidden</string>"));
        assert!(plist.contains("<key>RunAtLoad</key><true/>"));
    }

    #[test]
    fn desktop_entry_quotes_the_exec_path() {
        let entry = desktop_entry(Path::new("/opt/my apps/deployment-log"));
        assert!(entry.contains("Exec=\"/opt/my apps/deployment-log\" --hidden"));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true"));
    }
}
