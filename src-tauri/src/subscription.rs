//! A subscription: fetching it, checking what came back, and keeping only the
//! parts a profile is allowed to own.

use serde::{Deserialize, Serialize};

/// Engine-level keys a profile may never set: they would either break the
/// control channel this app depends on, or change how traffic leaves the host.
const RESERVED_KEYS: [&str; 12] = [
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
];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    #[serde(default)]
    pub overrides: Vec<String>,
    #[serde(default)]
    pub refresh_hours: u16,
    pub id: String,
    pub name: String,
    pub url: String,
    pub updated_at: i64,
    #[serde(default)]
    pub upload: u64,
    #[serde(default)]
    pub download: u64,
    #[serde(default)]
    pub total: u64,
    #[serde(default)]
    pub expire: i64,
    #[serde(default)]
    pub proxies: usize,
    #[serde(default)]
    pub groups: usize,
    #[serde(default)]
    pub rules: usize,
    #[serde(default)]
    pub plugin_id: Option<String>,
    #[serde(default)]
    pub plugin_account: Option<String>,
}

/// What came back from the server, before it is written anywhere.
pub struct Fetched {
    pub body: String,
    pub title: Option<String>,
    pub upload: u64,
    pub download: u64,
    pub total: u64,
    pub expire: i64,
}

impl Fetched {
    /// `Subscription-Userinfo: upload=1; download=2; total=3; expire=4`.
    pub fn parse_userinfo(header: Option<&str>) -> (u64, u64, u64, i64) {
        let Some(header) = header else {
            return (0, 0, 0, 0);
        };
        let mut upload = 0;
        let mut download = 0;
        let mut total = 0;
        let mut expire = 0;
        for field in header.split(';') {
            let mut parts = field.split('=');
            let key = parts.next().map(str::trim).unwrap_or_default();
            let value = parts
                .next()
                .map(|value| value.trim().parse::<i64>().unwrap_or(0))
                .unwrap_or(0);
            match key {
                "upload" => upload = value.max(0) as u64,
                "download" => download = value.max(0) as u64,
                "total" => total = value.max(0) as u64,
                "expire" => expire = value,
                _ => {}
            }
        }
        (upload, download, total, expire)
    }
}

/// A checked profile: the YAML to hand the core, plus what it contains.
pub struct Profile {
    pub yaml: String,
    pub proxies: usize,
    pub groups: usize,
    pub rules: usize,
}

#[derive(Debug)]
pub enum ProfileError {
    NotYaml(String),
    Empty,
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotYaml(reason) => write!(formatter, "订阅内容不是合法的 YAML：{reason}"),
            Self::Empty => write!(formatter, "订阅里没有节点"),
        }
    }
}

/// Parses a profile and strips every key a profile may not own.
pub fn parse(body: &str) -> Result<Profile, ProfileError> {
    let mut document: serde_yaml::Value =
        serde_yaml::from_str(body).map_err(|error| ProfileError::NotYaml(error.to_string()))?;

    let serde_yaml::Value::Mapping(ref mut map) = document else {
        return Err(ProfileError::NotYaml("顶层不是映射".to_string()));
    };
    for key in RESERVED_KEYS {
        map.remove(serde_yaml::Value::String(key.to_string()));
    }

    let proxies = count(map, "proxies") + count(map, "proxy-providers");
    let groups = count(map, "proxy-groups");
    let rules = count(map, "rules");
    if proxies == 0 && groups == 0 {
        return Err(ProfileError::Empty);
    }

    let yaml = serde_yaml::to_string(map)
        .map_err(|error| ProfileError::NotYaml(error.to_string()))?;

    Ok(Profile {
        proxies,
        groups,
        rules,
        yaml,
    })
}

fn count(map: &serde_yaml::Mapping, key: &str) -> usize {
    match map.get(serde_yaml::Value::String(key.to_string())) {
        Some(serde_yaml::Value::Sequence(items)) => items.len(),
        Some(serde_yaml::Value::Mapping(items)) => items.len(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn userinfo_splits_into_numbers() {
        let (upload, download, total, expire) =
            Fetched::parse_userinfo(Some("upload=10; download=20; total=30; expire=40"));
        assert_eq!((upload, download, total, expire), (10, 20, 30, 40));
        assert_eq!(Fetched::parse_userinfo(None), (0, 0, 0, 0));
    }

    #[test]
    fn a_profile_keeps_its_nodes_and_groups() {
        let body = "proxies:\n  - name: A\n    type: ss\nproxy-groups:\n  - name: G\n    type: select\n    proxies: [A]\nrules:\n  - MATCH,G\n";
        let profile = parse(body).unwrap();
        assert_eq!(profile.proxies, 1);
        assert_eq!(profile.groups, 1);
        assert_eq!(profile.rules, 1);
        assert!(profile.yaml.contains("name: A"));
    }

    #[test]
    fn engine_keys_never_survive_a_profile() {
        let body = "proxies:\n  - name: A\n    type: ss\nexternal-controller: 0.0.0.0:9090\nsecret: leaked\ntun:\n  enable: true\nmixed-port: 1234\n";
        let profile = parse(body).unwrap();
        assert!(!profile.yaml.contains("external-controller"));
        assert!(!profile.yaml.contains("leaked"));
        assert!(!profile.yaml.contains("mixed-port"));
        assert!(!profile.yaml.contains("tun"));
    }

    #[test]
    fn a_profile_without_nodes_is_rejected() {
        assert!(matches!(parse("rules:\n  - MATCH,DIRECT\n"), Err(ProfileError::Empty)));
        assert!(matches!(parse("just a string"), Err(ProfileError::NotYaml(_))));
    }

    #[test]
    fn a_providers_only_profile_counts_as_nodes() {
        let body = "proxy-providers:\n  a:\n    type: http\n    url: https://example.com\n";
        assert_eq!(parse(body).unwrap().proxies, 1);
    }
}
