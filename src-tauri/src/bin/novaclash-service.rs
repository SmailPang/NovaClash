#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(windows)]
mod win_service {
    use std::ffi::{OsStr, OsString};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use novaclash_lib::service_ipc::{
        SERVICE_ADDR, SERVICE_DISPLAY_NAME, SERVICE_NAME, SERVICE_VERSION, token_path,
    };
    use ring::rand::{SecureRandom, SystemRandom};
    use serde::Deserialize;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::watch;
    use windows_service::service::{
        ServiceAccess, ServiceControl, ServiceControlAccept, ServiceErrorControl, ServiceExitCode,
        ServiceInfo, ServiceStartType, ServiceState, ServiceStatus, ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
    use windows_service::service_dispatcher;
    use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    windows_service::define_windows_service!(ffi_service_main, service_main);

    #[derive(Default)]
    struct ManagedCore {
        child: Option<Child>,
        job: Option<OwnedHandle>,
    }

    impl ManagedCore {
        fn stop(&mut self) {
            if let Some(mut child) = self.child.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
            self.job = None;
        }

        fn running_pid(&mut self) -> Option<u32> {
            let alive = match self.child.as_mut() {
                Some(child) => matches!(child.try_wait(), Ok(None)),
                None => false,
            };
            if !alive {
                self.child = None;
                self.job = None;
                return None;
            }
            self.child.as_ref().map(Child::id)
        }

        fn running_memory(&mut self) -> u64 {
            let Some(child) = self.child.as_mut() else {
                return 0;
            };
            if !matches!(child.try_wait(), Ok(None)) {
                self.child = None;
                self.job = None;
                return 0;
            }
            use windows_sys::Win32::System::ProcessStatus::{
                K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
            };
            let mut counters = PROCESS_MEMORY_COUNTERS::default();
            counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
            // SAFETY: child handle is valid while `child` is alive and `counters` is properly sized.
            let ok = unsafe {
                K32GetProcessMemoryInfo(child.as_raw_handle(), &mut counters, counters.cb)
            };
            if ok != 0 {
                counters.WorkingSetSize as u64
            } else {
                0
            }
        }

        fn start(&mut self, binary: &Path, work_dir: &Path, config: &Path) -> Result<u32, String> {
            self.stop();

            let file_name = binary
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or_default();
            if !file_name.eq_ignore_ascii_case("mihomo.exe") {
                return Err("binary must be mihomo.exe".to_string());
            }
            if !binary.is_file() {
                return Err(format!("binary not found: {}", binary.display()));
            }
            if !config.is_file() {
                return Err(format!("config not found: {}", config.display()));
            }
            std::fs::create_dir_all(work_dir)
                .map_err(|e| format!("failed to create work_dir: {e}"))?;

            let mut child = Command::new(binary)
                .creation_flags(CREATE_NO_WINDOW)
                .current_dir(work_dir)
                .arg("-d")
                .arg(work_dir)
                .arg("-f")
                .arg(config)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("failed to spawn mihomo: {e}"))?;

            let job = match supervise(&child) {
                Ok(job) => job,
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("failed to assign job object: {e}"));
                }
            };

