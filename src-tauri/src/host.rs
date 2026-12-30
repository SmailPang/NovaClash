//! Host integration: the system proxy and starting with the session.
//!
//! Both are Windows registry edits. Other platforms compile to no-ops so the
//! commands stay present without pretending to work.

#[cfg(windows)]
mod imp {
    use winreg::RegKey;
    use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

    const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_NAME: &str = if cfg!(debug_assertions) {
        "NovaClashDev"
    } else {
        "NovaClash"
    };

    fn same_exe(command: &str, exe: &str) -> bool {
        command.trim().trim_matches('"').eq_ignore_ascii_case(exe)
    }

    pub fn owns_proxy(port: u16) -> bool {
        RegKey::predef(HKEY_CURRENT_USER)
            .open_subkey(INTERNET_SETTINGS)
            .ok()
            .and_then(|key| key.get_value::<String, _>("ProxyServer").ok())
            .is_some_and(|address| address == format!("127.0.0.1:{port}"))
    }

    const FIELDS: [&str; 3] = ["ProxyServer", "ProxyOverride", "ProxyEnable"];
    type Snapshot = [Option<winreg::RegValue>; 3];
    static PREVIOUS: std::sync::Mutex<Option<(String, Snapshot)>> = std::sync::Mutex::new(None);

    fn snapshot(key: &RegKey) -> std::io::Result<Snapshot> {
        let mut values = [None, None, None];
        for (slot, name) in values.iter_mut().zip(FIELDS) {
            match key.get_raw_value(name) {
                Ok(value) => *slot = Some(value),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => (),
                Err(err) => return Err(err),
            }
        }
        Ok(values)
    }

