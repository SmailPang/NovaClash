//! Persistent plugin store: supports standalone YAML merge plugins and
//! manifest-driven `.zip` extension packages (`plugin.json` + `main.js`).

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_yaml::Mapping;
use uuid::Uuid;

use crate::kernel::data_dir;

const MAX_PLUGIN_BYTES: usize = 32 * 1024 * 1024;
const MAX_SCRIPT_BYTES: usize = 4 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 256 * 1024;

pub const ALLOWED_PERMISSIONS: [&str; 7] = [
    "network.http",
    "dns.txt",
    "crypto",
    "secret.store",
    "profile.manage",
    "config.transform",
    "auth.webview",
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginFormField {
    pub key: String,
    pub label: String,
    #[serde(default)]
    pub placeholder: String,
    #[serde(default = "default_field_kind")]
    pub kind: String,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub default: String,
}

fn default_field_kind() -> String {
    "text".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginEditDialog {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub submit_label: String,
    #[serde(default)]
    pub fields: Vec<PluginFormField>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginProfileSource {
    pub menu_title: String,
    #[serde(default)]
    pub menu_summary: String,
    #[serde(default)]
    pub dialog_title: String,
    #[serde(default)]
    pub submit_label: String,
    #[serde(default)]
    pub fields: Vec<PluginFormField>,
    #[serde(default)]
    pub edit_dialog: Option<PluginEditDialog>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    #[serde(default = "default_version")]
    pub version: String,
    pub api_version: u32,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    pub entry: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub profile_source: Option<PluginProfileSource>,
}

fn default_version() -> String {
    "1.0.0".to_string()
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PluginItem {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub kind: String,
    pub enabled: bool,
    pub size: u64,
    pub updated_at: i64,
    pub description: String,
    #[serde(default)]
    pub manifest_id: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub entry: String,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    #[serde(default)]
    pub hooks: Vec<String>,
    #[serde(default)]
    pub profile_source: Option<PluginProfileSource>,
}

fn root_dir() -> PathBuf {
    data_dir().join("plugins")
}

fn index_path() -> PathBuf {
    root_dir().join("index.json")
}

pub fn pkg_dir(plugin_id: &str) -> PathBuf {
    root_dir().join(format!("pkg_{plugin_id}"))
}

pub fn secrets_path(plugin_id: &str) -> PathBuf {
    root_dir().join(format!("secrets_{plugin_id}.bin"))
}

fn load_index() -> Vec<PluginItem> {
    std::fs::read_to_string(index_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_index(items: &[PluginItem]) -> Result<(), String> {
    let dir = root_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let text = serde_json::to_string_pretty(items).map_err(|e| e.to_string())?;
    let temp = dir.join(format!("{}.tmp", Uuid::new_v4()));
    let result = std::fs::write(&temp, text).and_then(|_| std::fs::rename(&temp, index_path()));
    if result.is_err() && temp.parent() == Some(dir.as_path()) {
        let _ = std::fs::remove_file(&temp);
    }
    result.map_err(|e| e.to_string())
}

fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("plugin").trim();
    let cleaned: String = base
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .take(120)
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "plugin.dat".to_string()
    } else {
        cleaned
    }
}

fn is_safe_relative_path(raw: &str) -> bool {
    if raw.is_empty()
        || raw.starts_with('/')
        || raw.starts_with('\\')
        || raw.contains(':')
        || raw.contains('\\')
        || raw.chars().any(char::is_control)
    {
        return false;
    }
    for part in raw.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return false;
        }
    }
    true
}

fn detect_kind(filename: &str) -> (&'static str, &'static str) {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".yaml") || lower.ends_with(".yml") {
        ("yaml-merge", "YAML 配置合并插件，启用后在内核启动时自动合并")
    } else if lower.ends_with(".zip") {
        ("js-plugin", "扩展插件包")
    } else if lower.ends_with(".js") || lower.ends_with(".mjs") || lower.ends_with(".ts") {
        ("js-script", "脚本插件")
    } else if lower.ends_with(".json") {
        ("rule-pack", "规则数据插件")
    } else {
        ("archive", "扩展插件包")
    }
}

fn file_path(item: &PluginItem) -> PathBuf {
    root_dir().join(format!("{}_{}", item.id, sanitize_filename(&item.filename)))
}

fn validate_manifest(m: &PluginManifest) -> Result<(), String> {
    if m.api_version != 1 {
        return Err(format!("不支持的插件 apiVersion：{}（仅支持 1）", m.api_version));
    }
    let id_ok = !m.id.is_empty()
        && m.id.len() <= 80
        && m.id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !id_ok {
        return Err("插件 id 无效（1–80 个字母、数字、.、_ 或 -）".into());
    }
    let name_len = m.name.trim().chars().count();
    if name_len == 0 || name_len > 80 {
        return Err("插件 name 需为 1–80 个字符".into());
    }
    let entry_lower = m.entry.to_ascii_lowercase();
    if !is_safe_relative_path(&m.entry)
        || !(entry_lower.ends_with(".js") || entry_lower.ends_with(".mjs"))
    {
        return Err("插件 entry 必须为安全的相对 .js/.mjs 路径".into());
    }
    for perm in &m.permissions {
        if !ALLOWED_PERMISSIONS.contains(&perm.as_str()) {
            return Err(format!("插件声明了未知权限：{perm}"));
        }
    }
    if let Some(src) = &m.profile_source {
        if src.menu_title.trim().is_empty() {
            return Err("profileSource.menuTitle 不能为空".into());
        }
        for field in &src.fields {
            if field.key.trim().is_empty() || field.label.trim().is_empty() {
                return Err("profileSource.fields 中的 key 和 label 不能为空".into());
            }
            if !matches!(field.kind.as_str(), "text" | "password" | "url") {
                return Err(format!("不支持的表单字段类型：{}", field.kind));
            }
        }
        if let Some(edit_dialog) = &src.edit_dialog {
            for field in &edit_dialog.fields {
                if field.key.trim().is_empty() || field.label.trim().is_empty() {
                    return Err("profileSource.editDialog.fields 中的 key 和 label 不能为空".into());
                }
                if !matches!(field.kind.as_str(), "text" | "password" | "url") {
                    return Err(format!("不支持的编辑字段类型：{}", field.kind));
                }
            }
        }
    }
    Ok(())
}

pub fn parse_zip_package(bytes: &[u8]) -> Result<(PluginManifest, String, Vec<u8>), String> {
    let cursor = Cursor::new(bytes);
    let mut archive =
        zip::ZipArchive::new(cursor).map_err(|e| format!("无法解析 ZIP 插件包：{e}"))?;

    let mut manifest_entry_name: Option<String> = None;
    let mut prefix = String::new();
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| format!("读取 ZIP 条目失败：{e}"))?;
        let name = entry.name().replace('\\', "/");
        if name == "plugin.json" {
            manifest_entry_name = Some(name);
            prefix.clear();
            break;
        }
        if let Some(dir) = name.strip_suffix("/plugin.json") {
            if !dir.contains('/') && manifest_entry_name.is_none() {
                manifest_entry_name = Some(name.clone());
                prefix = format!("{dir}/");
            }
        }
    }

    let Some(manifest_name) = manifest_entry_name else {
        return Err("插件包中未找到 plugin.json".into());
    };

    let manifest_bytes = {
        let f = archive
            .by_name(&manifest_name)
            .map_err(|_| "无法读取 plugin.json".to_string())?;
        if f.size() > MAX_MANIFEST_BYTES as u64 {
            return Err("plugin.json 文件过大".into());
        }
        let mut buf = Vec::new();
        f.take(MAX_MANIFEST_BYTES as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取 plugin.json 失败：{e}"))?;
        if buf.len() > MAX_MANIFEST_BYTES {
            return Err("plugin.json 文件过大".into());
        }
        buf
    };
    let manifest_text = std::str::from_utf8(&manifest_bytes)
        .map_err(|_| "plugin.json 必须是 UTF-8 编码".to_string())?;
    let manifest: PluginManifest = serde_json::from_str(manifest_text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("plugin.json 格式无效：{e}"))?;
    validate_manifest(&manifest)?;

    let script_entry_name = format!("{prefix}{}", manifest.entry);
    let script_bytes = {
        let f = archive
            .by_name(&script_entry_name)
            .map_err(|_| format!("插件包中未找到入口脚本：{}", manifest.entry))?;
        if f.size() > MAX_SCRIPT_BYTES as u64 {
            return Err("插件入口脚本不能超过 4 MiB".into());
        }
        let mut buf = Vec::new();
        f.take(MAX_SCRIPT_BYTES as u64 + 1)
            .read_to_end(&mut buf)
            .map_err(|e| format!("读取入口脚本失败：{e}"))?;
        if buf.len() > MAX_SCRIPT_BYTES {
            return Err("插件入口脚本不能超过 4 MiB".into());
        }
        buf
    };
    let script_text = std::str::from_utf8(&script_bytes)
        .map_err(|_| "入口脚本必须是 UTF-8 文本".to_string())?
        .to_string();

    Ok((manifest, script_text, manifest_bytes))
}

