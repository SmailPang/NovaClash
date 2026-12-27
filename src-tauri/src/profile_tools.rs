use crate::{
    AppState,
    profiles_editor::{checked, document, revision, stored},
};
use serde::Deserialize;
use serde_json::json;
use serde_yaml::{Mapping, Value};
use tauri::State;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase", deny_unknown_fields)]
pub enum Change {
    EditProvider {
        kind: String,
        original: String,
        name: String,
        url: Option<String>,
        interval: Option<u32>,
    },
    RemoveProvider {
        kind: String,
        original: String,
    },
    Group {
        name: String,
        members: Vec<String>,
        providers: Vec<String>,
    },
    Rule {
        kind: String,
        value: String,
        target: String,
        position: usize,
    },
    Provider {
        kind: String,
        name: String,
        url: String,
        interval: u32,
        behavior: String,
    },
}

fn safe(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 256
        && !name.contains([',', '@', '?', '/', '\\', '#'])
        && !name.chars().any(char::is_control)
        && !name.to_lowercase().contains("token=")
}

fn choices(map: &Mapping, key: &str) -> Vec<String> {
    let Some(field) = map.get(key) else {
        return vec![];
    };
    let names: Vec<&str> = match field {
        Value::Sequence(seq) => seq.iter().filter_map(|v| v.get("name")?.as_str()).collect(),
        Value::Mapping(entries) => entries.keys().filter_map(Value::as_str).collect(),
        _ => vec![],
    };
    names
        .into_iter()
        .filter(|n| safe(n))
        .map(str::to_owned)
        .collect()
}

fn targets(map: &Mapping) -> Vec<String> {
    let mut result = vec!["DIRECT".into(), "REJECT".into()];
    result.extend(choices(map, "proxy-groups"));
    result.extend(choices(map, "proxies"));
    result
}

fn sequence<'a>(map: &'a mut Mapping, key: &str) -> Result<&'a mut Vec<Value>, String> {
    map.entry(Value::String(key.into()))
        .or_insert(Value::Sequence(vec![]))
        .as_sequence_mut()
        .ok_or_else(|| format!("{key} 不是列表"))
}

fn provider_entries(map: &Mapping) -> Vec<serde_json::Value> {
    let mut entries = Vec::new();
    for kind in ["proxy-providers", "rule-providers"] {
        for name in choices(map, kind) {
            let entry = &map[kind][&name];
            let http = entry["type"].as_str() == Some("http");
            entries.push(json!({"name":name,"kind":kind,"remote":http,
                "replaceable":http && replaceable(entry), "interval":entry["interval"].as_u64()}));
        }
    }
    entries
}

fn replaceable(entry: &Value) -> bool {
    entry.as_mapping().is_some_and(|fields| {
        fields.keys().all(|key| {
            matches!(
                key.as_str(),
                Some("type" | "url" | "interval" | "behavior" | "format" | "size-limit")
            )
        })
    })
}

fn secure_url(url: &str) -> bool {
    reqwest::Url::parse(url)
        .is_ok_and(|u| u.scheme() == "https" && u.username().is_empty() && u.password().is_none())
}

// Only rewrite exact references. Block deletion and unsupported indirect uses.
fn references(value: &mut Value, old: &str, new: Option<&str>) -> Result<(), String> {
    let blocked = "提供方仍被引用，请先调整对应的策略组或规则";
    match value {
        Value::Mapping(map) => {
            for (key, child) in map.iter_mut() {
                if let Some(k) = key.as_str() {
                    if k.to_ascii_lowercase().starts_with("rule-set:")
                        && k[9..].split(',').any(|n| n.trim() == old)
                    {
                        return Err("DNS 策略引用了此提供方，请先调整 DNS 配置".into());
                    }
                }
                references(child, old, new)?;
            }
        }
        Value::Sequence(list) => {
            for child in list {
                references(child, old, new)?;
            }
        }
        Value::String(line) if line.to_ascii_uppercase().contains("RULE-SET") => {
            let mut fields = line.split(',');
            if fields
                .next()
                .is_some_and(|s| s.trim().eq_ignore_ascii_case("RULE-SET"))
            {
                if fields.next().is_some_and(|s| s.trim() == old) {
                    let rest = fields.collect::<Vec<_>>().join(",");
                    *line = format!("RULE-SET,{},{rest}", new.ok_or(blocked)?);
                }
            } else if line.contains(old) {
                return Err("复合规则可能引用此提供方，请先修改复合规则".into());
            }
        }
        _ => {}
    }
    Ok(())
}

