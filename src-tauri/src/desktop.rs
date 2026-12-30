use crate::{AppState, api, control_of, start_kernel, stop_kernel};
use serde_json::{Value, json};
use tauri::{
    App, Manager, State,
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
};

#[tauri::command]
pub fn system_accent() -> Option<String> {
    #[cfg(windows)]
    {
        let mut color = 0u32;
        let mut opaque = 0;
        // SAFETY: DWM writes one ARGB value and one BOOL into these local variables.
        let status = unsafe { windows_sys::Win32::Graphics::Dwm::DwmGetColorizationColor(&mut color, &mut opaque) };
        if status >= 0 { return Some(format!("#{:06x}", color & 0xffffff)); }
    }
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("/usr/bin/defaults")
            .args(["read", "-g", "AppleAccentColor"])
            .output()
            .ok();
        let code = output
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<i32>().ok());
        let hex = match code {
            Some(-1) => "#8e8e93", // Graphite
            Some(0) => "#ff3b30",  // Red
            Some(1) => "#ff9500",  // Orange
            Some(2) => "#ffcc00",  // Yellow
            Some(3) => "#34c759",  // Green
            Some(5) => "#af52de",  // Purple
            Some(6) => "#ff2d55",  // Pink
            _ => "#007aff",        // Blue (default / multicolor)
        };
        return Some(hex.to_string());
    }
    #[cfg(not(target_os = "macos"))]
    None
}

pub(crate) fn show(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    } else if let Some(cfg) = app.config().app.windows.first() {
        if let Ok(builder) = tauri::WebviewWindowBuilder::from_config(app, cfg) {
            if let Ok(window) = builder.build() {
                let _ = window.center();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }
    }
}

pub fn install(app: &App) -> tauri::Result<()> {
    let show_item = MenuItem::with_id(app, "show", "打开 NovaClash", true, None::<&str>)?;
    let start = MenuItem::with_id(app, "start", "启动内核", true, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop", "停止内核", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 NovaClash", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &start, &stop])?;
    for (id, label) in [
        ("ruleMode", "规则模式"),
        ("globalMode", "全局模式"),
        ("directMode", "直连模式"),
        ("proxy", "切换系统代理…"),
        ("tun", "切换 TUN…"),
        ("delayTest", "节点测速…"),
        ("updateProfiles", "更新订阅…"),
        ("copyEnv", "复制代理环境变量…"),
    ] {
        menu.append(&MenuItem::with_id(app, id, label, true, None::<&str>)?)?;
    }
    menu.append(&quit)?;
    #[cfg(target_os = "macos")]
    {
        use tauri::menu::{PredefinedMenuItem, Submenu};
        let app_menu = Submenu::with_items(
            app,
            "NovaClash",
            true,
            &[
                &PredefinedMenuItem::about(app, None, None)?,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::hide(app, None)?,
                &PredefinedMenuItem::hide_others(app, None)?,
                &PredefinedMenuItem::show_all(app, None)?,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::quit(app, None)?,
            ],
        )?;
        let edit_menu = Submenu::with_items(
            app,
            "编辑",
            true,
            &[
                &PredefinedMenuItem::undo(app, None)?,
                &PredefinedMenuItem::redo(app, None)?,
                &PredefinedMenuItem::separator(app)?,
                &PredefinedMenuItem::cut(app, None)?,
                &PredefinedMenuItem::copy(app, None)?,
                &PredefinedMenuItem::paste(app, None)?,
                &PredefinedMenuItem::select_all(app, None)?,
            ],
        )?;
        let window_menu = Submenu::with_items(
            app,
            "窗口",
            true,
            &[
                &PredefinedMenuItem::minimize(app, None)?,
                &PredefinedMenuItem::close_window(app, None)?,
            ],
        )?;
        let app_bar = Menu::with_items(app, &[&app_menu, &edit_menu, &window_menu])?;
        app.set_menu(app_bar)?;
    }
    let mut tray = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("NovaClash")
        .show_menu_on_left_click(cfg!(target_os = "macos"));
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.on_tray_icon_event(|tray, event| {
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            show(tray.app_handle());
        }
    })
    .on_menu_event(|app, event| match event.id.as_ref() {
        "show" => show(app),
        "start" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if start_kernel(app.state::<AppState>(), None).await.is_err() {
                    show(&app);
                }
            });
        }
        "stop" => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = stop_kernel(app.state::<AppState>()).await;
            });
        }
        "quit" => {
            app.state::<AppState>()
                .exiting
                .store(true, std::sync::atomic::Ordering::Release);
            app.exit(0);
        }
        action => crate::shortcuts::dispatch(app, action),
    })
    .build(app)?;
    Ok(())
}

