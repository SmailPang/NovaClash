//! Engine settings, persisted so a restart does not move the ports.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::kernel::data_dir;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub mixed_port: u16,
    pub controller_port: u16,
    pub secret: String,
    pub mode: String,
    #[serde(default = "default_log_level")]
    pub log_level: String,
    #[serde(default)]
    pub system_proxy: bool,
    #[serde(default)]
    pub tun: bool,
    #[serde(default)]
    pub auto_launch: bool,
    pub close_to_tray: bool,
    pub start_in_tray: bool,
    pub auto_run: bool,
    pub delay_timeout: u32,
    pub close_on_switch: bool,
    pub network: Network,
    #[serde(default)]
    pub close_connections_on_stop: bool,
    #[serde(default)]
    pub extra: serde_json::Map<String, serde_json::Value>,
}

fn default_log_level() -> String {
    "info".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mixed_port: 7890,
            controller_port: 47891,
            secret: random_secret(),
            mode: "rule".to_string(),
            log_level: default_log_level(),
            system_proxy: true,
            tun: false,
            auto_launch: false,
            close_to_tray: true,
            start_in_tray: false,
            auto_run: false,
            delay_timeout: 4000,
            close_on_switch: false,
            network: Network::default(),
            close_connections_on_stop: true,
            extra: serde_json::Map::new(),
        }
    }
}

impl Settings {
    pub fn extra_str(&self, key: &str) -> Option<&str> {
        self.extra.get(key)?.as_str().map(str::trim).filter(|s| !s.is_empty())
    }

    pub fn extra_bool(&self, key: &str, default: bool) -> bool {
        match self.extra.get(key) {
            Some(v) => v.as_bool().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(default),
            None => default,
        }
    }

    pub fn extra_u64(&self, key: &str) -> Option<u64> {
        let v = self.extra.get(key)?;
        v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    }

    pub fn extra_lines(&self, key: &str) -> Vec<String> {
        let Some(s) = self.extra_str(key) else { return Vec::new(); };
        s.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_string)
            .collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Network {
    pub hosts: std::collections::BTreeMap<String, std::net::IpAddr>,
    pub process_mode: String,
    pub share_lan: bool,
    pub lan_clients: Vec<std::net::Ipv4Addr>,
    pub ipv6: bool,
    pub dns: String,
    pub servers: Vec<String>,
    pub policies: std::collections::BTreeMap<String, String>,
    pub stack: String,
    pub mtu: Option<u16>,
    pub strict_route: bool,
}

impl Default for Network {
    fn default() -> Self {
        Self { hosts: Default::default(), process_mode: "profile".into(), share_lan:false, lan_clients:vec![], ipv6: false, dns: "profile".into(), servers: vec![], policies: Default::default(), stack: "gvisor".into(), mtu: None, strict_route: false }
    }
}

fn valid_upstream(value: &str) -> bool {
    use std::net::IpAddr;
    if let Ok(ip) = value.parse::<IpAddr>() { return !ip.is_unspecified() && !ip.is_multicast(); }
    if value.len() > 512 || value.contains(['@', '#', '?', '\\', ',']) || value.chars().any(char::is_whitespace) { return false; }
    let Ok(url) = reqwest::Url::parse(value) else { return false };
    let Some(host) = url.host_str() else { return false };
    if host.trim_matches(['[',']']).parse::<IpAddr>().is_ok_and(|ip|ip.is_unspecified() || ip.is_multicast()) { return false; }
    if url.port() == Some(0) { return false; }
    match url.scheme() {
        "https" => value.starts_with("https://") && url.path().len() > 1,
        "tls" => value.starts_with("tls://") && url.path().is_empty(),
        _ => false,
    }
}

fn valid_domain(pattern:&str) -> bool {
    let name = pattern.strip_prefix("+.").or_else(||pattern.strip_prefix("*.")).unwrap_or(pattern);
    name.len() <= 253 && name.split('.').all(|part| !part.is_empty() && part.len() <= 63
        && !part.starts_with('-') && !part.ends_with('-') && part.chars().all(|c|c.is_ascii_alphanumeric() || c=='-'))
}

impl Network {
    pub fn validate(&self) -> Result<(), String> {
        if !matches!(self.process_mode.as_str(),"profile"|"always"|"strict"|"off") {
            return Err("进程识别模式无效".into());
        }
        if self.hosts.len()>256 || self.hosts.iter().any(|(key,ip)|!valid_domain(key) || ip.is_multicast()) {
            return Err("Hosts 最多 256 条，需使用有效域名和非组播 IP".into());
        }
        if self.share_lan && self.lan_clients.is_empty() {
            return Err("请先指定允许访问的局域网设备 IPv4 地址".into());
        }
        if self.lan_clients.len() > 32 || self.lan_clients.iter().any(|ip| !ip.is_private()) {
            return Err("最多允许 32 个私网 IPv4 地址，不能填写公网地址或网段".into());
        }
        if !matches!(self.dns.as_str(), "profile" | "fake-ip" | "redir-host") {
            return Err("DNS 模式无效".into());
        }
        if self.dns != "profile" && self.servers.is_empty() {
            return Err("请填写至少一个 DNS 服务器地址".into());
        }
        if self.servers.len() > 8 || self.servers.iter().any(|s| !valid_upstream(s)) {
            return Err("DNS 上游最多 8 个，支持 IP、https://主机/dns-query 或 tls://主机，不支持账号或查询参数".into());
        }
        if self.policies.len() > 128 || self.policies.iter().any(|(pattern,server)| !valid_domain(pattern) || !valid_upstream(server)) {
            return Err("分域名 DNS 格式无效，最多 128 条，请使用域名或 +.example.org 和有效上游".into());
        }
        if !matches!(self.stack.as_str(), "gvisor" | "mixed" | "system") {
            return Err("TUN 协议栈无效".into());
        }
        if self.mtu.is_some_and(|mtu| !(1280..=9000).contains(&mtu)) {
            return Err("MTU 应在 1280 至 9000 之间".into());
        }
        Ok(())
    }
}

fn random_secret() -> String {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0u8; 16];
    if SystemRandom::new().fill(&mut bytes).is_ok() {
        let mut out = String::with_capacity(32);
        for b in bytes {
            use std::fmt::Write;
            let _ = write!(&mut out, "{b:02x}");
        }
        return out;
    }
    uuid::Uuid::new_v4().simple().to_string()
}

