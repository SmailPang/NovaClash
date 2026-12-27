//! Password-protected, versioned archives. Only encrypted data leaves the backend.
use crate::{AppState, Subscription, profiles_editor};
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{num::NonZeroU32, time::Duration};
use tauri::State;

const MAGIC: &[u8; 8] = b"NOVA-B01";
const LIMIT: usize = 24 * 1024 * 1024;
const INVALID: &str = "备份格式错误、文件损坏或密码不正确";

#[derive(Serialize, Deserialize)]
struct Archive {
    created: i64,
    items: Vec<(Subscription, String)>,
    appearance: Option<String>,
    layout: Option<String>,
}

fn key(password: &str, salt: &[u8]) -> Result<aead::LessSafeKey, String> {
    if password.chars().count() < 12 || password.len() > 1024 {
        return Err("请使用至少 12 个字符的备份密码".into());
    }
    let mut material = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(600_000).unwrap(),
        salt,
        password.as_bytes(),
        &mut material,
    );
    let key = aead::UnboundKey::new(&aead::AES_256_GCM, &material).map_err(|_| INVALID)?;
    Ok(aead::LessSafeKey::new(key))
}

fn encrypt(password: &str, mut body: Vec<u8>) -> Result<String, String> {
    if body.len() + 52 > LIMIT {
        return Err("备份过大".into());
    }
    let mut salt = [0; 16];
    let mut nonce = [0; 12];
    let rng = SystemRandom::new();
    rng.fill(&mut salt)
        .and_then(|_| rng.fill(&mut nonce))
        .map_err(|_| "系统随机数不可用")?;
    key(password, &salt)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::from(MAGIC),
            &mut body,
        )
        .map_err(|_| INVALID)?;
    Ok(STANDARD.encode([MAGIC.as_slice(), &salt, &nonce, &body].concat()))
}

fn envelope(encoded: &str) -> Result<Vec<u8>, String> {
    if encoded.len() > LIMIT * 4 / 3 {
        return Err("文件超出大小限制".into());
    }
    let raw = STANDARD.decode(encoded).map_err(|_| INVALID)?;
    if raw.len() < 52 || !raw.starts_with(MAGIC) {
        return Err(INVALID.into());
    }
    Ok(raw)
}

fn decrypt(password: &str, encoded: &str) -> Result<Archive, String> {
    let mut raw = envelope(encoded)?;
    let key = key(password, &raw[8..24])?;
    let nonce = aead::Nonce::try_assume_unique_for_key(&raw[24..36]).map_err(|_| INVALID)?;
    let body = key
        .open_in_place(nonce, aead::Aad::from(MAGIC), &mut raw[36..])
        .map_err(|_| INVALID)?;
    serde_json::from_slice(body).map_err(|_| INVALID.into())
}

fn validate(archive: &mut Archive) -> Result<(), String> {
    if archive.items.len() > 100 {
        return Err("配置数量超限".into());
    }
    for value in [&archive.appearance, &archive.layout].into_iter().flatten() {
        if value.len() > 65536 || !serde_json::from_str::<Value>(value).is_ok_and(|v| v.is_object())
        {
            return Err("界面偏好格式错误".into());
        }
    }
    let mut size = 0;
    for (item, body) in &mut archive.items {
        size += body.len();
        if size > 16 * 1024 * 1024 || body.len() > 4 * 1024 * 1024 {
            return Err("配置文件过大".into());
        }
        if !item.url.is_empty() {
            let url = reqwest::Url::parse(&item.url).map_err(|_| INVALID)?;
            if !matches!(url.scheme(), "http" | "https")
                || !url.username().is_empty()
                || url.password().is_some()
            {
                return Err(INVALID.into());
            }
        }
        let p = profiles_editor::checked(
            serde_yaml::from_str(body).map_err(|_| "备份中存在无效 YAML")?,
        )?;
        crate::profile_tools::effective(&p.yaml, &item.overrides)?;
        *body = p.yaml;
        item.proxies = p.proxies;
        item.groups = p.groups;
        item.rules = p.rules;
    }
    Ok(())
}