#[tauri::command]
pub async fn test_delay(state: State<'_, AppState>, name: String) -> Result<u64, String> {
    let control = match control_of(&state) {
        Ok(ctl) => ctl,
        Err(_) => crate::ensure_core(&state, None, false, false).await?,
    };
    let timeout = state.settings.lock().unwrap().delay_timeout.clamp(1000, 30000);
    let path = format!(
        "/proxies/{}/delay?timeout={timeout}&url=https%3A%2F%2Fwww.gstatic.com%2Fgenerate_204",
        urlencoding::encode(&name)
    );
    let body = api::request(&control, reqwest::Method::GET, &path)
        .timeout(std::time::Duration::from_millis(u64::from(timeout) + 2000))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|_| "测速超时")?
        .json::<Value>()
        .await
        .map_err(|_| "测速响应无效")?;
    let delay = body
        .get("delay")
        .and_then(Value::as_u64)
        .ok_or_else(|| "测速响应无效".to_string())?;
    if delay == 0 {
        return Err("测速超时".into());
    }
    Ok(delay)
}

#[tauri::command]
pub async fn close_connection(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let control = control_of(&state)?;
    let id = uuid::Uuid::parse_str(&id).map_err(|_| "连接编号无效")?;
    api::request(
        &control,
        reqwest::Method::DELETE,
        &format!("/connections/{id}"),
    )
    .send()
    .await
    .and_then(reqwest::Response::error_for_status)
    .map(|_| ())
    .map_err(|_| "无法关闭连接".into())
}

#[tauri::command]
pub fn local_addresses() -> Result<Vec<String>, String> {
    let mut result = if_addrs::get_if_addrs()
        .map_err(|_| "无法读取本机网络接口")?
        .into_iter()
        .map(|i| i.ip())
        .filter(|ip| match ip {
            std::net::IpAddr::V4(v) => v.is_private() || v.is_link_local(),
            std::net::IpAddr::V6(v) => v.is_unique_local(),
        })
        .map(|ip| ip.to_string())
        .collect::<Vec<_>>();
    result.sort();
    result.dedup();
    Ok(result)
}

#[tauri::command]
pub async fn core_info(state: State<'_, AppState>) -> Result<Value, String> {
    let control = control_of(&state)?;
    let version = api::get(&control, "/version").await?;
    let stats = api::get(&control, "/connections").await?;
    Ok(json!({"version":version["version"], "memory":stats["memory"]}))
}

#[cfg(windows)]
fn process_working_set(pid: Option<u32>) -> u64 {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    unsafe {
        let (handle, should_close) = match pid {
            None => (GetCurrentProcess(), false),
            Some(id) => {
                let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
                if h.is_null() {
                    return 0;
                }
                (h, true)
            }
        };
        let mut counters = PROCESS_MEMORY_COUNTERS::default();
        counters.cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let ok = K32GetProcessMemoryInfo(handle, &mut counters, counters.cb);
        if should_close {
            CloseHandle(handle);
        }
        if ok != 0 {
            counters.WorkingSetSize as u64
        } else {
            0
        }
    }
}

