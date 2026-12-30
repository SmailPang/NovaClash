//! Sandboxed JS plugin runtime powered by Boa Engine, exposing the `nova.*`
//! Host SDK v1 (HTTP, DNS TXT, native crypto, YAML, DPAPI secret store).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::io::Read;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use boa_engine::builtins::promise::PromiseState;
use boa_engine::object::ObjectInitializer;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsError, JsResult, JsValue, NativeFunction, Source, js_string};
use flate2::read::DeflateDecoder;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::hkdf::{HKDF_SHA256, KeyType, Salt};
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{
    ECDSA_P256_SHA256_FIXED_SIGNING, ED25519, EcdsaKeyPair, KeyPair, UnparsedPublicKey,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tauri::{Manager, State};
use uuid::Uuid;

use crate::plugins::{self, PluginItem};
use crate::subscription::{self, Subscription};
use crate::{AppState, now, profile_tools};

const MAX_HTTP_BODY_BYTES: usize = 12 * 1024 * 1024;
const DEFAULT_INFLATE_MAX_BYTES: usize = 65536;
const HARD_INFLATE_MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
struct HostContext {
    plugin_id: String,
    manifest_id: String,
    permissions: Vec<String>,
    allowed_hosts: Vec<String>,
    mixed_port: u16,
    tokio_handle: Option<tokio::runtime::Handle>,
    app_handle: Option<tauri::AppHandle>,
}

thread_local! {
    static ACTIVE_HOST: RefCell<Option<HostContext>> = const { RefCell::new(None) };
}

struct HostGuard;

impl HostGuard {
    fn enter(ctx: HostContext) -> Self {
        ACTIVE_HOST.with(|slot| {
            *slot.borrow_mut() = Some(ctx);
        });
        Self
    }
}

impl Drop for HostGuard {
    fn drop(&mut self) {
        ACTIVE_HOST.with(|slot| {
            *slot.borrow_mut() = None;
        });
    }
}

fn with_host<R>(f: impl FnOnce(&HostContext) -> Result<R, String>) -> Result<R, String> {
    ACTIVE_HOST.with(|slot| {
        let guard = slot.borrow();
        let ctx = guard.as_ref().ok_or_else(|| "插件宿主上下文不可用".to_string())?;
        f(ctx)
    })
}

fn js_err(msg: impl Into<String>) -> JsError {
    JsError::from_opaque(JsValue::from(js_string!(msg.into())))
}

fn require_perm(ctx: &HostContext, perm: &str) -> Result<(), String> {
    if ctx.permissions.iter().any(|p| p == perm) {
        Ok(())
    } else {
        Err(format!("插件缺少权限：{perm}"))
    }
}

fn host_allowed(allowed: &[String], host: &str) -> bool {
    if allowed.is_empty() {
        return true;
    }
    let host_l = host.to_ascii_lowercase();
    allowed.iter().any(|pat| {
        let p = pat.trim().to_ascii_lowercase();
        if p.is_empty() {
            return false;
        }
        if let Some(suffix) = p.strip_prefix("*.") {
            host_l == suffix || host_l.ends_with(&format!(".{suffix}"))
        } else {
            host_l == p
        }
    })
}

fn arg_str(args: &[JsValue], idx: usize, ctx: &mut Context) -> JsResult<String> {
    let v = args.get(idx).cloned().unwrap_or(JsValue::undefined());
    if v.is_null() || v.is_undefined() {
        return Err(js_err(format!("缺少第 {} 个参数", idx + 1)));
    }
    Ok(v.to_string(ctx)?.to_std_string_escaped())
}

fn arg_opt_str(args: &[JsValue], idx: usize, ctx: &mut Context) -> JsResult<Option<String>> {
    let v = args.get(idx).cloned().unwrap_or(JsValue::undefined());
    if v.is_null() || v.is_undefined() {
        return Ok(None);
    }
    Ok(Some(v.to_string(ctx)?.to_std_string_escaped()))
}

fn arg_b64_bytes(args: &[JsValue], idx: usize, ctx: &mut Context) -> JsResult<Vec<u8>> {
    let raw = arg_str(args, idx, ctx)?;
    STANDARD
        .decode(raw.trim())
        .map_err(|_| js_err("Base64 参数格式无效"))
}

struct OutLen(usize);
impl KeyType for OutLen {
    fn len(&self) -> usize {
        self.0
    }
}

// ---------------------------------------------------------------------------
// DPAPI-backed per-plugin secret store
// ---------------------------------------------------------------------------

#[cfg(windows)]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: plain.len() as u32,
        pbData: plain.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptProtectData(
            &input,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err("DPAPI 加密失败".into());
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData.cast());
    }
    Ok(bytes)
}

#[cfg(windows)]
fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: cipher.len() as u32,
        pbData: cipher.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err("DPAPI 解密失败".into());
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec() };
    unsafe {
        LocalFree(output.pbData.cast());
    }
    Ok(bytes)
}

#[cfg(not(windows))]
fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, String> {
    Ok(plain.to_vec())
}

#[cfg(not(windows))]
fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, String> {
    Ok(cipher.to_vec())
}

fn load_secrets(plugin_id: &str) -> BTreeMap<String, String> {
    let path = plugins::secrets_path(plugin_id);
    let Ok(raw) = std::fs::read(path) else {
        return BTreeMap::new();
    };
    let Ok(plain) = dpapi_unprotect(&raw) else {
        return BTreeMap::new();
    };
    serde_json::from_slice(&plain).unwrap_or_default()
}

