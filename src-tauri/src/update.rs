//! GitHub Release updater with optional mirror acceleration (gh-proxy.com / ghfast.top).

use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::AppState;

const REPO_RELEASES_API: &str = "https://api.github.com/repos/SmailPang/NovaClash/releases?per_page=10";
const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub prerelease: bool,
    pub notes: String,
    pub published_at: String,
    pub asset_name: String,
    pub asset_size: u64,
    pub download_url: String,
    pub release_url: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DownloadProgress {
    pub status: String, // idle | downloading | ready | error
    pub downloaded: u64,
    pub total: u64,
    pub speed_bps: u64,
    pub path: String,
    pub error: String,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    size: u64,
    browser_download_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: String,
    #[serde(default)]
    published_at: String,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

fn progress_store() -> &'static Mutex<DownloadProgress> {
    static STORE: OnceLock<Mutex<DownloadProgress>> = OnceLock::new();
    STORE.get_or_init(|| {
        Mutex::new(DownloadProgress {
            status: "idle".into(),
            ..Default::default()
        })
    })
}

fn parse_version_tuple(raw: &str) -> (u64, u64, u64, bool, u64) {
    let cleaned = raw.trim().trim_start_matches('v').trim_start_matches('V');
    let (core, pre) = match cleaned.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (cleaned, None),
    };
    let mut nums = core.split('.').map(|s| s.parse::<u64>().unwrap_or(0));
    let major = nums.next().unwrap_or(0);
    let minor = nums.next().unwrap_or(0);
    let patch = nums.next().unwrap_or(0);
    let is_stable = pre.is_none();
    let pre_num = pre
        .map(|p| {
            let digits: String = p.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
            digits.parse::<u64>().unwrap_or(0)
        })
        .unwrap_or(u64::MAX);
    (major, minor, patch, is_stable, pre_num)
}

fn is_newer_version(current: &str, latest: &str) -> bool {
    parse_version_tuple(latest) > parse_version_tuple(current)
}

fn apply_mirror(url: &str, mirror: &str) -> String {
    let m = mirror.trim();
    if m.is_empty() || m == "direct" || m == "直连 GitHub" {
        return url.to_string();
    }
    if m == "gh-proxy.com" {
        return format!("https://gh-proxy.com/{url}");
    }
    if m == "ghfast.top" {
        return format!("https://ghfast.top/{url}");
    }
    let prefix = if m.starts_with("http://") || m.starts_with("https://") {
        m.trim_end_matches('/').to_string()
    } else {
        format!("https://{}", m.trim_end_matches('/'))
    };
    format!("{prefix}/{url}")
}

fn build_http_client(timeout_secs: u64, mixed_port: Option<u16>) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(format!("NovaClash/{CURRENT_VERSION}"));
    if let Some(port) = mixed_port {
        if port > 0 {
            let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{port}"))
                .map_err(|e| e.to_string())?;
            builder = builder.proxy(proxy);
        }
    }
    builder.build().map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))
}

#[cfg(not(target_os = "macos"))]
fn is_portable_install() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(".portable").exists()))
        .unwrap_or(false)
}

