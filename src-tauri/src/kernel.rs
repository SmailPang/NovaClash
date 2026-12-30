//! The mihomo process: where its binary and data live, and the HTTP control
//! channel it exposes to the rest of the app.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use serde::Serialize;

/// What the core is doing right now, as the UI sees it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KernelStatus {
    pub uptime: Option<u64>,
    pub running: bool,
    pub core_running: bool,
    pub mixed_port: u16,
    pub pid: Option<u32>,
    pub api: Option<String>,
}

/// The pieces of a config the control channel needs, kept beside it so the
/// process can be stopped without re-reading the file.
#[derive(Clone, Debug)]
pub struct Control {
    pub base: String,
    pub secret: String,
}

pub struct Kernel {
    started: Option<std::time::Instant>,
    child: Option<Child>,
    control: Option<Control>,
    service_managed: bool,
    service_pid: Option<u32>,
    #[cfg(windows)]
    job: Option<std::os::windows::io::OwnedHandle>,
}

impl Default for Kernel {
    fn default() -> Self {
        Self {
            child: None,
            started: None,
            control: None,
            service_managed: false,
            service_pid: None,
            #[cfg(windows)]
            job: None,
        }
    }
}

impl Kernel {
    pub fn status(&mut self) -> KernelStatus {
        if self.service_managed {
            let alive = self.service_pid.is_some();
            if !alive {
                self.started = None;
                self.control = None;
                self.service_managed = false;
            }
            return KernelStatus {
                uptime: self.started.map(|start| start.elapsed().as_secs()),
                running: alive,
                core_running: alive,
                mixed_port: 0,
                pid: self.service_pid,
                api: self.control.as_ref().map(|control| control.base.clone()),
            };
        }
        let alive = match self.child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        };
        if !alive {
            self.started = None;
            self.child = None;
            self.control = None;
        }
        KernelStatus {
            uptime: self.started.map(|start| start.elapsed().as_secs()),
            running: alive,
            core_running: alive,
            mixed_port: 0,
            pid: self.child.as_ref().map(|child| child.id()),
            api: self.control.as_ref().map(|control| control.base.clone()),
        }
    }

    pub fn control(&self) -> Option<&Control> {
        if self.child.is_some() || (self.service_managed && self.service_pid.is_some()) {
            self.control.as_ref()
        } else {
            None
        }
    }

    pub fn is_service_managed(&self) -> bool {
        self.service_managed
    }

    /// Prepares directories, seeds GeoIP/GeoSite data, and parses control settings
    /// before launching `mihomo` via `novaclash-service`.
    pub fn prepare_service_start(
        &mut self,
        binary: &Path,
        work_dir: &Path,
        config: &Path,
    ) -> Result<(Control, PathBuf), String> {
        self.stop();

        if !binary.is_file() {
            return Err(format!("core not found: {}", binary.display()));
        }
        std::fs::create_dir_all(work_dir).map_err(|error| error.to_string())?;
        #[cfg(target_os = "macos")]
        cleanup_stale_core(work_dir);
        seed_geodata(binary, work_dir);
        let service_bin = stage_core_for_service(binary, work_dir)?;
        let ctl = read_control(config)?;
        Ok((ctl, service_bin))
    }

    /// Marks the kernel as running under `novaclash-service.exe`.
    pub fn attach_service(&mut self, pid: u32, control: Control) {
        self.service_managed = true;
        self.service_pid = Some(pid);
        self.started = Some(std::time::Instant::now());
        self.control = Some(control);
    }

    /// Clears service-managed state when the service reports the core has exited.
    pub fn mark_service_stopped(&mut self) {
        if self.service_managed {
            self.service_managed = false;
            self.service_pid = None;
            self.started = None;
            self.control = None;
        }
    }

    /// Starts the core on `config`, replacing any process already running.
    pub fn start(&mut self, binary: &Path, work_dir: &Path, config: &Path) -> Result<Control, String> {
        self.stop();

        if !binary.is_file() {
            return Err(format!("core not found: {}", binary.display()));
        }
        std::fs::create_dir_all(work_dir).map_err(|error| error.to_string())?;
        #[cfg(target_os = "macos")]
        cleanup_stale_core(work_dir);
        seed_geodata(binary, work_dir);

        let control = read_control(config)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = std::fs::metadata(binary) {
                let mode = meta.permissions().mode();
                if mode & 0o111 == 0 {
                    let mut perms = meta.permissions();
                    perms.set_mode(mode | 0o755);
                    let _ = std::fs::set_permissions(binary, perms);
                }
            }
        }
        let mut command = Command::new(binary);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW);
        }
        let mut child = command.current_dir(work_dir)
            .arg("-d")
            .arg(work_dir)
            .arg("-f")
            .arg(config)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("failed to start core: {error}"))?;

        if let Some(stdout) = child.stdout.take() {
            std::thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    crate::logs::record_core_line("stdout", &line);
                }
            });
        }
        if let Some(stderr) = child.stderr.take() {
            std::thread::spawn(move || {
                use std::io::{BufRead, BufReader};
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    crate::logs::record_core_line("stderr", &line);
                }
            });
        }

        #[cfg(windows)]
        match supervise(&child) {
            Ok(job) => self.job = Some(job),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("无法托管内核进程：{error}"));
            }
        }
        #[cfg(target_os = "macos")]
        let _ = std::fs::write(work_dir.join("mihomo.pid"), child.id().to_string());

        self.child = Some(child);
        self.started = Some(std::time::Instant::now());
        self.control = Some(control.clone());
        Ok(control)
    }

    pub fn stop(&mut self) {
        if self.service_managed {
            self.service_managed = false;
            self.service_pid = None;
            let _ = crate::service_ipc::stop_core_blocking();
        }
        if let Some(mut child) = self.child.take() {
            #[cfg(target_os = "macos")]
            {
                let pid = child.id() as libc::pid_t;
                // SAFETY: sending SIGTERM to our own spawned child PID is valid.
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
                for _ in 0..10 {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        #[cfg(target_os = "macos")]
        let _ = std::fs::remove_file(data_dir().join("mihomo.pid"));
        self.started = None;
        self.control = None;
        #[cfg(windows)]
        { self.job = None; }
    }
}

impl Drop for Kernel {
    fn drop(&mut self) { self.stop(); }
}

// Keep only our own child in a kill-on-close job, including during dev rebuilds.
#[cfg(windows)]
fn supervise(child: &Child) -> std::io::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::JobObjects::*;
    // SAFETY: the returned non-null handle is owned once; child and info stay alive for both calls.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() { return Err(std::io::Error::last_os_error()); }
        let job = OwnedHandle::from_raw_handle(raw);
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(raw, JobObjectExtendedLimitInformation,
            (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(), std::mem::size_of_val(&info) as u32) == 0
            || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(job)
    }
}

fn is_valid_mmdb(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    if len < 100_000 {
        return false;
    }
    let tail_len = len.min(128 * 1024);
    if file.seek(SeekFrom::End(-(tail_len as i64))).is_err() {
        return false;
    }
    let mut buf = vec![0u8; tail_len as usize];
    if file.read_exact(&mut buf).is_err() {
        return false;
    }
    const MARKER: &[u8] = b"\xab\xcd\xefMaxMind.com";
    buf.windows(MARKER.len()).any(|w| w == MARKER)
}

/// Copies bundled GeoIP/GeoSite databases next to `mihomo.exe` into `work_dir`
/// if missing or corrupted, so first launch never stalls downloading from GitHub without a proxy.
fn seed_geodata(binary: &Path, work_dir: &Path) {
    let Some(res_dir) = binary.parent() else {
        return;
    };
    for name in ["geoip.metadb", "GeoSite.dat", "Country.mmdb", "GeoIP.dat"] {
        let src = res_dir.join(name);
        if !src.is_file() {
            continue;
        }
        let dest = work_dir.join(name);
        let is_mmdb = name.ends_with(".metadb") || name.ends_with(".mmdb");
        let valid = if is_mmdb {
            is_valid_mmdb(&dest)
        } else {
            std::fs::metadata(&dest).map(|m| m.len() >= 100_000).unwrap_or(false)
        };
        if !valid {
            let _ = std::fs::copy(&src, &dest);
        }
    }
}

/// Pulls the controller address and secret out of a config this app wrote.
fn read_control(config: &Path) -> Result<Control, String> {
    let text = std::fs::read_to_string(config).map_err(|error| error.to_string())?;
    let mut base = None;
    let mut secret = String::new();
    for line in text.lines() {
        let line = line.trim_end();
        if let Some(value) = line.strip_prefix("external-controller:") {
            let value = value.trim().trim_matches('"').to_string();
            if !value.is_empty() {
                base = Some(if value.starts_with("http") {
                    value
                } else {
                    format!("http://{value}")
                });
            }
        } else if let Some(value) = line.strip_prefix("secret:") {
            secret = value.trim().trim_matches('"').to_string();
        }
    }
    match base {
        Some(base) => Ok(Control { base, secret }),
        None => Err("config has no external-controller".to_string()),
    }
}

/// Where the app keeps its core and generated configs.
/// When a `.portable` or `portable.txt` marker exists beside the executable,
/// all runtime data stays in a local `data/` directory beside the app.
pub fn data_dir() -> PathBuf {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            if dir.join(".portable").exists() || dir.join("portable.txt").exists() {
                return dir.join("data");
            }
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME").map(PathBuf::from) {
            return home
                .join("Library")
                .join("Application Support")
                .join("NovaClash2");
        }
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("NovaClash2")
}