#[tauri::command]
pub async fn make_backup(
    state: State<'_, AppState>,
    password: String,
    appearance: Option<String>,
    layout: Option<String>,
) -> Result<String, String> {
    let items = {
        let _guard = state.profile_lock.lock().unwrap();
        state.store.backup_items()?
    };
    tauri::async_runtime::spawn_blocking(move || {
        let mut archive = Archive {
            created: crate::now(),
            items,
            appearance,
            layout,
        };
        validate(&mut archive)?;
        encrypt(
            &password,
            serde_json::to_vec(&archive).map_err(|_| INVALID)?,
        )
    })
    .await
    .map_err(|_| "创建备份失败")?
}

#[tauri::command]
pub async fn restore_backup(
    state: State<'_, AppState>,
    password: String,
    data: String,
    apply: bool,
) -> Result<Value, String> {
    let archive = tauri::async_runtime::spawn_blocking(move || -> Result<Archive, String> {
        let mut archive = decrypt(&password, &data)?;
        validate(&mut archive)?;
        Ok(archive)
    })
    .await
    .map_err(|_| INVALID)??;
    if !apply {
        return Ok(
            json!({"created":archive.created,"count":archive.items.len(),"preferences":archive.layout.is_some() || archive.appearance.is_some()}),
        );
    }
    let _guard = state.profile_lock.lock().unwrap();
    let added = state.store.merge_backup(archive.items)?;
    Ok(json!({"added":added,"appearance":archive.appearance,"layout":archive.layout}))
}

fn endpoint(input: &str) -> Result<reqwest::Url, String> {
    let url = reqwest::Url::parse(input).map_err(|_| "请输入完整的 WebDAV 文件地址")?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
        || !url.path().ends_with(".nova")
    {
        return Err("请使用 HTTPS 文件地址，以 .nova 结尾，勿附带账号、密码或参数".into());
    }
    Ok(url)
}

#[tauri::command]
pub async fn dav_transfer(
    address: String,
    user: String,
    password: String,
    data: Option<String>,
) -> Result<Option<String>, String> {
    let url = endpoint(&address)?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(45))
        .build()
        .map_err(|_| "网络组件不可用")?;
    let upload = data.is_some();
    let mut request = if let Some(encoded) = data {
        let raw = envelope(&encoded)?;
        client
            .put(url)
            .header("If-None-Match", "*")
            .header("Content-Type", "application/octet-stream")
            .body(raw)
    } else {
        client.get(url)
    };
    if !user.is_empty() {
        request = request.basic_auth(user, Some(password));
    }
    let mut response = request
        .send()
        .await
        .map_err(|_| "无法连接 WebDAV，请检查地址和证书")?;
    if response.status().as_u16() == 412 {
        return Err("远端文件已存在，请使用新文件名".into());
    }
    if !response.status().is_success() {
        return Err(format!("WebDAV 返回 HTTP {}", response.status().as_u16()));
    }
    if upload {
        return Ok(None);
    }
    let mut raw = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| "下载中断")? {
        if raw.len() + chunk.len() > LIMIT {
            return Err("远端文件过大".into());
        }
        raw.extend_from_slice(&chunk);
    }
    if !raw.starts_with(MAGIC) {
        return Err(INVALID.into());
    }
    Ok(Some(STANDARD.encode(raw)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_synthetic_archive() {
        let a = Archive {
            created: 42,
            items: vec![],
            appearance: None,
            layout: Some("{}".into()),
        };
        let password = "local-example-passphrase";
        let encoded = encrypt(password, serde_json::to_vec(&a).unwrap()).unwrap();
        assert_eq!(decrypt(password, &encoded).unwrap().created, 42);
        assert!(decrypt("different-example-passphrase", &encoded).is_err());
        assert!(envelope("bad").is_err());
    }
    #[test]
    fn dav_requires_explicit_secure_file() {
        assert!(endpoint("https://example.invalid/folder/archive.nova").is_ok());
        for input in [
            "http://example.invalid/a.nova",
            "https://example.invalid/",
            "https://example.invalid/a.nova?q=1",
        ] {
            assert!(endpoint(input).is_err());
        }
    }
}