    fn restore(key: &RegKey, old: &Snapshot, keep_override: bool) -> std::io::Result<()> {
        for (i, name) in FIELDS.into_iter().enumerate().rev() {
            if keep_override && name == "ProxyOverride" {
                continue;
            }
            if let Some(value) = &old[i] {
                key.set_raw_value(name, value)?;
            } else if let Err(error) = key.delete_value(name) {
                if error.kind() != std::io::ErrorKind::NotFound {
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    fn notify_windows() {
        use windows_sys::Win32::Networking::WinInet::{
            INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED, InternetSetOptionW,
        };
        // These process-wide WinINet notifications accept null handles and no data.
        unsafe {
            for option in [INTERNET_OPTION_SETTINGS_CHANGED, INTERNET_OPTION_REFRESH] {
                InternetSetOptionW(std::ptr::null(), option, std::ptr::null(), 0);
            }
        }
    }

    fn can_restore(owned: &str, requested: &str, current: &str, enabled: bool) -> bool {
        owned == requested && requested == current && enabled
    }

    fn snapshot_points_to_self(old: &Snapshot, address: &str) -> bool {
        let enabled = old[2]
            .as_ref()
            .is_some_and(|v| v.bytes == 1u32.to_le_bytes());
        let server = old[0]
            .as_ref()
            .and_then(|v| String::from_utf8(v.bytes.clone()).ok())
            .unwrap_or_default();
        let server = server.trim_end_matches('\0');
        enabled && (server.is_empty() || server.eq_ignore_ascii_case(address))
    }

    fn disable_proxy_flag(key: &RegKey) -> Result<(), String> {
        key.set_value("ProxyEnable", &0u32)
            .map_err(|e| e.to_string())?;
        notify_windows();
        Ok(())
    }

    #[test]
    fn never_restore_over_external_changes() {
        assert!(can_restore("A", "A", "A", true));
        assert!(!can_restore("A", "A", "B", true));
        assert!(!can_restore("A", "B", "B", true));
        assert!(!can_restore("A", "A", "A", false));
    }

    #[test]
    fn self_pointing_snapshot_is_detected() {
        let on = || {
            Some(winreg::RegValue {
                vtype: winreg::enums::REG_DWORD,
                bytes: 1u32.to_le_bytes().to_vec(),
            })
        };
        let off = || {
            Some(winreg::RegValue {
                vtype: winreg::enums::REG_DWORD,
                bytes: 0u32.to_le_bytes().to_vec(),
            })
        };
        let addr = |s: &[u8]| {
            Some(winreg::RegValue {
                vtype: winreg::enums::REG_SZ,
                bytes: s.to_vec(),
            })
        };
        assert!(snapshot_points_to_self(&[addr(b"127.0.0.1:7890\0"), None, on()], "127.0.0.1:7890"));
        assert!(!snapshot_points_to_self(&[addr(b"127.0.0.1:7892\0"), None, on()], "127.0.0.1:7890"));
        assert!(!snapshot_points_to_self(&[addr(b"127.0.0.1:7890\0"), None, off()], "127.0.0.1:7890"));
    }

    pub fn set_system_proxy(
        host: &str,
        port: u16,
        enable: bool,
        bypass: Option<&str>,
        _pac_url: Option<&str>,
    ) -> Result<(), String> {
        const DEFAULT_BYPASS: &str = "localhost;127.*;10.*;172.16.*;192.168.*;[::1];<local>";
        let formatted_bypass: String = bypass
            .map(|raw| {
                raw.lines()
                    .flat_map(|l| l.split(';'))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(";")
            })
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_BYPASS.to_string());
        let bypass_val = formatted_bypass.as_str();
        let mut saved = PREVIOUS.lock().unwrap();
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let settings = hkcu
            .open_subkey_with_flags(INTERNET_SETTINGS, KEY_READ | KEY_WRITE)
            .map_err(|error| error.to_string())?;

        let address = format!("{host}:{port}");
        let current = settings
            .get_value::<String, _>("ProxyServer")
            .unwrap_or_default();
        let active = system_proxy_enabled();
        if !enable {
            if let Some((owner, old)) = saved.as_ref() {
                if can_restore(owner, &address, &current, active) {
                    if snapshot_points_to_self(old, &address) {
                        disable_proxy_flag(&settings)?;
                    } else {
                        let keep = settings
                            .get_value::<String, _>("ProxyOverride")
                            .as_deref()
                            .ok()
                            .is_some_and(|v| v != bypass_val && v != DEFAULT_BYPASS);
                        restore(&settings, old, keep).map_err(|e| e.to_string())?;
                        notify_windows();
                    }
                } else if active && current == address {
                    disable_proxy_flag(&settings)?;
                }
            } else if active && current == address {
                disable_proxy_flag(&settings)?;
            }
            *saved = None;
            return Ok(());
        }
        if active && current == address {
            let _ = settings.set_value("ProxyOverride", &bypass_val);
            notify_windows();
            if saved.is_none() {
                *saved = Some((address, [None, None, None]));
            }
            return Ok(());
        }
        let old = snapshot(&settings).map_err(|e| e.to_string())?;
        let is_self = snapshot_points_to_self(&old, &address);
        let write = settings
            .set_value("ProxyServer", &address)
            .and_then(|_| settings.set_value("ProxyOverride", &bypass_val))
            .and_then(|_| settings.set_value("ProxyEnable", &1u32));
        if let Err(error) = write {
            let _ = restore(&settings, &old, false);
            return Err(error.to_string());
        }
        if let Some(entry) = saved.as_mut() {
            entry.0 = address;
        } else {
            let stored_old = if is_self { [None, None, None] } else { old };
            *saved = Some((address, stored_old));
        }
        notify_windows();
        Ok(())
    }

    pub fn system_proxy_enabled() -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let Ok(settings) = hkcu.open_subkey(INTERNET_SETTINGS) else {
            return false;
        };
        settings
            .get_value::<u32, _>("ProxyEnable")
            .map(|value| value == 1)
            .unwrap_or(false)
    }

    /// Registers or removes the app's own start-up entry.
    pub fn set_auto_launch(exe: &str, enable: bool) -> Result<(), String> {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let run = hkcu
            .open_subkey_with_flags(RUN_KEY, KEY_READ | KEY_WRITE)
            .map_err(|error| error.to_string())?;
        match run.get_value::<String, _>(RUN_NAME) {
            Ok(command) if !same_exe(&command, exe) => {
                return Err("启动项属于其他版本，未作修改".into());
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
                return Err(error.to_string());
            }
            _ => {}
        }
        if enable {
            run.set_value(RUN_NAME, &format!("\"{exe}\""))
                .map_err(|error| error.to_string())
        } else {
            match run.delete_value(RUN_NAME) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error.to_string()),
            }
        }
    }

