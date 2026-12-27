//! Offline profile operations. Never pass raw stored profiles to the editor.
use crate::{
    AppState,
    subscription::{self, Profile, Subscription},
};
use serde_json::{Value as Json, json};
use serde_yaml::{Mapping, Value};
use sha2::{Digest, Sha256};
use tauri::State;
use uuid::Uuid;

const MAX_BYTES: usize = 4 * 1024 * 1024;
const EDITABLE: [&str; 2] = ["proxy-groups", "rules"];

pub(crate) fn document(body: &str) -> Result<Mapping, String> {
    if body.len() > MAX_BYTES {
        return Err("配置文件不能超过 4 MiB".into());
    }
    serde_yaml::from_str::<Mapping>(body.trim_start_matches('\u{feff}')).map_err(|err| {
        err.location()
            .map(|p| format!("YAML 格式错误：第 {} 行，第 {} 列", p.line(), p.column()))
            .unwrap_or_else(|| "配置必须是单个 YAML 映射".into())
    })
}

fn encode(map: &Mapping) -> Result<String, String> {
    serde_yaml::to_string(map).map_err(|_| "无法序列化配置".to_owned())
}

pub(crate) fn checked(mut map: Mapping) -> Result<Profile, String> {
    if map.keys().any(|key| key.as_str().is_none()) {
        return Err("配置键名应为文本".into());
    }
    for key in ["script", "scripts", "mitm"] {
        if map.contains_key(key) {
            return Err(format!("不支持此配置项：{key}"));
        }
    }
    for key in [
        "mode",
        "log-level",
        "allow-lan",
        "bind-address",
        "ipv6",
        "external-ui",
        "external-ui-url",
        "listeners",
    ] {
        map.remove(key);
    }
    for key in ["proxy-providers", "rule-providers"] {
        if let Some(value) = map.get(key) {
            let providers = value
                .as_mapping()
                .ok_or_else(|| format!("{key} 应为映射"))?;
            if providers
                .iter()
                .any(|(name, provider)| name.as_str().is_none() || !provider.is_mapping())
            {
                return Err(format!("{key} 中的提供商格式无效"));
            }
        }
    }
    for key in ["proxies", "proxy-groups", "rules"] {
        let Some(value) = map.get(key) else {
            continue;
        };
        let list = value
            .as_sequence()
            .ok_or_else(|| format!("{key} 应为列表"))?;
        for (i, entry) in list.iter().enumerate() {
            let valid = if key == "rules" {
                entry
                    .as_str()
                    .is_some_and(|s| s.contains(',') && !s.trim_end().ends_with(','))
            } else {
                ["name", "type"].iter().all(|k| {
                    entry
                        .get(*k)
                        .and_then(Value::as_str)
                        .is_some_and(|s| !s.trim().is_empty())
                })
            };
            if !valid {
                return Err(format!("{key} 第 {} 项格式无效", i + 1));
            }
        }
    }
    let yaml = encode(&map)?;
    if yaml.len() > MAX_BYTES {
        return Err("展开后的配置超过 4 MiB".into());
    }
    subscription::parse(&yaml).map_err(|_| "请提供有效的节点、提供商或策略组".to_owned())
}

pub(crate) fn stored(state: &AppState, id: &str) -> Result<(Subscription, String), String> {
    if Uuid::parse_str(id).is_err() {
        return Err("配置编号无效".into());
    }
    let item = state
        .store
        .list()
        .0
        .into_iter()
        .find(|p| p.id == id)
        .ok_or("配置不存在")?;
    let body = state.store.body(id).ok_or("无法读取本地配置")?;
    Ok((item, body))
}

pub(crate) fn revision(item: &Subscription, body: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(item.updated_at.to_le_bytes());
    hash.update(item.name.as_bytes());
    hash.update(item.refresh_hours.to_le_bytes());
    for line in &item.overrides { hash.update(line.as_bytes()); hash.update([0]); }
    hash.update(body.as_bytes());
    format!("{:x}", hash.finalize())
}

// Only expose simple group/rule data; lock entire sections containing private options.
fn public_field(value: &Value) -> bool {
    match value {
        Value::String(s) => !s.contains("://") && !s.contains('@') && !s.contains("token="),
        Value::Bool(_) | Value::Number(_) | Value::Null => true,
        Value::Sequence(items) => items.iter().all(public_field),
        Value::Mapping(map) => map.iter().all(|(key, child)| {
            matches!(
                key.as_str(),
                Some(
                    "name"
                        | "type"
                        | "proxies"
                        | "use"
                        | "interval"
                        | "tolerance"
                        | "lazy"
                        | "disable-udp"
                        | "include-all"
                        | "hidden"
                        | "strategy"
                        | "timeout"
                )
            ) && public_field(child)
        }),
        Value::Tagged(_) => false,
    }
}

