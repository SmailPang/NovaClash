mod api;
mod backup;
mod chain;
mod config;
mod elevation;
mod fetch;
mod host;
mod ip;
mod kernel;
mod profiles_editor;
mod plugins;
mod plugin_runtime;
mod providers;
mod selections;
mod profile_tools;
mod refresh;
mod desktop;
pub mod service_ipc;
mod settings;
mod store;
mod subscription;
mod traffic;
mod update;
mod usage;
mod logs;
mod shortcuts;

use std::sync::Mutex;

use serde_json::{json, Value};
use tauri::{Manager, State};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};

use chain::Chain;
use config::Mode;
use kernel::{Kernel, KernelStatus};
use settings::Settings;
use store::Store;
use subscription::Subscription;
use traffic::{Traffic, TrafficMeter};

struct AppState {
    loaded_profile: Mutex<Option<String>>,
    core_lock: tokio::sync::Mutex<()>,
    selecting: tokio::sync::Mutex<()>,
    usage: Mutex<usage::Meter>,
    profile_lock: Mutex<()>,
    starting: AtomicBool,
    online: AtomicBool,
    core_ready: AtomicBool,
    core_tun: AtomicBool,
    active_mixed_port: AtomicU16,
    active_controller_port: AtomicU16,
    proxy_started: Mutex<Option<std::time::Instant>>,
    pub(crate) exiting: AtomicBool,
    startup_error: Mutex<Option<String>>,
    kernel: Mutex<Kernel>,
    settings: Mutex<Settings>,
    store: Store,
    meter: TrafficMeter,
    chain: Mutex<Option<Chain>>,
}

impl AppState {
    pub(crate) fn current_mixed_port(&self) -> u16 {
        let port = self.active_mixed_port.load(Ordering::Acquire);
        if port > 0 {
            port
        } else {
            self.settings.lock().unwrap().mixed_port
        }
    }

    fn current_controller_port(&self) -> u16 {
        let port = self.active_controller_port.load(Ordering::Acquire);
        if port > 0 {
            port
        } else {
            self.settings.lock().unwrap().controller_port
        }
    }
}

fn status_snapshot(state: &AppState) -> KernelStatus {
    let mut st = state.kernel.lock().unwrap().status();
    let ready = st.core_running && state.core_ready.load(Ordering::Acquire);
    st.core_running = ready;
    let online = state.online.load(Ordering::Acquire) && ready;
    st.running = online;
    st.uptime = if online {
        state.proxy_started.lock().unwrap().map(|t| t.elapsed().as_secs())
    } else {
        None
    };
    st.mixed_port = state.current_mixed_port();
    st
}