    pub fn auto_launch_enabled() -> bool {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let Ok(run) = hkcu.open_subkey(RUN_KEY) else {
            return false;
        };
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        run.get_value::<String, _>(RUN_NAME)
            .is_ok_and(|command| same_exe(&command, &exe.to_string_lossy()))
    }

    #[test]
    fn startup_entry_must_match_this_executable() {
        assert!(same_exe(
            r#""D:\App\NovaClash.exe""#,
            r"d:\app\novaclash.exe"
        ));
        assert!(!same_exe(
            r"D:\Release\NovaClash.exe",
            r"D:\Debug\NovaClash.exe"
        ));
        assert!(!same_exe(
            r#""D:\App\NovaClash.exe" --extra"#,
            r"D:\App\NovaClash.exe"
        ));
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::path::PathBuf;
    use std::process::Command;
    use std::sync::Mutex;

    const AGENT_LABEL: &str = if cfg!(debug_assertions) {
        "com.novaclash.app.dev"
    } else {
        "com.novaclash.app"
    };

    const DEFAULT_MAC_BYPASS: &[&str] = &[
        "127.0.0.1",
        "localhost",
        "*.local",
        "169.254/16",
        "10.0.0.0/8",
        "172.16.0.0/12",
        "192.168.0.0/16",
        "::1",
        "timestamp.apple.com",
        "sequoia.apple.com",
        "seed-sequoia.siri.apple.com",
    ];

    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    struct ProxyEntry {
        enabled: bool,
        server: String,
        port: u16,
    }

    #[derive(Clone, Debug, Default)]
    struct ServiceSnapshot {
        service: String,
        http: ProxyEntry,
        https: ProxyEntry,
        socks: ProxyEntry,
        bypass: Vec<String>,
    }

    static PREVIOUS: Mutex<Option<(String, u16, Vec<ServiceSnapshot>)>> = Mutex::new(None);

    fn run_networksetup(args: &[&str]) -> Result<String, String> {
        let output = Command::new("/usr/sbin/networksetup")
            .args(args)
            .output()
            .map_err(|e| format!("无法执行 networksetup：{e}"))?;
        if output.status.success() {
            Ok(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let detail = if !stderr.is_empty() { stderr } else { stdout };
            Err(if detail.is_empty() {
                format!("networksetup 退出码 {:?}", output.status.code())
            } else {
                detail
            })
        }
    }

    fn parse_network_services(raw: &str) -> Vec<String> {
        raw.lines()
            .skip(1)
            .map(str::trim)
            .filter(|line| !line.is_empty() && !line.starts_with('*'))
            .map(str::to_string)
            .collect()
    }

    fn parse_default_interface(raw: &str) -> Option<String> {
        raw.lines().find_map(|line| {
            let trimmed = line.trim();
            trimmed
                .strip_prefix("interface:")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        })
    }

    fn parse_service_for_device(order_output: &str, device: &str) -> Option<String> {
        let mut current_service: Option<String> = None;
        for line in order_output.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('(') {
                if let Some(idx) = trimmed.find(')') {
                    let header = trimmed[1..idx].trim();
                    if header.chars().all(|c| c.is_ascii_digit()) {
                        let name = trimmed[idx + 1..].trim();
                        if !name.is_empty() && !name.starts_with('*') {
                            current_service = Some(name.to_string());
                        } else {
                            current_service = None;
                        }
                        continue;
                    }
                }
            }
            if let Some(svc) = current_service.as_ref() {
                if let Some(dev_pos) = trimmed.find("Device:") {
                    let dev = trimmed[dev_pos + "Device:".len()..]
                        .trim()
                        .trim_end_matches(')')
                        .trim();
                    if dev == device {
                        return Some(svc.clone());
                    }
                }
            }
        }
        None
    }

    fn target_network_services() -> Result<Vec<String>, String> {
        // Fast path: only configure the active default-route network service (e.g. Ethernet / Wi-Fi)
        // instead of iterating every inactive bridge/USB service.
        if let Ok(route_out) = Command::new("/sbin/route")
            .args(["-n", "get", "default"])
            .output()
        {
            if route_out.status.success() {
                let text = String::from_utf8_lossy(&route_out.stdout);
                if let Some(device) = parse_default_interface(&text) {
                    if let Ok(order_out) = run_networksetup(&["-listnetworkserviceorder"]) {
                        if let Some(service) = parse_service_for_device(&order_out, &device) {
                            return Ok(vec![service]);
                        }
                    }
                }
            }
        }
        let out = run_networksetup(&["-listallnetworkservices"])?;
        let services: Vec<String> = parse_network_services(&out)
            .into_iter()
            .filter(|s| !s.eq_ignore_ascii_case("Thunderbolt Bridge"))
            .collect();
        if services.is_empty() {
            let all = parse_network_services(&out);
            if all.is_empty() {
                return Err("未找到可用的 macOS 网络服务".into());
            }
            return Ok(all);
        }
        Ok(services)
    }

    fn parse_proxy_entry(raw: &str) -> ProxyEntry {
        let mut entry = ProxyEntry::default();
        for line in raw.lines() {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "Enabled" => entry.enabled = val.eq_ignore_ascii_case("Yes"),
                "Server" => entry.server = val.to_string(),
                "Port" => entry.port = val.parse().unwrap_or(0),
                _ => {}
            }
        }
        entry
    }

