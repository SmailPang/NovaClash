//! Chain proxying: an entry node dials through a landing proxy the user
//! supplies. mihomo expresses it as one `dialer-proxy` hop, so the entry node
//! is copied under a reserved name and every group that listed the original
//! lists the copy instead.

use serde::{Deserialize, Serialize};

/// The copied entry node, which carries the hop.
pub const FRONT: &str = "__NovaClash_chain_front";

/// The landing proxy itself.
pub const EXIT: &str = "__NovaClash_chain_exit";

/// Names of chain plumbing that must never reach the UI as a selectable node.
pub fn is_internal(name: &str) -> bool {
    name.starts_with("__MihomoN_chain_") || name.starts_with("__NovaClash_chain_")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LandingKind {
    Socks5,
    Http,
}

impl LandingKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Socks5 => "socks5",
            Self::Http => "http",
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chain {
    pub kind: LandingKind,
    pub server: String,
    pub port: u16,
    pub entry: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub udp: bool,
    #[serde(default)]
    pub tls: bool,
}

impl Chain {
    pub fn is_complete(&self) -> bool {
        !self.entry.is_empty() && !self.server.is_empty() && self.port > 0
    }

    fn landing(&self) -> serde_yaml::Value {
        use serde_yaml::{Mapping, Value};
        let mut map = Mapping::new();
        let mut put = |key: &str, value: Value| {
            map.insert(Value::String(key.to_string()), value);
        };
        put("name", Value::String(EXIT.to_string()));
        put("type", Value::String(self.kind.as_str().to_string()));
        put("server", Value::String(self.server.clone()));
        put("port", Value::Number(self.port.into()));
        if !self.username.is_empty() {
            put("username", Value::String(self.username.clone()));
        }
        if !self.password.is_empty() {
            put("password", Value::String(self.password.clone()));
        }
        if self.kind == LandingKind::Socks5 {
            put("udp", Value::Bool(self.udp));
        } else {
            put("tls", Value::Bool(self.tls));
        }
        Value::Mapping(map)
    }
}

/// Applies the hop to a decoded profile. Returns false when the profile cannot
/// take it, leaving it untouched.
pub fn apply(document: &mut serde_yaml::Value, chain: Option<&Chain>) -> bool {
    let Some(chain) = chain else {
        return false;
    };
    if !chain.is_complete() {
        return false;
    }
    let Some(map) = document.as_mapping_mut() else {
        return false;
    };
    let Some(proxies) = map
        .get_mut(serde_yaml::Value::String("proxies".to_string()))
        .and_then(|value| value.as_sequence_mut())
    else {
        return false;
    };
    let index = proxies.iter().position(|proxy| {
        proxy
            .as_mapping()
            .and_then(|map| map.get(serde_yaml::Value::String("name".to_string())))
            .and_then(|value| value.as_str())
            == Some(chain.entry.as_str())
    });
    let Some(index) = index else {
        return false;
    };

    let mut front = proxies[index].clone();
    if let Some(front_map) = front.as_mapping_mut() {
        front_map.insert(
            serde_yaml::Value::String("name".to_string()),
            serde_yaml::Value::String(FRONT.to_string()),
        );
        front_map.insert(
            serde_yaml::Value::String("dialer-proxy".to_string()),
            serde_yaml::Value::String(EXIT.to_string()),
        );
    }
    proxies.insert(index + 1, front);
    proxies.push(chain.landing());

    if let Some(groups) = map
        .get_mut(serde_yaml::Value::String("proxy-groups".to_string()))
        .and_then(|value| value.as_sequence_mut())
    {
        for group in groups.iter_mut() {
            let Some(members) = group
                .as_mapping_mut()
                .and_then(|group| {
                    group.get_mut(serde_yaml::Value::String("proxies".to_string()))
                })
                .and_then(|value| value.as_sequence_mut())
            else {
                continue;
            };
            for member in members.iter_mut() {
                if member.as_str() == Some(chain.entry.as_str()) {
                    *member = serde_yaml::Value::String(FRONT.to_string());
                }
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROFILE: &str = "\
proxies:
  - {name: HK-01, type: ss, server: h, port: 1}
  - {name: JP-01, type: ss, server: j, port: 2}
proxy-groups:
  - {name: Proxy, type: select, proxies: [HK-01, JP-01, DIRECT]}
";

    fn chain() -> Chain {
        Chain {
            kind: LandingKind::Socks5,
            server: "10.0.0.1".to_string(),
            port: 1080,
            entry: "HK-01".to_string(),
            username: "u".to_string(),
            password: "p".to_string(),
            udp: true,
            tls: false,
        }
    }

    fn load() -> serde_yaml::Value {
        serde_yaml::from_str(PROFILE).unwrap()
    }

    #[test]
    fn the_entry_is_copied_onto_the_hop() {
        let mut document = load();
        assert!(apply(&mut document, Some(&chain())));

        let map = document.as_mapping().unwrap();
        let proxies = map
            .get(serde_yaml::Value::String("proxies".to_string()))
            .unwrap()
            .as_sequence()
            .unwrap();
        assert_eq!(proxies.len(), 4);

        let front = proxies[1].as_mapping().unwrap();
        assert_eq!(
            front.get(serde_yaml::Value::String("name".to_string())),
            Some(&serde_yaml::Value::String(FRONT.to_string()))
        );
        assert_eq!(
            front.get(serde_yaml::Value::String("dialer-proxy".to_string())),
            Some(&serde_yaml::Value::String(EXIT.to_string()))
        );

        let exit = proxies[3].as_mapping().unwrap();
        assert_eq!(
            exit.get(serde_yaml::Value::String("type".to_string())).and_then(|v| v.as_str()),
            Some("socks5")
        );
    }

    #[test]
    fn the_group_points_at_the_copy() {
        let mut document = load();
        apply(&mut document, Some(&chain()));

        let groups = document
            .as_mapping()
            .unwrap()
            .get(serde_yaml::Value::String("proxy-groups".to_string()))
            .unwrap()
            .as_sequence()
            .unwrap();
        let members = groups[0]
            .as_mapping()
            .unwrap()
            .get(serde_yaml::Value::String("proxies".to_string()))
            .unwrap()
            .as_sequence()
            .unwrap();
        assert_eq!(members[0].as_str(), Some(FRONT));
        assert_eq!(members[1].as_str(), Some("JP-01"));
    }

    #[test]
    fn the_entry_node_itself_is_untouched() {
        let mut document = load();
        apply(&mut document, Some(&chain()));

        let proxies = document
            .as_mapping()
            .unwrap()
            .get(serde_yaml::Value::String("proxies".to_string()))
            .unwrap()
            .as_sequence()
            .unwrap();
        let entry = proxies[0].as_mapping().unwrap();
        assert!(entry
            .get(serde_yaml::Value::String("dialer-proxy".to_string()))
            .is_none());
    }

    #[test]
    fn an_incomplete_chain_changes_nothing() {
        let mut document = load();
        let before = serde_yaml::to_string(&document).unwrap();
        let mut broken = chain();
        broken.entry.clear();
        assert!(!apply(&mut document, Some(&broken)));
        assert_eq!(serde_yaml::to_string(&document).unwrap(), before);
        assert!(!apply(&mut document, None));
    }

    #[test]
    fn an_entry_that_is_not_there_changes_nothing() {
        let mut document = load();
        let mut missing = chain();
        missing.entry = "gone".to_string();
        assert!(!apply(&mut document, Some(&missing)));
    }

    #[test]
    fn internal_names_are_recognised() {
        assert!(is_internal("__NovaClash_chain_front"));
        assert!(is_internal("__MihomoN_chain_exit"));
        assert!(!is_internal("HK-01"));
    }
}