fn pick_available_port(
    preferred: u16,
    bind_ip: std::net::Ipv4Addr,
    exclude: Option<u16>,
) -> Result<u16, String> {
    if Some(preferred) != exclude && std::net::TcpListener::bind((bind_ip, preferred)).is_ok() {
        return Ok(preferred);
    }
    for offset in 1u16..=200 {
        let candidate = preferred.wrapping_add(offset);
        if candidate < 1024 || Some(candidate) == exclude {
            continue;
        }
        if std::net::TcpListener::bind((bind_ip, candidate)).is_ok() {
            return Ok(candidate);
        }
    }
    let listener = std::net::TcpListener::bind((bind_ip, 0))
        .map_err(|_| "无法分配本地可用端口".to_string())?;
    let port = listener
        .local_addr()
        .map_err(|_| "无法读取本地可用端口".to_string())?
        .port();
    Ok(port)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn control_of(state: &AppState) -> Result<kernel::Control, String> {
    state
        .kernel
        .lock()
        .unwrap()
        .control()
        .cloned()
        .ok_or_else(|| "内核未运行".to_string())
}

#[tauri::command]
fn startup_status(state: State<'_, AppState>) -> Value {
    json!({"starting":state.starting.load(Ordering::Acquire), "error":state.startup_error.lock().unwrap().clone()})
}

#[tauri::command]
fn kernel_status(state: State<'_, AppState>) -> KernelStatus {
    status_snapshot(&state)
}

async fn graceful_disable_tun(state: &AppState) {
    if !state.core_tun.load(Ordering::Acquire) {
        return;
    }
    if let Ok(ctl) = control_of(state) {
        let _ = api::request(&ctl, reqwest::Method::PATCH, "/configs")
            .timeout(std::time::Duration::from_millis(1500))
            .json(&json!({ "tun": { "enable": false } }))
            .send()
            .await;
        tokio::time::sleep(std::time::Duration::from_millis(350)).await;
    }
    state.core_tun.store(false, Ordering::Release);
}

pub(crate) async fn ensure_core(
    state: &AppState,
    profile: Option<String>,
    with_tun: bool,
    force_restart: bool,
) -> Result<kernel::Control, String> {
    let _core_guard = state.core_lock.lock().await;
    if !force_restart && profile.is_none() {
        let mut kernel = state.kernel.lock().unwrap();
        if kernel.status().core_running
            && state.core_ready.load(Ordering::Acquire)
            && state.core_tun.load(Ordering::Acquire) == with_tun
        {
            if let Some(ctl) = kernel.control().cloned() {
                return Ok(ctl);
            }
        }
    }
    let use_service = if with_tun {
        let running = service_ipc::ping().await.is_some();
        if !running && !elevation::is_elevated() {
            return Err("needs_service".to_string());
        }
        running
    } else {
        false
    };
    if state.core_tun.load(Ordering::Acquire) {
        graceful_disable_tun(state).await;
    }
    let (body, loaded, choices) = match profile {
        Some(profile) => (Some(profile), None, Default::default()),
        None => {
            let _guard = state.profile_lock.lock().unwrap();
            match state.store.active() {
                Some((item, body)) => {
                    let choices = state.store.selections(&item.id);
                    (
                        Some(profile_tools::effective(&body, &item.overrides)?),
                        Some(item.id),
                        choices,
                    )
                }
                None => (None, None, Default::default()),
            }
        }
    };
    let mut runtime_settings = state.settings.lock().unwrap().clone();
    runtime_settings.network.validate()?;
    let chain_config = state.chain.lock().unwrap().clone();
    let path = config::config_path();
    let binary = kernel::core_path();
    let work_dir = kernel::data_dir();
    let control = if use_service {
        let (ctl, service_binary, ctl_port, mix_port) = {
            let mut kernel = state.kernel.lock().unwrap();
            if state.exiting.load(Ordering::Acquire) {
                return Err("应用正在退出".into());
            }
            state.core_ready.store(false, Ordering::Release);
            kernel.stop();
            let ctl_port = pick_available_port(
                runtime_settings.controller_port,
                std::net::Ipv4Addr::LOCALHOST,
                None,
            )?;
            let mix_ip = if runtime_settings.network.share_lan {
                std::net::Ipv4Addr::UNSPECIFIED
            } else {
                std::net::Ipv4Addr::LOCALHOST
            };
            let mix_port = pick_available_port(runtime_settings.mixed_port, mix_ip, Some(ctl_port))?;
            runtime_settings.controller_port = ctl_port;
            runtime_settings.mixed_port = mix_port;
            let yaml = config::build(
                body.as_deref(),
                &runtime_settings,
                chain_config.as_ref(),
                with_tun,
            );
            config::write(&path, &yaml)?;
            let (ctl, service_bin) = kernel.prepare_service_start(&binary, &work_dir, &path)?;
            (ctl, service_bin, ctl_port, mix_port)
        };
        let pid = service_ipc::start_core(&service_binary, &work_dir, &path).await?;
        if state.exiting.load(Ordering::Acquire) {
            let _ = service_ipc::stop_core().await;
            return Err("应用正在退出".into());
        }
        {
            let mut kernel = state.kernel.lock().unwrap();
            kernel.attach_service(pid, ctl.clone());
            state.active_controller_port.store(ctl_port, Ordering::Release);
            state.active_mixed_port.store(mix_port, Ordering::Release);
        }
        ctl
    } else {
        let mut kernel = state.kernel.lock().unwrap();
        if state.exiting.load(Ordering::Acquire) {
            return Err("应用正在退出".into());
        }
        state.core_ready.store(false, Ordering::Release);
        kernel.stop();
        let ctl_port = pick_available_port(
            runtime_settings.controller_port,
            std::net::Ipv4Addr::LOCALHOST,
            None,
        )?;
        let mix_ip = if runtime_settings.network.share_lan {
            std::net::Ipv4Addr::UNSPECIFIED
        } else {
            std::net::Ipv4Addr::LOCALHOST
        };
        let mix_port = pick_available_port(runtime_settings.mixed_port, mix_ip, Some(ctl_port))?;
        runtime_settings.controller_port = ctl_port;
        runtime_settings.mixed_port = mix_port;
        let yaml = config::build(
            body.as_deref(),
            &runtime_settings,
            chain_config.as_ref(),
            with_tun,
        );
        config::write(&path, &yaml)?;
        let ctl = kernel.start(&binary, &work_dir, &path)?;
        state.active_controller_port.store(ctl_port, Ordering::Release);
        state.active_mixed_port.store(mix_port, Ordering::Release);
        ctl
    };
    if let Err(error) = api::wait_ready(&control, 60).await {
        state.kernel.lock().unwrap().stop();
        return Err(error);
    }
    selections::restore(&control, choices).await;
    {
        let mut kernel = state.kernel.lock().unwrap();
        if !kernel.status().core_running || state.exiting.load(Ordering::Acquire) {
            kernel.stop();
            return Err("内核已退出，请检查配置".into());
        }
    }
    state.core_tun.store(with_tun, Ordering::Release);
    state.core_ready.store(true, Ordering::Release);
    *state.loaded_profile.lock().unwrap() = loaded;
    let (open_logs, log_level) = {
        let s = state.settings.lock().unwrap();
        (s.extra_bool("openLogs", false), s.log_level.clone())
    };
    logs::sync_capture(open_logs, Some(control.clone()), log_level);
    logs::record_app(open_logs, "info", "Mihomo 内核已就绪");
    Ok(control)
}

#[tauri::command]
async fn start_kernel(
    state: State<'_, AppState>,
    profile: Option<String>,
) -> Result<KernelStatus, String> {
    if state.starting.swap(true, Ordering::AcqRel) {
        return Err("内核正在启动".into());
    }
    let result = launch_core(&state, profile).await;
    *state.startup_error.lock().unwrap() = result.as_ref().err().cloned();
    state.starting.store(false, Ordering::Release);
    result
}

async fn launch_core(state: &AppState, profile: Option<String>) -> Result<KernelStatus, String> {
    if state.online.load(Ordering::Acquire) && state.kernel.lock().unwrap().status().core_running {
        return Ok(status_snapshot(state));
    }
    let current = state.settings.lock().unwrap().clone();
    let control = ensure_core(state, profile, current.tun, false).await?;
    if current.system_proxy {
        let bypass = current.extra_str("bypassDomains");
        host::set_system_proxy(
            "127.0.0.1",
            state.current_mixed_port(),
            true,
            bypass,
            None,
        )?;
    }
    *state.proxy_started.lock().unwrap() = Some(std::time::Instant::now());
    let session = state.meter.reset();
    state.online.store(true, Ordering::Release);
    let meter = state.meter.clone();
    state.usage.lock().unwrap().start();
    let followed = control.clone();
    tauri::async_runtime::spawn(async move {
        traffic::follow(followed, meter, session).await;
    });
    Ok(status_snapshot(state))
}

#[tauri::command]
async fn stop_kernel(state: State<'_, AppState>) -> Result<KernelStatus, String> {
    if state.starting.load(Ordering::Acquire) {
        return Err("内核正在启动".into());
    }
    Ok(deactivate_proxy(&state).await)
}

async fn deactivate_proxy(state: &AppState) -> KernelStatus {
    let close_conns = state.settings.lock().unwrap().close_connections_on_stop;
    let mixed_port = state.current_mixed_port();
    state.online.store(false, Ordering::Release);
    *state.proxy_started.lock().unwrap() = None;
    let _ = host::set_system_proxy("127.0.0.1", mixed_port, false, None, None);
    state.usage.lock().unwrap().stop();
    state.meter.reset();
    if state.core_tun.load(Ordering::Acquire) {
        graceful_disable_tun(state).await;
        let _ = ensure_core(state, None, false, true).await;
    } else if close_conns {
        if let Ok(ctl) = control_of(state) {
            let _ = api::request(&ctl, reqwest::Method::DELETE, "/connections")
                .send()
                .await;
        }
    }
    status_snapshot(state)
}

async fn try_hot_reload(state: &AppState) -> Result<KernelStatus, String> {
    let _core_guard = state.core_lock.lock().await;
    let running = state.kernel.lock().unwrap().status().core_running;
    if !running {
        return Err("内核未运行".into());
    }
    let ctl = control_of(state)?;
    let was_online = state.online.load(Ordering::Acquire);
    let current = state.settings.lock().unwrap().clone();
    let want_tun = was_online && current.tun;
    if state.core_tun.load(Ordering::Acquire) != want_tun {
        return Err("TUN 状态变化需重启内核".into());
    }
    let (body, loaded, choices) = {
        let _guard = state.profile_lock.lock().unwrap();
        match state.store.active() {
            Some((item, body)) => {
                let choices = state.store.selections(&item.id);
                (
                    Some(profile_tools::effective(&body, &item.overrides)?),
                    Some(item.id),
                    choices,
                )
            }
            None => (None, None, Default::default()),
        }
    };
    let mut runtime_settings = current;
    runtime_settings.network.validate()?;
    runtime_settings.controller_port = state.current_controller_port();
    runtime_settings.mixed_port = state.current_mixed_port();
    let chain_config = state.chain.lock().unwrap().clone();
    let yaml = config::build(
        body.as_deref(),
        &runtime_settings,
        chain_config.as_ref(),
        want_tun,
    );
    let path = config::config_path();
    config::write(&path, &yaml)?;
    api::put(
        &ctl,
        "/configs?force=true",
        json!({ "path": path.display().to_string() }),
    )
    .await?;
    selections::restore(&ctl, choices).await;
    *state.loaded_profile.lock().unwrap() = loaded;
    Ok(status_snapshot(state))
}

#[tauri::command]
async fn reload_core(state: State<'_, AppState>, hot: Option<bool>) -> Result<KernelStatus, String> {
    if hot.unwrap_or(false) {
        if let Ok(st) = try_hot_reload(&state).await {
            *state.startup_error.lock().unwrap() = None;
            return Ok(st);
        }
    }
    let was_online = state.online.load(Ordering::Acquire);
    let old_port = state.current_mixed_port();
    let current = state.settings.lock().unwrap().clone();
    let control = ensure_core(&state, None, was_online && current.tun, true).await?;
    if was_online {
        let new_port = state.current_mixed_port();
        if current.system_proxy {
            if old_port != new_port {
                let _ = host::set_system_proxy("127.0.0.1", old_port, false, None, None);
            }
            let _ = host::set_system_proxy(
                "127.0.0.1",
                new_port,
                true,
                current.extra_str("bypassDomains"),
                None,
            );
        }
        let session = state.meter.reset();
        let meter = state.meter.clone();
        tauri::async_runtime::spawn(async move {
            traffic::follow(control, meter, session).await;
        });
    }
    *state.startup_error.lock().unwrap() = None;
    Ok(status_snapshot(&state))
}

fn shutdown_all(state: &AppState) {
    state.core_ready.store(false, Ordering::Release);
    logs::sync_capture(false, None, String::new());
    if state.core_tun.load(Ordering::Acquire) {
        let _ = tauri::async_runtime::block_on(tokio::time::timeout(
            std::time::Duration::from_millis(2000),
            graceful_disable_tun(state),
        ));
    }
    let active_port = state.current_mixed_port();
    let pref_port = state.settings.lock().unwrap().mixed_port;
    state.online.store(false, Ordering::Release);
    *state.proxy_started.lock().unwrap() = None;
    let _ = host::set_system_proxy("127.0.0.1", active_port, false, None, None);
    if pref_port != active_port {
        let _ = host::set_system_proxy("127.0.0.1", pref_port, false, None, None);
    }
    let mut kernel = state.kernel.lock().unwrap();
    kernel.stop();
    state.core_tun.store(false, Ordering::Release);
    state.usage.lock().unwrap().stop();
    state.meter.reset();
}

async fn monitor_core(app: tauri::AppHandle) {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let state = app.state::<AppState>();
        if state.exiting.load(Ordering::Acquire) {
            break;
        }
        if !state.online.load(Ordering::Acquire) || state.starting.load(Ordering::Acquire) {
            continue;
        }
        let mixed_port = state.current_mixed_port();
        let is_service = state.kernel.lock().unwrap().is_service_managed();
        if is_service {
            if let Ok(None) = service_ipc::core_status().await {
                state.kernel.lock().unwrap().mark_service_stopped();
            }
        }
        let mut kernel = state.kernel.lock().unwrap();
        if !state.online.load(Ordering::Acquire)
            || state.starting.load(Ordering::Acquire)
            || kernel.status().core_running
        {
            continue;
        }
        state.online.store(false, Ordering::Release);
        *state.proxy_started.lock().unwrap() = None;
        state.core_tun.store(false, Ordering::Release);
        state.usage.lock().unwrap().stop();
        state.meter.reset();
        let result = host::set_system_proxy("127.0.0.1", mixed_port, false, None, None);
        let message = if result.is_err() {
            if cfg!(target_os = "macos") {
                "内核意外退出，系统代理恢复失败，请检查 macOS 网络代理设置"
            } else {
                "内核意外退出，系统代理恢复失败，请检查 Windows 设置"
            }
        } else {
            "内核意外退出，请检查配置后重试"
        };
        *state.startup_error.lock().unwrap() = Some(message.into());
    }
}