    fn query_proxy(flag: &str, service: &str) -> ProxyEntry {
        run_networksetup(&[flag, service])
            .map(|out| parse_proxy_entry(&out))
            .unwrap_or_default()
    }

    fn query_bypass(service: &str) -> Vec<String> {
        let Ok(out) = run_networksetup(&["-getproxybypassdomains", service]) else {
            return Vec::new();
        };
        let lines: Vec<String> = out
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        if lines
            .first()
            .is_some_and(|l| l.starts_with("There aren't any bypass domains"))
        {
            return Vec::new();
        }
        lines
    }

    fn snapshot_service(service: &str) -> ServiceSnapshot {
        std::thread::scope(|s| {
            let h_http = s.spawn(|| query_proxy("-getwebproxy", service));
            let h_https = s.spawn(|| query_proxy("-getsecurewebproxy", service));
            let h_socks = s.spawn(|| query_proxy("-getsocksfirewallproxy", service));
            let h_bypass = s.spawn(|| query_bypass(service));
            ServiceSnapshot {
                service: service.to_string(),
                http: h_http.join().unwrap_or_default(),
                https: h_https.join().unwrap_or_default(),
                socks: h_socks.join().unwrap_or_default(),
                bypass: h_bypass.join().unwrap_or_default(),
            }
        })
    }

    fn matches_target(entry: &ProxyEntry, host: &str, port: u16) -> bool {
        entry.enabled && entry.port == port && entry.server.eq_ignore_ascii_case(host)
    }