fn update_references(
    map: &mut Mapping,
    kind: &str,
    old: &str,
    new: Option<&str>,
) -> Result<(), String> {
    if kind == "proxy-providers" {
        if let Some(groups) = map.get_mut("proxy-groups").and_then(Value::as_sequence_mut) {
            for group in groups {
                if let Some(list) = group.get_mut("use") {
                    for entry in list.as_sequence_mut().ok_or("无法识别提供方引用格式")?
                    {
                        if entry.as_str() == Some(old) {
                            *entry = Value::String(new.ok_or("提供方仍被策略组引用")?.to_owned());
                        }
                    }
                }
            }
        }
    } else {
        for key in ["rules", "sub-rules", "dns"] {
            if let Some(field) = map.get_mut(key) {
                references(field, old, new)?;
            }
        }
    }
    Ok(())
}

fn update_provider(
    map: &mut Mapping,
    kind: &str,
    original: &str,
    edit: Option<(String, Option<String>, Option<u32>)>,
) -> Result<(), String> {
    if !matches!(kind, "proxy-providers" | "rule-providers") || !safe(original) {
        return Err("无效的提供方".into());
    }
    let mut next = map.clone();
    let entries = next
        .get_mut(kind)
        .and_then(Value::as_mapping_mut)
        .ok_or("提供方不存在")?;
    let mut entry = entries.remove(original).ok_or("提供方不存在")?;
    if let Some((name, url, interval)) = edit {
        if !safe(&name)
            || name.trim() != name
            || matches!(name.as_str(), "." | "..")
            || entries.contains_key(&name)
        {
            return Err("提供方名称无效或重复".into());
        }
        if (url.is_some() || interval.is_some()) && entry["type"].as_str() != Some("http") {
            return Err("非远程提供方仅可改名".into());
        }
        if let Some(url) = url {
            if !replaceable(&entry) || !secure_url(&url) {
                return Err("地址不合法或存在自定义字段，请重新添加提供方".into());
            }
            entry["url"] = Value::String(url);
        }
        if let Some(seconds) = interval {
            if !(300..=604800).contains(&seconds) {
                return Err("更新周期超出范围".into());
            }
            entry["interval"] = Value::Number(seconds.into());
        }
        entries.insert(Value::String(name.clone()), entry);
        if original != name {
            update_references(&mut next, kind, original, Some(&name))?;
        }
    } else {
        if entries.is_empty() {
            next.remove(kind);
        }
        update_references(&mut next, kind, original, None)?;
    }
    *map = next;
    Ok(())
}

fn apply(map: &mut Mapping, change: Change) -> Result<(), String> {
    match change {
        Change::EditProvider {
            kind,
            original,
            name,
            url,
            interval,
        } => update_provider(map, &kind, &original, Some((name, url, interval)))?,
        Change::RemoveProvider { kind, original } => update_provider(map, &kind, &original, None)?,
        Change::Group {
            name,
            members,
            providers,
        } => {
            let available = targets(map);
            let sources = choices(map, "proxy-providers");
            if !safe(&name) || name == "GLOBAL" || available.contains(&name) {
                return Err("组名无效或已存在".into());
            }
            if members.is_empty() && providers.is_empty() {
                return Err("请至少选择一个成员或提供方".into());
            }
            if members.iter().any(|n| !available.contains(n))
                || providers.iter().any(|n| !sources.contains(n))
            {
                return Err("组成员或提供方已失效".into());
            }
            let mut group = json!({"name":name,"type":"select"});
            if !members.is_empty() {
                group["proxies"] = json!(members);
            }
            if !providers.is_empty() {
                group["use"] = json!(providers);
            }
            sequence(map, "proxy-groups")?
                .push(serde_yaml::to_value(group).map_err(|_| "策略组格式错误")?);
        }
        Change::Rule {
            kind,
            value,
            target,
            position,
        } => {
            if !targets(map).contains(&target) {
                return Err("规则目标不存在".into());
            }
            let valid = match kind.as_str() {
                "DOMAIN" | "DOMAIN-SUFFIX" => {
                    safe(&value)
                        && value.split('.').all(|p| {
                            !p.is_empty()
                                && p.len() <= 63
                                && p.chars()
                                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
                        })
                }
                "DOMAIN-KEYWORD" | "PROCESS-NAME" => safe(&value),
                "DST-PORT" => value.parse::<u16>().is_ok_and(|p| p > 0),
                "RULE-SET" => choices(map, "rule-providers").contains(&value),
                _ => false,
            };
            if !valid {
                return Err("规则类型或匹配值无效".into());
            }
            let rules = sequence(map, "rules")?;
            if position > rules.len() {
                return Err("插入位置超出规则范围".into());
            }
            let entry = Value::String(format!("{kind},{value},{target}"));
            if rules.contains(&entry) {
                return Err("相同规则已存在".into());
            }
            rules.insert(position, entry);
        }
        Change::Provider {
            kind,
            name,
            url,
            interval,
            behavior,
        } => {
            if !matches!(kind.as_str(), "proxy-providers" | "rule-providers")
                || !safe(&name)
                || matches!(name.as_str(), "." | "..")
            {
                return Err("提供方名称或类型无效".into());
            }
            if !secure_url(&url) || !(300..=604800).contains(&interval) {
                return Err("请使用 HTTPS 地址和有效的更新周期".into());
            }
            let entries = map
                .entry(Value::String(kind.clone()))
                .or_insert(Value::Mapping(Mapping::new()))
                .as_mapping_mut()
                .ok_or("提供方不是映射")?;
            if entries.contains_key(&name) {
                return Err("提供方名称已存在".into());
            }
            let mut spec = json!({"type":"http","url":url,"interval":interval});
            if kind == "rule-providers" {
                if !matches!(behavior.as_str(), "domain" | "ipcidr" | "classical") {
                    return Err("规则行为无效".into());
                }
                spec["behavior"] = json!(behavior);
            }
            entries.insert(
                Value::String(name),
                serde_yaml::to_value(spec).map_err(|_| "提供方格式无效")?,
            );
        }
    }
    Ok(())
}

