//! Bounded, on-demand log subscription and optional in-memory log capture/export.
use crate::{AppState, control_of};
use chrono::Local;
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tauri::State;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

const MAX_CAPTURED_LINES: usize = 2000;
const MAX_CORE_OUTPUT_LINES: usize = 300;

struct Feed {
    owner: String,
    dns: bool,
    lines: Arc<Mutex<VecDeque<Value>>>,
    touched: Arc<Mutex<Instant>>,
    worker: tauri::async_runtime::JoinHandle<()>,
}

struct CaptureState {
    key: String,
    worker: tauri::async_runtime::JoinHandle<()>,
}

static FEED: Mutex<Option<Feed>> = Mutex::new(None);
static CAPTURED: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static CORE_OUTPUT: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());
static CAPTURE_WORKER: Mutex<Option<CaptureState>> = Mutex::new(None);

fn push_captured(level: &str, message: &str) {
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    let line = format!("[{ts}] [{}] {message}", level.to_ascii_uppercase());
    let mut buf = CAPTURED.lock().unwrap();
    if buf.len() >= MAX_CAPTURED_LINES {
        buf.pop_front();
    }
    buf.push_back(line);
}

fn sanitize_core_line(message: &str) -> String {
    let lower = message.to_ascii_lowercase();
    if ["authorization", "password", "token", "cookie", "secret"]
        .iter()
        .any(|key| lower.contains(key))
    {
        return "已隐藏可能包含敏感信息的日志".into();
    }
    let mut out = String::with_capacity(message.len().min(500));
    let mut rest = message;
    while let Some(idx) = rest.find("://") {
        let start = rest[..idx]
            .rfind(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '(' | '[' | '='))
            .map(|p| p + 1)
            .unwrap_or(0);
        out.push_str(&rest[..start]);
        out.push_str("[URL]");
        let after = &rest[idx + 3..];
        let end = after
            .find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | ')' | ']' | ','))
            .unwrap_or(after.len());
        rest = &after[end..];
    }
    out.push_str(rest);
    out.chars().filter(|c| !c.is_control()).take(500).collect()
}

pub fn record_core_line(stream: &str, raw: &str) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let clean = sanitize_core_line(trimmed);
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    let line = format!("[{ts}] [CORE/{}] {clean}", stream.to_ascii_uppercase());
    let mut buf = CORE_OUTPUT.lock().unwrap();
    if buf.len() >= MAX_CORE_OUTPUT_LINES {
        buf.pop_front();
    }
    buf.push_back(line);
}

pub fn record_app(enabled: bool, level: &str, message: &str) {
    if !enabled {
        return;
    }
    push_captured(level, &sanitize(message, ""));
}

pub fn sync_capture(enabled: bool, control: Option<crate::kernel::Control>, level: String) {
    let mut slot = CAPTURE_WORKER.lock().unwrap();
    if !enabled {
        if let Some(old) = slot.take() {
            old.worker.abort();
        }
        return;
    }
    let Some(control) = control else {
        if let Some(old) = slot.take() {
            old.worker.abort();
        }
        return;
    };
    let lvl = match level.as_str() {
        "debug" | "info" | "warning" | "error" | "silent" => level,
        _ => "info".to_string(),
    };
    if lvl == "silent" {
        if let Some(old) = slot.take() {
            old.worker.abort();
        }
        return;
    }
    let key = format!("{}|{}", control.base, lvl);
    if let Some(cur) = slot.as_ref() {
        if cur.key == key && !cur.worker.inner().is_finished() {
            return;
        }
    }
    if let Some(old) = slot.take() {
        old.worker.abort();
    }
    let worker = tauri::async_runtime::spawn(async move {
        let url = format!("{}/logs?level={lvl}", control.base.replacen("http://", "ws://", 1));
        loop {
            let Ok(mut request) = url.clone().into_client_request() else {
                break;
            };
            if !control.secret.is_empty() {
                if let Ok(val) = format!("Bearer {}", control.secret).parse() {
                    request.headers_mut().insert("authorization", val);
                }
            }
            match tokio_tungstenite::connect_async(request).await {
                Ok((mut stream, _)) => {
                    while let Some(frame) = stream.next().await {
                        let Ok(frame) = frame else { break };
                        let Ok(raw) = frame.to_text() else { continue };
                        let Ok(item) = serde_json::from_str::<Value>(raw) else { continue };
                        let Some(payload) = item["payload"].as_str() else { continue };
                        let kind = match item["type"].as_str() {
                            Some("debug") => "debug",
                            Some("warning") => "warning",
                            Some("error" | "fatal") => "error",
                            _ => "info",
                        };
                        push_captured(kind, &sanitize(payload, &control.secret));
                    }
                }
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_secs(2)).await;
        }
    });
    *slot = Some(CaptureState { key, worker });
}