/// Proxies as the UI should see them: chain plumbing stays hidden.
#[tauri::command]
async fn proxies(state: State<'_, AppState>) -> Result<Value, String> {
    let control = control_of(&state)?;
    let mut body = api::get(&control, "/proxies").await?;
    if let Some(map) = body.get_mut("proxies").and_then(Value::as_object_mut) {
        map.retain(|name, _| !chain::is_internal(name));
        for node in map.values_mut() {
            if let Some(members) = node.get_mut("all").and_then(Value::as_array_mut) {
                members.retain(|member| {
                    member
                        .as_str()
                        .map(|name| !chain::is_internal(name))
                        .unwrap_or(true)
                });
            }
        }
    }
    Ok(body)
}

#[tauri::command]
async fn connections(state: State<'_, AppState>) -> Result<Value, String> {
    let control = control_of(&state)?;
    api::get(&control, "/connections").await
}

#[tauri::command]
fn traffic(state: State<'_, AppState>) -> Traffic {
    state.meter.read()
}

#[tauri::command]
async fn select_proxy(
    state: State<'_, AppState>,
    group: String,
    name: String,
) -> Result<(), String> {
    let _selection = state.selecting.lock().await;
    let Ok(control) = control_of(&state) else {
        let _guard = state.profile_lock.lock().unwrap();
        let Some((item, _)) = state.store.active() else {
            return Err("内核尚未就绪".into());
        };
        return state
            .store
            .remember(&item.id, group, name)
            .map_err(|_| "未能保存节点选择".to_string());
    };
    let session = state.meter.generation();
    let loaded = state
        .loaded_profile
        .lock()
        .unwrap()
        .clone()
        .or_else(|| state.store.active().map(|(i, _)| i.id));
    let close = state.settings.lock().unwrap().close_on_switch;
    let data = api::get(&control, "/proxies").await?;
    if !selections::available(&data, &group, &name) {
        return Err("节点不可用，请刷新代理组".into());
    }
    let changed = data["proxies"][&group]["now"].as_str() != Some(name.as_str());
    if session != state.meter.generation() {
        return Err("内核已重启，请重试".into());
    }
    if changed {
        selections::select(&control, &group, &name).await?;
    }
    if group != "GLOBAL" {
        selections::sync_global_with_data(&control, &data, Some(&group)).await;
    }
    if session != state.meter.generation() {
        return Err("内核已重启，请重试".into());
    }
    if let Some(id) = loaded {
        let _guard = state.profile_lock.lock().unwrap();
        state
            .store
            .remember(&id, group, name)
            .map_err(|_| "节点已切换，但未能保存选择")?;
    }
    if state.online.load(Ordering::Acquire) && changed && close {
        api::request(&control, reqwest::Method::DELETE, "/connections")
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(|_| "节点已切换，但现有连接未能关闭")?;
    }
    Ok(())
}

