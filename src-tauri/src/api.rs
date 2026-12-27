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
    for _ in 0..tries {
        match request(control, reqwest::Method::GET, "/version")
            .send()
            .await
        {
            Ok(response) if response.status().is_success() => return Ok(()),
            Ok(response) => last = format!("core answered {}", response.status()),
            Err(error) => last = error.to_string(),
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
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