fn save_secrets(plugin_id: &str, map: &BTreeMap<String, String>) -> Result<(), String> {
    let path = plugins::secrets_path(plugin_id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = serde_json::to_vec(map).map_err(|e| e.to_string())?;
    let protected = dpapi_protect(&json)?;
    std::fs::write(&path, protected).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

pub fn clear_account_secrets(plugin_id: &str, account_id: &str) {
    let prefix = format!("account:{account_id}:");
    let mut map = load_secrets(plugin_id);
    let before = map.len();
    map.retain(|k, _| !k.starts_with(&prefix));
    if map.len() != before {
        let _ = save_secrets(plugin_id, &map);
    }
}

fn derived_device_id(manifest_id: &str) -> String {
    #[cfg(windows)]
    let host_seed = {
        use winreg::RegKey;
        use winreg::enums::HKEY_LOCAL_MACHINE;
        RegKey::predef(HKEY_LOCAL_MACHINE)
            .open_subkey(r"SOFTWARE\Microsoft\Cryptography")
            .ok()
            .and_then(|k| k.get_value::<String, _>("MachineGuid").ok())
            .unwrap_or_else(|| {
                std::env::var("COMPUTERNAME").unwrap_or_else(|_| "windows-host".into())
            })
    };
    #[cfg(target_os = "macos")]
    let host_seed = {
        std::process::Command::new("/usr/sbin/ioreg")
            .args(["-rd1", "-c", "IOPlatformExpertDevice"])
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| {
                let text = String::from_utf8_lossy(&o.stdout);
                text.lines()
                    .find(|l| l.contains("IOPlatformUUID"))
                    .and_then(|l| l.split('"').nth(3))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| std::env::var("HOSTNAME").unwrap_or_else(|_| "macos-host".into()))
    };
    #[cfg(not(any(windows, target_os = "macos")))]
    let host_seed = std::env::var("HOSTNAME").unwrap_or_else(|_| "unix-host".into());

    let mut hasher = Sha256::new();
    hasher.update(b"NovaClash plugin device v1\n");
    hasher.update(host_seed.trim().as_bytes());
    hasher.update(b"\n");
    hasher.update(manifest_id.as_bytes());
    format!("{:x}", hasher.finalize())
}

// ---------------------------------------------------------------------------
// Native SDK functions exposed on `globalThis.nova`
// ---------------------------------------------------------------------------

fn js_value_to_json(val: &JsValue, ctx: &mut Context) -> JsResult<Value> {
    if val.is_undefined() || val.is_null() {
        return Ok(Value::Null);
    }
    let json_obj = ctx.global_object().get(js_string!("JSON"), ctx)?;
    let stringify_fn = json_obj
        .as_object()
        .ok_or_else(|| js_err("JSON 对象不可用"))?
        .get(js_string!("stringify"), ctx)?;
    let Some(callable) = stringify_fn.as_callable() else {
        return Err(js_err("JSON.stringify 不可用"));
    };
    let out = callable.call(&json_obj, std::slice::from_ref(val), ctx)?;
    if out.is_undefined() || out.is_null() {
        return Ok(Value::Null);
    }
    let s = out.to_string(ctx)?.to_std_string_escaped();
    serde_json::from_str::<Value>(&s).map_err(|e| js_err(format!("JSON 解析失败：{e}")))
}

fn nova_http_request(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let opts_val = args.first().cloned().unwrap_or(JsValue::undefined());
    let opts = js_value_to_json(&opts_val, ctx)?;

    let (allowed, mixed_port, handle) = with_host(|h| {
        require_perm(h, "network.http")?;
        let handle = h
            .tokio_handle
            .clone()
            .ok_or_else(|| "当前上下文不支持网络请求".to_string())?;
        Ok((h.allowed_hosts.clone(), h.mixed_port, handle))
    })
    .map_err(js_err)?;

    let url_str = opts
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| js_err("缺少 url 参数"))?;
    let parsed = reqwest::Url::parse(url_str).map_err(|_| js_err("URL 格式无效"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(js_err("仅支持 http 或 https 协议"));
    }
    let host = parsed.host_str().unwrap_or_default();
    if !host_allowed(&allowed, host) {
        return Err(js_err(format!("插件未被允许访问域名：{host}")));
    }

    let method_str = opts
        .get("method")
        .and_then(Value::as_str)
        .unwrap_or("GET")
        .to_ascii_uppercase();
    let method = reqwest::Method::from_bytes(method_str.as_bytes())
        .map_err(|_| js_err("HTTP 方法无效"))?;
    let timeout_ms = opts
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(15000)
        .clamp(1000, 45000);
    let follow_redirect = opts.get("redirect").and_then(Value::as_bool).unwrap_or(true);
    let proxy_mode = opts.get("proxy").and_then(Value::as_str).unwrap_or("direct");
    let body_opt = opts.get("body").and_then(Value::as_str).map(str::to_string);
    let headers_opt = opts.get("headers").and_then(Value::as_object).cloned();

    let result = handle
        .block_on(async move {
            let mut builder = reqwest::Client::builder()
                .timeout(Duration::from_millis(timeout_ms))
                .redirect(if follow_redirect {
                    reqwest::redirect::Policy::limited(10)
                } else {
                    reqwest::redirect::Policy::none()
                });
            match proxy_mode {
                "core" if mixed_port > 0 => {
                    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{mixed_port}"))
                        .map_err(|_| "内核代理地址无效".to_string())?;
                    builder = builder.proxy(proxy);
                }
                "system" => {}
                _ => {
                    builder = builder.no_proxy();
                }
            }
            let client = builder
                .build()
                .map_err(|e| format!("初始化 HTTP 客户端失败：{e}"))?;
            let mut req = client.request(method, parsed);
            if let Some(hdrs) = headers_opt {
                for (k, v) in hdrs {
                    if let Some(vs) = v.as_str() {
                        req = req.header(k.as_str(), vs);
                    }
                }
            }
            if let Some(b) = body_opt {
                req = req.body(b);
            }
            let mut resp = req.send().await.map_err(|e| format!("网络请求失败：{e}"))?;
            let status = resp.status().as_u16();
            let mut resp_headers = serde_json::Map::new();
            for (k, v) in resp.headers() {
                if let Ok(vs) = v.to_str() {
                    let key = k.as_str().to_ascii_lowercase();
                    if let Some(Value::String(existing)) = resp_headers.get_mut(&key) {
                        existing.push_str(", ");
                        existing.push_str(vs);
                    } else {
                        resp_headers.insert(key, Value::String(vs.to_string()));
                    }
                }
            }
            let mut buf = Vec::new();
            while let Some(chunk) = resp
                .chunk()
                .await
                .map_err(|e| format!("读取响应失败：{e}"))?
            {
                if buf.len() + chunk.len() > MAX_HTTP_BODY_BYTES {
                    return Err("响应体超过 12 MiB 上限".into());
                }
                buf.extend_from_slice(&chunk);
            }
            let body = String::from_utf8_lossy(&buf).into_owned();
            Ok::<Value, String>(json!({
                "status": status,
                "headers": Value::Object(resp_headers),
                "body": body,
            }))
        })
        .map_err(js_err)?;

    JsValue::from_json(&result, ctx)
}

fn nova_dns_resolve_txt(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let domain = arg_str(args, 0, ctx)?;
    let handle = with_host(|h| {
        require_perm(h, "dns.txt")?;
        h.tokio_handle
            .clone()
            .ok_or_else(|| "当前上下文不支持 DNS 查询".to_string())
    })
    .map_err(js_err)?;

    let encoded = urlencoding::encode(domain.trim()).into_owned();
    let records = handle.block_on(async move {
        let client = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(|e| e.to_string())?;
        let urls = [
            format!("https://223.5.5.5/resolve?name={encoded}&type=TXT"),
            format!("https://cloudflare-dns.com/dns-query?name={encoded}&type=TXT"),
        ];
        for url in urls {
            let Ok(resp) = client
                .get(&url)
                .header("Accept", "application/dns-json")
                .send()
                .await
            else {
                continue;
            };
            let Ok(v) = resp.json::<Value>().await else {
                continue;
            };
            if let Some(answers) = v.get("Answer").and_then(Value::as_array) {
                let mut out = Vec::new();
                for ans in answers {
                    if ans.get("type").and_then(Value::as_u64) == Some(16) {
                        if let Some(data) = ans.get("data").and_then(Value::as_str) {
                            let clean = data.trim().trim_matches('"').replace("\" \"", "");
                            if !clean.is_empty() {
                                out.push(clean);
                            }
                        }
                    }
                    if out.len() >= 16 {
                        break;
                    }
                }
                if !out.is_empty() {
                    return Ok::<Vec<String>, String>(out);
                }
            }
        }
        Ok(Vec::new())
    });

    let val = json!(records.map_err(js_err)?);
    JsValue::from_json(&val, ctx)
}

fn check_crypto() -> JsResult<()> {
    with_host(|h| require_perm(h, "crypto")).map_err(js_err)
}

fn nova_sha256_hex(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let input = arg_str(args, 0, ctx)?;
    let mut h = Sha256::new();
    h.update(input.as_bytes());
    Ok(JsValue::from(js_string!(format!("{:x}", h.finalize()))))
}

fn nova_sha256_b64(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let input = arg_b64_bytes(args, 0, ctx)?;
    let mut h = Sha256::new();
    h.update(&input);
    Ok(JsValue::from(js_string!(STANDARD.encode(h.finalize()))))
}

fn nova_hmac_sha256(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let key = arg_b64_bytes(args, 0, ctx)?;
    let data = arg_b64_bytes(args, 1, ctx)?;
    let signing_key = hmac::Key::new(hmac::HMAC_SHA256, &key);
    let tag = hmac::sign(&signing_key, &data);
    Ok(JsValue::from(js_string!(STANDARD.encode(tag.as_ref()))))
}

fn nova_hkdf_sha256(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let ikm = arg_b64_bytes(args, 0, ctx)?;
    let salt_opt = arg_opt_str(args, 1, ctx)?;
    let info = arg_str(args, 2, ctx)?;
    let out_len = args
        .get(3)
        .and_then(|v| v.as_number())
        .map(|n| n as usize)
        .unwrap_or(32)
        .clamp(1, 256);

    let salt_bytes = match salt_opt {
        Some(s) if !s.trim().is_empty() => STANDARD
            .decode(s.trim())
            .map_err(|_| js_err("HKDF salt Base64 无效"))?,
        _ => vec![0u8; 32],
    };
    let salt = Salt::new(HKDF_SHA256, &salt_bytes);
    let prk = salt.extract(&ikm);
    let info_slices = [info.as_bytes()];
    let okm = prk
        .expand(&info_slices, OutLen(out_len))
        .map_err(|_| js_err("HKDF 派生失败"))?;
    let mut out = vec![0u8; out_len];
    okm.fill(&mut out).map_err(|_| js_err("HKDF 填充失败"))?;
    Ok(JsValue::from(js_string!(STANDARD.encode(out))))
}

fn nova_aes256_gcm_decrypt(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let key_bytes = arg_b64_bytes(args, 0, ctx)?;
    let nonce_bytes = arg_b64_bytes(args, 1, ctx)?;
    let ct_bytes = arg_b64_bytes(args, 2, ctx)?;
    let tag_bytes = arg_b64_bytes(args, 3, ctx)?;
    let aad_str = arg_opt_str(args, 4, ctx)?.unwrap_or_default();

    if key_bytes.len() != 32 {
        return Err(js_err("AES-256-GCM 密钥必须为 32 字节"));
    }
    if nonce_bytes.len() != 12 {
        return Err(js_err("AES-256-GCM nonce 必须为 12 字节"));
    }
    if tag_bytes.len() != 16 {
        return Err(js_err("AES-256-GCM tag 必须为 16 字节"));
    }

    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|_| js_err("AES-256-GCM 密钥无效"))?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::try_assume_unique_for_key(&nonce_bytes)
        .map_err(|_| js_err("AES-256-GCM nonce 无效"))?;
    let mut in_out = Vec::with_capacity(ct_bytes.len() + tag_bytes.len());
    in_out.extend_from_slice(&ct_bytes);
    in_out.extend_from_slice(&tag_bytes);
    let plain = key
        .open_in_place(nonce, Aad::from(aad_str.as_bytes()), &mut in_out)
        .map_err(|_| js_err("AES-256-GCM 解密校验失败"))?;
    Ok(JsValue::from(js_string!(STANDARD.encode(plain))))
}

fn nova_aes256_gcm_encrypt(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let key_bytes = arg_b64_bytes(args, 0, ctx)?;
    let nonce_bytes = arg_b64_bytes(args, 1, ctx)?;
    let mut pt_bytes = arg_b64_bytes(args, 2, ctx)?;
    let aad_str = arg_opt_str(args, 3, ctx)?.unwrap_or_default();

    if key_bytes.len() != 32 {
        return Err(js_err("AES-256-GCM 密钥必须为 32 字节"));
    }
    if nonce_bytes.len() != 12 {
        return Err(js_err("AES-256-GCM nonce 必须为 12 字节"));
    }
    let unbound = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|_| js_err("AES-256-GCM 密钥无效"))?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::try_assume_unique_for_key(&nonce_bytes)
        .map_err(|_| js_err("AES-256-GCM nonce 无效"))?;
    let tag = key
        .seal_in_place_separate_tag(nonce, Aad::from(aad_str.as_bytes()), &mut pt_bytes)
        .map_err(|_| js_err("AES-256-GCM 加密失败"))?;
    let out = json!({
        "ciphertext": STANDARD.encode(&pt_bytes),
        "tag": STANDARD.encode(tag.as_ref()),
    });
    JsValue::from_json(&out, ctx)
}

