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

#[cfg(not(windows))]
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
