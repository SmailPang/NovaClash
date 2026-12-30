//! Elevation: whether this process can touch the routing table, and how to
//! restart it so that it can.

/// TUN needs an adapter, and an adapter needs administrator rights.
#[cfg(windows)]
pub fn is_elevated() -> bool {
    // `net session` opens the server service, which only an administrator may do.
    std::process::Command::new("net")
        .arg("session")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "macos")]
pub fn is_elevated() -> bool {
    // SAFETY: `geteuid` is always safe to call and has no preconditions.
    unsafe { libc::geteuid() == 0 }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn is_elevated() -> bool {
    // Unix asks for the capability at the point of use, not up front.
    true
}

/// Restarts this executable through the shell's "run as administrator" verb.
#[cfg(windows)]
pub fn relaunch_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let escaped = exe.display().to_string().replace('\'', "''");
    let script = format!("Start-Process -FilePath '{escaped}' -Verb RunAs");
    std::process::Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", &script])
        .status()
        .map_err(|error| error.to_string())
        .and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err("提权被取消".to_string())
            }
        })
}

#[cfg(target_os = "macos")]
pub fn relaunch_as_admin() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|error| error.to_string())?;
    let sh_escaped = exe.to_string_lossy().replace('\'', "'\\''");
    let shell_cmd = format!("cd /tmp && '{sh_escaped}' >/dev/null 2>&1 &");
    let as_escaped = shell_cmd.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!("do shell script \"{as_escaped}\" with administrator privileges");
    std::process::Command::new("/usr/bin/osascript")
        .current_dir("/tmp")
        .args(["-e", &script])
        .status()
        .map_err(|error| error.to_string())
        .and_then(|status| {
            if status.success() {
                Ok(())
            } else {
                Err("管理员授权被取消".to_string())
            }
        })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn relaunch_as_admin() -> Result<(), String> {
    Err("这个平台不需要提权重启".to_string())
}