fn nova_ed25519_verify(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let pubkey = arg_b64_bytes(args, 0, ctx)?;
    let msg = arg_b64_bytes(args, 1, ctx)?;
    let sig = arg_b64_bytes(args, 2, ctx)?;
    let ok = UnparsedPublicKey::new(&ED25519, &pubkey)
        .verify(&msg, &sig)
        .is_ok();
    Ok(JsValue::from(ok))
}

fn nova_b64_encode(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let s = arg_str(args, 0, ctx)?;
    Ok(JsValue::from(js_string!(STANDARD.encode(s.as_bytes()))))
}

fn nova_b64_decode(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let bytes = arg_b64_bytes(args, 0, ctx)?;
    let s = String::from_utf8(bytes).map_err(|_| js_err("Base64 解码结果不是有效 UTF-8"))?;
    Ok(JsValue::from(js_string!(s)))
}

fn nova_b64_decode_strict(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let raw = arg_str(args, 0, ctx)?;
    let bytes = STANDARD
        .decode(&raw)
        .map_err(|_| js_err("严格 Base64 解码失败"))?;
    if STANDARD.encode(&bytes) != raw {
        return Err(js_err("Base64 非规范编码"));
    }
    Ok(JsValue::from(js_string!(STANDARD.encode(bytes))))
}

fn nova_b64url_encode(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let bytes = arg_b64_bytes(args, 0, ctx)?;
    Ok(JsValue::from(js_string!(URL_SAFE_NO_PAD.encode(bytes))))
}

fn nova_b64url_decode(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let raw = arg_str(args, 0, ctx)?;
    let bytes = URL_SAFE_NO_PAD
        .decode(raw.trim().trim_end_matches('='))
        .map_err(|_| js_err("Base64URL 解码失败"))?;
    Ok(JsValue::from(js_string!(STANDARD.encode(bytes))))
}

fn nova_utf8_to_bytes(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let s = arg_str(args, 0, ctx)?;
    Ok(JsValue::from(js_string!(STANDARD.encode(s.as_bytes()))))
}