    fn format_bypass_domains(bypass: Option<&str>) -> Vec<String> {
        let parsed: Vec<String> = bypass
            .map(|raw| {
                raw.lines()
                    .flat_map(|l| l.split([';', ',']))
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("<local>"))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        if parsed.is_empty() {
            DEFAULT_MAC_BYPASS.iter().map(|s| (*s).to_string()).collect()
        } else {
            parsed
        }
    }

    fn restore_proxy_entry(
        set_flag: &str,
        state_flag: &str,
        service: &str,
        entry: &ProxyEntry,
    ) -> Result<(), String> {
        if entry.enabled && !entry.server.is_empty() && entry.port > 0 {
            let port_str = entry.port.to_string();
            run_networksetup(&[set_flag, service, &entry.server, &port_str])?;
            run_networksetup(&[state_flag, service, "on"])?;
        } else {
            run_networksetup(&[state_flag, service, "off"])?;
        }
        Ok(())
    }

    fn parse_scutil_proxy(raw: &str) -> (bool, Option<(String, u16)>, Option<(String, u16)>) {
        let mut http_en = false;
        let mut http_host = String::new();
        let mut http_port: u16 = 0;
        let mut https_en = false;
        let mut socks_en = false;
        let mut socks_host = String::new();
        let mut socks_port: u16 = 0;

        for line in raw.lines() {
            let Some((k, v)) = line.split_once(':') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "HTTPEnable" => http_en = val == "1",
                "HTTPProxy" => http_host = val.to_string(),
                "HTTPPort" => http_port = val.parse().unwrap_or(0),
                "HTTPSEnable" => https_en = val == "1",
                "SOCKSEnable" => socks_en = val == "1",
                "SOCKSProxy" => socks_host = val.to_string(),
                "SOCKSPort" => socks_port = val.parse().unwrap_or(0),
                _ => {}
            }
        }
        let any_enabled = http_en || https_en || socks_en;
        let http = if http_en && !http_host.is_empty() && http_port > 0 {
            Some((http_host, http_port))
        } else {
            None
        };
        let socks = if socks_en && !socks_host.is_empty() && socks_port > 0 {
            Some((socks_host, socks_port))
        } else {
            None
        };
        (any_enabled, http, socks)
    }

    fn scutil_proxy_output() -> Option<String> {
        let output = Command::new("/usr/sbin/scutil")
            .arg("--proxy")
            .output()
            .ok()?;
        if output.status.success() {
            Some(String::from_utf8_lossy(&output.stdout).into_owned())
        } else {
            None
        }
    }

    pub fn owns_proxy(port: u16) -> bool {
        let Some(raw) = scutil_proxy_output() else {
            return false;
        };
        let (_, http, socks) = parse_scutil_proxy(&raw);
        let is_local = |h: &str| h == "127.0.0.1" || h.eq_ignore_ascii_case("localhost");
        http.is_some_and(|(h, p)| is_local(&h) && p == port)
            || socks.is_some_and(|(h, p)| is_local(&h) && p == port)
    }

    pub fn system_proxy_enabled() -> bool {
        let Some(raw) = scutil_proxy_output() else {
            return false;
        };
        let (enabled, _, _) = parse_scutil_proxy(&raw);
        enabled
    }