#[tauri::command]
async fn set_mode(state: State<'_, AppState>, mode: String) -> Result<(), String> {
    let mode: Mode = mode.parse().map_err(|_| "未知模式".to_string())?;
    if let Ok(control) = control_of(&state) {
        api::patch_mode(&control, mode.as_str()).await?;
        if mode == Mode::Global {
            selections::sync_global(&control, None).await;
        }
    }
    let mut settings = state.settings.lock().unwrap();
    settings.mode = mode.as_str().to_string();
    settings::save(&settings)?;
    Ok(())
}

#[tauri::command]
fn elevation_status() -> Value {
    json!({ "elevated": elevation::is_elevated() })
}

#[tauri::command]
async fn service_status() -> Value {
    let installed = service_ipc::is_service_installed();
    let version = service_ipc::ping().await;
    let running = version.is_some();
    json!({ "installed": installed, "running": running, "version": version })
}

#[tauri::command]
async fn install_service() -> Result<Value, String> {
    service_ipc::run_elevated_service_cmd("install")?;
    for _ in 0..25 {
        if service_ipc::ping().await.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
    }
    Ok(service_status().await)
}

#[tauri::command]
async fn uninstall_service(state: State<'_, AppState>) -> Result<Value, String> {
    if state.core_tun.load(Ordering::Acquire) {
        graceful_disable_tun(&state).await;
    }
    if state.kernel.lock().unwrap().is_service_managed() {
        state.kernel.lock().unwrap().stop();
    } else {
        let _ = service_ipc::stop_core().await;
    }
    service_ipc::run_elevated_service_cmd("uninstall")?;
    for _ in 0..17 {
        if service_ipc::ping().await.is_none() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    }
    Ok(service_status().await)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct RelaunchResult {
    relaunched: bool,
}

#[tauri::command]
fn relaunch_as_admin(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
) -> Result<RelaunchResult, String> {
    shutdown_all(&state);
    match elevation::relaunch_as_admin() {
        Ok(()) => {
            let exit_handle = app.clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(150));
                exit_handle.exit(0);
            });
            Ok(RelaunchResult { relaunched: true })
        }
        Err(err) => {
            let handle = app.clone();
            tauri::async_runtime::spawn(async move {
                let app_state = handle.state::<AppState>();
                let _ = ensure_core(&app_state, None, false, false).await;
            });
            Err(err)
        }
    }
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Value {
    let settings = state.settings.lock().unwrap().clone();
    let mut map = serde_json::Map::new();
    for (k, v) in settings.extra {
        map.insert(k, v);
    }
    map.insert("mixedPort".into(), json!(settings.mixed_port));
    map.insert("controllerPort".into(), json!(settings.controller_port));
    let active_mixed = state.current_mixed_port();
    let active_controller = state.current_controller_port();
    map.insert("activeMixedPort".into(), json!(active_mixed));
    map.insert("activeControllerPort".into(), json!(active_controller));
    map.insert("mode".into(), json!(settings.mode));
    map.insert("logLevel".into(), json!(settings.log_level));
    map.insert("systemProxy".into(), json!(settings.system_proxy));
    map.insert("tun".into(), json!(settings.tun));
    map.insert("autoLaunch".into(), json!(settings.auto_launch));
    map.insert("closeToTray".into(), json!(settings.close_to_tray));
    map.insert("startInTray".into(), json!(settings.start_in_tray));
    map.insert("autoRun".into(), json!(settings.auto_run));
    map.insert("delayTimeout".into(), json!(settings.delay_timeout));
    map.insert("closeOnSwitch".into(), json!(settings.close_on_switch));
    map.insert("network".into(), serde_json::to_value(settings.network).unwrap_or(Value::Null));
    map.insert("systemProxyActive".into(), json!(host::system_proxy_enabled()));
    map.insert("systemProxyOwned".into(), json!(host::system_proxy_enabled() && host::owns_proxy(active_mixed)));
    map.insert("autoLaunchActive".into(), json!(host::auto_launch_enabled()));
    map.insert("chain".into(), serde_json::to_value(state.chain.lock().unwrap().clone()).unwrap_or(Value::Null));
    Value::Object(map)
}