#[tauri::command]
pub async fn check_update(state: State<'_, AppState>) -> Result<UpdateCheckResult, String> {
    let mixed_port = state.current_mixed_port();
    let core_running = state.core_ready.load(Ordering::Acquire);

    let mut last_err = String::new();
    let mut releases: Option<Vec<GhRelease>> = None;

    // Try direct first, then fallback through local Mihomo proxy if running.
    let attempts: Vec<Option<u16>> = if core_running && mixed_port > 0 {
        vec![None, Some(mixed_port)]
    } else {
        vec![None]
    };

    for proxy_port in attempts {
        let client = match build_http_client(12, proxy_port) {
            Ok(c) => c,
            Err(e) => {
                last_err = e;
                continue;
            }
        };
        match client
            .get(REPO_RELEASES_API)
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
        {
            Ok(resp) if resp.status().is_success() => match resp.json::<Vec<GhRelease>>().await {
                Ok(list) => {
                    releases = Some(list);
                    break;
                }
                Err(e) => last_err = format!("解析更新响应失败：{e}"),
            },
            Ok(resp) => last_err = format!("GitHub 接口返回 HTTP {}", resp.status().as_u16()),
            Err(e) => last_err = format!("连接 GitHub 失败：{e}"),
        }
    }

    let list = releases.ok_or_else(|| {
        if last_err.is_empty() {
            "检查更新失败，请检查网络连接".to_string()
        } else {
            last_err
        }
    })?;

    let latest = list
        .into_iter()
        .find(|r| !r.draft)
        .ok_or_else(|| "仓库暂无可用发布版本".to_string())?;

    #[cfg(target_os = "macos")]
    let asset = {
        let arch_hints: &[&str] = if cfg!(target_arch = "aarch64") {
            &["aarch64", "arm64", "apple-silicon"]
        } else {
            &["x64", "x86_64", "intel"]
        };
        latest
            .assets
            .iter()
            .find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower.ends_with(".dmg") && arch_hints.iter().any(|h| lower.contains(h))
            })
            .or_else(|| {
                latest
                    .assets
                    .iter()
                    .find(|a| a.name.to_ascii_lowercase().ends_with(".dmg"))
            })
    };

    #[cfg(not(target_os = "macos"))]
    let asset = {
        let portable = is_portable_install();
        if portable {
            latest
                .assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with("portable.zip"))
                .or_else(|| {
                    latest
                        .assets
                        .iter()
                        .find(|a| a.name.to_ascii_lowercase().ends_with("-setup.exe"))
                })
        } else {
            latest
                .assets
                .iter()
                .find(|a| a.name.to_ascii_lowercase().ends_with("-setup.exe"))
                .or_else(|| {
                    latest
                        .assets
                        .iter()
                        .find(|a| a.name.to_ascii_lowercase().ends_with(".exe"))
                })
        }
    };

    let latest_ver = latest.tag_name.trim_start_matches('v').to_string();
    let has_update = is_newer_version(CURRENT_VERSION, &latest_ver);

    Ok(UpdateCheckResult {
        current_version: CURRENT_VERSION.to_string(),
        latest_version: latest_ver,
        has_update,
        prerelease: latest.prerelease,
        notes: latest.body,
        published_at: latest.published_at,
        asset_name: asset.map(|a| a.name.clone()).unwrap_or_default(),
        asset_size: asset.map(|a| a.size).unwrap_or(0),
        download_url: asset.map(|a| a.browser_download_url.clone()).unwrap_or_default(),
        release_url: latest.html_url,
    })
}

