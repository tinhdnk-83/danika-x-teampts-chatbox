use std::{
    fs,
    path::PathBuf,
    process::{Command, Stdio},
    time::Duration,
};

#[cfg(target_os = "windows")]
use std::os::windows::process::CommandExt;

#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x08000000;

pub fn find_zalo_exe() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let mut candidates = vec![PathBuf::from("/Applications/Zalo.app")];
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(PathBuf::from(home).join("Applications").join("Zalo.app"));
        }
        return candidates.into_iter().find(|p| p.is_dir());
    }

    #[cfg(target_os = "windows")]
    {
        let mut base_dirs = Vec::new();
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            base_dirs.push(PathBuf::from(local).join("Programs").join("Zalo"));
        }
        if let Ok(pf) = std::env::var("ProgramFiles") {
            base_dirs.push(PathBuf::from(pf).join("Zalo"));
        }
        if let Ok(pf86) = std::env::var("ProgramFiles(x86)") {
            base_dirs.push(PathBuf::from(pf86).join("Zalo"));
        }

        let mut candidates: Vec<PathBuf> = base_dirs.iter().map(|d| d.join("Zalo.exe")).collect();
        for d in &base_dirs {
            if let Ok(entries) = fs::read_dir(d) {
                let mut subs: Vec<PathBuf> = entries
                    .flatten()
                    .filter(|e| {
                        e.path().is_dir()
                            && e.file_name()
                                .to_string_lossy()
                                .to_lowercase()
                                .starts_with("zalo-")
                    })
                    .map(|e| e.path().join("Zalo.exe"))
                    .collect();
                subs.sort();
                subs.reverse();
                candidates.extend(subs);
            }
        }
        return candidates.into_iter().find(|p| p.is_file());
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        None
    }
}

/// Kiểm tra Zalo PC đang chạy (`Some(true)` / `Some(false)` / `None` nếu lệnh kiểm tra nghẽn tạm thời)
pub async fn is_zalo_running() -> Option<bool> {
    tokio::task::spawn_blocking(|| {
        #[cfg(target_os = "macos")]
        {
            let out = Command::new("pgrep").args(["-x", "Zalo"]).output().ok()?;
            if out.status.success() {
                return Some(!String::from_utf8_lossy(&out.stdout).trim().is_empty());
            }
            if out.status.code() == Some(1) {
                return Some(false);
            }
            return None;
        }

        #[cfg(target_os = "windows")]
        {
            let out = Command::new("tasklist")
                .args(["/FI", "IMAGENAME eq Zalo.exe", "/NH", "/FO", "CSV"])
                .creation_flags(CREATE_NO_WINDOW)
                .output()
                .ok()?;
            if !out.status.success() {
                return None;
            }
            let s = String::from_utf8_lossy(&out.stdout).to_lowercase();
            return Some(s.contains("\"zalo.exe\""));
        }

        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            Some(false)
        }
    })
    .await
    .ok()
    .flatten()
}

pub fn launch_zalo_pc() -> bool {
    let Some(exe) = find_zalo_exe() else {
        return false;
    };
    #[cfg(target_os = "macos")]
    {
        return Command::new("open")
            .arg("-a")
            .arg(exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok();
    }
    #[cfg(target_os = "windows")]
    {
        return Command::new(exe)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .is_ok();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = exe;
        false
    }
}

pub fn open_external_url(url: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        // rundll32 url.dll,FileProtocolHandler mở an toàn cả http(s):// lẫn zalo:// không qua cmd shell
        return Command::new("rundll32")
            .args(["url.dll,FileProtocolHandler", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .is_ok();
    }
    #[cfg(target_os = "macos")]
    {
        return Command::new("open").arg(url).spawn().is_ok();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Command::new("xdg-open").arg(url).spawn().is_ok()
    }
}

pub async fn kill_zalo_pc() {
    if is_zalo_running().await != Some(true) {
        return;
    }
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("osascript")
            .args(["-e", "tell application \"Zalo\" to quit"])
            .status();
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if is_zalo_running().await != Some(true) {
                return;
            }
        }
        let _ = Command::new("pkill").args(["-x", "Zalo"]).status();
    }

    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("taskkill")
            .args(["/IM", "Zalo.exe", "/T"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        for _ in 0..8 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if is_zalo_running().await != Some(true) {
                return;
            }
        }
        let _ = Command::new("taskkill")
            .args(["/IM", "Zalo.exe", "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
}