/// Materialize local rules only for launch/validation; never mutate the downloaded YAML.
pub fn effective(body: &str, overrides: &[String]) -> Result<String, String> {
    if overrides.is_empty() {
        return Ok(body.to_owned());
    }
    if overrides.len() > 256 {
        return Err("每个配置最多 256 条覆写规则".into());
    }
    let mut map = document(body)?;
    let mut seen = std::collections::HashSet::new();
    let original = map
        .remove("rules")
        .unwrap_or_else(|| Value::Sequence(vec![]));
    let existing = original.as_sequence().ok_or("配置未使用标准规则列表")?;
    for (i, line) in overrides.iter().enumerate() {
        let parts: Vec<_> = line.split(',').map(str::trim).collect();
        if parts.len() != 3 || line.len() > 768 || line.chars().any(char::is_control) {
            return Err(format!("覆写第 {} 行需要类型、匹配值、策略三项", i + 1));
        }
        let normalized = parts.join(",");
        if !seen.insert(normalized) {
            return Err(format!("覆写第 {} 行重复", i + 1));
        }
        apply(
            &mut map,
            Change::Rule {
                kind: parts[0].into(),
                value: parts[1].into(),
                target: parts[2].into(),
                position: i,
            },
        )
        .map_err(|err| format!("覆写第 {} 行：{err}", i + 1))?;
    }
    let rules = sequence(&mut map, "rules")?;
    rules.extend(
        existing
            .iter()
            .filter(|rule| !rule.as_str().is_some_and(|s|seen.contains(s)))
            .cloned(),
    );
    serde_yaml::to_string(&map).map_err(|_| "无法生成覆写配置".into())
}

#[tauri::command]
pub fn save_overrides(
    state: State<'_, AppState>,
    id: String,
    expected: String,
    rules: Vec<String>,
) -> Result<(), String> {
    let _guard = state.profile_lock.lock().unwrap();
    let (item, body) = stored(&state, &id)?;
    if expected != revision(&item, &body) {
        return Err("配置已更新，请重新打开编辑器".into());
    }
    effective(&body, &rules)?;
    state.store.set_overrides(&id, rules)
}

#[tauri::command]
pub fn profile_choices(
    state: State<'_, AppState>,
    id: String,
) -> Result<serde_json::Value, String> {
    let _guard = state.profile_lock.lock().unwrap();
    let (item, body) = stored(&state, &id)?;
    let map = document(&body)?;
    Ok(
        json!({"revision":revision(&item,&body),"overrides":item.overrides,"targets":targets(&map),"providers":choices(&map,"proxy-providers"),"sets":choices(&map,"rule-providers"),"entries":provider_entries(&map),"count":map.get("rules").and_then(Value::as_sequence).map_or(0,Vec::len)}),
    )
}

