use crate::{api, chain, kernel::Control};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

pub fn available(data: &Value, group: &str, name: &str) -> bool {
    let node = &data["proxies"][group];
    !matches!(group, "" | "." | "..")
        && !chain::is_internal(group)
        && !chain::is_internal(name)
        && node["type"] == "Selector"
        && node["all"]
            .as_array()
            .is_some_and(|items| items.iter().any(|member| member == name))
}

pub async fn select(control: &Control, group: &str, name: &str) -> Result<(), String> {
    api::put(
        control,
        &format!("/proxies/{}", urlencoding::encode(group)),
        json!({"name":name}),
    )
    .await
}

pub fn pick_global_target(data: &Value, preferred: Option<&str>) -> Option<String> {
    let global = &data["proxies"]["GLOBAL"];
    if global["type"] != "Selector" {
        return None;
    }
    let members = global["all"].as_array()?;
    let now = global["now"].as_str().unwrap_or("");
    if !now.is_empty() && !matches!(now, "DIRECT" | "REJECT") && !chain::is_internal(now) {
        return None;
    }
    if let Some(p) = preferred {
        if !matches!(p, "DIRECT" | "REJECT") && available(data, "GLOBAL", p) {
            return Some(p.to_string());
        }
    }
    let is_valid_member = |m: &str| {
        !m.is_empty() && !matches!(m, "GLOBAL" | "DIRECT" | "REJECT") && !chain::is_internal(m)
    };
    if let Some(group) = members.iter().filter_map(Value::as_str).find(|m| {
        is_valid_member(m) && data["proxies"][*m]["all"].is_array()
    }) {
        return Some(group.to_string());
    }
    members
        .iter()
        .filter_map(Value::as_str)
        .find(|m| is_valid_member(m))
        .map(str::to_string)
}

pub async fn sync_global_with_data(control: &Control, data: &Value, preferred: Option<&str>) {
    if let Some(target) = pick_global_target(data, preferred) {
        let _ = select(control, "GLOBAL", &target).await;
    }
}

pub async fn sync_global(control: &Control, preferred: Option<&str>) {
    let _ = tokio::time::timeout(Duration::from_secs(4), async {
        let Ok(data) = api::get(control, "/proxies").await else {
            return;
        };
        sync_global_with_data(control, &data, preferred).await;
    })
    .await;
}

pub async fn restore(control: &Control, choices: BTreeMap<String, String>) {
    // Missing groups or a slow controller should not prevent startup.
    let _ = tokio::time::timeout(Duration::from_secs(4), async {
        let Ok(data) = api::get(control, "/proxies").await else {
            return;
        };
        for (group, name) in choices {
            if available(&data, &group, &name) && data["proxies"][&group]["now"] != name {
                let _ = select(control, &group, &name).await;
            }
        }
        sync_global_with_data(control, &data, None).await;
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_restore_current_members_of_manual_groups() {
        let data = json!({"proxies":{"work":{"type":"Selector","all":["A","B"]},"auto":{"type":"URLTest","all":["A"]}}});
        assert!(available(&data, "work", "A"));
        assert!(!available(&data, "work", "removed"));
        assert!(!available(&data, "auto", "A"));
        assert!(!available(&data, "missing", "A"));
    }

    #[test]
    fn pick_global_target_prefers_group_and_avoids_direct() {
        let data = json!({
            "proxies": {
                "GLOBAL": { "type": "Selector", "now": "DIRECT", "all": ["DIRECT", "REJECT", "NodeA", "Main", "Other"] },
                "Main": { "type": "Selector", "all": ["NodeA", "NodeB"] },
                "Other": { "type": "Selector", "all": ["NodeB"] },
                "NodeA": { "type": "vless" }
            }
        });
        assert_eq!(pick_global_target(&data, Some("Other")).as_deref(), Some("Other"));
        assert_eq!(pick_global_target(&data, None).as_deref(), Some("Main"));

        let nodes_only = json!({
            "proxies": {
                "GLOBAL": { "type": "Selector", "now": "REJECT", "all": ["DIRECT", "REJECT", "NodeA"] },
                "NodeA": { "type": "vless" }
            }
        });
        assert_eq!(pick_global_target(&nodes_only, None).as_deref(), Some("NodeA"));

        let already_set = json!({
            "proxies": {
                "GLOBAL": { "type": "Selector", "now": "Main", "all": ["DIRECT", "Main"] },
                "Main": { "type": "Selector", "all": ["NodeA"] }
            }
        });
        assert_eq!(pick_global_target(&already_set, Some("Main")), None);
    }
}