#[cfg(target_os = "macos")]
fn process_working_set(pid: Option<u32>) -> u64 {
    let target = pid.unwrap_or_else(std::process::id);
    // SAFETY: `rusage_info_v4` is a plain C struct zero-initialized for `proc_pid_rusage`.
    unsafe {
        let mut info: libc::rusage_info_v4 = std::mem::zeroed();
        let rc = libc::proc_pid_rusage(
            target as libc::c_int,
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

#[cfg(not(any(windows, target_os = "macos")))]
fn process_working_set(_pid: Option<u32>) -> u64 {
    0
}

#[tauri::command]
pub async fn pick_file(kind: String) -> Result<Option<Value>, String> {
    let (title, filter_name, exts, max_bytes): (&str, &str, &[&str], usize) = match kind.as_str() {
        "yaml" => ("选择配置文件", "Clash 配置", &["yaml", "yml"], 8 * 1024 * 1024),
        "plugin" => (
            "选择插件文件",
            "插件文件",
            &["zip", "yaml", "yml", "js", "mjs", "ts", "json", "wasm"],
            32 * 1024 * 1024,
        ),
        "image" => (
            "选择背景图片",
            "图片文件",
            &["png", "jpg", "jpeg", "webp", "gif", "bmp"],
            16 * 1024 * 1024,
        ),
        "backup" => (
            "选择备份文件",
            "NovaClash 备份",
            &["nova", "txt"],
            32 * 1024 * 1024,
        ),
        _ => return Err("不支持的文件选择类型".to_string()),
    };

    let Some(handle) = rfd::AsyncFileDialog::new()
        .set_title(title)
        .add_filter(filter_name, exts)
        .pick_file()
        .await
    else {
        return Ok(None);
    };
    let path = handle.path().to_path_buf();

    tokio::task::spawn_blocking(move || {
        let meta = std::fs::metadata(&path).map_err(|_| "无法读取所选文件信息".to_string())?;
        if meta.len() as usize > max_bytes {
            return Err(format!("文件过大，不能超过 {} MB", max_bytes / (1024 * 1024)));
        }
        let bytes = std::fs::read(&path).map_err(|_| "无法读取所选文件".to_string())?;
        let filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file")
            .to_string();

        match kind.as_str() {
            "yaml" => {
                let text =
                    String::from_utf8(bytes).map_err(|_| "YAML 文件必须是 UTF-8 文本".to_string())?;
                Ok(Some(json!({ "name": filename, "yaml": text })))
            }
            "plugin" => {
                use base64::Engine;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Ok(Some(json!({ "name": filename, "size": bytes.len(), "base64": b64 })))
            }
            "image" => {
                use base64::Engine;
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let mime = match ext.as_str() {
                    "png" => "image/png",
                    "webp" => "image/webp",
                    "gif" => "image/gif",
                    "bmp" => "image/bmp",
                    _ => "image/jpeg",
                };
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                Ok(Some(json!({ "name": filename, "mime": mime, "base64": b64 })))
            }
            "backup" => {
                let text =
                    String::from_utf8(bytes).map_err(|_| "备份文件必须是文本格式".to_string())?;
                Ok(Some(json!({ "name": filename, "text": text })))
            }
            _ => Ok(None),
        }
    })
    .await
    .map_err(|_| "文件选择线程异常".to_string())?
}

#[tauri::command]
pub async fn save_text_file(default_name: String, content: String) -> Result<bool, String> {
    let Some(handle) = rfd::AsyncFileDialog::new()
        .set_title("保存备份文件")
        .set_file_name(&default_name)
        .add_filter("NovaClash 备份", &["nova", "txt"])
        .save_file()
        .await
    else {
        return Ok(false);
    };
    let path = handle.path().to_path_buf();
    tokio::task::spawn_blocking(move || {
        std::fs::write(&path, content.as_bytes()).map_err(|e| format!("保存文件失败：{e}"))?;
        Ok(true)
    })
    .await
    .map_err(|_| "文件保存线程异常".to_string())?
}

#[tauri::command]
pub async fn memory_usage(state: State<'_, AppState>) -> Result<Value, String> {
    let app_bytes = process_working_set(None);
    let (pid, service_managed, control) = {
        let mut kernel = state.kernel.lock().unwrap();
        let status = kernel.status();
        let managed = kernel.is_service_managed();
        let ctl = if status.running {
            kernel.control().cloned()
        } else {
            None
        };
        (status.pid, managed, ctl)
    };
    let mut core_bytes = 0u64;
    if service_managed {
        core_bytes = crate::service_ipc::core_memory().await.unwrap_or(0);
    }
    if core_bytes == 0 {
        if let Some(core_pid) = pid {
            core_bytes = process_working_set(Some(core_pid));
        }
    }
    if core_bytes == 0 {
        if let Some(ctl) = control {
            if let Ok(inuse) = api::memory(&ctl).await {
                core_bytes = inuse;
            }
            if core_bytes == 0 {
                if let Ok(stats) = api::get(&ctl, "/connections").await {
                    core_bytes = stats.get("memory").and_then(Value::as_u64).unwrap_or(0);
                }
            }
        }
    }
    Ok(json!({ "appBytes": app_bytes, "coreBytes": core_bytes }))
}