#[tauri::command]
pub fn apply_profile_tool(
    state: State<'_, AppState>,
    id: String,
    expected: String,
    change: Change,
) -> Result<(), String> {
    let _guard = state.profile_lock.lock().unwrap();
    let (mut item, body) = stored(&state, &id)?;
    if expected != revision(&item, &body) {
        return Err("配置已更新，请重新打开编辑器".into());
    }
    let mut map = document(&body)?;
    apply(&mut map, change)?;
    let profile = checked(map)?;
    effective(&profile.yaml, &item.overrides)?;
    item.refresh_hours = 0;
    item.updated_at = crate::now();
    item.proxies = profile.proxies;
    item.groups = profile.groups;
    item.rules = profile.rules;
    state
        .store
        .put(item, &profile.yaml)
        .map_err(|_| "保存失败".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn overrides_survive_refresh_without_modifying_the_original() {
        let lines = vec![
            "DOMAIN,example.invalid,Office".into(),
            "DST-PORT,8443,DIRECT".into(),
        ];
        for target in ["DIRECT", "REJECT"] {
            let base = format!(
                "proxy-groups: [{{name: Office, type: select, proxies: [DIRECT]}}]\nrules: ['DST-PORT,8443,DIRECT','MATCH,{target}']"
            );
            let output = document(&effective(&base, &lines).unwrap()).unwrap();
            assert_eq!(output["rules"][0], lines[0]);
            assert_eq!(output["rules"][1], lines[1]);
            assert_eq!(output["rules"][2], format!("MATCH,{target}"));
            assert_eq!(effective(&base, &[]).unwrap(), base);
        }
        assert!(
            effective("rules: []", &lines)
                .unwrap_err()
                .contains("目标不存在")
        );
        assert!(effective("rules: []", &[lines[1].clone(), lines[1].clone()]).is_err());
    }
    #[test]
    fn change_provider_protects_references_and_private_fields() {
        let mut map = document("proxy-providers:\n  A: {type: http, url: 'https://example.invalid/old', header: {X: [private]}}\nproxy-groups:\n- {name: Work, type: select, use: [A]}\nrule-providers:\n  A: {type: http, behavior: domain, url: 'https://example.invalid/rules'}\nrules: ['RULE-SET,A,Work,no-resolve','DOMAIN,A,Work']").unwrap();
        let initial = map.clone();
        let metadata = serde_json::to_string(&provider_entries(&map)).unwrap();
        assert!(!metadata.contains("example.invalid") && !metadata.contains("private"));
        for kind in ["proxy-providers", "rule-providers"] {
            assert!(update_provider(&mut map, kind, "A", None).is_err());
        }
        assert!(
            update_provider(
                &mut map,
                "proxy-providers",
                "A",
                Some(("B".into(), Some("https://another.invalid".into()), None))
            )
            .is_err()
        );
        assert_eq!(map, initial);
        update_provider(
            &mut map,
            "proxy-providers",
            "A",
            Some(("B".into(), None, Some(3600))),
        )
        .unwrap();
        assert_eq!(map["proxy-groups"][0]["use"][0], "B");
        assert_eq!(map["proxy-providers"]["B"]["header"]["X"][0], "private");
        update_provider(
            &mut map,
            "rule-providers",
            "A",
            Some(("C".into(), None, None)),
        )
        .unwrap();
        assert_eq!(map["rules"][0], "RULE-SET,C,Work,no-resolve");
        assert_eq!(map["rules"][1], "DOMAIN,A,Work");
        map.remove("rules");
        update_provider(&mut map, "rule-providers", "C", None).unwrap();
        assert!(!map.contains_key("rule-providers"));
    }

    #[test]
    fn additions_validate_references_and_preserve_order() {
        let mut doc = document("rules: [\"MATCH,DIRECT\"]").unwrap();
        let group = |target: &str| Change::Group {
            name: "work".into(),
            members: vec![target.into()],
            providers: vec![],
        };
        assert!(apply(&mut doc, group("missing")).is_err());
        apply(&mut doc, group("DIRECT")).unwrap();
        assert!(apply(&mut doc, group("DIRECT")).is_err());
        let rule = |value: &str| Change::Rule {
            kind: "DOMAIN".into(),
            value: value.into(),
            target: "work".into(),
            position: 0,
        };
        assert!(apply(&mut doc, rule("bad,REJECT")).is_err());
        apply(&mut doc, rule("example.invalid")).unwrap();
        assert_eq!(doc["rules"][1], "MATCH,DIRECT");
        assert_eq!(checked(doc).unwrap().rules, 2);
    }
    #[test]
    fn provider_choices_expose_names_only() {
        let mut doc = Mapping::new();
        let provider = |url: &str| Change::Provider {
            kind: "rule-providers".into(),
            name: "docs".into(),
            url: url.into(),
            interval: 3600,
            behavior: "domain".into(),
        };
        assert!(apply(&mut doc, provider("file:///test")).is_err());
        apply(&mut doc, provider("https://example.invalid/list")).unwrap();
        assert_eq!(choices(&doc, "rule-providers"), ["docs"]);
        assert!(apply(&mut doc, provider("https://example.invalid/other")).is_err());
    }
}
