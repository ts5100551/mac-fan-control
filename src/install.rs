//! Installing the root daemon and the per-user login item.

use std::os::unix::fs::{PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs, io};

use crate::daemon::process_running;
use crate::ipc::SOCKET;
use crate::smc::{self, Smc};

const LABEL: &str = "local.mac-fan-control.daemon";
const BINARY: &str = "/Library/PrivilegedHelperTools/local.mac-fan-control.daemon";
const PLIST: &str = "/Library/LaunchDaemons/local.mac-fan-control.daemon.plist";
const LOG: &str = "/var/log/mac-fan-control.log";
const LOGIN_LABEL: &str = "local.mac-fan-control.tray";

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn plist(label: &str, arguments: &[&str], extra: &str) -> String {
    let arguments: String = arguments
        .iter()
        .map(|a| format!("\t\t<string>{}</string>\n", escape(a)))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
{arguments}	</array>
	<key>RunAtLoad</key>
	<true/>
{extra}</dict>
</plist>
"#
    )
}

fn require_root(command: &str) -> Result<(), String> {
    match unsafe { libc::geteuid() } {
        0 => Ok(()),
        _ => Err(format!("需要管理者權限，請用 sudo 執行 {command}")),
    }
}

fn remove(path: &str) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(format!("無法移除 {path}：{e}")),
        _ => Ok(()),
    }
}

fn launchctl(arguments: &[&str]) -> Result<(), String> {
    let output = Command::new("/bin/launchctl")
        .args(arguments)
        .output()
        .map_err(|e| format!("無法執行 launchctl：{e}"))?;
    if output.status.success() {
        return Ok(());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(format!("launchctl {} 失敗：{}", arguments[0], error.trim()))
}

/// Stops a running daemon, which hands the fans back as it exits.
fn stop() -> Result<(), String> {
    let target = format!("system/{LABEL}");
    if launchctl(&["print", &target]).is_ok() {
        launchctl(&["bootout", &target])?;
    }
    Ok(())
}

/// Write through a new root-owned file, so nothing can follow or modify a stale one.
fn place(path: &str, contents: &[u8], mode: u32) -> Result<(), String> {
    let write = || -> io::Result<()> {
        let temp = format!("{path}.new");
        match fs::remove_file(&temp) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        fs::write(&temp, contents)?;
        chown(&temp, Some(0), Some(0))?;
        fs::set_permissions(&temp, fs::Permissions::from_mode(mode))?;
        fs::rename(&temp, path)
    };
    write().map_err(|e| format!("無法寫入 {path}：{e}"))
}

pub fn install() -> Result<(), String> {
    require_root("install")?;
    if smc::model() != smc::SUPPORTED_MODEL {
        return Err(format!("只支援 {}", smc::SUPPORTED_MODEL));
    }
    let uid = env::var("SUDO_UID")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|uid| *uid != 0)
        .ok_or("無法得知要授權的使用者，請從一般帳號用 sudo 執行")?;
    let binary = env::current_exe()
        .and_then(fs::read)
        .map_err(|e| format!("無法讀取執行檔：{e}"))?;

    stop()?;
    fs::create_dir_all("/Library/PrivilegedHelperTools").map_err(|e| e.to_string())?;
    place(BINARY, &binary, 0o755)?;
    let extra = format!(
        "\t<key>KeepAlive</key>\n\t<true/>\n\t<key>ThrottleInterval</key>\n\t<integer>1</integer>\n\
         \t<key>StandardErrorPath</key>\n\t<string>{LOG}</string>\n"
    );
    let arguments = [BINARY, "daemon", &uid.to_string()];
    place(PLIST, plist(LABEL, &arguments, &extra).as_bytes(), 0o644)?;
    launchctl(&["bootstrap", "system", PLIST])?;
    println!("已安裝背景服務，記錄檔位於 {LOG}");
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    require_root("uninstall")?;
    stop()?;
    // The daemon restores the fans on exit; repeat it here in case it was not running.
    if !process_running("Macs Fan Control") {
        Smc::open()?.restore_auto()?;
    }
    for path in [PLIST, BINARY, SOCKET, LOG] {
        remove(path)?;
    }
    println!("已移除背景服務，風扇由系統自動控制");
    Ok(())
}

fn login_plist() -> Result<PathBuf, String> {
    let home = env::var_os("HOME").ok_or("沒有設定 HOME 環境變數")?;
    Ok(Path::new(&home).join(format!("Library/LaunchAgents/{LOGIN_LABEL}.plist")))
}

pub fn starts_at_login() -> bool {
    login_plist().is_ok_and(|path| path.exists())
}

/// Takes effect at the next login; the running instance is left alone.
pub fn set_start_at_login(enabled: bool) -> Result<(), String> {
    let path = login_plist()?;
    let apply = || -> io::Result<()> {
        if !enabled {
            return fs::remove_file(&path);
        }
        let exe = env::current_exe()?;
        fs::create_dir_all(path.parent().expect("plist path has a parent"))?;
        let arguments = [exe.to_str().ok_or(io::ErrorKind::InvalidFilename)?, "tray"];
        fs::write(&path, plist(LOGIN_LABEL, &arguments, ""))
    };
    apply().map_err(|e| format!("無法變更登入時啟動：{e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plist_escapes_paths() {
        let text = plist("x", &["/A & B/<c>"], "");
        assert!(text.contains("<string>/A &amp; B/&lt;c&gt;</string>"));
    }
}