pub fn find_plugin(id_or_manifest: &str) -> Option<PluginItem> {
    load_index()
        .into_iter()
        .find(|p| p.id == id_or_manifest || (!p.manifest_id.is_empty() && p.manifest_id == id_or_manifest))
}

pub fn read_plugin_script(item: &PluginItem) -> Result<String, String> {
    if item.kind != "js-plugin" || !is_safe_relative_path(&item.entry) {
        return Err("不是有效的 JS 扩展插件包".into());
    }
    let path = pkg_dir(&item.id).join(&item.entry);
    let text = std::fs::read_to_string(&path).map_err(|_| "无法读取插件入口脚本".to_string())?;
    Ok(text.trim_start_matches('\u{feff}').to_string())
}

pub fn enabled_js_plugins_with_hook(hook: &str) -> Vec<PluginItem> {
    load_index()
        .into_iter()
        .filter(|p| p.enabled && p.kind == "js-plugin" && p.hooks.iter().any(|h| h == hook))
        .collect()
}

pub fn enabled_yaml_patches() -> Vec<Mapping> {
    let mut patches = Vec::new();
    for item in load_index() {
        if !item.enabled || item.kind != "yaml-merge" {
            continue;
        }
        let Ok(body) = std::fs::read_to_string(file_path(&item)) else {
            continue;
        };
        if let Ok(map) = serde_yaml::from_str::<Mapping>(body.trim_start_matches('\u{feff}')) {
            patches.push(map);
        }
    }
    patches
}