#[tauri::command]
async fn update_settings(
    state: State<'_, AppState>,
    patch: Value,
) -> Result<Value, String> {
    let want_tun_online = patch.get("tun").and_then(Value::as_bool) == Some(true)
        && state.online.load(Ordering::Acquire);
    let service_ready_for_tun = if want_tun_online && !elevation::is_elevated() {
        service_ipc::ping().await.is_some()
    } else {
        false
    };
    let log_level_live: Option<String>;
    {
        let mut saved = state.settings.lock().unwrap();
        let mut settings = saved.clone();
        if state.starting.load(Ordering::Acquire) { return Err("内核正在启动".into()); }
        let known_keys = [
            "mixedPort", "controllerPort", "mode", "logLevel", "systemProxy", "tun",
            "autoLaunch", "closeToTray", "startInTray", "autoRun", "delayTimeout",
            "closeOnSwitch", "network", "systemProxyActive", "systemProxyOwned",
            "autoLaunchActive", "chain",
        ];
        if let Some(obj) = patch.as_object() {
            for (k, v) in obj {
                if !known_keys.contains(&k.as_str()) {
                    settings.extra.insert(k.clone(), v.clone());
                }
            }
        }
        if let Some(network) = patch.get("network") {
            let network: settings::Network = serde_json::from_value(network.clone()).map_err(|_| "网络参数无效，请检查 Hosts 地址、局域网 IPv4 地址和 MTU")?;
            network.validate()?;
            settings.network = network;
        }
        if let Some(port) = patch.get("mixedPort") {
            let port = port.as_u64().filter(|n| (1..=65535).contains(n)).ok_or("端口无效")? as u16;
            if port == settings.controller_port { return Err("端口与控制端口冲突".into()); }
            settings.mixed_port = port;
        }
        if let Some(value) = patch.get("closeToTray").and_then(Value::as_bool) {
            settings.close_to_tray = value;
        }
        if let Some(value) = patch.get("startInTray").and_then(Value::as_bool) {
            settings.start_in_tray = value;
        }
        if let Some(value) = patch.get("autoRun").and_then(Value::as_bool) { settings.auto_run = value; }
        if let Some(value) = patch.get("closeOnSwitch").and_then(Value::as_bool) { settings.close_on_switch = value; }
        if let Some(value) = patch.get("delayTimeout") {
            let ms = value.as_u64().filter(|v| (1000..=30000).contains(v)).ok_or("测速超时应在 1 到 30 秒之间")?;
            settings.delay_timeout = ms as u32;
        }
        log_level_live = if let Some(level) = patch.get("logLevel").and_then(Value::as_str) {
            if matches!(level, "info" | "debug" | "warning" | "error" | "silent") {
                settings.log_level = level.to_string();
                Some(level.to_string())
            } else {
                return Err("日志级别无效".into());
            }
        } else {
            None
        };
        let online = state.online.load(Ordering::Acquire);
        let active_port = state.current_mixed_port();
        if let Some(value) = patch.get("systemProxy").and_then(Value::as_bool) {
            if value != settings.system_proxy && online {
                host::set_system_proxy(
                    "127.0.0.1",
                    active_port,
                    value,
                    settings.extra_str("bypassDomains"),
                    None,
                )?;
            }
            settings.system_proxy = value;
        } else if patch.get("bypassDomains").is_some() && settings.system_proxy && online {
            host::set_system_proxy(
                "127.0.0.1",
                active_port,
                true,
                settings.extra_str("bypassDomains"),
                None,
            )?;
        }
        if let Some(value) = patch.get("tun").and_then(Value::as_bool) {
            if value && online && !elevation::is_elevated() && !service_ready_for_tun {
                return Err("needs_service".into());
            }
            settings.tun = value;
        }
        if let Some(value) = patch.get("autoLaunch").and_then(Value::as_bool) {
            settings.auto_launch = value;
            let exe = std::env::current_exe()
                .map_err(|error| error.to_string())?
                .display()
                .to_string();
            host::set_auto_launch(&exe, value)?;
        }
        settings::save(&settings)?;
        *saved = settings;
    }
    if let Some(level) = log_level_live {
        if let Ok(control) = control_of(&state) {
            let _ = api::request(&control, reqwest::Method::PATCH, "/configs")
                .json(&json!({ "log-level": level }))
                .send()
                .await;
        }
    }
    if patch.get("openLogs").is_some() || patch.get("logLevel").is_some() {
        let (open_logs, log_level) = {
            let s = state.settings.lock().unwrap();
            (s.extra_bool("openLogs", false), s.log_level.clone())
        };
        let ctl = if state.core_ready.load(Ordering::Acquire) {
            control_of(&state).ok()
        } else {
            None
        };
        logs::sync_capture(open_logs, ctl, log_level);
        if open_logs {
            logs::record_app(true, "info", "日志捕获已开启");
        }
    }
    Ok(get_settings(state))
}

#[tauri::command]
fn set_chain(state: State<'_, AppState>, chain_config: Option<Chain>) -> Result<(), String> {
    *state.chain.lock().unwrap() = chain_config;
    Ok(())
}

#[tauri::command]
fn list_subscriptions(state: State<'_, AppState>) -> Value {
    let (items, active) = state.store.list();
    json!({ "items": items, "active": active })
}