    pub fn set_system_proxy(
        host: &str,
        port: u16,
        enable: bool,
        bypass: Option<&str>,
        _pac_url: Option<&str>,
    ) -> Result<(), String> {
        let services = target_network_services()?;
        let mut saved = PREVIOUS.lock().unwrap();
        let port_str = port.to_string();

        if !enable {
            let mut last_err = None;
            let mut succeeded = 0usize;
            if let Some((owner_host, owner_port, snapshots)) = saved.take() {
                for snap in snapshots {
                    let cur_http = query_proxy("-getwebproxy", &snap.service);
                    let cur_https = query_proxy("-getsecurewebproxy", &snap.service);
                    let cur_socks = query_proxy("-getsocksfirewallproxy", &snap.service);
                    let mut ok = true;
                    if matches_target(&cur_http, &owner_host, owner_port)
                        || matches_target(&cur_http, host, port)
                    {
                        let target = if matches_target(&snap.http, &owner_host, owner_port) {
                            ProxyEntry::default()
                        } else {
                            snap.http.clone()
                        };
                        if let Err(e) = restore_proxy_entry(
                            "-setwebproxy",
                            "-setwebproxystate",
                            &snap.service,
                            &target,
                        ) {
                            last_err = Some(e);
                            ok = false;
                        }
                    }
                    if matches_target(&cur_https, &owner_host, owner_port)
                        || matches_target(&cur_https, host, port)
                    {
                        let target = if matches_target(&snap.https, &owner_host, owner_port) {
                            ProxyEntry::default()
                        } else {
                            snap.https.clone()
                        };
                        if let Err(e) = restore_proxy_entry(
                            "-setsecurewebproxy",
                            "-setsecurewebproxystate",
                            &snap.service,
                            &target,
                        ) {
                            last_err = Some(e);
                            ok = false;
                        }
                    }
                    if matches_target(&cur_socks, &owner_host, owner_port)
                        || matches_target(&cur_socks, host, port)
                    {
                        let target = if matches_target(&snap.socks, &owner_host, owner_port) {
                            ProxyEntry::default()
                        } else {
                            snap.socks.clone()
                        };
                        if let Err(e) = restore_proxy_entry(
                            "-setsocksfirewallproxy",
                            "-setsocksfirewallproxystate",
                            &snap.service,
                            &target,
                        ) {
                            last_err = Some(e);
                            ok = false;
                        }
                    }
                    if !snap.bypass.is_empty() {
                        let mut args: Vec<&str> = vec!["-setproxybypassdomains", &snap.service];
                        args.extend(snap.bypass.iter().map(String::as_str));
                        let _ = run_networksetup(&args);
                    }
                    if ok {
                        succeeded += 1;
                    }
                }
            } else {
                for service in &services {
                    let cur_http = query_proxy("-getwebproxy", service);
                    let cur_https = query_proxy("-getsecurewebproxy", service);
                    let cur_socks = query_proxy("-getsocksfirewallproxy", service);
                    let mut touched = false;
                    if matches_target(&cur_http, host, port) {
                        touched = true;
                        if let Err(e) = run_networksetup(&["-setwebproxystate", service, "off"]) {
                            last_err = Some(e);
                        } else {
                            succeeded += 1;
                        }
                    }
                    if matches_target(&cur_https, host, port) {
                        touched = true;
                        if let Err(e) =
                            run_networksetup(&["-setsecurewebproxystate", service, "off"])
                        {
                            last_err = Some(e);
                        } else {
                            succeeded += 1;
                        }
                    }
                    if matches_target(&cur_socks, host, port) {
                        touched = true;
                        if let Err(e) =
                            run_networksetup(&["-setsocksfirewallproxystate", service, "off"])
                        {
                            last_err = Some(e);
                        } else {
                            succeeded += 1;
                        }
                    }
                    if !touched {
                        succeeded += 1;
                    }
                }
            }
            if succeeded == 0 {
                if let Some(err) = last_err {
                    return Err(format!("关闭 macOS 系统代理失败：{err}"));
                }
            }
            return Ok(());
        }

        let bypass_list = format_bypass_domains(bypass);
        let mut snapshots = Vec::new();
        let mut succeeded = 0usize;
        let mut last_err = None;

        for service in &services {
            if saved.is_none() {
                snapshots.push(snapshot_service(service));
            }
            // `-set*proxy` automatically enables the proxy state on macOS, avoiding 3 redundant calls.
            let res = run_networksetup(&["-setwebproxy", service, host, &port_str])
                .and_then(|_| run_networksetup(&["-setsecurewebproxy", service, host, &port_str]))
                .and_then(|_| {
                    run_networksetup(&["-setsocksfirewallproxy", service, host, &port_str])
                })
                .and_then(|_| {
                    let mut args: Vec<&str> = vec!["-setproxybypassdomains", service];
                    args.extend(bypass_list.iter().map(String::as_str));
                    run_networksetup(&args)
                });
            match res {
                Ok(_) => succeeded += 1,
                Err(e) => last_err = Some(e),
            }
        }

        if succeeded == 0 {
            return Err(format!(
                "设置 macOS 系统代理失败：{}",
                last_err.unwrap_or_else(|| "无可用网络服务".into())
            ));
        }

        if let Some(entry) = saved.as_mut() {
            entry.0 = host.to_string();
            entry.1 = port;
        } else {
            *saved = Some((host.to_string(), port, snapshots));
        }
        Ok(())
    }