fn path() -> PathBuf {
    data_dir().join("settings.json")
}

/// Reads what was saved, filling in anything a newer build added.
pub fn load() -> Settings {
    let Ok(text) = std::fs::read_to_string(path()) else {
        return Settings::default();
    };
    serde_json::from_str::<Settings>(&text).unwrap_or_default()
}

pub fn save(settings: &Settings) -> Result<(), String> {
    let path = path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    let text = serde_json::to_string_pretty(settings).map_err(|error| error.to_string())?;
    std::fs::write(path, text).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lan_sharing_requires_explicit_private_clients() {
        let mut network = Network { share_lan:true, ..Default::default() };
        assert!(network.validate().is_err());
        for ip in ["0.0.0.0", "127.0.0.1", "198.51.100.1", "224.0.0.2"] {
            network.lan_clients=vec![ip.parse().unwrap()];
            assert!(network.validate().is_err());
        }
        network.lan_clients=vec!["192.168.1.23".parse().unwrap()];
        assert!(network.validate().is_ok());
        network.lan_clients=vec!["10.0.0.8".parse().unwrap();33];
        assert!(network.validate().is_err());
        assert!(!serde_json::from_str::<Network>("{}").unwrap().share_lan);
    }

    #[test]
    fn network_rejects_invalid_overrides() {
        let mut n = Network { dns: "fake-ip".into(), ..Network::default() };
        assert!(n.validate().is_err());
        n.servers.push("192.0.2.1".parse().unwrap());
        assert!(n.validate().is_ok());
        n.mtu = Some(9001);
        assert!(n.validate().is_err());
        n.mtu = None;
        n.stack = "bad".into();
        assert!(n.validate().is_err());
        assert!(serde_json::from_str::<Network>(r#"{"servers":["bad"]}"#).unwrap().validate().is_err());
    }

    #[test]
    fn encrypted_upstreams_and_domain_policies_are_checked() {
        for address in ["192.0.2.1", "2001:db8::1", "https://resolver.invalid/dns-query", "tls://resolver.invalid:853"] {
            assert!(valid_upstream(address), "{address}");
        }
        for address in ["http://example.invalid", "https://user@example.invalid/dns-query", "tls://example.invalid/path", "0.0.0.0", "https://resolver.invalid/dns-query?key=abc", "tls://[::]"] {
            assert!(!valid_upstream(address), "{address}");
        }
        for domain in ["+.example.org", "*.test.invalid", "example.invalid"] { assert!(valid_domain(domain)); }
        for domain in ["+.", "a..b", "-foo.test", "test:123", "rule-set:test"] { assert!(!valid_domain(domain)); }
    }

    #[test]
    fn secrets_differ_between_calls() {
        assert_ne!(random_secret(), random_secret());
    }

    #[test]
    fn a_saved_settings_round_trips() {
        let settings = Settings {
            mixed_port: 17890,
            mode: "global".to_string(),
            system_proxy: true,
            ..Settings::default()
        };
        let text = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&text).unwrap();
        assert_eq!(back.mixed_port, 17890);
        assert_eq!(back.mode, "global");
        assert!(back.system_proxy);
    }

    #[test]
    fn missing_fields_take_their_defaults() {
        let back: Settings = serde_json::from_str(r#"{"mixedPort":7891}"#).unwrap();
        assert_eq!(back.mixed_port, 7891);
        assert_eq!(back.mode, "rule");
        assert!(!back.tun);
        assert!(!back.start_in_tray);
        assert!(back.close_to_tray);
        assert!(!back.auto_run);
        assert!(!back.close_on_switch);
        assert_eq!(back.delay_timeout,4000);
        assert_eq!(back.network.process_mode,"profile");
    }
}