fn nova_bytes_to_utf8(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let bytes = arg_b64_bytes(args, 0, ctx)?;
    let s = String::from_utf8(bytes).map_err(|_| js_err("字节不是有效 UTF-8"))?;
    Ok(JsValue::from(js_string!(s)))
}

fn nova_inflate_raw(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let compressed = arg_b64_bytes(args, 0, ctx)?;
    let max_bytes = args
        .get(1)
        .and_then(|v| v.as_number())
        .map(|n| n as usize)
        .unwrap_or(DEFAULT_INFLATE_MAX_BYTES)
        .clamp(1, HARD_INFLATE_MAX_BYTES);
    let mut decoder = DeflateDecoder::new(&compressed[..]);
    let mut out = Vec::new();
    decoder
        .by_ref()
        .take(max_bytes as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| js_err(format!("Deflate 解压失败：{e}")))?;
    if out.len() > max_bytes {
        return Err(js_err("解压结果超出大小上限"));
    }
    Ok(JsValue::from(js_string!(STANDARD.encode(out))))
}

fn nova_random_bytes(_: &JsValue, args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let len = args
        .first()
        .and_then(|v| v.as_number())
        .map(|n| n as usize)
        .unwrap_or(16)
        .clamp(1, 1024);
    let mut buf = vec![0u8; len];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| js_err("生成随机字节失败"))?;
    Ok(JsValue::from(js_string!(STANDARD.encode(buf))))
}

fn nova_ecdsa_p256_generate(_: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let rng = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &rng)
        .map_err(|_| js_err("生成 P-256 密钥对失败"))?;
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8.as_ref(), &rng)
        .map_err(|_| js_err("解析 P-256 密钥对失败"))?;
    let pub_bytes = pair.public_key().as_ref();
    if pub_bytes.len() != 65 || pub_bytes[0] != 0x04 {
        return Err(js_err("P-256 公钥格式无效"));
    }
    let out = json!({
        "privateKeyPkcs8": STANDARD.encode(pkcs8.as_ref()),
        "x": URL_SAFE_NO_PAD.encode(&pub_bytes[1..33]),
        "y": URL_SAFE_NO_PAD.encode(&pub_bytes[33..65]),
    });
    JsValue::from_json(&out, ctx)
}

fn nova_ecdsa_p256_sign(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let pkcs8_bytes = arg_b64_bytes(args, 0, ctx)?;
    let message_bytes = arg_b64_bytes(args, 1, ctx)?;
    let rng = SystemRandom::new();
    let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &pkcs8_bytes, &rng)
        .map_err(|_| js_err("P-256 私钥格式无效"))?;
    let sig = pair
        .sign(&rng, &message_bytes)
        .map_err(|_| js_err("ECDSA P-256 签名失败"))?;
    Ok(JsValue::from(js_string!(STANDARD.encode(sig.as_ref()))))
}

fn nova_x25519_generate(_: &JsValue, _args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let mut raw = [0u8; 32];
    SystemRandom::new()
        .fill(&mut raw)
        .map_err(|_| js_err("生成 X25519 随机私钥失败"))?;
    let sk = crypto_box::SecretKey::from(raw);
    let pk = sk.public_key();
    let out = json!({
        "secretKey": STANDARD.encode(sk.to_bytes()),
        "publicKey": STANDARD.encode(pk.as_bytes()),
    });
    JsValue::from_json(&out, ctx)
}

fn nova_sealed_box_open(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    check_crypto()?;
    let sk_bytes = arg_b64_bytes(args, 0, ctx)?;
    let ciphertext = arg_b64_bytes(args, 1, ctx)?;
    let sk_arr: [u8; 32] = sk_bytes
        .try_into()
        .map_err(|_| js_err("X25519 私钥必须为 32 字节"))?;
    let sk = crypto_box::SecretKey::from(sk_arr);
    let plain = sk
        .unseal(&ciphertext)
        .map_err(|_| js_err("SealedBox 解密失败"))?;
    Ok(JsValue::from(js_string!(STANDARD.encode(plain))))
}

fn nova_yaml_parse(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let raw = arg_str(args, 0, ctx)?;
    let val: Value = serde_yaml::from_str(raw.trim_start_matches('\u{feff}'))
        .map_err(|e| js_err(format!("YAML 解析失败：{e}")))?;
    JsValue::from_json(&val, ctx)
}

fn nova_yaml_stringify(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let val = js_value_to_json(&args.first().cloned().unwrap_or(JsValue::undefined()), ctx)?;
    let yaml =
        serde_yaml::to_string(&val).map_err(|e| js_err(format!("YAML 序列化失败：{e}")))?;
    Ok(JsValue::from(js_string!(yaml)))
}

fn nova_secret_get(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args, 0, ctx)?;
    let val = with_host(|h| {
        require_perm(h, "secret.store")?;
        Ok(load_secrets(&h.plugin_id).get(&key).cloned())
    })
    .map_err(js_err)?;
    Ok(match val {
        Some(s) => JsValue::from(js_string!(s)),
        None => JsValue::null(),
    })
}

fn nova_secret_set(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args, 0, ctx)?;
    let value = arg_str(args, 1, ctx)?;
    with_host(|h| {
        require_perm(h, "secret.store")?;
        let mut map = load_secrets(&h.plugin_id);
        map.insert(key, value);
        save_secrets(&h.plugin_id, &map)
    })
    .map_err(js_err)?;
    Ok(JsValue::undefined())
}

fn nova_secret_delete(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let key = arg_str(args, 0, ctx)?;
    with_host(|h| {
        require_perm(h, "secret.store")?;
        let mut map = load_secrets(&h.plugin_id);
        map.remove(&key);
        save_secrets(&h.plugin_id, &map)
    })
    .map_err(js_err)?;
    Ok(JsValue::undefined())
}

fn nova_device_id(_: &JsValue, _args: &[JsValue], _ctx: &mut Context) -> JsResult<JsValue> {
    let id = with_host(|h| Ok(derived_device_id(&h.manifest_id))).map_err(js_err)?;
    Ok(JsValue::from(js_string!(id)))
}