    fn launch_agent_path() -> Result<PathBuf, String> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "无法读取用户主目录".to_string())?;
        Ok(home
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{AGENT_LABEL}.plist")))
    }

    fn xml_escape(s: &str) -> String {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    fn plist_content(exe: &str) -> String {
        let escaped_exe = xml_escape(exe);
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{AGENT_LABEL}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{escaped_exe}</string>
    </array>
    <key>RunAtLoad</key>
    <true/>
</dict>
</plist>
"#
        )
    }

    pub fn set_auto_launch(exe: &str, enable: bool) -> Result<(), String> {
        let path = launch_agent_path()?;
        if enable {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("无法创建 LaunchAgents 目录：{e}"))?;
            }
            std::fs::write(&path, plist_content(exe))
                .map_err(|e| format!("无法写入开机自启配置：{e}"))
        } else {
            match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(format!("无法移除开机自启配置：{e}")),
            }
        }
    }

    pub fn auto_launch_enabled() -> bool {
        let Ok(path) = launch_agent_path() else {
            return false;
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return false;
        };
        let Ok(exe) = std::env::current_exe() else {
            return false;
        };
        let needle = format!("<string>{}</string>", xml_escape(&exe.to_string_lossy()));
        text.contains(&needle)
    }

    #[test]
    fn parses_networksetup_and_scutil_outputs() {
        let services = parse_network_services(
            "An asterisk (*) denotes that a network service is disabled.\nWi-Fi\n*Bluetooth PAN\nUSB 10/100/1000 LAN\n",
        );
        assert_eq!(services, vec!["Wi-Fi", "USB 10/100/1000 LAN"]);

        let entry = parse_proxy_entry("Enabled: Yes\nServer: 127.0.0.1\nPort: 7890\nAuthenticated Proxy Enabled: 0\n");
        assert!(matches_target(&entry, "127.0.0.1", 7890));
        assert!(!matches_target(&entry, "127.0.0.1", 7891));

        let (enabled, http, socks) = parse_scutil_proxy(
            "<dictionary> {\n  HTTPEnable : 1\n  HTTPPort : 7890\n  HTTPProxy : 127.0.0.1\n  SOCKSEnable : 1\n  SOCKSPort : 7890\n  SOCKSProxy : 127.0.0.1\n}\n",
        );
        assert!(enabled);
        assert_eq!(http, Some(("127.0.0.1".to_string(), 7890)));
        assert_eq!(socks, Some(("127.0.0.1".to_string(), 7890)));

        let bypass = format_bypass_domains(Some("localhost;127.*;<local>\n10.*"));
        assert_eq!(bypass, vec!["localhost", "127.*", "10.*"]);

        assert_eq!(
            parse_default_interface("   route to: default\n  interface: en0\n"),
            Some("en0".to_string())
        );
        assert_eq!(
            parse_service_for_device(
                "(1) Ethernet\n(Hardware Port: Ethernet, Device: en0)\n\n(2) Wi-Fi\n(Hardware Port: Wi-Fi, Device: en1)\n",
                "en0"
            ),
            Some("Ethernet".to_string())
        );
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    pub fn owns_proxy(_port: u16) -> bool {
        false
    }
    pub fn set_system_proxy(
        _host: &str,
        _port: u16,
        _enable: bool,
        _bypass: Option<&str>,
        _pac_url: Option<&str>,
    ) -> Result<(), String> {
        Err("这个平台还不支持自动设置系统代理".to_string())
    }

    pub fn system_proxy_enabled() -> bool {
        false
    }

    pub fn set_auto_launch(_exe: &str, _enable: bool) -> Result<(), String> {
        Err("这个平台还不支持开机自启".to_string())
    }

    pub fn auto_launch_enabled() -> bool {
        false
    }
}

pub use imp::{
    auto_launch_enabled, owns_proxy, set_auto_launch, set_system_proxy, system_proxy_enabled,
};
