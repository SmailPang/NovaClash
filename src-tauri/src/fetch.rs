//! Fetching a profile over HTTP and reading back what the server said.

use std::time::Duration;

use crate::subscription::{Fetched, ProfileError};

/// What the server answered, or why it did not.
#[derive(Debug)]
pub enum FetchError {
    Network(String),
    Status(u16),
    Empty,
}

impl std::fmt::Display for FetchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Network(reason) => write!(formatter, "网络错误：{reason}"),
            Self::Status(code) => write!(formatter, "服务器返回 {code}"),
            Self::Empty => write!(formatter, "订阅内容为空"),
        }
    }
}

/// The identity this client presents to a subscription server.
const DEFAULT_USER_AGENT: &str = concat!("clash.meta/NovaClash-", env!("CARGO_PKG_VERSION"));

fn parse_profile_title(header: Option<&str>) -> Option<String> {
    let raw = header?.trim();
    if raw.is_empty() {
        return None;
    }
    let title = if let Some(b64) = raw.strip_prefix("base64:") {
        decode_base64(b64).ok()?
    } else {
        urlencoding::decode(raw).map(|s| s.into_owned()).unwrap_or_else(|_| raw.to_string())
    };
    clean_subscription_name(&title)
}

fn parse_content_disposition_title(header: Option<&str>) -> Option<String> {
    let raw = header?.trim();
    if raw.is_empty() {
        return None;
    }
    let mut candidate: Option<String> = None;
    for part in raw.split(';') {
        let p = part.trim();
        let lower = p.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("filename*=") {
            let orig = &p[p.len() - rest.len()..];
            let val = orig.trim().trim_matches('"');
            let encoded = val.split_once("''").map(|(_, r)| r).unwrap_or(val);
            if let Ok(decoded) = urlencoding::decode(encoded) {
                candidate = Some(decoded.into_owned());
                break;
            }
        } else if lower.starts_with("filename=") && candidate.is_none() {
            let orig = &p["filename=".len()..];
            let val = orig.trim().trim_matches('"');
            let decoded = urlencoding::decode(val)
                .map(|s| s.into_owned())
                .unwrap_or_else(|_| val.to_string());
            candidate = Some(decoded);
        }
    }
    let name = candidate?;
    let stripped = name
        .trim()
        .strip_suffix(".yaml")
        .or_else(|| name.trim().strip_suffix(".yml"))
        .or_else(|| name.trim().strip_suffix(".txt"))
        .unwrap_or(name.trim());
    clean_subscription_name(stripped)
}

fn clean_subscription_name(raw: &str) -> Option<String> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(80)
        .collect();
    if clean.is_empty() || clean.contains("://") {
        None
    } else {
        Some(clean)
    }
}

pub async fn fetch(url: &str, user_agent: Option<&str>, check_cert: bool) -> Result<Fetched, FetchError> {
    let ua = user_agent
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_USER_AGENT);
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(ua)
        .danger_accept_invalid_certs(!check_cert)
        .build()
        .map_err(|error| FetchError::Network(error.to_string()))?;

    let response = client
        .get(url)
        .header("Accept", "*/*")
        .send()
        .await
        .map_err(|error| FetchError::Network(error.to_string()))?;

    let status = response.status();
    let userinfo = response
        .headers()
        .get("subscription-userinfo")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let title = parse_profile_title(
        response
            .headers()
            .get("profile-title")
            .and_then(|value| value.to_str().ok()),
    )
    .or_else(|| {
        parse_content_disposition_title(
            response
                .headers()
                .get("content-disposition")
                .and_then(|value| value.to_str().ok()),
        )
    });
    let body = response
        .text()
        .await
        .map_err(|error| FetchError::Network(error.to_string()))?;

    if !status.is_success() {
        return Err(FetchError::Status(status.as_u16()));
    }
    let body = normalise(body)?;
    let (upload, download, total, expire) = Fetched::parse_userinfo(userinfo.as_deref());
    Ok(Fetched {
        body,
        title,
        upload,
        download,
        total,
        expire,
    })
}

/// Some servers hand back a base64 blob instead of YAML; both are accepted, and
/// a body that is neither is rejected here rather than at parse time.
fn normalise(body: String) -> Result<String, FetchError> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return Err(FetchError::Empty);
    }
    if trimmed.contains("proxies") || trimmed.contains("proxy-groups") {
        return Ok(trimmed.to_string());
    }
    if let Ok(decoded) = decode_base64(trimmed) {
        if decoded.contains("proxies") || decoded.contains("proxy-groups") {
            return Ok(decoded);
        }
    }
    // Let the profile parser name the problem precisely.
    if trimmed.starts_with('{') || trimmed.contains(':') {
        return Ok(trimmed.to_string());
    }
    Err(FetchError::Empty)
}

fn decode_base64(input: &str) -> Result<String, ProfileError> {
    use base64::Engine;
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    let cleaned = cleaned
        .replace('-', "+")
        .replace('_', "/")
        .trim_end_matches('=')
        .to_string();
    let engine = base64::engine::general_purpose::STANDARD_NO_PAD;
    let bytes = engine
        .decode(cleaned)
        .map_err(|error| ProfileError::NotYaml(error.to_string()))?;
    String::from_utf8(bytes).map_err(|error| ProfileError::NotYaml(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_is_taken_as_is() {
        let body = "proxies:\n  - name: A\n".to_string();
        assert_eq!(normalise(body.clone()).unwrap(), body.trim());
    }

    #[test]
    fn a_base64_profile_is_decoded() {
        use base64::Engine;
        let raw = "proxies:\n  - name: A\n    type: ss\n";
        let encoded = base64::engine::general_purpose::STANDARD.encode(raw);
        assert_eq!(normalise(encoded).unwrap().trim(), raw.trim());
    }

    #[test]
    fn an_empty_body_is_refused() {
        assert!(matches!(normalise("   ".to_string()), Err(FetchError::Empty)));
    }
}