fn projection(map: &Mapping) -> Mapping {
    map.iter()
        .filter(|(key, value)| {
            key.as_str().is_some_and(|k| EDITABLE.contains(&k)) && public_field(value)
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

fn merge(mut original: Mapping, patch: Mapping) -> Result<Mapping, String> {
    let visible = projection(&original);
    if patch.keys().any(|k| {
        !k.as_str().is_some_and(|s| EDITABLE.contains(&s))
            || (original.contains_key(k) && !visible.contains_key(k))
    }) {
        return Err("仅可修改未锁定的 proxy-groups 和 rules".into());
    }
    if !patch.values().all(public_field) {
        return Err("编辑内容含受保护字段，请改用本地文件导入".into());
    }
    for key in visible.keys() {
        original.remove(key);
    }
    for (key, value) in patch {
        original.insert(key, value);
    }
    Ok(original)
}

#[tauri::command]
pub(crate) fn profile_edit_source(state: State<'_, AppState>, id: String) -> Result<Json, String> {
    let (item, body) = stored(&state, &id)?;
    let map = document(&body)?;
    let view = projection(&map);
    let locked: Vec<_> = EDITABLE
        .into_iter()
        .filter(|key| map.contains_key(*key) && !view.contains_key(*key))
        .collect();
    Ok(json!({"yaml":encode(&view)?, "revision":revision(&item,&body), "locked":locked}))
}

fn prepare(
    state: &AppState,
    id: Option<&str>,
    yaml: &str,
    expected: Option<&str>,
) -> Result<(Option<Subscription>, Profile), String> {
    let input = document(yaml)?;
    if let Some(id) = id {
        let (item, body) = stored(state, id)?;
        if expected != Some(revision(&item, &body).as_str()) {
            return Err("配置已变更，请关闭后重新编辑".into());
        }
        Ok((Some(item), checked(merge(document(&body)?, input)?)?))
    } else {
        Ok((None, checked(input)?))
    }
}

#[tauri::command]
pub(crate) fn validate_profile_yaml(
    state: State<'_, AppState>,
    id: Option<String>,
    yaml: String,
    revision: Option<String>,
) -> Result<Json, String> {
    let (_, p) = prepare(&state, id.as_deref(), &yaml, revision.as_deref())?;
    Ok(json!({"proxies":p.proxies,"groups":p.groups,"rules":p.rules}))
}

#[tauri::command]
pub(crate) fn save_profile_yaml(
    state: State<'_, AppState>,
    id: Option<String>,
    name: String,
    yaml: String,
    revision: Option<String>,
) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > 80
        || name.contains("://")
        || name.chars().any(char::is_control)
    {
        return Err("请填写 1–80 字的配置名称，勿使用链接".into());
    }
    let _guard = state.profile_lock.lock().unwrap();
    let (existing, p) = prepare(&state, id.as_deref(), &yaml, revision.as_deref())?;
    let mut item = existing.unwrap_or_else(|| Subscription {
        overrides: vec![],
        refresh_hours: 0,
        id: Uuid::new_v4().to_string(),
        name: String::new(),
        url: String::new(),
        updated_at: 0,
        upload: 0,
        download: 0,
        total: 0,
        expire: 0,
        proxies: 0,
        groups: 0,
        rules: 0,
        plugin_id: None,
        plugin_account: None,
    });
    item.name = name.to_owned();
    crate::profile_tools::effective(&p.yaml, &item.overrides)?;
    // Local edits must not be silently overwritten by an existing schedule.
    item.refresh_hours = 0;
    item.updated_at = crate::now();
    item.proxies = p.proxies;
    item.groups = p.groups;
    item.rules = p.rules;
    let item_id = item.id.clone();
    state
        .store
        .put(item, &p.yaml)
        .map_err(|_| "无法保存配置".to_owned())?;
    if id.is_none() {
        state
            .store
            .set_active(Some(&item_id))
            .map_err(|_| "配置已导入，请手动选用".to_owned())?;
    }
    Ok(())
}

#[tauri::command]
pub(crate) fn export_profile_yaml(
    state: State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    let (_, body) = stored(&state, &id)?;
    Ok(subscription::parse(&body)
        .map_err(|_| "配置无效，无法导出".to_owned())?
        .yaml)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preserves_private_sections_without_showing_them() {
        let original = document("proxies: [{name: A, type: ss, password: sample}]\nproxy-groups: [{name: G, type: url-test, url: 'https://example.test'}]\nrules: [MATCH,DIRECT]\n").unwrap();
        let view = encode(&projection(&original)).unwrap();
        assert!(!view.contains("sample") && !view.contains("example.test"));
        assert!(merge(original.clone(), document("proxy-groups: []").unwrap()).is_err());
        let changed = merge(original, document("rules: ['MATCH,G']").unwrap()).unwrap();
        let p = checked(changed).unwrap();
        assert!(p.yaml.contains("sample") && p.yaml.contains("example.test"));
        assert_eq!(p.rules, 1);
    }
    #[test]
    fn validates_and_strips_engine_settings() {
        assert!(checked(document("proxies: [invalid]").unwrap()).is_err());
        let p = checked(
            document(
                "proxies: [{name: A, type: ss}]\nmode: rule\nsecret: sample\nmixed-port: 1111",
            )
            .unwrap(),
        )
        .unwrap();
        assert!(
            !p.yaml.contains("mode:")
                && !p.yaml.contains("sample")
                && !p.yaml.contains("mixed-port")
        );
    }
}