            let pid = child.id();
            self.child = Some(child);
            self.job = Some(job);
            Ok(pid)
        }
    }

    impl Drop for ManagedCore {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn supervise(child: &Child) -> std::io::Result<OwnedHandle> {
        // SAFETY: `CreateJobObjectW` returns a new handle owned here; `child` and `info` stay valid.
        unsafe {
            let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if raw.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let job = OwnedHandle::from_raw_handle(raw);
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                raw,
                JobObjectExtendedLimitInformation,
                (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&info) as u32,
            ) == 0
                || AssignProcessToJobObject(raw, child.as_raw_handle()) == 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    #[derive(Deserialize)]
    struct StartRequest {
        binary: String,
        work_dir: String,
        config: String,
    }

    fn generate_token() -> Result<String, String> {
        let rng = SystemRandom::new();
        let mut bytes = [0u8; 32];
        rng.fill(&mut bytes)
            .map_err(|_| "failed to generate random token".to_string())?;
        let mut hex = String::with_capacity(64);
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Ok(hex)
    }

    fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        let mut diff = 0u8;
        for (x, y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        diff == 0
    }

    async fn write_json(stream: &mut TcpStream, status_line: &str, body: Value) {
        let payload = body.to_string();
        let response = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
    }

    async fn read_http_request(
        stream: &mut TcpStream,
    ) -> Result<(String, String, Option<String>, Vec<u8>), &'static str> {
        const MAX_REQUEST_BYTES: usize = 128 * 1024;
        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 2048];
        let header_end;

        loop {
            let n = stream.read(&mut chunk).await.map_err(|_| "read_error")?;
            if n == 0 {
                return Err("eof");
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = pos + 4;
                break;
            }
            if buf.len() > MAX_REQUEST_BYTES {
                return Err("too_large");
            }
        }

        let header_str = std::str::from_utf8(&buf[..header_end]).map_err(|_| "invalid_utf8")?;
        let mut lines = header_str.split("\r\n");
        let req_line = lines.next().ok_or("empty_request")?;
        let mut parts = req_line.split_whitespace();
        let method = parts.next().ok_or("missing_method")?.to_string();
        let path = parts
            .next()
            .ok_or("missing_path")?
            .split('?')
            .next()
            .unwrap_or("/")
            .to_string();

        let mut content_length: usize = 0;
        let mut authorization: Option<String> = None;
        for line in lines {
            if line.is_empty() {
                continue;
            }
            if let Some((name, value)) = line.split_once(':') {
                let name_lower = name.trim().to_ascii_lowercase();
                let val = value.trim();
                if name_lower == "content-length" {
                    content_length = val.parse().map_err(|_| "invalid_content_length")?;
                } else if name_lower == "authorization" {
                    authorization = Some(val.to_string());
                }
            }
        }

        if header_end + content_length > MAX_REQUEST_BYTES {
            return Err("too_large");
        }

        while buf.len() < header_end + content_length {
            let n = stream.read(&mut chunk).await.map_err(|_| "read_error")?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }

        let body_end = (header_end + content_length).min(buf.len());
        let body = buf[header_end..body_end].to_vec();
        Ok((method, path, authorization, body))
    }

    async fn handle_client(
        mut stream: TcpStream,
        expected_token: Arc<String>,
        core: Arc<Mutex<ManagedCore>>,
    ) {
        let Ok((method, path, auth, body)) =
            tokio::time::timeout(Duration::from_secs(5), read_http_request(&mut stream))
                .await
                .unwrap_or(Err("timeout"))
        else {
            write_json(&mut stream, "400 Bad Request", json!({ "error": "bad_request" })).await;
            return;
        };

        if method == "GET" && path == "/ping" {
            write_json(
                &mut stream,
                "200 OK",
                json!({ "ok": true, "version": SERVICE_VERSION }),
            )
            .await;
            return;
        }

        let authorized = auth
            .as_deref()
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|t| constant_time_eq(t.as_bytes(), expected_token.as_bytes()))
            .unwrap_or(false);
        if !authorized {
            write_json(
                &mut stream,
                "401 Unauthorized",
                json!({ "error": "unauthorized" }),
            )
            .await;
            return;
        }

        match (method.as_str(), path.as_str()) {
            ("GET", "/status") => {
                let (pid, memory) = {
                    let mut guard = core.lock().unwrap();
                    let pid = guard.running_pid();
                    let memory = if pid.is_some() {
                        guard.running_memory()
                    } else {
                        0
                    };
                    (pid, memory)
                };
                write_json(
                    &mut stream,
                    "200 OK",
                    json!({ "running": pid.is_some(), "pid": pid, "memory": memory }),
                )
                .await;
            }
            ("POST", "/start") => {
                let req: StartRequest = match serde_json::from_slice(&body) {
                    Ok(r) => r,
                    Err(e) => {
                        write_json(
                            &mut stream,
                            "400 Bad Request",
                            json!({ "error": format!("invalid json: {e}") }),
                        )
                        .await;
                        return;
                    }
                };
                let result = core.lock().unwrap().start(
                    Path::new(&req.binary),
                    Path::new(&req.work_dir),
                    Path::new(&req.config),
                );
                match result {
                    Ok(pid) => write_json(&mut stream, "200 OK", json!({ "pid": pid })).await,
                    Err(msg) => {
                        write_json(&mut stream, "400 Bad Request", json!({ "error": msg })).await
                    }
                }
            }
            ("POST", "/stop") => {
                core.lock().unwrap().stop();
                write_json(&mut stream, "200 OK", json!({ "ok": true })).await;
            }
            _ => {
                write_json(&mut stream, "404 Not Found", json!({ "error": "not_found" })).await;
            }
        }
    }

    async fn serve_ipc(
        token: String,
        core: Arc<Mutex<ManagedCore>>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> Result<(), String> {
        let listener = TcpListener::bind(SERVICE_ADDR)
            .await
            .map_err(|e| format!("failed to bind {SERVICE_ADDR}: {e}"))?;
        let token = Arc::new(token);

        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    if let Ok((stream, _)) = accepted {
                        let tok = token.clone();
                        let c = core.clone();
                        tokio::spawn(async move {
                            handle_client(stream, tok, c).await;
                        });
                    }
                }
            }
        }

        core.lock().unwrap().stop();
        Ok(())
    }

    fn service_main(_arguments: Vec<OsString>) {
        if let Err(err) = run_service() {
            eprintln!("NovaClashService error: {err}");
        }
    }

    fn run_service() -> Result<(), String> {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let tx = Arc::new(Mutex::new(Some(shutdown_tx)));
        let tx_handler = tx.clone();

        let status_handle = service_control_handler::register(
            SERVICE_NAME,
            move |control_event| match control_event {
                ServiceControl::Stop | ServiceControl::Shutdown => {
                    if let Some(sender) = tx_handler.lock().unwrap().take() {
                        let _ = sender.send(true);
                    }
                    ServiceControlHandlerResult::NoError
                }
                ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
                _ => ServiceControlHandlerResult::NotImplemented,
            },
        )
        .map_err(|e| format!("failed to register service control handler: {e}"))?;

        let set_state = |state: ServiceState, exit_code: u32| {
            let controls = if state == ServiceState::Running {
                ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN
            } else {
                ServiceControlAccept::empty()
            };
            let _ = status_handle.set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: state,
                controls_accepted: controls,
                exit_code: ServiceExitCode::Win32(exit_code),
                checkpoint: 0,
                wait_hint: Duration::default(),
                process_id: None,
            });
        };

        let token = generate_token()?;
        let tpath = token_path();
        if let Some(parent) = tpath.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create token dir: {e}"))?;
        }
        std::fs::write(&tpath, &token)
            .map_err(|e| format!("failed to write token file: {e}"))?;

        set_state(ServiceState::Running, 0);

        let core = Arc::new(Mutex::new(ManagedCore::default()));
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| format!("failed to build tokio runtime: {e}"))?;

        let run_result = rt.block_on(serve_ipc(token, core.clone(), shutdown_rx));
        core.lock().unwrap().stop();
        let _ = std::fs::remove_file(&tpath);

        let code = if run_result.is_ok() { 0 } else { 1 };
        set_state(ServiceState::Stopped, code);
        run_result
    }

    fn stop_and_delete_existing(manager: &ServiceManager) {
        if let Ok(service) = manager.open_service(
            SERVICE_NAME,
            ServiceAccess::STOP | ServiceAccess::DELETE | ServiceAccess::QUERY_STATUS,
        ) {
            let _ = service.stop();
            for _ in 0..20 {
                if let Ok(status) = service.query_status() {
                    if status.current_state == ServiceState::Stopped {
                        break;
                    }
                }
                std::thread::sleep(Duration::from_millis(250));
            }
            let _ = service.delete();
            drop(service);
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    fn install_service() -> Result<(), String> {
        let manager = ServiceManager::local_computer(
            None::<&str>,
            ServiceManagerAccess::CONNECT | ServiceManagerAccess::CREATE_SERVICE,
        )
        .map_err(|e| format!("failed to open SCM: {e}"))?;

        stop_and_delete_existing(&manager);

        let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
        let service_info = ServiceInfo {
            name: OsString::from(SERVICE_NAME),
            display_name: OsString::from(SERVICE_DISPLAY_NAME),
            service_type: ServiceType::OWN_PROCESS,
            start_type: ServiceStartType::AutoStart,
            error_control: ServiceErrorControl::Normal,
            executable_path: exe_path,
            launch_arguments: vec![OsString::from("--service")],
            dependencies: vec![],
            account_name: None,
            account_password: None,
        };

        let service = manager
            .create_service(
                &service_info,
                ServiceAccess::START | ServiceAccess::QUERY_STATUS | ServiceAccess::CHANGE_CONFIG,
            )
            .map_err(|e| format!("failed to create service: {e}"))?;

        let _ = service.set_description("Runs NovaClash Mihomo core with TUN privileges.");
        service
            .start(&[] as &[&OsStr])
            .map_err(|e| format!("failed to start service: {e}"))?;
        Ok(())
    }

    fn uninstall_service() -> Result<(), String> {
        let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
            .map_err(|e| format!("failed to open SCM: {e}"))?;
        stop_and_delete_existing(&manager);
        let _ = std::fs::remove_file(token_path());
        Ok(())
    }

    pub fn entry() {
        let arg = std::env::args().nth(1);
        match arg.as_deref() {
            Some("install") => {
                if let Err(e) = install_service() {
                    eprintln!("install failed: {e}");
                    std::process::exit(1);
                }
            }
            Some("uninstall") => {
                if let Err(e) = uninstall_service() {
                    eprintln!("uninstall failed: {e}");
                    std::process::exit(1);
                }
            }
            Some("--service") | None => {
                if let Err(e) = service_dispatcher::start(SERVICE_NAME, ffi_service_main) {
                    eprintln!("service dispatcher failed: {e}");
                    std::process::exit(1);
                }
            }
            Some(other) => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod mac_service {
    use std::ffi::OsStr;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use novaclash_lib::service_ipc::{
        MACOS_HELPER_BIN, MACOS_LAUNCHD_LABEL, MACOS_LAUNCHD_PLIST, SERVICE_ADDR, SERVICE_VERSION,
        token_path,
    };
    use ring::rand::{SecureRandom, SystemRandom};
    use serde::Deserialize;
    use serde_json::{Value, json};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::watch;

    #[derive(Default)]
    struct ManagedCore {
        child: Option<Child>,
    }

    impl ManagedCore {
        fn stop(&mut self) {
            if let Some(mut child) = self.child.take() {
                let pid = child.id() as libc::pid_t;
                // SAFETY: sending SIGTERM to our own child process is valid.
                unsafe {
                    libc::kill(pid, libc::SIGTERM);
                }
                for _ in 0..10 {
                    if matches!(child.try_wait(), Ok(Some(_))) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let _ = child.kill();
                let _ = child.wait();
            }
        }

        fn running_pid(&mut self) -> Option<u32> {
            let alive = match self.child.as_mut() {
                Some(child) => matches!(child.try_wait(), Ok(None)),
                None => false,
            };
            if !alive {
                self.child = None;
                return None;
            }
            self.child.as_ref().map(Child::id)
        }

        fn running_memory(&mut self) -> u64 {
            let Some(pid) = self.running_pid() else {
                return 0;
            };
            // SAFETY: `rusage_info_v4` is a plain C struct zero-initialized for `proc_pid_rusage`.
            unsafe {
                let mut info: libc::rusage_info_v4 = std::mem::zeroed();
                let rc = libc::proc_pid_rusage(
                    pid as libc::c_int,
                    libc::RUSAGE_INFO_V4,
                    (&mut info as *mut libc::rusage_info_v4).cast(),
                );
                if rc == 0 {
                    info.ri_phys_footprint
                } else {
                    0
                }
            }
        }

        fn start(&mut self, binary: &Path, work_dir: &Path, config: &Path) -> Result<u32, String> {
            self.stop();

            let file_name = binary
                .file_name()
                .and_then(OsStr::to_str)
                .unwrap_or_default();
            if file_name != "mihomo" {
                return Err("binary must be mihomo".to_string());
            }
            if !binary.is_file() {
                return Err(format!("binary not found: {}", binary.display()));
            }
            if !config.is_file() {
                return Err(format!("config not found: {}", config.display()));
            }
            std::fs::create_dir_all(work_dir)
                .map_err(|e| format!("failed to create work_dir: {e}"))?;

            if let Ok(meta) = std::fs::metadata(binary) {
                let mode = meta.permissions().mode();
                if mode & 0o111 == 0 {
                    let mut perms = meta.permissions();
                    perms.set_mode(mode | 0o755);
                    let _ = std::fs::set_permissions(binary, perms);
                }
            }

            let child = Command::new(binary)
                .current_dir(work_dir)
                .arg("-d")
                .arg(work_dir)
                .arg("-f")
                .arg(config)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| format!("failed to spawn mihomo: {e}"))?;

            let pid = child.id();
            self.child = Some(child);
            Ok(pid)
        }
    }

    impl Drop for ManagedCore {
        fn drop(&mut self) {
            self.stop();
        }
    }

    #[derive(Deserialize)]
    struct StartRequest {
        binary: String,
        work_dir: String,
        config: String,
    }

    fn generate_token() -> Result<String, String> {
        let rng = SystemRandom::new();
        let mut bytes = [0u8; 32];
        rng.fill(&mut bytes)
            .map_err(|_| "failed to generate random token".to_string())?;
        let mut hex = String::with_capacity(64);
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut hex, "{b:02x}");
        }
        Ok(hex)
    }

    fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
        if a.len() != b.len() {
            return false;
        }
        let mut diff = 0u8;
        for (x, y) in a.iter().zip(b.iter()) {
            diff |= x ^ y;
        }
        diff == 0
    }

    async fn write_json(stream: &mut TcpStream, status_line: &str, body: Value) {
        let payload = body.to_string();
        let response = format!(
            "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            payload.len(),
            payload
        );
        let _ = stream.write_all(response.as_bytes()).await;
        let _ = stream.shutdown().await;
    }

    async fn read_http_request(
        stream: &mut TcpStream,
    ) -> Result<(String, String, Option<String>, Vec<u8>), &'static str> {
        const MAX_REQUEST_BYTES: usize = 128 * 1024;
        let mut buf = Vec::with_capacity(4096);
        let mut chunk = [0u8; 2048];
        let header_end;

        loop {
            let n = stream.read(&mut chunk).await.map_err(|_| "read_error")?;
            if n == 0 {
                return Err("eof");
            }
            buf.extend_from_slice(&chunk[..n]);
            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                header_end = pos + 4;
                break;
            }
            if buf.len() > MAX_REQUEST_BYTES {
                return Err("too_large");
            }
        }

        let header_str = std::str::from_utf8(&buf[..header_end]).map_err(|_| "invalid_utf8")?;
        let mut lines = header_str.split("\r\n");
        let req_line = lines.next().ok_or("empty_request")?;
        let mut parts = req_line.split_whitespace();
        let method = parts.next().ok_or("missing_method")?.to_string();
        let path = parts
            .next()
            .ok_or("missing_path")?
            .split('?')
            .next()
            .unwrap_or("/")
            .to_string();

        let mut content_length: usize = 0;
        let mut authorization: Option<String> = None;
        for line in lines {
            if line.is_empty() {
                continue;
            }
            if let Some((name, value)) = line.split_once(':') {
                let name_lower = name.trim().to_ascii_lowercase();
                let val = value.trim();
                if name_lower == "content-length" {
                    content_length = val.parse().map_err(|_| "invalid_content_length")?;
                } else if name_lower == "authorization" {
                    authorization = Some(val.to_string());
                }
            }
        }

        if header_end + content_length > MAX_REQUEST_BYTES {
            return Err("too_large");
        }

        while buf.len() < header_end + content_length {
            let n = stream.read(&mut chunk).await.map_err(|_| "read_error")?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..n]);
        }

        let body_end = (header_end + content_length).min(buf.len());
        let body = buf[header_end..body_end].to_vec();
        Ok((method, path, authorization, body))
    }

    async fn handle_client(
        mut stream: TcpStream,
        expected_token: Arc<String>,
        core: Arc<Mutex<ManagedCore>>,
    ) {
        let Ok((method, path, auth, body)) =
            tokio::time::timeout(Duration::from_secs(5), read_http_request(&mut stream))
                .await
                .unwrap_or(Err("timeout"))
        else {
            write_json(&mut stream, "400 Bad Request", json!({ "error": "bad_request" })).await;
            return;
        };

        if method == "GET" && path == "/ping" {
            write_json(
                &mut stream,
                "200 OK",
                json!({ "ok": true, "version": SERVICE_VERSION }),
            )
            .await;
            return;
        }

        let authorized = auth
            .as_deref()
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(|t| constant_time_eq(t.as_bytes(), expected_token.as_bytes()))
            .unwrap_or(false);
        if !authorized {
            write_json(
                &mut stream,
                "401 Unauthorized",
                json!({ "error": "unauthorized" }),
            )
            .await;
            return;
        }

        match (method.as_str(), path.as_str()) {
            ("GET", "/status") => {
                let (pid, memory) = {
                    let mut guard = core.lock().unwrap();
                    let pid = guard.running_pid();
                    let memory = if pid.is_some() {
                        guard.running_memory()
                    } else {
                        0
                    };
                    (pid, memory)
                };
                write_json(
                    &mut stream,
                    "200 OK",
                    json!({ "running": pid.is_some(), "pid": pid, "memory": memory }),
                )
                .await;
            }
            ("POST", "/start") => {
                let req: StartRequest = match serde_json::from_slice(&body) {
                    Ok(r) => r,
                    Err(e) => {
                        write_json(
                            &mut stream,
                            "400 Bad Request",
                            json!({ "error": format!("invalid json: {e}") }),
                        )
                        .await;
                        return;
                    }
                };
                let result = core.lock().unwrap().start(
                    Path::new(&req.binary),
                    Path::new(&req.work_dir),
                    Path::new(&req.config),
                );
                match result {
                    Ok(pid) => write_json(&mut stream, "200 OK", json!({ "pid": pid })).await,
                    Err(msg) => {
                        write_json(&mut stream, "400 Bad Request", json!({ "error": msg })).await
                    }
                }
            }
            ("POST", "/stop") => {
                core.lock().unwrap().stop();
                write_json(&mut stream, "200 OK", json!({ "ok": true })).await;
            }
            _ => {
                write_json(&mut stream, "404 Not Found", json!({ "error": "not_found" })).await;
            }
        }
    }

    async fn serve_ipc(
        token: String,
        core: Arc<Mutex<ManagedCore>>,
        mut shutdown_rx: watch::Receiver<bool>,
    ) -> Result<(), String> {
        let listener = TcpListener::bind(SERVICE_ADDR)
            .await
            .map_err(|e| format!("failed to bind {SERVICE_ADDR}: {e}"))?;
        let token = Arc::new(token);

        loop {
            tokio::select! {
                changed = shutdown_rx.changed() => {
                    if changed.is_err() || *shutdown_rx.borrow() {
                        break;
                    }
                }
                accepted = listener.accept() => {
                    if let Ok((stream, _)) = accepted {
                        let tok = token.clone();
                        let c = core.clone();
                        tokio::spawn(async move {
                            handle_client(stream, tok, c).await;
                        });
                    }
                }
            }
        }

        core.lock().unwrap().stop();
        Ok(())
    }

    fn run_service() -> Result<(), String> {
        let token = generate_token()?;
        let tpath = token_path();
        if let Some(parent) = tpath.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create token dir: {e}"))?;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755));
        }
        std::fs::write(&tpath, &token)
            .map_err(|e| format!("failed to write token file: {e}"))?;
        let _ = std::fs::set_permissions(&tpath, std::fs::Permissions::from_mode(0o644));

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let core = Arc::new(Mutex::new(ManagedCore::default()));
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .map_err(|e| format!("failed to build tokio runtime: {e}"))?;

        let run_result = rt.block_on(async {
            let sig_tx = shutdown_tx.clone();
            tokio::spawn(async move {
                let mut sigterm =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
                let mut sigint =
                    tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt()).ok();
                tokio::select! {
                    _ = async { if let Some(s) = sigterm.as_mut() { s.recv().await; } else { std::future::pending::<()>().await; } } => {}
                    _ = async { if let Some(s) = sigint.as_mut() { s.recv().await; } else { std::future::pending::<()>().await; } } => {}
                }
                let _ = sig_tx.send(true);
            });
            serve_ipc(token, core.clone(), shutdown_rx).await
        });

        core.lock().unwrap().stop();
        let _ = std::fs::remove_file(&tpath);
        run_result
    }

    fn plist_body() -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{MACOS_LAUNCHD_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{MACOS_HELPER_BIN}</string>
        <string>--service</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
</dict>
</plist>
"#
        )
    }

    fn install_service() -> Result<(), String> {
        let exe_path = std::env::current_exe().map_err(|e| e.to_string())?;
        let helper_dest = Path::new(MACOS_HELPER_BIN);
        if let Some(parent) = helper_dest.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create helper dir: {e}"))?;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o755));
        }

        let _ = Command::new("/bin/launchctl")
            .args(["bootout", &format!("system/{MACOS_LAUNCHD_LABEL}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = std::fs::remove_file("/Library/PrivilegedHelperTools/com.novaclash.service");

        if exe_path != helper_dest {
            let _ = std::fs::remove_file(helper_dest);
            std::fs::copy(&exe_path, helper_dest)
                .map_err(|e| format!("failed to copy helper binary: {e}"))?;
        }
        std::fs::set_permissions(helper_dest, std::fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("failed to chmod helper binary: {e}"))?;
        let _ = Command::new("/usr/sbin/chown")
            .args(["root:wheel", MACOS_HELPER_BIN])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("/usr/bin/xattr")
            .args(["-c", MACOS_HELPER_BIN])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", "-", MACOS_HELPER_BIN])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        let plist_path = Path::new(MACOS_LAUNCHD_PLIST);
        std::fs::write(plist_path, plist_body())
            .map_err(|e| format!("failed to write launchd plist: {e}"))?;
        std::fs::set_permissions(plist_path, std::fs::Permissions::from_mode(0o644))
            .map_err(|e| format!("failed to chmod launchd plist: {e}"))?;
        let _ = Command::new("/usr/sbin/chown")
            .args(["root:wheel", MACOS_LAUNCHD_PLIST])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("/usr/bin/xattr")
            .args(["-c", MACOS_LAUNCHD_PLIST])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();

        let status = Command::new("/bin/launchctl")
            .args(["bootstrap", "system", MACOS_LAUNCHD_PLIST])
            .status()
            .map_err(|e| format!("failed to invoke launchctl bootstrap: {e}"))?;
        if !status.success() {
            let fallback = Command::new("/bin/launchctl")
                .args(["load", "-w", MACOS_LAUNCHD_PLIST])
                .status()
                .map_err(|e| format!("failed to invoke launchctl load: {e}"))?;
            if !fallback.success() {
                return Err("launchctl failed to load NovaClash service".to_string());
            }
        }
        Ok(())
    }

    fn uninstall_service() -> Result<(), String> {
        let _ = Command::new("/bin/launchctl")
            .args(["bootout", &format!("system/{MACOS_LAUNCHD_LABEL}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("/bin/launchctl")
            .args(["unload", "-w", MACOS_LAUNCHD_PLIST])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = std::fs::remove_file(MACOS_LAUNCHD_PLIST);
        let _ = std::fs::remove_file(MACOS_HELPER_BIN);
        let _ = std::fs::remove_file("/Library/PrivilegedHelperTools/com.novaclash.service");
        let _ = std::fs::remove_file(token_path());
        Ok(())
    }

    pub fn entry() {
        let arg = std::env::args().nth(1);
        match arg.as_deref() {
            Some("install") => {
                if let Err(e) = install_service() {
                    eprintln!("install failed: {e}");
                    std::process::exit(1);
                }
            }
            Some("uninstall") => {
                if let Err(e) = uninstall_service() {
                    eprintln!("uninstall failed: {e}");
                    std::process::exit(1);
                }
            }
            Some("--service") | None => {
                if let Err(e) = run_service() {
                    eprintln!("NovaClashService error: {e}");
                    std::process::exit(1);
                }
            }
            Some(other) => {
                eprintln!("unknown argument: {other}");
                std::process::exit(2);
            }
        }
    }
}

fn main() {
    #[cfg(windows)]
    win_service::entry();
    #[cfg(target_os = "macos")]
    mac_service::entry();
}
