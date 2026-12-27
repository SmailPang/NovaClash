use crate::{AppState, api, control_of};
use serde_json::{Value, json};
use tauri::State;

fn base(kind: &str) -> Result<&'static str, String> {
    match kind {
        "proxy" => Ok("/providers/proxies"),
        "rule" => Ok("/providers/rules"),
        _ => Err("未知提供方类型".into()),
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(['/', '\\', '?', '#', '@'])
        && !name.chars().any(char::is_control)
}

fn summarize(body: &Value, kind: &str) -> Result<Vec<Value>, String> {
    let providers = body["providers"]
        .as_object()
        .ok_or("提供方响应格式不受支持")?;
    Ok(providers
        .iter()
        .filter_map(|(name, entry)| {
            let source = entry["vehicleType"].as_str().unwrap_or("Unknown");
            if source.eq_ignore_ascii_case("compatible") || !valid_name(name) {
                return None;
            }
            let count = if kind == "proxy" {
                entry["proxies"].as_array().map(|list| list.len() as u64)
            } else {
                entry["ruleCount"].as_u64()
            };
            Some(json!({"name":name, "source":source, "count":count,
            "updated":entry["updatedAt"].as_str(), "remote":source.eq_ignore_ascii_case("http")}))
        })
        .collect())
}

#[tauri::command]
pub async fn list_providers(
    state: State<'_, AppState>,
    kind: String,
) -> Result<Vec<Value>, String> {
    let control = control_of(&state)?;
    let body = api::get(&control, base(&kind)?)
        .await
        .map_err(|_| "无法读取提供方")?;
    summarize(&body, &kind)
}

#[tauri::command]
pub async fn refresh_provider(
    state: State<'_, AppState>,
    kind: String,
    name: String,
) -> Result<(), String> {
    let control = control_of(&state)?;
    let route = base(&kind)?;
    if !valid_name(&name) {
        return Err("无效提供方名称".into());
    }
    let path = format!("{route}/{}", urlencoding::encode(&name));
    let info = api::get(&control, &path)
        .await
        .map_err(|_| "提供方已不存在")?;
    if !info["vehicleType"]
        .as_str()
        .is_some_and(|v| v.eq_ignore_ascii_case("http"))
    {
        return Err("仅支持更新远程提供方".into());
    }
    api::request(&control, reqwest::Method::PUT, &path)
        .timeout(std::time::Duration::from_secs(45))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map(|_| ())
        .map_err(|_| "提供方更新失败".into())
}

fn rules(body: &Value) -> Result<Vec<Value>, String> {
    let list = body["rules"].as_array().ok_or("无法读取规则列表")?;
    Ok(list.iter().enumerate().map(|(index,item)| {
        let payload = item["payload"].as_str().unwrap_or_default();
        let value = if payload.contains("://") || payload.contains(['?', '@']) { "已隐藏" } else { payload };
        json!({"index":index+1, "kind":item["type"].as_str(), "value":value,"policy":item["proxy"].as_str()})
    }).collect())
}

#[tauri::command]
pub async fn runtime_rules(state: State<'_, AppState>) -> Result<Vec<Value>, String> {
    let control = control_of(&state)?;
    rules(
        &api::get(&control, "/rules")
            .await
            .map_err(|_| "无法读取运行规则")?,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_returns_provider_summaries() {
        let sample = json!({"providers":{"default":{"vehicleType":"Compatible"},"区域 A":{"vehicleType":"HTTP","url":"https://example.invalid","proxies":[{"name":"private"}]},"..":{}}});
        let rows = summarize(&sample, "proxy").unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["count"], 1);
        assert_eq!(rows[0]["remote"], true);
        assert!(!rows[0].to_string().contains("private"));
        assert!(rows[0].get("url").is_none());
        assert!(base("invalid").is_err());
    }

    #[test]
    fn preserves_priority_and_hides_sensitive_urls() {
        let sample = json!({"rules":[{"type":"Domain","payload":"https://example.invalid/a","proxy":"A"},{"type":"Match","proxy":"DIRECT"}]});
        let rows = rules(&sample).unwrap();
        assert_eq!(rows[0]["value"], "已隐藏");
        assert_eq!(rows[1]["index"], 2);
        assert_eq!(rows[1]["policy"], "DIRECT");
    }
}