fn nova_auth_web_login(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let opts_val = args.first().cloned().unwrap_or(JsValue::undefined());
    let opts = js_value_to_json(&opts_val, ctx)?;

    let (allowed, app, handle) = with_host(|h| {
        require_perm(h, "auth.webview")?;
        let app = h
            .app_handle
            .clone()
            .ok_or_else(|| "当前上下文不支持登录弹窗".to_string())?;
        let handle = h
            .tokio_handle
            .clone()
            .ok_or_else(|| "当前上下文不支持异步等待".to_string())?;
        Ok((h.allowed_hosts.clone(), app, handle))
    })
    .map_err(js_err)?;

    let url_str = opts
        .get("url")
        .and_then(Value::as_str)
        .ok_or_else(|| js_err("缺少 url 参数"))?;
    let parsed = reqwest::Url::parse(url_str).map_err(|_| js_err("登录地址 URL 无效"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(js_err("登录地址仅支持 http 或 https 协议"));
    }
    let host = parsed.host_str().unwrap_or_default();
    if !host_allowed(&allowed, host) {
        return Err(js_err(format!("插件未被允许打开登录域名：{host}")));
    }

    let callback_scheme = opts
        .get("callbackScheme")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| js_err("缺少 callbackScheme 参数"))?
        .to_ascii_lowercase();
    let title = opts
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("登录")
        .to_string();
    let width = opts
        .get("width")
        .and_then(Value::as_f64)
        .unwrap_or(520.0)
        .clamp(360.0, 1280.0);
    let height = opts
        .get("height")
        .and_then(Value::as_f64)
        .unwrap_or(720.0)
        .clamp(420.0, 1000.0);
    let timeout_ms = opts
        .get("timeoutMs")
        .and_then(Value::as_u64)
        .unwrap_or(300_000)
        .clamp(15_000, 300_000);

    let label = format!("auth-{}", Uuid::new_v4().simple());
    let (tx, rx) = tokio::sync::oneshot::channel::<Result<String, String>>();
    let sender = std::sync::Arc::new(std::sync::Mutex::new(Some(tx)));
    let sender_nav = sender.clone();
    let sender_ev = sender.clone();
    let app_close = app.clone();
    let label_close = label.clone();
    let scheme_nav = callback_scheme.clone();

    let win = tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::External(parsed))
        .title(&title)
        .inner_size(width, height)
        .center()
        .resizable(true)
        .on_navigation(move |nav_url| {
            let full = nav_url.as_str();
            if full.to_ascii_lowercase().starts_with(&scheme_nav) {
                if let Some(s) = sender_nav.lock().unwrap().take() {
                    let _ = s.send(Ok(full.to_string()));
                }
                let app_c = app_close.clone();
                let lbl_c = label_close.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(60));
                    if let Some(w) = app_c.get_webview_window(&lbl_c) {
                        let _ = w.close();
                    }
                });
                return false;
            }
            true
        })
        .build()
        .map_err(|e| js_err(format!("无法打开登录窗口：{e}")))?;

    win.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            if let Some(s) = sender_ev.lock().unwrap().take() {
                let _ = s.send(Err("已取消登录".to_string()));
            }
        }
    });

    let callback_url = handle
        .block_on(async move {
            match tokio::time::timeout(Duration::from_millis(timeout_ms), rx).await {
                Ok(Ok(res)) => res,
                Ok(Err(_)) => Err("已取消登录".to_string()),
                Err(_) => {
                    if let Some(w) = app.get_webview_window(&label) {
                        let _ = w.close();
                    }
                    Err("登录超时，请重试".to_string())
                }
            }
        })
        .map_err(js_err)?;

    let out = json!({ "url": callback_url });
    JsValue::from_json(&out, ctx)
}

fn nova_log(_: &JsValue, args: &[JsValue], ctx: &mut Context) -> JsResult<JsValue> {
    let msg = arg_opt_str(args, 0, ctx)?.unwrap_or_default();
    let clean: String = msg
        .chars()
        .filter(|c| !c.is_control() || *c == ' ')
        .take(500)
        .collect();
    let tag = with_host(|h| Ok(h.manifest_id.clone())).unwrap_or_else(|_| "plugin".into());
    eprintln!("[plugin:{tag}] {clean}");
    Ok(JsValue::undefined())
}