fn build_export_text(
    version: &str,
    mode: &str,
    log_level: &str,
    capture_enabled: bool,
    core_running: bool,
    proxy_running: bool,
    active_profile: Option<&str>,
    lines: &[String],
) -> String {
    let mut out = String::new();
    let now_str = Local::now().format("%Y-%m-%d %H:%M:%S");
    out.push_str("# NovaClash 运行日志\n");
    out.push_str(&format!("# 导出时间: {now_str}\n"));
    out.push_str(&format!("# 版本: {version}\n"));
    out.push_str(&format!("# 代理模式: {mode} | 日志级别: {log_level} | 日志捕获: {}\n", if capture_enabled { "已开启" } else { "未开启" }));
    out.push_str(&format!("# 内核状态: {} | 代理状态: {}\n", if core_running { "已连接" } else { "未连接" }, if proxy_running { "运行中" } else { "未运行" }));
    if let Some(name) = active_profile {
        out.push_str(&format!("# 当前配置: {name}\n"));
    }
    out.push_str(&format!("# 日志条数: {}\n\n", lines.len()));
    for line in lines {
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[tauri::command]
pub async fn export_logs(state: State<'_, AppState>) -> Result<Value, String> {
    let (capture_enabled, log_level, mode) = {
        let s = state.settings.lock().unwrap();
        (s.extra_bool("openLogs", false), s.log_level.clone(), s.mode.clone())
    };
    let status = crate::status_snapshot(&state);
    let active_profile = state.store.active().map(|(item, _)| item.name);
    let mut lines: Vec<String> = CORE_OUTPUT.lock().unwrap().iter().cloned().collect();
    let captured: Vec<String> = CAPTURED.lock().unwrap().iter().cloned().collect();
    lines.extend(captured);
    let content = build_export_text(
        env!("CARGO_PKG_VERSION"),
        &mode,
        &log_level,
        capture_enabled,
        status.core_running,
        status.running,
        active_profile.as_deref(),
        &lines,
    );
    let default_name = format!(
        "novaclash-logs-{}.log",
        Local::now().format("%Y%m%d-%H%M%S")
    );
    let Some(handle) = rfd::AsyncFileDialog::new()
        .set_file_name(&default_name)
        .add_filter("日志文件", &["log", "txt"])
        .save_file()
        .await
    else {
        return Ok(json!({ "saved": false, "lines": lines.len() }));
    };
    let path = handle.path().to_path_buf();
    std::fs::write(&path, content).map_err(|e| format!("无法保存日志文件：{e}"))?;
    Ok(json!({
        "saved": true,
        "lines": lines.len(),
        "path": path.display().to_string()
    }))
}

fn sanitize(message: &str, secret: &str) -> String {
    let lower = message.to_ascii_lowercase();
    if [
        "authorization",
        "password",
        "token",
        "cookie",
        "secret",
        "://",
        "?",
        "@",
    ]
    .iter()
    .any(|key| lower.contains(key))
        || (!secret.is_empty() && message.contains(secret))
    {
        return "已隐藏可能包含敏感信息的日志".into();
    }
    message
        .chars()
        .filter(|c| !c.is_control())
        .take(500)
        .collect()
}

// Project only the DNS fields we understand. In particular, never forward resolver URLs.
fn dns_event(payload: &str) -> Option<Value> {
    let event = payload.strip_prefix("[DNS] ")?.split(" from ").next()?;
    let (host, kind, answer) = if let Some(query) = event.strip_prefix("resolve ") {
        let (host, kind) = query.split_once(' ')?;
        (host, kind, None)
    } else {
        let (host, result) = event.split_once(" --> ")?;
        let (addresses, kind) = result.rsplit_once(' ')?;
        let addresses = addresses.strip_prefix('[')?.strip_suffix(']')?;
        let parsed: Vec<_> = addresses
            .split_whitespace()
            .take(16)
            .map(str::parse::<std::net::IpAddr>)
            .collect::<Result<_, _>>()
            .ok()?;
        (
            host,
            kind,
            Some(
                parsed
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        )
    };
    if host.is_empty()
        || host.len() > 254
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        || !matches!(
            kind,
            "A" | "AAAA" | "HTTPS" | "CNAME" | "PTR" | "TXT" | "SRV" | "MX" | "NS"
        )
    {
        return None;
    }
    Some(json!({"time":crate::now(), "level":kind, "message":host, "answer":answer}))
}

#[tauri::command]
pub fn read_logs(
    state: State<'_, AppState>,
    owner: String,
    dns: Option<bool>,
) -> Result<Vec<Value>, String> {
    let dns = dns.unwrap_or(false);
    let control = control_of(&state)?;
    let mut current = FEED.lock().unwrap();
    if let Some(feed) = current.as_ref() {
        if feed.owner == owner && feed.dns == dns && !feed.worker.inner().is_finished() {
            *feed.touched.lock().unwrap() = Instant::now();
            return Ok(feed.lines.lock().unwrap().drain(..).collect());
        }
    }
    if let Some(old) = current.take() {
        old.worker.abort();
    }
    let mut request = format!(
        "{}/logs?level={}",
        control.base.replacen("http://", "ws://", 1),
        if dns { "debug" } else { "info" }
    )
    .into_client_request()
    .map_err(|_| "日志地址不可用")?;
    if !control.secret.is_empty() {
        request.headers_mut().insert(
            "authorization",
            format!("Bearer {}", control.secret)
                .parse()
                .map_err(|_| "内核认证不可用")?,
        );
    }
    let lines = Arc::new(Mutex::new(VecDeque::new()));
    let queue = lines.clone();
    let touched = Arc::new(Mutex::new(Instant::now()));
    let last = touched.clone();
    let worker = tauri::async_runtime::spawn(async move {
        let Ok((mut stream, _)) = tokio_tungstenite::connect_async(request).await else {
            return;
        };
        while last.lock().unwrap().elapsed() < Duration::from_secs(12) {
            let Ok(frame) = tokio::time::timeout(Duration::from_secs(3), stream.next()).await
            else {
                continue;
            };
            let Some(Ok(frame)) = frame else { break };
            let Ok(raw) = frame.to_text() else { continue };
            let Ok(item) = serde_json::from_str::<Value>(raw) else {
                continue;
            };
            let Some(payload) = item["payload"].as_str() else {
                continue;
            };
            let level = match item["type"].as_str() {
                Some("warning") => "warning",
                Some("error" | "fatal") => "error",
                _ => "info",
            };
            let line = if dns {
                let Some(event) = dns_event(payload) else {
                    continue;
                };
                event
            } else {
                json!({"time":crate::now(), "level":level, "message":sanitize(payload, &control.secret)})
            };
            let mut q = queue.lock().unwrap();
            if q.len() >= 300 {
                q.pop_front();
            }
            q.push_back(line);
        }
    });
    *current = Some(Feed {
        owner,
        dns,
        lines,
        worker,
        touched,
    });
    Ok(vec![])
}

#[tauri::command]
pub fn release_logs(owner: String) {
    let mut current = FEED.lock().unwrap();
    if current.as_ref().is_some_and(|feed| feed.owner == owner) {
        if let Some(feed) = current.take() {
            feed.worker.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dns_projection_only_includes_domain_kind_and_answer() {
        let query =
            dns_event("[DNS] resolve synthetic.example.invalid A from udp://127.0.0.1:5300")
                .unwrap();
        assert_eq!(query["message"], "synthetic.example.invalid");
        assert!(query["answer"].is_null());
        let answer = dns_event("[DNS] synthetic.example.invalid --> [192.0.2.5 192.0.2.6] A from https://example.invalid/private").unwrap();
        assert_eq!(answer["answer"], "192.0.2.5, 192.0.2.6");
        assert!(!answer.to_string().contains("private"));
        assert!(dns_event("[TCP] unrelated.invalid").is_none());
        assert!(dns_event("[DNS] resolve x?token=abc A").is_none());
        assert!(dns_event("[DNS] example.invalid --> [private] A").is_none());
    }
    #[test]
    fn does_not_show_urls_auth_or_control_characters() {
        for line in [
            "https://example.invalid/a",
            "Cookie: session",
            "token=abc",
            "internal-key",
        ] {
            assert!(sanitize(line, "internal-key").starts_with("已隐藏"));
        }
        assert_eq!(sanitize("OK\r\n", ""), "OK");
        assert_eq!(sanitize(&"好".repeat(600), "").chars().count(), 500);
    }
    #[test]
    fn export_text_contains_header_and_lines() {
        let text = build_export_text(
            "0.1.0-rc3",
            "rule",
            "info",
            true,
            true,
            false,
            Some("示例配置"),
            &["[2026-12-27 18:00:00] [INFO] core ready".to_string()],
        );
        assert!(text.contains("版本: 0.1.0-rc3"));
        assert!(text.contains("当前配置: 示例配置"));
        assert!(text.contains("日志条数: 1"));
        assert!(text.contains("[INFO] core ready"));
    }
}