#[tauri::command]
async fn add_subscription(
    state: State<'_, AppState>,
    url: String,
    name: Option<String>,
    batch: Option<bool>,
) -> Result<Subscription, String> {
    let url = url.trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("订阅地址必须以 http:// 或 https:// 开头".to_string());
    }
    let batch = batch.unwrap_or(false);
    let parsed = reqwest::Url::parse(&url).map_err(|_| "订阅地址无效")?;
    if !parsed.username().is_empty() || parsed.password().is_some() { return Err("请勿在地址中包含登录信息".into()); }
    if batch && state.store.list().0.iter().any(|p| p.url == url) { return Err("重复订阅".into()); }
    let (ua, check_cert) = {
        let s = state.settings.lock().unwrap();
        (s.extra_str("userAgent").map(str::to_string), s.extra_bool("checkCertificate", true))
    };
    let fetched = fetch::fetch(&url, ua.as_deref(), check_cert).await.map_err(|e| format!("订阅下载失败：{e}"))?;
    let profile = subscription::parse(&fetched.body).map_err(|error| error.to_string())?;
    let host_name = parsed.host_str().unwrap_or("订阅").to_owned();

    let item = Subscription {
        overrides: vec![],
        refresh_hours: 0,
        id: uuid::Uuid::new_v4().to_string(),
        name: name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty() && n != &host_name)
            .or(fetched.title)
            .unwrap_or(host_name),
        url,
        updated_at: now(),
        upload: fetched.upload,
        download: fetched.download,
        total: fetched.total,
        expire: fetched.expire,
        proxies: profile.proxies,
        groups: profile.groups,
        rules: profile.rules,
        plugin_id: None,
        plugin_account: None,
    };
    let _guard = state.profile_lock.lock().unwrap();
    let (items, active) = state.store.list();
    if batch && items.iter().any(|p| p.url == item.url) { return Err("重复订阅".into()); }
    state.store.put(item.clone(), &profile.yaml)?;
    if !batch || active.is_none() { state.store.set_active(Some(&item.id))?; }
    Ok(item)
}

#[tauri::command]
async fn update_subscription(
    state: State<'_, AppState>,
    id: String,
) -> Result<Subscription, String> {
    refresh_one(&state, &id, false).await
}

async fn refresh_one(state: &AppState, id: &str, scheduled: bool) -> Result<Subscription, String> {
    let (existing, original) = {
        let _guard = state.profile_lock.lock().unwrap();
        let existing = state.store.list().0.into_iter().find(|item| item.id == id).ok_or("订阅不存在")?;
        if scheduled && !refresh::due(&existing, now()) { return Err("已取消更新".into()); }
        (existing, state.store.body(id))
    };
    if existing.plugin_id.is_some() {
        return plugin_runtime::run_plugin_refresh(state, &existing).await;
    }
    if existing.url.is_empty() { return Err("本地配置不支持在线更新".into()); }
    let (ua, check_cert) = {
        let s = state.settings.lock().unwrap();
        (s.extra_str("userAgent").map(str::to_string), s.extra_bool("checkCertificate", true))
    };
    let fetched = fetch::fetch(&existing.url, ua.as_deref(), check_cert)
        .await
        .map_err(|e| format!("订阅下载失败：{e}"))?;
    let profile = subscription::parse(&fetched.body).map_err(|_| "订阅格式无效")?;
    profile_tools::effective(&profile.yaml, &existing.overrides)?;
    let _guard = state.profile_lock.lock().unwrap();
    if !state.store.unchanged(&existing, &original) { return Err("订阅已修改，本次更新已取消".into()); }

    let item = Subscription {
        updated_at: now(),
        upload: fetched.upload,
        download: fetched.download,
        total: fetched.total,
        expire: fetched.expire,
        proxies: profile.proxies,
        groups: profile.groups,
        rules: profile.rules,
        ..existing
    };
    state.store.put(item.clone(), &profile.yaml)?;
    Ok(item)
}

#[tauri::command]
fn edit_subscription(
    state: State<'_, AppState>,
    id: String,
    name: String,
    url: String,
) -> Result<Subscription, String> {
    let trimmed_name = name.trim();
    if trimmed_name.is_empty() || trimmed_name.chars().count() > 80 {
        return Err("请填写 1–80 字的订阅名称".into());
    }
    let trimmed_url = url.trim();
    if !trimmed_url.is_empty() {
        let parsed = reqwest::Url::parse(trimmed_url).map_err(|_| "订阅地址无效")?;
        if !matches!(parsed.scheme(), "http" | "https") || !parsed.username().is_empty() || parsed.password().is_some() {
            return Err("订阅地址需为不含登录信息的 HTTP(S) 链接".into());
        }
    }
    let _guard = state.profile_lock.lock().unwrap();
    let existing = state.store.list().0.into_iter().find(|item| item.id == id).ok_or("订阅不存在")?;
    let body = state.store.body(&id).ok_or("无法读取配置文件")?;
    let updated = Subscription {
        name: trimmed_name.to_string(),
        url: trimmed_url.to_string(),
        updated_at: now(),
        ..existing
    };
    state.store.put(updated.clone(), &body)?;
    Ok(updated)
}