/// The core ships beside the app's own executable.
pub fn core_path() -> PathBuf {
    let name = if cfg!(windows) {
        "mihomo.exe"
    } else {
        "mihomo"
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let beside = dir.join(name);
            if beside.is_file() {
                return beside;
            }
            let resources = dir.join("resources").join(name);
            if resources.is_file() {
                return resources;
            }
            #[cfg(target_os = "macos")]
            if let Some(contents) = dir.parent() {
                for candidate in [
                    contents.join("Resources").join("resources").join(name),
                    contents.join("Resources").join(name),
                ] {
                    if candidate.is_file() {
                        return candidate;
                    }
                }
            }
        }
    }
    #[cfg(debug_assertions)]
    {
        let dev_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join(name);
        if dev_path.is_file() {
            return dev_path;
        }
    }
    data_dir().join(name)
}

/// Ensures the core binary is accessible to the elevated background service.
/// On macOS, a root LaunchDaemon cannot read or execute binaries inside TCC-protected
/// directories such as `~/Documents`, `~/Desktop`, or `~/Downloads`, so we sync the
/// core binary into `work_dir` (`~/Library/Application Support/NovaClash2/mihomo`).
#[cfg(target_os = "macos")]
fn cleanup_stale_core(work_dir: &Path) {
    let work_dir_str = work_dir.to_string_lossy();
    let mut pids = Vec::new();

    // Check recorded PID file first.
    let pid_file = work_dir.join("mihomo.pid");
    if let Ok(raw) = std::fs::read_to_string(&pid_file) {
        if let Ok(pid) = raw.trim().parse::<i32>() {
            if pid > 1 {
                if let Ok(out) = Command::new("/bin/ps")
                    .args(["-o", "command=", "-p", &pid.to_string()])
                    .output()
                {
                    let cmd = String::from_utf8_lossy(&out.stdout);
                    if cmd.contains("mihomo") && cmd.contains(work_dir_str.as_ref()) {
                        pids.push(pid);
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&pid_file);
    }

    // Also catch any orphaned NovaClash mihomo processes holding `work_dir/cache.db`
    // (e.g. after SIGKILL during dev hot-reloads or Force Quit).
    if let Ok(out) = Command::new("/bin/ps")
        .args(["-ax", "-o", "pid=,command="])
        .output()
    {
        if out.status.success() {
            for line in String::from_utf8_lossy(&out.stdout).lines() {
                let trimmed = line.trim_start();
                let Some((pid_str, cmd)) = trimmed.split_once(char::is_whitespace) else {
                    continue;
                };
                if cmd.contains("mihomo") && cmd.contains(work_dir_str.as_ref()) {
                    if let Ok(pid) = pid_str.trim().parse::<i32>() {
                        if pid > 1 && !pids.contains(&pid) {
                            pids.push(pid);
                        }
                    }
                }
            }
        }
    }

    if pids.is_empty() {
        return;
    }

    for &pid in &pids {
        // SAFETY: targeted PIDs were verified to be our own mihomo instances.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
    for _ in 0..10 {
        let any_alive = pids.iter().any(|&pid| {
            // SAFETY: kill(pid, 0) checks process existence without sending a signal.
            unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
        });
        if !any_alive {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    for &pid in &pids {
        // SAFETY: escalate to SIGKILL if orphaned mihomo did not exit on SIGTERM.
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGKILL);
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
}

#[cfg(target_os = "macos")]
fn stage_core_for_service(binary: &Path, work_dir: &Path) -> Result<PathBuf, String> {
    use std::os::unix::fs::PermissionsExt;

    let dest = work_dir.join("mihomo");
    if binary == dest {
        return Ok(dest);
    }
    let src_meta = std::fs::metadata(binary).map_err(|e| format!("无法读取内核文件：{e}"))?;
    let up_to_date = std::fs::metadata(&dest)
        .map(|dst_meta| {
            dst_meta.len() == src_meta.len()
                && match (dst_meta.modified(), src_meta.modified()) {
                    (Ok(d), Ok(s)) => d >= s,
                    _ => true,
                }
        })
        .unwrap_or(false);
    if !up_to_date {
        let tmp = work_dir.join(format!("mihomo.tmp.{}", std::process::id()));
        std::fs::copy(binary, &tmp).map_err(|e| format!("复制内核到运行目录失败：{e}"))?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("设置内核权限失败：{e}"))?;
        let _ = std::fs::remove_file(&dest);
        std::fs::rename(&tmp, &dest).map_err(|e| format!("更新运行目录内核失败：{e}"))?;
    }
    Ok(dest)
}

#[cfg(not(target_os = "macos"))]
fn stage_core_for_service(binary: &Path, _work_dir: &Path) -> Result<PathBuf, String> {
    Ok(binary.to_path_buf())
}
