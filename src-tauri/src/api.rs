//! Talks to the core over its controller: readiness, proxies, selection, mode.

use serde_json::Value;

use crate::kernel::Control;

fn client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(5))
            .build()
            .expect("http client")
    })
}

pub(crate) fn request(control: &Control, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
    let mut builder = client()
        .request(method, format!("{}{}", control.base, path))
        .header("Content-Type", "application/json");
    if !control.secret.is_empty() {
        builder = builder.bearer_auth(&control.secret);
    }
    builder
}

/// Waits until the controller answers, which also means the config was accepted.
pub async fn wait_ready(control: &Control, tries: u32) -> Result<(), String> {
    let mut last = String::from("core did not answer");
    let attempts = tries.saturating_mul(5).max(1);
    for _ in 0..attempts {
        match request(control, reqwest::Method::GET, "/version")
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => return Ok(()),
            Ok(response) => last = format!("core answered {}", response.status()),
            Err(error) => last = error.to_string(),
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    Err(last)
}

pub async fn get(control: &Control, path: &str) -> Result<Value, String> {
    let response = request(control, reqwest::Method::GET, path)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    response
        .error_for_status()
        .map_err(|error| error.to_string())?
        .json::<Value>()
        .await
        .map_err(|error| error.to_string())
}

pub async fn patch_mode(control: &Control, mode: &str) -> Result<(), String> {
    request(control, reqwest::Method::PATCH, "/configs")
        .json(&serde_json::json!({ "mode": mode }))
        .send().await
        .and_then(reqwest::Response::error_for_status)
        .map(|_| ())
        .map_err(|error| error.to_string())
}

pub async fn put(control: &Control, path: &str, body: Value) -> Result<(), String> {
    let response = request(control, reqwest::Method::PUT, path)
        .json(&body)
        .send()
        .await
        .map_err(|error| error.to_string())?;
    response
        .error_for_status()
        .map(|_| ())
        .map_err(|error| error.to_string())
}

/// Reads a single memory sample (`inuse` bytes) from the core's `/memory` stream.
pub async fn memory(control: &Control) -> Result<u64, String> {
    let fut = async {
        let mut response = request(control, reqwest::Method::GET, "/memory")
            .send()
            .await
            .map_err(|error| error.to_string())?
            .error_for_status()
            .map_err(|error| error.to_string())?;
        let mut buf = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|error| error.to_string())? {
            buf.extend_from_slice(&chunk);
            if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let line = std::str::from_utf8(&buf[..pos]).map_err(|error| error.to_string())?;
                let value: Value =
                    serde_json::from_str(line.trim()).map_err(|error| error.to_string())?;
                if let Some(inuse) = value.get("inuse").and_then(Value::as_u64) {
                    return Ok(inuse);
                }
                buf.drain(..=pos);
            }
            if buf.len() > 16 * 1024 {
                return Err("memory response too large".into());
            }
        }
        if !buf.is_empty() {
            let value: Value =
                serde_json::from_slice(&buf).map_err(|error| error.to_string())?;
            if let Some(inuse) = value.get("inuse").and_then(Value::as_u64) {
                return Ok(inuse);
            }
        }
        Err("memory stream ended without data".into())
    };
    tokio::time::timeout(std::time::Duration::from_millis(1800), fut)
        .await
        .map_err(|_| "memory stream timed out".to_string())?
}
