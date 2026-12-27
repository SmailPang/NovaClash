//! Two-stage exit/local IP detection and multi-source IP quality scoring.
//!
//! Stage 1 (`ip_detect`) mirrors FlClash's concurrent outbound IP probe sources
//! to show the IP, country flag, and fallback ISP immediately.
//! Stage 2 (`ip_quality`) mirrors FlClash's multi-source scoring waves
//! (ipLocate / ipQuery / proxyCheck, falling back to ip-api / ipapi.is / ident.me)
//! to classify residential vs datacenter and purity accurately.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tauri::State;

use crate::AppState;

const QUALITY_CACHE_TTL: Duration = Duration::from_secs(30 * 60);

fn quality_cache() -> &'static Mutex<HashMap<String, (Instant, Value)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Value)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn cache_get(ip: &str) -> Option<Value> {
    let mut map = quality_cache().lock().unwrap();
    if let Some((stored_at, val)) = map.get(ip) {
        if stored_at.elapsed() < QUALITY_CACHE_TTL {
            return Some(val.clone());
        }
        map.remove(ip);
    }
    None
}

fn cache_put(ip: String, val: Value) {
    let mut map = quality_cache().lock().unwrap();
    if map.len() > 256 {
        map.retain(|_, (ts, _)| ts.elapsed() < QUALITY_CACHE_TTL);
    }
    map.insert(ip, (Instant::now(), val));
}

fn build_client(
    use_proxy: bool,
    mixed_port: u16,
    connect_secs: u64,
    timeout_ms: u64,
) -> Result<reqwest::Client, String> {
    let mut builder = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(connect_secs))
        .timeout(Duration::from_millis(timeout_ms))
        .user_agent(concat!("NovaClash/", env!("CARGO_PKG_VERSION")));
    if use_proxy {
        let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{mixed_port}"))
            .map_err(|_| "代理地址无效".to_string())?;
        builder = builder.proxy(proxy);
    } else {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|_| "网络组件不可用".to_string())
}

fn ensure_proxy_ready(state: &AppState, use_proxy: bool) -> Result<u16, String> {
    let mixed_port = state.current_mixed_port();
    if use_proxy {
        let core_running = state.kernel.lock().unwrap().status().core_running;
        if !core_running || mixed_port == 0 {
            return Err("内核未就绪".to_string());
        }
    }
    Ok(mixed_port)
}

fn strip_asn_prefix(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("AS") {
        if let Some((digits, org)) = rest.split_once(' ') {
            if !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()) {
                return org.trim().to_string();
            }
        }
    }
    trimmed.to_string()
}

fn detect_result(ip: &str, country_code: &str, provider: &str) -> Option<Value> {
    let ip = ip.trim();
    if ip.is_empty() || ip.parse::<IpAddr>().is_err() {
        return None;
    }
    let cc = country_code.trim().to_ascii_uppercase();
    let cc = if cc.is_empty() { "UN" } else { cc.as_str() };
    Some(json!({
        "ip": ip,
        "countryCode": cc,
        "provider": provider.trim(),
    }))
}

fn parse_cloudflare_trace(body: &str) -> Option<Value> {
    let mut ip = "";
    let mut loc = "";
    for line in body.lines() {
        if let Some((k, v)) = line.split_once('=') {
            match k.trim() {
                "ip" => ip = v.trim(),
                "loc" => loc = v.trim(),
                _ => {}
            }
        }
    }
    detect_result(ip, loc, "")
}

fn parse_ipsb(v: &Value) -> Option<Value> {
    let ip = v.get("ip").and_then(Value::as_str)?;
    let cc = v.get("country_code").and_then(Value::as_str).unwrap_or("");
    let provider = v
        .get("isp")
        .and_then(Value::as_str)
        .or_else(|| v.get("organization").and_then(Value::as_str))
        .or_else(|| v.get("asn_organization").and_then(Value::as_str))
        .unwrap_or("");
    detect_result(ip, cc, provider)
}

fn parse_ipinfo(v: &Value) -> Option<Value> {
    let ip = v.get("ip").and_then(Value::as_str)?;
    let cc = v.get("country").and_then(Value::as_str).unwrap_or("");
    let provider = v
        .get("org")
        .and_then(Value::as_str)
        .map(strip_asn_prefix)
        .unwrap_or_default();
    detect_result(ip, cc, &provider)
}