#[tauri::command]
pub async fn download_update(
    state: State<'_, AppState>,
    url: String,
    filename: String,
    mirror: String,
) -> Result<DownloadProgress, String> {
    let clean_url = url.trim();
    if !clean_url.starts_with("https://github.com/SmailPang/NovaClash/") {
        return Err("仅允许下载 NovaClash 官方 GitHub 发布包".into());
    }
    let safe_name: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    if safe_name.is_empty() {
        return Err("文件名无效".into());
    }

    let target_url = apply_mirror(clean_url, &mirror);
    let mixed_port = state.current_mixed_port();
    let core_running = state.core_ready.load(Ordering::Acquire);
    let use_direct_only = mirror != "direct" && mirror != "直连 GitHub" && !mirror.trim().is_empty();

    let dest_dir = std::env::temp_dir().join("NovaClash-Updates");
    std::fs::create_dir_all(&dest_dir).map_err(|e| format!("创建下载目录失败：{e}"))?;
    let dest_path: PathBuf = dest_dir.join(&safe_name);
    let tmp_path: PathBuf = dest_dir.join(format!("{safe_name}.part"));

    {
        let mut p = progress_store().lock().unwrap();
        *p = DownloadProgress {
            status: "downloading".into(),
            downloaded: 0,
            total: 0,
            speed_bps: 0,
            path: dest_path.to_string_lossy().into_owned(),
            error: String::new(),
        };
    }

    let proxy_port = if !use_direct_only && core_running && mixed_port > 0 {
        Some(mixed_port)
    } else {
        None
    };

    tokio::spawn(async move {
        let result: Result<(), String> = async {
            let client = build_http_client(300, proxy_port)?;
            let mut resp = client
                .get(&target_url)
                .send()
                .await
                .map_err(|e| format!("下载请求失败：{e}"))?;
            if !resp.status().is_success() {
                return Err(format!("下载失败：HTTP {}", resp.status().as_u16()));
            }
            let total = resp.content_length().unwrap_or(0);
            {
                let mut p = progress_store().lock().unwrap();
                p.total = total;
            }

            let mut file = std::fs::File::create(&tmp_path)
                .map_err(|e| format!("创建临时文件失败：{e}"))?;
            let mut downloaded: u64 = 0;
            let started = Instant::now();
            while let Some(bytes) = resp
                .chunk()
                .await
                .map_err(|e| format!("读取下载流失败：{e}"))?
            {
                file.write_all(&bytes)
                    .map_err(|e| format!("写入文件失败：{e}"))?;
                downloaded += bytes.len() as u64;
                let elapsed = started.elapsed().as_secs_f64().max(0.1);
                let speed = (downloaded as f64 / elapsed) as u64;
                let mut p = progress_store().lock().unwrap();
                p.downloaded = downloaded;
                p.speed_bps = speed;
            }
            file.flush().map_err(|e| format!("刷新文件失败：{e}"))?;
            drop(file);

            if dest_path.exists() {
                let _ = std::fs::remove_file(&dest_path);
            }
            std::fs::rename(&tmp_path, &dest_path)
                .map_err(|e| format!("保存安装包失败：{e}"))?;
            Ok(())
        }
        .await;

        let mut p = progress_store().lock().unwrap();
        match result {
            Ok(()) => {
                p.status = "ready".into();
                p.speed_bps = 0;
            }
            Err(err) => {
                let _ = std::fs::remove_file(&tmp_path);
                p.status = "error".into();
                p.error = err;
            }
        }
    });

    Ok(progress_store().lock().unwrap().clone())
}

#[tauri::command]
pub fn update_progress() -> DownloadProgress {
    progress_store().lock().unwrap().clone()
}

#[cfg(windows)]
fn shell_open_windows(target: &std::path::Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    fn to_wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    let verb = to_wide(OsStr::new("open"));
    let file = to_wide(target.as_os_str());
    let dir = target.parent().map(|p| to_wide(p.as_os_str()));
    let dir_ptr = dir.as_ref().map_or(std::ptr::null(), |d| d.as_ptr());

    // SAFETY: all wide strings are null-terminated and remain valid for the call duration.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            file.as_ptr(),
            std::ptr::null(),
            dir_ptr,
            SW_SHOWNORMAL,
        )
    };
    let code = result as isize;
    if code > 32 {
        Ok(())
    } else if code == 5 {
        Err("启动安装程序被取消或权限不足".into())
    } else {
        Err(format!("启动安装程序失败（ShellExecute 错误码：{code}）"))
    }
}

#[tauri::command]
pub fn install_update(path: String) -> Result<bool, String> {
    let target = PathBuf::from(&path);
    if !target.exists() {
        return Err("未找到已下载的安装包".into());
    }
    #[cfg(windows)]
    {
        if path.to_ascii_lowercase().ends_with(".exe") {
            shell_open_windows(&target)?;
        } else {
            let parent = target.parent().unwrap_or(&target);
            std::process::Command::new("explorer.exe")
                .arg(parent)
                .spawn()
                .map_err(|e| format!("打开目录失败：{e}"))?;
        }
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("/usr/bin/open")
            .arg(&target)
            .spawn()
            .map_err(|e| format!("打开安装包失败：{e}"))?;
    }
    Ok(true)
}