fn write_extracted_file(base: &Path, rel: &str, bytes: &[u8]) -> Result<(), String> {
    let dest = base.join(rel);
    if !dest.starts_with(base) {
        return Err("插件包路径越界".into());
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(dest, bytes).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn list_plugins() -> Vec<PluginItem> {
    load_index()
}

#[tauri::command]
pub fn import_plugin(name: String, content_base64: String) -> Result<PluginItem, String> {
    let filename = sanitize_filename(&name);
    let cleaned_b64: String = content_base64
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if cleaned_b64.len() > MAX_PLUGIN_BYTES * 4 / 3 + 4 {
        return Err("插件文件不能超过 32 MB".into());
    }
    let bytes = STANDARD
        .decode(cleaned_b64)
        .map_err(|_| "插件文件编码无效".to_string())?;
    if bytes.len() > MAX_PLUGIN_BYTES {
        return Err("插件文件不能超过 32 MB".into());
    }

    let (kind, desc) = detect_kind(&filename);
    if kind == "js-plugin" {
        let (manifest, script_text, manifest_bytes) = parse_zip_package(&bytes)?;
        let mut items = load_index();
        let existing_idx = items
            .iter()
            .position(|p| !p.manifest_id.is_empty() && p.manifest_id == manifest.id);
        let id = existing_idx
            .map(|i| items[i].id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string());
        let enabled = existing_idx.map(|i| items[i].enabled).unwrap_or(true);

        let dir = pkg_dir(&id);
        if dir.parent() == Some(root_dir().as_path()) && dir.exists() {
            let _ = std::fs::remove_dir_all(&dir);
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        write_extracted_file(&dir, "plugin.json", &manifest_bytes)?;
        write_extracted_file(&dir, &manifest.entry, script_text.as_bytes())?;

        let item = PluginItem {
            id,
            name: manifest.name.trim().to_string(),
            filename,
            kind: "js-plugin".to_string(),
            enabled,
            size: bytes.len() as u64,
            updated_at: crate::now(),
            description: if manifest.description.trim().is_empty() {
                desc.to_string()
            } else {
                manifest.description.trim().to_string()
            },
            manifest_id: manifest.id,
            version: manifest.version,
            author: manifest.author,
            entry: manifest.entry,
            permissions: manifest.permissions,
            allowed_hosts: manifest.allowed_hosts,
            hooks: manifest.hooks,
            profile_source: manifest.profile_source,
        };
        if let Some(i) = existing_idx {
            items[i] = item.clone();
        } else {
            items.push(item.clone());
        }
        save_index(&items)?;
        return Ok(item);
    }

    if kind == "yaml-merge" {
        let text =
            std::str::from_utf8(&bytes).map_err(|_| "YAML 插件必须是 UTF-8 文本".to_string())?;
        serde_yaml::from_str::<Mapping>(text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("YAML 插件格式无效：{e}"))?;
    }

    let display_name = filename
        .rsplit_once('.')
        .map(|(stem, _)| stem.to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| filename.clone());

    let item = PluginItem {
        id: Uuid::new_v4().to_string(),
        name: display_name,
        filename,
        kind: kind.to_string(),
        enabled: true,
        size: bytes.len() as u64,
        updated_at: crate::now(),
        description: desc.to_string(),
        manifest_id: String::new(),
        version: String::new(),
        author: String::new(),
        entry: String::new(),
        permissions: Vec::new(),
        allowed_hosts: Vec::new(),
        hooks: Vec::new(),
        profile_source: None,
    };

    let dir = root_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    std::fs::write(file_path(&item), &bytes).map_err(|e| e.to_string())?;

    let mut items = load_index();
    items.push(item.clone());
    save_index(&items)?;
    Ok(item)
}

#[tauri::command]
pub fn toggle_plugin(id: String, enabled: bool) -> Result<PluginItem, String> {
    let mut items = load_index();
    let Some(item) = items.iter_mut().find(|p| p.id == id) else {
        return Err("插件不存在".into());
    };
    item.enabled = enabled;
    let updated = item.clone();
    save_index(&items)?;
    Ok(updated)
}

#[tauri::command]
pub fn remove_plugin(id: String) -> Result<(), String> {
    let mut items = load_index();
    let Some(pos) = items.iter().position(|p| p.id == id) else {
        return Err("插件不存在".into());
    };
    let removed = items.remove(pos);
    let path = file_path(&removed);
    if path.parent() == Some(root_dir().as_path()) {
        let _ = std::fs::remove_file(path);
    }
    let dir = pkg_dir(&removed.id);
    if dir.parent() == Some(root_dir().as_path()) && dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
    let sec = secrets_path(&removed.id);
    if sec.parent() == Some(root_dir().as_path()) && sec.exists() {
        let _ = std::fs::remove_file(sec);
    }
    save_index(&items)
}