fn parse_profile_proxies(
    body: &str,
    selections: &std::collections::BTreeMap<String, String>,
) -> Value {
    let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(body) else {
        return json!({ "proxies": {} });
    };
    let mut proxies_map = serde_json::Map::new();
    let mut all_proxy_names = Vec::new();
    if let Some(list) = doc.get("proxies").and_then(serde_yaml::Value::as_sequence) {
        for entry in list {
            let Some(name) = entry.get("name").and_then(serde_yaml::Value::as_str) else {
                continue;
            };
            let kind = entry
                .get("type")
                .and_then(serde_yaml::Value::as_str)
                .unwrap_or("unknown");
            proxies_map.insert(name.to_string(), json!({ "name": name, "type": kind }));
            all_proxy_names.push(name.to_string());
        }
    }
    let mut group_names = Vec::new();
    if let Some(list) = doc
        .get("proxy-groups")
        .and_then(serde_yaml::Value::as_sequence)
    {
        for entry in list {
            let Some(name) = entry.get("name").and_then(serde_yaml::Value::as_str) else {
                continue;
            };
            let raw_type = entry
                .get("type")
                .and_then(serde_yaml::Value::as_str)
                .unwrap_or("select");
            let mapped_type = match raw_type {
                "select" => "Selector",
                "url-test" => "URLTest",
                "fallback" => "Fallback",
                "load-balance" => "LoadBalance",
                "relay" => "Relay",
                other => other,
            };
            let mut members = Vec::new();
            if let Some(seq) = entry.get("proxies").and_then(serde_yaml::Value::as_sequence) {
                for m in seq {
                    if let Some(s) = m.as_str() {
                        members.push(s.to_string());
                    }
                }
            }
            let include_all = entry
                .get("include-all")
                .and_then(serde_yaml::Value::as_bool)
                .unwrap_or(false)
                || entry
                    .get("include-all-proxies")
                    .and_then(serde_yaml::Value::as_bool)
                    .unwrap_or(false);
            if include_all {
                for proxy_name in &all_proxy_names {
                    if !members.contains(proxy_name) {
                        members.push(proxy_name.clone());
                    }
                }
            }
            let now = selections
                .get(name)
                .filter(|saved| members.contains(saved))
                .cloned()
                .or_else(|| members.first().cloned())
                .unwrap_or_default();
            proxies_map.insert(
                name.to_string(),
                json!({
                    "name": name,
                    "type": mapped_type,
                    "now": now,
                    "all": members
                }),
            );
            group_names.push(name.to_string());
        }
    }
    if !group_names.is_empty() && !proxies_map.contains_key("GLOBAL") {
        proxies_map.insert(
            "GLOBAL".to_string(),
            json!({
                "name": "GLOBAL",
                "type": "Selector",
                "now": group_names[0],
                "all": group_names
            }),
        );
    }
    json!({ "proxies": proxies_map })
}

#[tauri::command]
fn profile_proxies(state: State<'_, AppState>) -> Value {
    let Some((item, body)) = state.store.active() else {
        return json!({ "proxies": {} });
    };
    let choices = state.store.selections(&item.id);
    parse_profile_proxies(&body, &choices)
}

#[tauri::command]
fn profile_rules(state: State<'_, AppState>) -> Vec<Value> {
    let Some((_, body)) = state.store.active() else {
        return Vec::new();
    };
    let Ok(doc) = serde_yaml::from_str::<serde_yaml::Value>(&body) else {
        return Vec::new();
    };
    let Some(list) = doc.get("rules").and_then(serde_yaml::Value::as_sequence) else {
        return Vec::new();
    };
    list.iter()
        .enumerate()
        .filter_map(|(idx, entry)| {
            let line = entry.as_str()?;
            let mut parts: Vec<&str> = line.split(',').map(str::trim).collect();
            while parts.last() == Some(&"no-resolve") {
                parts.pop();
            }
            if parts.len() < 2 {
                return None;
            }
            let kind = parts[0];
            let policy = parts[parts.len() - 1];
            let value = if parts.len() > 2 {
                parts[1..parts.len() - 1].join(",")
            } else {
                String::new()
            };
            Some(json!({ "index": idx + 1, "kind": kind, "value": value, "policy": policy }))
        })
        .collect()
}

#[tauri::command]
fn remove_subscription(state: State<'_, AppState>, id: String) -> Result<(), String> {
    let plugin_cleanup = {
        let _guard = state.profile_lock.lock().unwrap();
        let existing = state
            .store
            .list()
            .0
            .into_iter()
            .find(|item| item.id == id)
            .ok_or("订阅不存在")?;
        if state.loaded_profile.lock().unwrap().as_deref() == Some(id.as_str()) {
            *state.loaded_profile.lock().unwrap() = None;
        }
        state.store.remove(&id)?;
        existing.plugin_id.zip(existing.plugin_account)
    };
    if let Some((pid, acct)) = plugin_cleanup {
        plugin_runtime::clear_account_secrets(&pid, &acct);
    }
    Ok(())
}

#[tauri::command]
fn set_active_subscription(state: State<'_, AppState>, id: Option<String>) -> Result<(), String> {
    let _guard = state.profile_lock.lock().unwrap();
    if id.as_ref().is_some_and(|id| !state.store.list().0.iter().any(|item| &item.id == id)) { return Err("订阅不存在".into()); }
    state.store.set_active(id.as_deref())
}