fn install_nova_sdk(ctx: &mut Context) -> JsResult<()> {
    let http_obj = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(nova_http_request), js_string!("request"), 1)
        .build();
    let dns_obj = ObjectInitializer::new(ctx)
        .function(
            NativeFunction::from_fn_ptr(nova_dns_resolve_txt),
            js_string!("resolveTxt"),
            1,
        )
        .build();
    let crypto_obj = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(nova_sha256_hex), js_string!("sha256Hex"), 1)
        .function(NativeFunction::from_fn_ptr(nova_sha256_b64), js_string!("sha256Base64"), 1)
        .function(NativeFunction::from_fn_ptr(nova_hmac_sha256), js_string!("hmacSha256"), 2)
        .function(NativeFunction::from_fn_ptr(nova_hkdf_sha256), js_string!("hkdfSha256"), 4)
        .function(
            NativeFunction::from_fn_ptr(nova_aes256_gcm_decrypt),
            js_string!("aes256GcmDecrypt"),
            5,
        )
        .function(
            NativeFunction::from_fn_ptr(nova_aes256_gcm_encrypt),
            js_string!("aes256GcmEncrypt"),
            4,
        )
        .function(
            NativeFunction::from_fn_ptr(nova_ed25519_verify),
            js_string!("ed25519Verify"),
            3,
        )
        .function(NativeFunction::from_fn_ptr(nova_b64_encode), js_string!("base64Encode"), 1)
        .function(NativeFunction::from_fn_ptr(nova_b64_decode), js_string!("base64Decode"), 1)
        .function(
            NativeFunction::from_fn_ptr(nova_b64_decode_strict),
            js_string!("base64DecodeStrict"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(nova_b64url_encode),
            js_string!("base64UrlEncode"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(nova_b64url_decode),
            js_string!("base64UrlDecode"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(nova_utf8_to_bytes),
            js_string!("utf8ToBytes"),
            1,
        )
        .function(
            NativeFunction::from_fn_ptr(nova_bytes_to_utf8),
            js_string!("bytesToUtf8"),
            1,
        )
        .function(NativeFunction::from_fn_ptr(nova_inflate_raw), js_string!("inflateRaw"), 2)
        .function(NativeFunction::from_fn_ptr(nova_random_bytes), js_string!("randomBytes"), 1)
        .function(
            NativeFunction::from_fn_ptr(nova_ecdsa_p256_generate),
            js_string!("ecdsaP256Generate"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(nova_ecdsa_p256_sign),
            js_string!("ecdsaP256Sign"),
            2,
        )
        .function(
            NativeFunction::from_fn_ptr(nova_x25519_generate),
            js_string!("x25519Generate"),
            0,
        )
        .function(
            NativeFunction::from_fn_ptr(nova_sealed_box_open),
            js_string!("sealedBoxOpen"),
            2,
        )
        .build();
    let yaml_obj = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(nova_yaml_parse), js_string!("parse"), 1)
        .function(
            NativeFunction::from_fn_ptr(nova_yaml_stringify),
            js_string!("stringify"),
            1,
        )
        .build();
    let secret_obj = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(nova_secret_get), js_string!("get"), 1)
        .function(NativeFunction::from_fn_ptr(nova_secret_set), js_string!("set"), 2)
        .function(NativeFunction::from_fn_ptr(nova_secret_delete), js_string!("delete"), 1)
        .build();
    let device_obj = ObjectInitializer::new(ctx)
        .function(NativeFunction::from_fn_ptr(nova_device_id), js_string!("id"), 0)
        .build();
    let auth_obj = ObjectInitializer::new(ctx)
        .function(
            NativeFunction::from_fn_ptr(nova_auth_web_login),
            js_string!("webLogin"),
            1,
        )
        .build();

    let nova_obj = ObjectInitializer::new(ctx)
        .property(js_string!("http"), http_obj, Attribute::READONLY)
        .property(js_string!("dns"), dns_obj, Attribute::READONLY)
        .property(js_string!("crypto"), crypto_obj, Attribute::READONLY)
        .property(js_string!("yaml"), yaml_obj, Attribute::READONLY)
        .property(js_string!("secret"), secret_obj, Attribute::READONLY)
        .property(js_string!("device"), device_obj, Attribute::READONLY)
        .property(js_string!("auth"), auth_obj, Attribute::READONLY)
        .function(NativeFunction::from_fn_ptr(nova_log), js_string!("log"), 1)
        .build();

    ctx.register_global_property(js_string!("nova"), nova_obj, Attribute::READONLY)?;
    Ok(())
}

fn format_js_error(err: JsError, ctx: &mut Context) -> String {
    match err.try_native(ctx) {
        Ok(native) => native.message().to_string(),
        Err(_) => err
            .to_opaque(ctx)
            .to_string(ctx)
            .map(|s| s.to_std_string_escaped())
            .unwrap_or_else(|_| err.to_string()),
    }
}

fn run_hook_sync(
    script: &str,
    host_ctx: HostContext,
    hook_name: &str,
    arg: Value,
    meta: Value,
    loop_limit: u64,
) -> Result<Value, String> {
    let _guard = HostGuard::enter(host_ctx);
    let mut ctx = Context::default();
    ctx.runtime_limits_mut().set_loop_iteration_limit(loop_limit);
    ctx.runtime_limits_mut().set_recursion_limit(128);

    install_nova_sdk(&mut ctx).map_err(|e| format_js_error(e, &mut ctx))?;
    ctx.eval(Source::from_bytes(script.as_bytes()))
        .map_err(|e| format!("脚本加载失败：{}", format_js_error(e, &mut ctx)))?;

    let func_val = ctx
        .global_object()
        .get(js_string!(hook_name), &mut ctx)
        .map_err(|e| format_js_error(e, &mut ctx))?;
    let Some(func) = func_val.as_callable() else {
        return Err(format!("插件未定义函数：{hook_name}"));
    };

    let js_arg = JsValue::from_json(&arg, &mut ctx).map_err(|e| format_js_error(e, &mut ctx))?;
    let js_meta = JsValue::from_json(&meta, &mut ctx).map_err(|e| format_js_error(e, &mut ctx))?;
    let mut ret = func
        .call(&JsValue::undefined(), &[js_arg, js_meta], &mut ctx)
        .map_err(|e| format_js_error(e, &mut ctx))?;

    if let Some(promise) = ret.as_promise() {
        let _ = ctx.run_jobs();
        match promise.state() {
            PromiseState::Fulfilled(val) => ret = val,
            PromiseState::Rejected(err_val) => {
                let msg = err_val
                    .to_string(&mut ctx)
                    .map(|s| s.to_std_string_escaped())
                    .unwrap_or_else(|_| "异步执行被拒绝".into());
                return Err(msg);
            }
            PromiseState::Pending => return Err("插件异步任务未完成".into()),
        }
    }

    js_value_to_json(&ret, &mut ctx).map_err(|e| format_js_error(e, &mut ctx))
}

pub async fn execute_hook(
    plugin: &PluginItem,
    hook_name: &str,
    arg: Value,
    mixed_port: u16,
    timeout: Duration,
    app_handle: Option<tauri::AppHandle>,
) -> Result<Value, String> {
    let script = plugins::read_plugin_script(plugin)?;
    let handle = tokio::runtime::Handle::current();
    let host_ctx = HostContext {
        plugin_id: plugin.id.clone(),
        manifest_id: plugin.manifest_id.clone(),
        permissions: plugin.permissions.clone(),
        allowed_hosts: plugin.allowed_hosts.clone(),
        mixed_port,
        tokio_handle: Some(handle),
        app_handle,
    };
    let meta = json!({
        "pluginId": plugin.id,
        "manifestId": plugin.manifest_id,
        "version": plugin.version,
        "mixedPort": mixed_port,
    });
    let hook = hook_name.to_string();
    let task = tokio::task::spawn_blocking(move || {
        run_hook_sync(&script, host_ctx, &hook, arg, meta, 2_000_000)
    });
    tokio::time::timeout(timeout, task)
        .await
        .map_err(|_| "插件执行超时".to_string())?
        .map_err(|_| "插件执行线程异常".to_string())?
}

fn require_plugin_source(plugin_id: &str) -> Result<PluginItem, String> {
    let plugin = plugins::find_plugin(plugin_id).ok_or("插件不存在")?;
    if !plugin.enabled {
        return Err("插件已禁用，请先在插件页启用".into());
    }
    if plugin.kind != "js-plugin" {
        return Err("该插件不是可扩展脚本包".into());
    }
    if !plugin.permissions.iter().any(|p| p == "profile.manage") {
        return Err("插件缺少 profile.manage 权限".into());
    }
    Ok(plugin)
}

#[tauri::command]
pub async fn plugin_login(
    app: tauri::AppHandle,
    state: State<'_, AppState>,
    plugin_id: String,
    form: Value,
) -> Result<Subscription, String> {
    let plugin = require_plugin_source(&plugin_id)?;
    let mixed_port = state.current_mixed_port();
    let uses_webview = plugin.permissions.iter().any(|p| p == "auth.webview");
    let timeout = if uses_webview {
        Duration::from_secs(360)
    } else {
        Duration::from_secs(60)
    };
    let out = execute_hook(&plugin, "onLogin", form.clone(), mixed_port, timeout, Some(app)).await?;
    let yaml = out
        .get("yaml")
        .and_then(Value::as_str)
        .ok_or("插件未返回 yaml 配置")?;
    let profile = subscription::parse(yaml).map_err(|e| e.to_string())?;
    let account_id = out
        .get("accountId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| {
            form.get("email")
                .or_else(|| form.get("username"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .map(str::to_string)
        .unwrap_or_else(|| Uuid::new_v4().to_string());
    let name = out
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&plugin.name)
        .to_string();

    let _guard = state.profile_lock.lock().unwrap();
    let existing = state
        .store
        .list()
        .0
        .into_iter()
        .find(|p| p.plugin_id.as_deref() == Some(&plugin.id) && p.plugin_account.as_deref() == Some(&account_id));

    let item = Subscription {
        overrides: existing.as_ref().map(|e| e.overrides.clone()).unwrap_or_default(),
        refresh_hours: existing.as_ref().map(|e| e.refresh_hours).unwrap_or(0),
        id: existing
            .as_ref()
            .map(|e| e.id.clone())
            .unwrap_or_else(|| Uuid::new_v4().to_string()),
        name,
        url: String::new(),
        updated_at: now(),
        upload: out.get("upload").and_then(Value::as_u64).unwrap_or(0),
        download: out.get("download").and_then(Value::as_u64).unwrap_or(0),
        total: out.get("total").and_then(Value::as_u64).unwrap_or(0),
        expire: out.get("expire").and_then(Value::as_i64).unwrap_or(0),
        proxies: profile.proxies,
        groups: profile.groups,
        rules: profile.rules,
        plugin_id: Some(plugin.id),
        plugin_account: Some(account_id),
    };
    state.store.put(item.clone(), &profile.yaml)?;
    state.store.set_active(Some(&item.id))?;
    Ok(item)
}

#[tauri::command]
pub async fn plugin_edit_profile(
    state: State<'_, AppState>,
    id: String,
    form: Value,
) -> Result<Subscription, String> {
    let (existing, existing_body) = {
        let _guard = state.profile_lock.lock().unwrap();
        let existing = state
            .store
            .list()
            .0
            .into_iter()
            .find(|item| item.id == id)
            .ok_or("配置不存在")?;
        let body = state.store.body(&id).ok_or("无法读取配置文件")?;
        (existing, body)
    };
    let pid = existing.plugin_id.as_deref().ok_or("不是插件托管的配置")?;
    let plugin_opt = plugins::find_plugin(pid);
    let has_edit_hook = plugin_opt
        .as_ref()
        .is_some_and(|p| p.enabled && p.hooks.iter().any(|h| h == "onEdit"));

    let (next_name, next_yaml) = if has_edit_hook {
        let plugin = plugin_opt.unwrap();
        let out = execute_hook(
            &plugin,
            "onEdit",
            json!({
                "accountId": existing.plugin_account,
                "name": existing.name,
                "form": form
            }),
            state.current_mixed_port(),
            Duration::from_secs(30),
            None,
        )
        .await?;
        let custom_name = out
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let custom_yaml = out
            .get("yaml")
            .and_then(Value::as_str)
            .map(str::to_string);
        (custom_name, custom_yaml)
    } else {
        let raw_name = form
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or(&existing.name);
        (Some(raw_name.to_string()), None)
    };

    let final_name = next_name.unwrap_or_else(|| existing.name.clone());
    if final_name.is_empty() || final_name.chars().count() > 80 {
        return Err("请填写 1–80 字的配置名称".into());
    }

    let (final_body, proxies, groups, rules) = if let Some(yaml_str) = next_yaml {
        let profile = subscription::parse(&yaml_str).map_err(|e| e.to_string())?;
        profile_tools::effective(&profile.yaml, &existing.overrides)?;
        (profile.yaml, profile.proxies, profile.groups, profile.rules)
    } else {
        (existing_body, existing.proxies, existing.groups, existing.rules)
    };

    let _guard = state.profile_lock.lock().unwrap();
    let updated = Subscription {
        name: final_name,
        proxies,
        groups,
        rules,
        ..existing
    };
    state.store.put(updated.clone(), &final_body)?;
    Ok(updated)
}

pub async fn run_plugin_refresh(
    state: &AppState,
    existing: &Subscription,
) -> Result<Subscription, String> {
    let plugin_id = existing.plugin_id.as_deref().ok_or("不是插件托管的配置")?;
    let plugin = require_plugin_source(plugin_id)?;
    let account_id = existing.plugin_account.clone().unwrap_or_default();
    let mixed_port = state.current_mixed_port();
    let out = execute_hook(
        &plugin,
        "onRefresh",
        Value::String(account_id),
        mixed_port,
        Duration::from_secs(60),
        None,
    )
    .await?;
    let yaml = out
        .get("yaml")
        .and_then(Value::as_str)
        .ok_or("插件未返回 yaml 配置")?;
    let profile = subscription::parse(yaml).map_err(|e| e.to_string())?;
    profile_tools::effective(&profile.yaml, &existing.overrides)?;

    let _guard = state.profile_lock.lock().unwrap();
    let updated = Subscription {
        name: out
            .get("name")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| existing.name.clone()),
        updated_at: now(),
        upload: out.get("upload").and_then(Value::as_u64).unwrap_or(existing.upload),
        download: out.get("download").and_then(Value::as_u64).unwrap_or(existing.download),
        total: out.get("total").and_then(Value::as_u64).unwrap_or(existing.total),
        expire: out.get("expire").and_then(Value::as_i64).unwrap_or(existing.expire),
        proxies: profile.proxies,
        groups: profile.groups,
        rules: profile.rules,
        ..existing.clone()
    };
    state.store.put(updated.clone(), &profile.yaml)?;
    Ok(updated)
}

const PROTECTED_KEYS: [&str; 19] = [
    "external-controller",
    "external-controller-tls",
    "external-controller-unix",
    "external-controller-pipe",
    "secret",
    "authentication",
    "mixed-port",
    "port",
    "socks-port",
    "redir-port",
    "tproxy-port",
    "tun",
    "allow-lan",
    "bind-address",
    "lan-allowed-ips",
    "lan-disallowed-ips",
    "listeners",
    "mode",
    "log-level",
];

pub fn run_config_build_hooks(map: &mut serde_yaml::Mapping) {
    let plugins = plugins::enabled_js_plugins_with_hook("onConfigBuild");
    if plugins.is_empty() {
        return;
    }
    for plugin in plugins {
        if !plugin.permissions.iter().any(|p| p == "config.transform") {
            continue;
        }
        let Ok(script) = plugins::read_plugin_script(&plugin) else {
            continue;
        };
        let mut safe_map = map.clone();
        for k in PROTECTED_KEYS {
            safe_map.remove(k);
        }
        let Ok(arg_json) = serde_json::to_value(&safe_map) else {
            continue;
        };
        let host_ctx = HostContext {
            plugin_id: plugin.id.clone(),
            manifest_id: plugin.manifest_id.clone(),
            permissions: plugin.permissions.clone(),
            allowed_hosts: plugin.allowed_hosts.clone(),
            mixed_port: 0,
            tokio_handle: None,
            app_handle: None,
        };
        let meta = json!({
            "pluginId": plugin.id,
            "manifestId": plugin.manifest_id,
            "version": plugin.version,
        });
        match run_hook_sync(&script, host_ctx, "onConfigBuild", arg_json, meta, 500_000) {
            Ok(Value::Object(obj)) => {
                for (k, v) in obj {
                    if PROTECTED_KEYS.contains(&k.as_str()) {
                        continue;
                    }
                    if let Ok(yv) = serde_yaml::to_value(v) {
                        map.insert(serde_yaml::Value::String(k), yv);
                    }
                }
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!("[plugin:{}] onConfigBuild failed: {err}", plugin.manifest_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn boa_crypto_and_yaml_sdk_round_trip() {
        let script = r#"
            function onLogin(form, ctx) {
                const ikm = nova.crypto.utf8ToBytes("pa_test_token");
                const key = nova.crypto.hkdfSha256(ikm, null, "entry-response", 32);
                const nonce = nova.crypto.randomBytes(12);
                const plainB64 = nova.crypto.utf8ToBytes(JSON.stringify({ config_version: 1, entry_server: "edge.example.com" }));
                const enc = nova.crypto.aes256GcmEncrypt(key, nonce, plainB64, "entry-response");
                const decB64 = nova.crypto.aes256GcmDecrypt(key, nonce, enc.ciphertext, enc.tag, "entry-response");
                const decObj = JSON.parse(nova.crypto.bytesToUtf8(decB64));
                const cfg = nova.yaml.parse("proxies:\n  - name: HK1\n    type: vless\n    server: 127.0.0.1\n    uuid: old\nproxy-groups:\n  - name: Main\n    type: select\n    proxies: [HK1]\n");
                cfg.proxies[0].server = decObj.entry_server;
                cfg.proxies[0].uuid = "11111111-1111-1111-1111-111111111111";
                const sha = nova.crypto.sha256Hex("hello");
                return {
                    name: "OKTest",
                    sha: sha,
                    yaml: nova.yaml.stringify(cfg),
                    server: cfg.proxies[0].server
                };
            }
        "#;
        let ctx = HostContext {
            plugin_id: "test-id".into(),
            manifest_id: "com.test.crypto".into(),
            permissions: vec!["crypto".into(), "profile.manage".into()],
            allowed_hosts: vec![],
            mixed_port: 0,
            tokio_handle: None,
            app_handle: None,
        };
        let res = run_hook_sync(script, ctx, "onLogin", json!({}), json!({}), 500_000).unwrap();
        assert_eq!(res["name"], "OKTest");
        assert_eq!(res["server"], "edge.example.com");
        assert_eq!(
            res["sha"],
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        let parsed = subscription::parse(res["yaml"].as_str().unwrap()).unwrap();
        assert_eq!(parsed.proxies, 1);
        assert!(parsed.yaml.contains("edge.example.com"));
        assert!(parsed.yaml.contains("11111111-1111-1111-1111-111111111111"));
    }

    #[test]
    fn boa_denies_http_without_permission() {
        let script = r#"
            function onLogin() {
                return nova.http.request({ url: "https://example.com" });
            }
        "#;
        let ctx = HostContext {
            plugin_id: "test-id".into(),
            manifest_id: "com.test.perm".into(),
            permissions: vec!["crypto".into()],
            allowed_hosts: vec![],
            mixed_port: 0,
            tokio_handle: None,
            app_handle: None,
        };
        let err = run_hook_sync(script, ctx, "onLogin", json!({}), json!({}), 100_000).unwrap_err();
        assert!(err.contains("network.http"), "unexpected err: {err}");
    }

    #[test]
    fn zip_manifest_package_parses_and_validates() {
        let manifest = json!({
            "id": "com.example.provider",
            "name": "示例服务商",
            "version": "1.0.0",
            "apiVersion": 1,
            "entry": "main.js",
            "permissions": ["network.http", "crypto", "secret.store", "profile.manage"],
            "hooks": ["onLogin", "onRefresh"],
            "profileSource": {
                "menuTitle": "示例服务商",
                "menuSummary": "账号登录",
                "fields": [
                    { "key": "email", "label": "邮箱", "kind": "text", "required": true },
                    { "key": "password", "label": "密码", "kind": "password", "required": true }
                ]
            }
        });
        let mut buf = Vec::new();
        {
            let mut zw = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("plugin.json", opts).unwrap();
            zw.write_all(manifest.to_string().as_bytes()).unwrap();
            zw.start_file("main.js", opts).unwrap();
            zw.write_all(b"function onLogin(f){ return { yaml: '' }; }").unwrap();
            zw.finish().unwrap();
        }
        let (parsed, script, _) = plugins::parse_zip_package(&buf).unwrap();
        assert_eq!(parsed.id, "com.example.provider");
        assert!(parsed.profile_source.is_some());
        assert!(script.contains("onLogin"));
    }

    #[test]
    fn host_whitelist_matches_exact_and_wildcard() {
        let allowed = vec!["*.provider.example".to_string(), "api.example.com".to_string()];
        assert!(host_allowed(&allowed, "live.provider.example"));
        assert!(host_allowed(&allowed, "API.EXAMPLE.COM"));
        assert!(!host_allowed(&allowed, "evil.com"));
        assert!(!host_allowed(&allowed, "fakeprovider.example"));
    }

    #[test]
    fn boa_js_value_to_json_handles_undefined_fields() {
        let script = r#"
            function onLogin() {
                const y = nova.yaml.stringify({ proxies: [], extra: undefined });
                return { ok: true, missing: undefined, nested: { a: 1, b: undefined }, yaml: y };
            }
        "#;
        let ctx = HostContext {
            plugin_id: "undef-test".into(),
            manifest_id: "com.test.undef".into(),
            permissions: vec![],
            allowed_hosts: vec![],
            mixed_port: 0,
            tokio_handle: None,
            app_handle: None,
        };
        let res = run_hook_sync(script, ctx, "onLogin", json!({}), json!({}), 100_000).unwrap();
        assert_eq!(res["ok"], true);
        assert!(res.get("missing").is_none());
        assert_eq!(res["nested"]["a"], 1);
        assert!(res["nested"].get("b").is_none());
    }

    #[test]
    fn boa_ecdsa_p256_and_sealed_box_round_trip() {
        let script = r#"
            function onLogin(arg) {
                const p256 = nova.crypto.ecdsaP256Generate();
                const msgB64 = nova.crypto.utf8ToBytes("header.payload");
                const sigB64 = nova.crypto.ecdsaP256Sign(p256.privateKeyPkcs8, msgB64);
                const x25519 = nova.crypto.x25519Generate();
                return { p256: p256, sigB64: sigB64, x25519: x25519 };
            }
        "#;
        let ctx = HostContext {
            plugin_id: "crypto-ext-test".into(),
            manifest_id: "com.test.crypto.ext".into(),
            permissions: vec!["crypto".into()],
            allowed_hosts: vec![],
            mixed_port: 0,
            tokio_handle: None,
            app_handle: None,
        };
        let res = run_hook_sync(script, ctx.clone(), "onLogin", json!({}), json!({}), 200_000)
            .unwrap();
        let x_bytes = URL_SAFE_NO_PAD
            .decode(res["p256"]["x"].as_str().unwrap())
            .unwrap();
        let y_bytes = URL_SAFE_NO_PAD
            .decode(res["p256"]["y"].as_str().unwrap())
            .unwrap();
        assert_eq!(x_bytes.len(), 32);
        assert_eq!(y_bytes.len(), 32);

        let sig_bytes = STANDARD.decode(res["sigB64"].as_str().unwrap()).unwrap();
        assert_eq!(sig_bytes.len(), 64);

        let mut pub_uncompressed = Vec::with_capacity(65);
        pub_uncompressed.push(0x04);
        pub_uncompressed.extend_from_slice(&x_bytes);
        pub_uncompressed.extend_from_slice(&y_bytes);
        UnparsedPublicKey::new(
            &ring::signature::ECDSA_P256_SHA256_FIXED,
            &pub_uncompressed,
        )
        .verify(b"header.payload", &sig_bytes)
        .expect("ES256 signature must verify");

        let x25519_sk_b64 = res["x25519"]["secretKey"].as_str().unwrap().to_string();
        let x25519_pk_bytes: [u8; 32] = STANDARD
            .decode(res["x25519"]["publicKey"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let pk = crypto_box::PublicKey::from(x25519_pk_bytes);
        let mut rng = crypto_box::aead::OsRng;
        let sealed = pk.seal(&mut rng, b"hello sealed box").unwrap();

        let open_script = r#"
            function openBox(arg) {
                const pt = nova.crypto.sealedBoxOpen(arg.sk, arg.ct);
                return { text: nova.crypto.bytesToUtf8(pt) };
            }
        "#;
        let opened = run_hook_sync(
            open_script,
            ctx,
            "openBox",
            json!({ "sk": x25519_sk_b64, "ct": STANDARD.encode(&sealed) }),
            json!({}),
            200_000,
        )
        .unwrap();
        assert_eq!(opened["text"], "hello sealed box");
    }

}