fn parse_ipwhois(v: &Value) -> Option<Value> {
    if v.get("success").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    let ip = v.get("ip").and_then(Value::as_str)?;
    let cc = v.get("country_code").and_then(Value::as_str).unwrap_or("");
    let conn = v.get("connection");
    let provider = conn
        .and_then(|c| c.get("isp"))
        .and_then(Value::as_str)
        .or_else(|| conn.and_then(|c| c.get("org")).and_then(Value::as_str))
        .unwrap_or("");
    detect_result(ip, cc, provider)
}

fn parse_geojs(v: &Value) -> Option<Value> {
    let ip = v.get("ip").and_then(Value::as_str)?;
    let cc = v.get("country_code").and_then(Value::as_str).unwrap_or("");
    let provider = v
        .get("organization_name")
        .and_then(Value::as_str)
        .or_else(|| v.get("organization").and_then(Value::as_str))
        .unwrap_or("");
    detect_result(ip, cc, provider)
}

fn parse_ipquery_detect(v: &Value) -> Option<Value> {
    let ip = v.get("ip").and_then(Value::as_str)?;
    let cc = v
        .get("location")
        .and_then(|l| l.get("country_code"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let isp = v.get("isp");
    let provider = isp
        .and_then(|i| i.get("org"))
        .and_then(Value::as_str)
        .or_else(|| isp.and_then(|i| i.get("isp")).and_then(Value::as_str))
        .unwrap_or("");
    detect_result(ip, cc, provider)
}

fn parse_identme_detect(v: &Value) -> Option<Value> {
    let ip = v.get("ip").and_then(Value::as_str)?;
    let cc = v.get("cc").and_then(Value::as_str).unwrap_or("");
    let provider = v.get("aso").and_then(Value::as_str).unwrap_or("");
    detect_result(ip, cc, provider)
}

fn parse_ipapi_detect(v: &Value) -> Option<Value> {
    if v.get("status").and_then(Value::as_str) != Some("success") {
        return None;
    }
    let ip = v.get("query").and_then(Value::as_str)?;
    let cc = v.get("countryCode").and_then(Value::as_str).unwrap_or("");
    let provider = v
        .get("isp")
        .and_then(Value::as_str)
        .or_else(|| v.get("org").and_then(Value::as_str))
        .unwrap_or("");
    detect_result(ip, cc, provider)
}

async fn fetch_json(client: &reqwest::Client, url: &str) -> Option<Value> {
    client
        .get(url)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .json::<Value>()
        .await
        .ok()
}

async fn fetch_text(client: &reqwest::Client, url: &str) -> Option<String> {
    client
        .get(url)
        .send()
        .await
        .ok()?
        .error_for_status()
        .ok()?
        .text()
        .await
        .ok()
}

async fn detect_exit_ip(client: &reqwest::Client) -> Option<Value> {
    let mut set = tokio::task::JoinSet::new();

    macro_rules! spawn_json {
        ($url:expr, $parser:expr) => {{
            let c = client.clone();
            set.spawn(async move {
                let v = fetch_json(&c, $url).await?;
                $parser(&v)
            });
        }};
    }

    {
        let c = client.clone();
        set.spawn(async move {
            let text = fetch_text(&c, "https://www.cloudflare.com/cdn-cgi/trace").await?;
            parse_cloudflare_trace(&text)
        });
    }
    spawn_json!("https://api.ip.sb/geoip", parse_ipsb);
    spawn_json!("https://ipinfo.io/json", parse_ipinfo);
    spawn_json!("https://ipwho.is/", parse_ipwhois);
    spawn_json!("https://get.geojs.io/v1/ip/geo.json", parse_geojs);
    spawn_json!("https://api.ipquery.io/?format=json", parse_ipquery_detect);
    spawn_json!("https://ident.me/json", parse_identme_detect);
    spawn_json!(
        "http://ip-api.com/json/?fields=status,countryCode,isp,org,query",
        parse_ipapi_detect
    );

    while let Some(res) = set.join_next().await {
        if let Ok(Some(info)) = res {
            set.abort_all();
            return Some(info);
        }
    }
    None
}

// ---------- Stage 2: FlClash multi-source IP quality scoring ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum IpType {
    Residential,
    Mobile,
    Business,
    Hosting,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SourceReport {
    vpn: Option<bool>,
    proxy: Option<bool>,
    tor: Option<bool>,
    abuser: Option<bool>,
}

impl SourceReport {
    fn is_empty(&self) -> bool {
        self.vpn.is_none() && self.proxy.is_none() && self.tor.is_none() && self.abuser.is_none()
    }
}

#[derive(Clone, Debug)]
struct QualityAnswer {
    report: SourceReport,
    ip_type: Option<IpType>,
    assumes_residential: bool,
    organization: Option<String>,
}

fn non_empty_str(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn bool_flag(v: Option<&Value>) -> bool {
    v.and_then(Value::as_bool) == Some(true)
}

fn reported_bool(v: Option<&Value>) -> Option<bool> {
    v.and_then(Value::as_bool)
}

fn declared_type(v: Option<&Value>) -> Option<IpType> {
    match v.and_then(Value::as_str)? {
        "isp" => Some(IpType::Residential),
        "business" | "education" | "government" | "banking" => Some(IpType::Business),
        "hosting" => Some(IpType::Hosting),
        _ => None,
    }
}

fn pick_type(hosting: bool, mobile: bool, declared: Option<IpType>) -> Option<IpType> {
    if hosting || declared == Some(IpType::Hosting) {
        return Some(IpType::Hosting);
    }
    if mobile {
        return Some(IpType::Mobile);
    }
    declared
}

fn make_answer(
    report: SourceReport,
    ip_type: Option<IpType>,
    assumes_residential: bool,
    organization: Option<String>,
) -> Option<QualityAnswer> {
    if ip_type.is_none() && !assumes_residential && report.is_empty() {
        return None;
    }
    Some(QualityAnswer {
        report,
        ip_type,
        assumes_residential,
        organization,
    })
}

fn parse_iplocate_quality(json: &Value) -> Option<QualityAnswer> {
    let privacy = json.get("privacy");
    let company = json.get("company");
    let asn = json.get("asn");
    let report = SourceReport {
        vpn: reported_bool(privacy.and_then(|p| p.get("is_vpn"))),
        proxy: reported_bool(privacy.and_then(|p| p.get("is_proxy"))),
        tor: reported_bool(privacy.and_then(|p| p.get("is_tor"))),
        abuser: reported_bool(privacy.and_then(|p| p.get("is_abuser"))),
    };
    let ip_type = pick_type(
        bool_flag(privacy.and_then(|p| p.get("is_hosting"))),
        false,
        declared_type(company.and_then(|c| c.get("type")))
            .or_else(|| declared_type(asn.and_then(|a| a.get("type")))),
    );
    let org = non_empty_str(company.and_then(|c| c.get("name")))
        .or_else(|| non_empty_str(asn.and_then(|a| a.get("name"))));
    make_answer(report, ip_type, false, org)
}

fn parse_ipquery_quality(json: &Value) -> Option<QualityAnswer> {
    let risk = json.get("risk")?.as_object()?;
    let isp = json.get("isp");
    let report = SourceReport {
        vpn: reported_bool(risk.get("is_vpn")),
        proxy: reported_bool(risk.get("is_proxy")),
        tor: reported_bool(risk.get("is_tor")),
        abuser: None,
    };
    let ip_type = pick_type(
        bool_flag(risk.get("is_datacenter")),
        bool_flag(risk.get("is_mobile")),
        None,
    );
    let org = non_empty_str(isp.and_then(|i| i.get("org")))
        .or_else(|| non_empty_str(isp.and_then(|i| i.get("isp"))));
    make_answer(report, ip_type, true, org)
}

fn parse_proxycheck_quality(ip: &str, json: &Value) -> Option<QualityAnswer> {
    let status = json.get("status").and_then(Value::as_str)?;
    if status != "ok" && status != "warning" {
        return None;
    }
    let result = json.get(ip)?;
    let network = result.get("network");
    let detections = result.get("detections");
    let network_type = network.and_then(|n| n.get("type")).and_then(Value::as_str);
    let compromised = reported_bool(detections.and_then(|d| d.get("compromised")));
    let scraper = reported_bool(detections.and_then(|d| d.get("scraper")));
    let abuser = match (compromised, scraper) {
        (None, None) => None,
        (c, s) => Some(c == Some(true) || s == Some(true)),
    };
    let report = SourceReport {
        vpn: reported_bool(detections.and_then(|d| d.get("vpn"))),
        proxy: reported_bool(detections.and_then(|d| d.get("proxy"))),
        tor: reported_bool(detections.and_then(|d| d.get("tor"))),
        abuser,
    };
    let ip_type = pick_type(
        bool_flag(detections.and_then(|d| d.get("hosting"))) || network_type == Some("Hosting"),
        network_type == Some("Wireless"),
        match network_type {
            Some("Residential") => Some(IpType::Residential),
            Some("Business") => Some(IpType::Business),
            _ => None,
        },
    );
    let org = non_empty_str(network.and_then(|n| n.get("organisation")))
        .or_else(|| non_empty_str(network.and_then(|n| n.get("provider"))));
    make_answer(report, ip_type, false, org)
}

fn parse_ipapi_quality(json: &Value) -> Option<QualityAnswer> {
    if json.get("status").and_then(Value::as_str) != Some("success") {
        return None;
    }
    let report = SourceReport {
        vpn: None,
        proxy: reported_bool(json.get("proxy")),
        tor: None,
        abuser: None,
    };
    let ip_type = pick_type(
        bool_flag(json.get("hosting")),
        bool_flag(json.get("mobile")),
        None,
    );
    let org = non_empty_str(json.get("org")).or_else(|| non_empty_str(json.get("isp")));
    make_answer(report, ip_type, true, org)
}

fn parse_ipapi_is_quality(json: &Value) -> Option<QualityAnswer> {
    let company = json.get("company");
    let asn = json.get("asn");
    let report = SourceReport {
        vpn: reported_bool(json.get("is_vpn")),
        proxy: reported_bool(json.get("is_proxy")),
        tor: reported_bool(json.get("is_tor")),
        abuser: reported_bool(json.get("is_abuser")),
    };
    let ip_type = pick_type(
        bool_flag(json.get("is_datacenter")),
        bool_flag(json.get("is_mobile")),
        declared_type(company.and_then(|c| c.get("type")))
            .or_else(|| declared_type(asn.and_then(|a| a.get("type")))),
    );
    let org = non_empty_str(company.and_then(|c| c.get("name")))
        .or_else(|| non_empty_str(asn.and_then(|a| a.get("org"))));
    make_answer(report, ip_type, false, org)
}

fn parse_identme_quality(ip: &str, json: &Value) -> Option<QualityAnswer> {
    if json.get("ip").and_then(Value::as_str) != Some(ip) {
        return None;
    }
    let ip_type = declared_type(json.get("type"));
    let org = non_empty_str(json.get("aso"));
    make_answer(SourceReport::default(), ip_type, false, org)
}

fn is_datacenter_keyword(provider: &str) -> bool {
    let lower = provider.to_ascii_lowercase();
    [
        "cloud",
        "hosting",
        "server",
        "datacenter",
        "data center",
        "vps",
        "ovh",
        "digitalocean",
        "amazon",
        "aws",
        "google",
        "microsoft",
        "azure",
        "alibaba",
        "aliyun",
        "tencent",
        "vultr",
        "linode",
        "hetzner",
        "choopa",
        "m247",
        "zenlayer",
        "xtom",
        "dmit",
        "bandwagon",
        "akari",
        "cloudflare",
        "fastly",
        "oracle",
        "contabo",
        "cogent",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn tally(answers: &[QualityAnswer], f: fn(&SourceReport) -> Option<bool>) -> (usize, usize) {
    let mut hits = 0usize;
    let mut reporters = 0usize;
    for a in answers {
        if let Some(val) = f(&a.report) {
            reporters += 1;
            if val {
                hits += 1;
            }
        }
    }
    (hits, reporters)
}

fn merge_quality(ip: &str, answers: &[QualityAnswer]) -> Option<Value> {
    let stated: Vec<IpType> = answers.iter().filter_map(|a| a.ip_type).collect();
    let ip_type = if stated.contains(&IpType::Hosting) {
        IpType::Hosting
    } else if stated.contains(&IpType::Mobile) {
        IpType::Mobile
    } else if let Some(&first) = stated.first() {
        first
    } else if answers.iter().any(|a| a.assumes_residential) {
        IpType::Residential
    } else {
        return None;
    };

    let provider = answers
        .iter()
        .find_map(|a| a.organization.as_deref())
        .unwrap_or("")
        .to_string();

    let (vpn_hits, vpn_rep) = tally(answers, |r| r.vpn);
    let (proxy_hits, proxy_rep) = tally(answers, |r| r.proxy);
    let (tor_hits, _) = tally(answers, |r| r.tor);
    let (abuser_hits, _) = tally(answers, |r| r.abuser);

    let checked = answers
        .iter()
        .any(|a| a.report.vpn.is_some() && a.report.proxy.is_some() && a.report.tor.is_some());

    let score = if checked {
        let mut deduction = match ip_type {
            IpType::Residential | IpType::Mobile => 0,
            IpType::Business => 10,
            IpType::Hosting => 25,
        };
        if vpn_hits > 0 && vpn_rep > 0 {
            deduction += ((15.0 * vpn_hits as f64) / vpn_rep as f64).round() as i32;
        }
        if proxy_hits > 0 && proxy_rep > 0 {
            deduction += ((20.0 * proxy_hits as f64) / proxy_rep as f64).round() as i32;
        }
        if tor_hits > 0 {
            deduction += 70;
        }
        if abuser_hits > 0 {
            deduction += 55;
        }
        Some((100 - deduction).max(0))
    } else {
        None
    };

    let ip_type_label = if ip_type == IpType::Hosting
        || (ip_type == IpType::Business && is_datacenter_keyword(&provider))
    {
        "机房"
    } else {
        "住宅"
    };

    let purity_label = if ip_type_label == "住宅" {
        let clean = match score {
            Some(s) => s >= 80 && proxy_hits == 0 && tor_hits == 0 && abuser_hits == 0,
            None => proxy_hits == 0 && vpn_hits == 0 && tor_hits == 0 && abuser_hits == 0,
        };
        if clean { "优质" } else { "普通" }
    } else {
        "普通"
    };

    Some(json!({
        "ip": ip,
        "ipType": ip_type_label,
        "purity": purity_label,
        "provider": provider,
        "score": score,
    }))
}

async fn resolve_quality(client: &reqwest::Client, ip: &str) -> Result<Value, String> {
    if let Some(cached) = cache_get(ip) {
        return Ok(cached);
    }

    let url_iplocate = format!("https://iplocate.io/api/lookup/{ip}");
    let url_ipquery = format!("https://api.ipquery.io/{ip}?format=json");
    let url_proxycheck = format!("https://proxycheck.io/v3/{ip}");

    let mut wave1_set = tokio::task::JoinSet::new();
    {
        let c = client.clone();
        let u = url_iplocate;
        wave1_set.spawn(async move {
            (0usize, fetch_json(&c, &u).await.and_then(|v| parse_iplocate_quality(&v)))
        });
    }
    {
        let c = client.clone();
        let u = url_ipquery;
        wave1_set.spawn(async move {
            (1usize, fetch_json(&c, &u).await.and_then(|v| parse_ipquery_quality(&v)))
        });
    }
    {
        let c = client.clone();
        let u = url_proxycheck;
        let ip_owned = ip.to_string();
        wave1_set.spawn(async move {
            (2usize, fetch_json(&c, &u).await.and_then(|v| parse_proxycheck_quality(&ip_owned, &v)))
        });
    }
    let mut wave1 = Vec::with_capacity(3);
    while let Some(res) = wave1_set.join_next().await {
        if let Ok((idx, Some(ans))) = res {
            wave1.push((idx, ans));
        }
    }
    wave1.sort_by_key(|(idx, _)| *idx);

    let mut answers = Vec::with_capacity(6);
    for (_, ans) in wave1 {
        answers.push(ans);
    }

    if let Some(merged) = merge_quality(ip, &answers) {
        cache_put(ip.to_string(), merged.clone());
        return Ok(merged);
    }

    let url_ipapi = format!(
        "http://ip-api.com/json/{ip}?fields=status,isp,org,as,mobile,proxy,hosting"
    );
    let url_ipapi_is = format!("https://api.ipapi.is/?q={ip}");
    let url_identme = "https://ident.me/json";

    let mut wave2_set = tokio::task::JoinSet::new();
    {
        let c = client.clone();
        let u = url_ipapi;
        wave2_set.spawn(async move {
            (0usize, fetch_json(&c, &u).await.and_then(|v| parse_ipapi_quality(&v)))
        });
    }
    {
        let c = client.clone();
        let u = url_ipapi_is;
        wave2_set.spawn(async move {
            (1usize, fetch_json(&c, &u).await.and_then(|v| parse_ipapi_is_quality(&v)))
        });
    }
    {
        let c = client.clone();
        let ip_owned = ip.to_string();
        wave2_set.spawn(async move {
            (2usize, fetch_json(&c, url_identme).await.and_then(|v| parse_identme_quality(&ip_owned, &v)))
        });
    }
    let mut wave2 = Vec::with_capacity(3);
    while let Some(res) = wave2_set.join_next().await {
        if let Ok((idx, Some(ans))) = res {
            wave2.push((idx, ans));
        }
    }
    wave2.sort_by_key(|(idx, _)| *idx);

    for (_, ans) in wave2 {
        answers.push(ans);
    }

    if let Some(merged) = merge_quality(ip, &answers) {
        cache_put(ip.to_string(), merged.clone());
        return Ok(merged);
    }

    Err("无法获取 IP 质量评分".to_string())
}

#[tauri::command]
pub async fn ip_detect(state: State<'_, AppState>, use_proxy: bool) -> Result<Value, String> {
    let mixed_port = ensure_proxy_ready(&state, use_proxy)?;
    let (connect_secs, timeout_ms) = if use_proxy { (5, 6000) } else { (4, 5000) };
    let client = build_client(use_proxy, mixed_port, connect_secs, timeout_ms)?;
    detect_exit_ip(&client)
        .await
        .ok_or_else(|| "无法检测 IP 信息，请检查网络连接".to_string())
}

#[tauri::command]
pub async fn ip_quality(
    state: State<'_, AppState>,
    ip: String,
    use_proxy: bool,
) -> Result<Value, String> {
    let parsed_ip: IpAddr = ip
        .trim()
        .parse()
        .map_err(|_| "IP 地址格式无效".to_string())?;
    let normalized = parsed_ip.to_string();
    if let Some(cached) = cache_get(&normalized) {
        return Ok(cached);
    }
    let mixed_port = ensure_proxy_ready(&state, use_proxy)?;
    let client = build_client(use_proxy, mixed_port, 4, 4500)?;
    resolve_quality(&client, &normalized).await
}

#[tauri::command]
pub async fn ip_info(state: State<'_, AppState>, use_proxy: bool) -> Result<Value, String> {
    let mixed_port = ensure_proxy_ready(&state, use_proxy)?;
    let (connect_secs, timeout_ms) = if use_proxy { (5, 6000) } else { (4, 5000) };
    let client = build_client(use_proxy, mixed_port, connect_secs, timeout_ms)?;
    let detected = detect_exit_ip(&client)
        .await
        .ok_or_else(|| "无法检测 IP 信息，请检查网络连接".to_string())?;
    let ip = detected
        .get("ip")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let cc = detected
        .get("countryCode")
        .and_then(Value::as_str)
        .unwrap_or("UN")
        .to_string();
    let fallback_provider = detected
        .get("provider")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let q_client = build_client(use_proxy, mixed_port, 4, 4500)?;
    let (ip_type, purity, provider, score) = match resolve_quality(&q_client, &ip).await {
        Ok(q) => {
            let p = q
                .get("provider")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .unwrap_or(&fallback_provider)
                .to_string();
            (
                q.get("ipType").and_then(Value::as_str).unwrap_or("住宅").to_string(),
                q.get("purity").and_then(Value::as_str).unwrap_or("普通").to_string(),
                p,
                q.get("score").cloned().unwrap_or(Value::Null),
            )
        }
        Err(_) => ("住宅".to_string(), "普通".to_string(), fallback_provider, Value::Null),
    };
    Ok(json!({
        "ip": ip,
        "countryCode": cc,
        "ipType": ip_type,
        "purity": purity,
        "provider": if provider.is_empty() { "未知提供商".to_string() } else { provider },
        "score": score,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cloudflare_trace() {
        let body = "fl=966f32\nip=218.33.109.131\nloc=JP\ntls=TLSv1.3\n";
        let res = parse_cloudflare_trace(body).unwrap();
        assert_eq!(res["ip"], "218.33.109.131");
        assert_eq!(res["countryCode"], "JP");
    }

    #[test]
    fn scores_live_datacenter_ip_as_hosting_normal() {
        let iplocate = json!({
            "ip": "218.33.109.131",
            "asn": { "name": "BACK WAVES LIMITED", "type": "isp" },
            "privacy": { "is_hosting": true, "is_vpn": false, "is_proxy": false, "is_tor": false, "is_abuser": false },
            "company": { "name": "BACK WAVES LIMITED - JP", "type": "hosting" }
        });
        let ipquery = json!({
            "ip": "218.33.109.131",
            "isp": { "org": "BACK WAVES LIMITED", "isp": "BACK WAVES LIMITED" },
            "risk": { "is_mobile": false, "is_vpn": false, "is_tor": false, "is_proxy": false, "is_datacenter": true }
        });
        let proxycheck = json!({
            "status": "ok",
            "218.33.109.131": {
                "network": { "organisation": "Back Waves Limited", "type": "Hosting" },
                "detections": { "proxy": false, "vpn": false, "compromised": false, "scraper": false, "tor": false, "hosting": true }
            }
        });
        let answers = vec![
            parse_iplocate_quality(&iplocate).unwrap(),
            parse_ipquery_quality(&ipquery).unwrap(),
            parse_proxycheck_quality("218.33.109.131", &proxycheck).unwrap(),
        ];
        let merged = merge_quality("218.33.109.131", &answers).unwrap();
        assert_eq!(merged["ipType"], "机房");
        assert_eq!(merged["purity"], "普通");
        assert_eq!(merged["score"], 75);
        assert_eq!(merged["provider"], "BACK WAVES LIMITED - JP");
    }

    #[test]
    fn scores_china_telecom_residential_ip_as_clean() {
        let iplocate = json!({
            "ip": "113.110.1.1",
            "asn": { "name": "China Telecom", "type": "isp" },
            "privacy": { "is_hosting": false, "is_vpn": false, "is_proxy": false, "is_tor": false, "is_abuser": false },
            "company": { "name": "CHINANET Guangdong province network", "type": "isp" }
        });
        let ipquery = json!({
            "ip": "113.110.1.1",
            "isp": { "org": "CHINATELECOM Guangdong province Zhongshan 5G network" },
            "risk": { "is_mobile": false, "is_vpn": false, "is_tor": false, "is_proxy": false, "is_datacenter": false }
        });
        let proxycheck = json!({
            "status": "ok",
            "113.110.1.1": {
                "network": { "organisation": "Chinanet GD", "type": "Business" },
                "detections": { "proxy": false, "vpn": false, "compromised": false, "scraper": false, "tor": false, "hosting": false }
            }
        });
        let answers = vec![
            parse_iplocate_quality(&iplocate).unwrap(),
            parse_ipquery_quality(&ipquery).unwrap(),
            parse_proxycheck_quality("113.110.1.1", &proxycheck).unwrap(),
        ];
        let merged = merge_quality("113.110.1.1", &answers).unwrap();
        assert_eq!(merged["ipType"], "住宅");
        assert_eq!(merged["purity"], "优质");
        assert_eq!(merged["score"], 100);
    }

    #[test]
    fn flagged_residential_proxy_is_normal_not_premium() {
        let ipapi = json!({
            "status": "success",
            "isp": "China Telecom",
            "org": "Chinanet",
            "hosting": false,
            "mobile": false,
            "proxy": true
        });
        let answers = vec![parse_ipapi_quality(&ipapi).unwrap()];
        let merged = merge_quality("1.2.3.4", &answers).unwrap();
        assert_eq!(merged["ipType"], "住宅");
        assert_eq!(merged["purity"], "普通");
    }

    #[test]
    fn parses_ipapi_is_and_identme_fallbacks() {
        let ipapi_is = json!({
            "is_datacenter": true,
            "is_mobile": false,
            "is_vpn": true,
            "is_proxy": false,
            "is_tor": false,
            "is_abuser": false,
            "company": { "name": "CloudProvider", "type": "hosting" }
        });
        let ans = parse_ipapi_is_quality(&ipapi_is).unwrap();
        assert_eq!(ans.ip_type, Some(IpType::Hosting));
        assert_eq!(ans.report.vpn, Some(true));

        let identme = json!({ "ip": "8.8.8.8", "type": "hosting", "aso": "Google LLC" });
        assert!(parse_identme_quality("1.1.1.1", &identme).is_none());
        let ans2 = parse_identme_quality("8.8.8.8", &identme).unwrap();
        assert_eq!(ans2.ip_type, Some(IpType::Hosting));
        assert_eq!(ans2.organization.as_deref(), Some("Google LLC"));
    }
}