#[tauri::command]
fn active_subscription(state: State<'_, AppState>) -> Option<Subscription> {
    state.store.active().map(|(item, _)| item)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let settings = settings::load();
    let state = AppState {
        loaded_profile: Mutex::new(None),
        core_lock: tokio::sync::Mutex::new(()),
        selecting: tokio::sync::Mutex::new(()),
        usage: Mutex::new(usage::Meter::load()),
        profile_lock: Mutex::new(()),
        starting: AtomicBool::new(false),
        online: AtomicBool::new(false),
        core_ready: AtomicBool::new(false),
        core_tun: AtomicBool::new(false),
        active_mixed_port: AtomicU16::new(0),
        active_controller_port: AtomicU16::new(0),
        proxy_started: Mutex::new(None),
        exiting: AtomicBool::new(false),
        startup_error: Mutex::new(None),
        kernel: Mutex::new(Kernel::default()),
        settings: Mutex::new(settings),
        store: Store::default(),
        meter: TrafficMeter::default(),
        chain: Mutex::new(None),
    };
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            desktop::show(app);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_opener::init())
        .manage(state)
        .setup(|app| {
            use tauri::Manager;

            let window = app.get_webview_window("main").expect("missing main window");
            desktop::install(app)?;
            tauri::async_runtime::spawn(monitor_core(app.handle().clone()));
            shortcuts::restore(app.handle());
            tauri::async_runtime::spawn(refresh::run(app.handle().clone()));
            tauri::async_runtime::spawn(usage::run(app.handle().clone()));
            window.center()?;
            let (quiet, auto_run) = {
                let state = app.state::<AppState>();
                let settings = state.settings.lock().unwrap();
                (settings.start_in_tray,settings.auto_run)
            };
            if !quiet { window.show()?; }
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let app_state = handle.state::<AppState>();
                if auto_run {
                    match start_kernel(app_state.clone(), None).await {
                        Ok(status) => {
                            eprintln!("Mihomo ready: pid={:?}, port={}", status.pid, status.mixed_port);
                        }
                        Err(error) => {
                            eprintln!("Mihomo auto-start proxy failed: {error}");
                            if let Err(core_err) = ensure_core(&app_state, None, false, false).await {
                                eprintln!("Mihomo background core failed: {core_err}");
                            } else {
                                eprintln!("Mihomo background core ready (port={})", app_state.current_mixed_port());
                            }
                            if quiet {
                                desktop::show(&handle);
                            }
                        }
                    }
                } else {
                    app_state.starting.store(true, Ordering::Release);
                    let res = ensure_core(&app_state, None, false, false).await;
                    app_state.starting.store(false, Ordering::Release);
                    match res {
                        Ok(_) => {
                            eprintln!("Mihomo background core ready (port={})", app_state.current_mixed_port());
                        }
                        Err(error) => {
                            eprintln!("Mihomo background core failed: {error}");
                        }
                    }
                }
            });
            #[cfg(debug_assertions)]
            eprintln!("Window: {:?}, scale: {}", window.outer_size()?, window.scale_factor()?);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            profile_tools::save_overrides,
            profile_tools::profile_choices,
            profile_tools::apply_profile_tool,
            providers::list_providers,
            providers::refresh_provider,
            providers::runtime_rules,
            backup::make_backup,
            backup::restore_backup,
            backup::dav_transfer,
            shortcuts::get_shortcuts,
            shortcuts::set_shortcut,
            logs::read_logs,
            logs::release_logs,
            logs::export_logs,
            usage::usage_history,
            usage::usage_options,
            refresh::set_refresh,
            profiles_editor::profile_edit_source,
            profiles_editor::validate_profile_yaml,
            profiles_editor::save_profile_yaml,
            profiles_editor::export_profile_yaml,
            desktop::test_delay,
            desktop::close_connection,
            desktop::core_info,
            desktop::memory_usage,
            desktop::local_addresses,
            desktop::system_accent,
            desktop::pick_file,
            desktop::save_text_file,
            ip::ip_detect,
            ip::ip_quality,
            ip::ip_info,
            plugins::list_plugins,
            plugins::import_plugin,
            plugins::toggle_plugin,
            plugins::remove_plugin,
            plugin_runtime::plugin_login,
            plugin_runtime::plugin_edit_profile,
            edit_subscription,
            profile_proxies,
            profile_rules,
            startup_status,
            kernel_status,
            start_kernel,
            stop_kernel,
            reload_core,
            proxies,
            connections,
            traffic,
            select_proxy,
            set_mode,
            get_settings,
            elevation_status,
            service_status,
            install_service,
            uninstall_service,
            relaunch_as_admin,
            update_settings,
            set_chain,
            list_subscriptions,
            add_subscription,
            update_subscription,
            remove_subscription,
            set_active_subscription,
            active_subscription,
            update::check_update,
            update::download_update,
            update::update_progress,
            update::install_update,
        ])
        .on_window_event(|window, event| {
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                let state = window.state::<AppState>();
                let (close_to_tray, lightweight) = {
                    let s = state.settings.lock().unwrap();
                    (s.close_to_tray, s.extra_bool("lightweightMode", false))
                };
                if window.label() == "main" && close_to_tray {
                    api.prevent_close();
                    if lightweight {
                        let _ = window.destroy();
                    } else {
                        let _ = window.hide();
                    }
                }
            }
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| match event {
            tauri::RunEvent::ExitRequested { api, code, .. } => {
                if code.is_none() && !app.state::<AppState>().exiting.load(Ordering::Acquire) {
                    api.prevent_exit();
                }
            }
            #[cfg(target_os = "macos")]
            tauri::RunEvent::Reopen { .. } => {
                desktop::show(app);
            }
            tauri::RunEvent::Exit => {
                let state = app.state::<AppState>();
                state.exiting.store(true, Ordering::Release);
                shutdown_all(&state);
            }
            _ => {}
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_profile_proxies_preserves_order_and_selections() {
        let yaml = r#"
proxies:
  - name: NodeA
    type: ss
  - name: NodeB
    type: vless
proxy-groups:
  - name: Main
    type: select
    include-all: true
    proxies:
      - Auto
  - name: Auto
    type: url-test
    proxies:
      - NodeA
      - NodeB
"#;
        let mut selections = std::collections::BTreeMap::new();
        selections.insert("Main".to_string(), "NodeB".to_string());
        let parsed = parse_profile_proxies(yaml, &selections);
        let proxies = parsed["proxies"].as_object().unwrap();

        assert_eq!(proxies["NodeA"]["type"], "ss");
        assert_eq!(proxies["NodeB"]["type"], "vless");

        assert_eq!(proxies["Main"]["type"], "Selector");
        assert_eq!(proxies["Main"]["now"], "NodeB");
        assert_eq!(proxies["Main"]["all"], json!(["Auto", "NodeA", "NodeB"]));

        assert_eq!(proxies["Auto"]["type"], "URLTest");
        assert_eq!(proxies["Auto"]["now"], "NodeA");
        assert_eq!(proxies["Auto"]["all"], json!(["NodeA", "NodeB"]));

        assert_eq!(proxies["GLOBAL"]["type"], "Selector");
        assert_eq!(proxies["GLOBAL"]["now"], "Main");
        assert_eq!(proxies["GLOBAL"]["all"], json!(["Main", "Auto"]));
    }

    #[test]
    fn pick_available_port_skips_occupied_port() {
        let occupied = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let busy_port = occupied.local_addr().unwrap().port();
        let picked = pick_available_port(busy_port, std::net::Ipv4Addr::LOCALHOST, None).unwrap();
        assert_ne!(picked, busy_port);
        assert!(picked >= 1024);
    }
}
