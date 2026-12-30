//! Builds the config handed to the core, and owns the files it reads.

use std::path::{Path, PathBuf};

use serde_yaml::{Mapping, Value};

use crate::chain;
use crate::settings::Settings;

/// The three routing modes the core understands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Rule,
    Global,
    Direct,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rule => "rule",
            Self::Global => "global",
            Self::Direct => "direct",
        }
    }
}

impl std::str::FromStr for Mode {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "rule" => Ok(Self::Rule),
            "global" => Ok(Self::Global),
            "direct" => Ok(Self::Direct),
            _ => Err(()),
        }
    }
}

fn yaml_seq(items: Vec<String>) -> Value {
    Value::Sequence(items.into_iter().map(Value::String).collect())
}

fn parse_csv_ports(raw: &str, fallback: &str) -> Vec<String> {
    let list: Vec<String> = raw
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    if list.is_empty() {
        fallback.split(',').map(str::to_string).collect()
    } else {
        list
    }
}

fn build_dns_map(settings: &Settings, tun: bool) -> Mapping {
    let network = &settings.network;
    let mut dns = Mapping::new();
    dns.insert("enable".into(), Value::Bool(settings.extra_bool("dns.enable", true)));
    dns.insert("enhanced-mode".into(), Value::String(network.dns.clone()));
    dns.insert("ipv6".into(), Value::Bool(network.ipv6));
    let mut nameservers: Vec<String> = if tun {
        network.servers.iter().filter(|s| !s.trim().eq_ignore_ascii_case("system")).cloned().collect()
    } else {
        network.servers.clone()
    };
    if nameservers.is_empty() {
        nameservers = vec!["223.5.5.5".into(), "119.29.29.29".into()];
    }
    dns.insert("nameserver".into(), yaml_seq(nameservers));
    if !network.policies.is_empty() {
        let mut pol = Mapping::new();
        for (k, v) in &network.policies {
            pol.insert(Value::String(k.clone()), Value::String(v.clone()));
        }
        dns.insert("nameserver-policy".into(), Value::Mapping(pol));
    }
    if let Some(listen) = settings.extra_str("dns.listen") {
        dns.insert("listen".into(), Value::String(listen.to_string()));
    }
    if settings.extra.contains_key("dns.useHosts") {
        dns.insert("use-hosts".into(), Value::Bool(settings.extra_bool("dns.useHosts", true)));
    }
    if settings.extra.contains_key("dns.useSystemHosts") {
        dns.insert("use-system-hosts".into(), Value::Bool(settings.extra_bool("dns.useSystemHosts", true)));
    }
    if settings.extra.contains_key("dns.respectRules") {
        dns.insert("respect-rules".into(), Value::Bool(settings.extra_bool("dns.respectRules", false)));
    }
    if settings.extra.contains_key("dns.preferH3") {
        dns.insert("prefer-h3".into(), Value::Bool(settings.extra_bool("dns.preferH3", false)));
    }
    let mut default_ns = settings.extra_lines("dns.defaultNameserver");
    if tun {
        default_ns.retain(|s| !s.trim().eq_ignore_ascii_case("system"));
        if default_ns.is_empty() {
            default_ns = vec!["223.5.5.5".into(), "119.29.29.29".into()];
        }
    }
    if !default_ns.is_empty() {
        dns.insert("default-nameserver".into(), yaml_seq(default_ns));
    }
    let fallback = settings.extra_lines("dns.fallback");
    if !fallback.is_empty() {
        dns.insert("fallback".into(), yaml_seq(fallback));
        let mut ff = Mapping::new();
        ff.insert("geoip".into(), Value::Bool(settings.extra_bool("dns.geoip", true)));
        if let Some(code) = settings.extra_str("dns.geoipCode") {
            ff.insert("geoip-code".into(), Value::String(code.to_string()));
        }
        let gs = settings.extra_lines("dns.geosite");
        if !gs.is_empty() { ff.insert("geosite".into(), yaml_seq(gs)); }
        let ipcidr = settings.extra_lines("dns.ipcidr");
        if !ipcidr.is_empty() { ff.insert("ipcidr".into(), yaml_seq(ipcidr)); }
        let domains = settings.extra_lines("dns.domains");
        if !domains.is_empty() { ff.insert("domain".into(), yaml_seq(domains)); }
        dns.insert("fallback-filter".into(), Value::Mapping(ff));
    }
    let mut proxy_ns = settings.extra_lines("dns.proxyServerNameserver");
    if tun {
        proxy_ns.retain(|s| !s.trim().eq_ignore_ascii_case("system"));
        if proxy_ns.is_empty() {
            proxy_ns = vec![
                "https://223.5.5.5/dns-query".into(),
                "https://1.12.12.12/dns-query".into(),
            ];
        }
    }
    if !proxy_ns.is_empty() {
        dns.insert("proxy-server-nameserver".into(), yaml_seq(proxy_ns));
    }
    let direct_ns = settings.extra_lines("dns.directNameserver");
    if !direct_ns.is_empty() {
        dns.insert("direct-nameserver".into(), yaml_seq(direct_ns));
    }
    if network.dns == "fake-ip" {
        if let Some(range) = settings.extra_str("dns.fakeIpRange") {
            dns.insert("fake-ip-range".into(), Value::String(range.to_string()));
        }
        if let Some(mode) = settings.extra_str("dns.filterMode") {
            dns.insert("fake-ip-filter-mode".into(), Value::String(mode.to_string()));
        }
        let filters = settings.extra_lines("dns.fakeIpFilter");
        if !filters.is_empty() {
            dns.insert("fake-ip-filter".into(), yaml_seq(filters));
        }
    }
    dns
}

fn build_tun_map(settings: &Settings) -> Mapping {
    let network = &settings.network;
    let mut tun = Mapping::new();
    tun.insert("enable".into(), Value::Bool(true));
    tun.insert("stack".into(), Value::String(network.stack.clone()));
    #[cfg(not(target_os = "macos"))]
    tun.insert("device".into(), Value::String("NovaClash".into()));
    tun.insert("auto-route".into(), Value::Bool(true));
    tun.insert("auto-detect-interface".into(), Value::Bool(true));
    tun.insert("strict-route".into(), Value::Bool(network.strict_route));
    if let Some(mtu) = network.mtu {
        tun.insert("mtu".into(), Value::Number(mtu.into()));
    }
    if let Some(udp) = settings.extra_u64("tun.udpTimeout").filter(|v| *v >= 1 && *v <= 86400) {
        tun.insert("udp-timeout".into(), Value::Number(udp.into()));
    }
    if settings.extra_bool("tun.disableIcmpForwarding", false) {
        tun.insert("disable-icmp-forwarding".into(), Value::Bool(true));
    }
    let routes = settings.extra_lines("tun.routes");
    if !routes.is_empty() {
        tun.insert("route-address".into(), yaml_seq(routes));
    }
    let excl = settings.extra_lines("tun.excludeRoutes");
    if !excl.is_empty() {
        tun.insert("route-exclude-address".into(), yaml_seq(excl));
    }
    let hijack = settings.extra_lines("tun.dnsHijack");
    tun.insert(
        "dns-hijack".into(),
        yaml_seq(if hijack.is_empty() {
            vec!["any:53".into(), "tcp://any:53".into()]
        } else {
            hijack
        }),
    );
    tun
}

fn build_sniffer_map(settings: &Settings) -> Mapping {
    let mut s = Mapping::new();
    s.insert("enable".into(), Value::Bool(true));
    s.insert("override-destination".into(), Value::Bool(settings.extra_bool("sniffer.overrideDest", false)));
    s.insert("force-dns-mapping".into(), Value::Bool(settings.extra_bool("sniffer.forceDnsMapping", false)));
    s.insert("parse-pure-ip".into(), Value::Bool(settings.extra_bool("sniffer.parsePureIp", false)));

    let mut sniff = Mapping::new();
    for (proto, default_ports) in [("HTTP", "80,8080-8880"), ("TLS", "443"), ("QUIC", "443")] {
        let mut p = Mapping::new();
        let raw_ports = settings.extra_str(&format!("sniffer.{proto}.ports")).unwrap_or(default_ports);
        p.insert("ports".into(), yaml_seq(parse_csv_ports(raw_ports, default_ports)));
        match settings.extra_str(&format!("sniffer.{proto}.override")) {
            Some("开启") => { p.insert("override-destination".into(), Value::Bool(true)); }
            Some("关闭") => { p.insert("override-destination".into(), Value::Bool(false)); }
            _ => {}
        }
        sniff.insert(Value::String(proto.into()), Value::Mapping(p));
    }
    s.insert("sniff".into(), Value::Mapping(sniff));

    for (key, yaml_key) in [
        ("sniffer.forceDomain", "force-domain"),
        ("sniffer.skipDomain", "skip-domain"),
        ("sniffer.skipSrc", "skip-src-address"),
        ("sniffer.skipDst", "skip-dst-address"),
    ] {
        let list = settings.extra_lines(key);
        if !list.is_empty() {
            s.insert(Value::String(yaml_key.into()), yaml_seq(list));
        }
    }
    s
}

fn build_ntp_map(settings: &Settings) -> Mapping {
    let mut ntp = Mapping::new();
    ntp.insert("enable".into(), Value::Bool(true));
    ntp.insert("server".into(), Value::String(settings.extra_str("ntp.server").unwrap_or("time.apple.com").to_string()));
    let port = settings.extra_u64("ntp.port").filter(|v| *v >= 1 && *v <= 65535).unwrap_or(123);
    ntp.insert("port".into(), Value::Number(port.into()));
    let interval = settings.extra_u64("ntp.interval").filter(|v| *v >= 1 && *v <= 525600).unwrap_or(30);
    ntp.insert("interval".into(), Value::Number(interval.into()));
    if let Some(dialer) = settings.extra_str("ntp.dialerProxy") {
        ntp.insert("dialer-proxy".into(), Value::String(dialer.to_string()));
    }
    ntp.insert("write-to-system".into(), Value::Bool(settings.extra_bool("ntp.writeToSystem", false)));
    ntp
}

const PROTECTED_PLUGIN_KEYS: [&str; 19] = [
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

fn apply_yaml_patch(target: &mut Mapping, patch: Mapping) {
    for (k, v) in patch {
        if let Some(ks) = k.as_str() {
            if PROTECTED_PLUGIN_KEYS.contains(&ks) {
                continue;
            }
            if matches!(ks, "rules" | "proxies" | "proxy-groups") {
                match (target.get_mut(&k), v) {
                    (Some(Value::Sequence(existing)), Value::Sequence(mut added)) => {
                        if ks == "rules" {
                            let match_pos = existing.iter().position(|r| {
                                r.as_str().is_some_and(|s| s.trim_start().to_ascii_uppercase().starts_with("MATCH,"))
                            });
                            if let Some(pos) = match_pos {
                                for (i, item) in added.into_iter().enumerate() {
                                    existing.insert(pos + i, item);
                                }
                            } else {
                                existing.append(&mut added);
                            }
                        } else {
                            existing.append(&mut added);
                        }
                        continue;
                    }
                    (_, other) => {
                        target.insert(k, other);
                        continue;
                    }
                }
            } else if ks == "hosts" {
                match (target.get_mut(&k), v) {
                    (Some(Value::Mapping(existing)), Value::Mapping(added)) => {
                        for (hk, hv) in added {
                            existing.insert(hk, hv);
                        }
                        continue;
                    }
                    (_, other) => {
                        target.insert(k, other);
                        continue;
                    }
                }
            }
        }
        target.insert(k, v);
    }
}

/// The YAML the core starts on. A profile replaces the stub proxies and rules
/// but keeps these engine settings, and takes the chain hop when one is set.
pub fn build(
    profile: Option<&str>,
    settings: &Settings,
    chain_config: Option<&chain::Chain>,
    tun: bool,
) -> String {
    let mut out = String::new();
    out.push_str(&format!("mixed-port: {}\n", settings.mixed_port));
    let network = &settings.network;
    if network.share_lan && !network.lan_clients.is_empty() && network.validate().is_ok() {
        out.push_str("allow-lan: true\nbind-address: 0.0.0.0\nlan-allowed-ips:\n  - 127.0.0.1/32\n");
        for ip in &network.lan_clients { out.push_str(&format!("  - {ip}/32\n")); }
    } else {
        out.push_str("allow-lan: false\nbind-address: 127.0.0.1\n");
    }
    out.push_str(&format!("mode: {}\n", settings.mode));
    out.push_str(&format!("log-level: {}\n", settings.log_level));
    out.push_str(&format!(
        "external-controller: 127.0.0.1:{}\n",
        settings.controller_port
    ));
    out.push_str(&format!("secret: \"{}\"\n", settings.secret));
    out.push_str(&format!("ipv6: {}\n", network.ipv6));
    out.push_str("tcp-concurrent: true\n");
    if settings.extra_str("interfaceMode") == Some("自定义") {
        if let Some(iface) = settings.extra_str("interfaceName") {
            let line = serde_yaml::to_string(&{
                let mut m = Mapping::new();
                m.insert("interface-name".into(), Value::String(iface.to_string()));
                m
            }).unwrap_or_default();
            out.push_str(&line);
        }
    }
    if settings.extra_bool("disableKeepAlive", false) {
        out.push_str("disable-keep-alive: true\n");
    }
    if let Some(idle) = settings.extra_u64("keepAliveIdle").filter(|v| *v >= 1 && *v <= 86400) {
        out.push_str(&format!("keep-alive-idle: {idle}\n"));
    }
    if let Some(interval) = settings.extra_u64("keepAliveInterval").filter(|v| *v >= 1 && *v <= 86400) {
        out.push_str(&format!("keep-alive-interval: {interval}\n"));
    }
    if network.dns != "profile" {
        let mut wrapper = Mapping::new();
        wrapper.insert("dns".into(), Value::Mapping(build_dns_map(settings, tun)));
        out.push_str(&serde_yaml::to_string(&wrapper).unwrap_or_default());
    }
    if tun {
        let mut wrapper = Mapping::new();
        wrapper.insert("tun".into(), Value::Mapping(build_tun_map(settings)));
        out.push_str(&serde_yaml::to_string(&wrapper).unwrap_or_default());
    }
    if settings.extra_bool("sniffer.enable", false) {
        let mut wrapper = Mapping::new();
        wrapper.insert("sniffer".into(), Value::Mapping(build_sniffer_map(settings)));
        out.push_str(&serde_yaml::to_string(&wrapper).unwrap_or_default());
    }
    if settings.extra_bool("ntp.enable", false) {
        let mut wrapper = Mapping::new();
        wrapper.insert("ntp".into(), Value::Mapping(build_ntp_map(settings)));
        out.push_str(&serde_yaml::to_string(&wrapper).unwrap_or_default());
    }
    if network.process_mode != "profile" {
        out.push_str(&format!("find-process-mode: {}\n", network.process_mode));
    }
    out.push_str(&body(profile, chain_config, settings, tun));
    out
}

fn body(profile: Option<&str>, chain_config: Option<&chain::Chain>, settings: &Settings, tun: bool) -> String {
    let network = &settings.network;
    let profile = profile.filter(|profile| !profile.trim().is_empty()).unwrap_or(
        "proxies: []\nproxy-groups:\n  - name: PROXY\n    type: select\n    proxies:\n      - DIRECT\nrules:\n  - MATCH,PROXY\n");
    let Ok(mut document) = serde_yaml::from_str::<Value>(profile) else {
        return profile.to_string();
    };
    if let Some(map) = document.as_mapping_mut() {
        for key in ["mixed-port", "allow-lan", "bind-address", "lan-allowed-ips", "lan-disallowed-ips", "listeners", "port", "socks-port", "redir-port", "tproxy-port", "mode", "log-level", "external-controller", "external-controller-tls", "secret", "ipv6", "tun", "tcp-concurrent", "disable-keep-alive", "keep-alive-idle", "keep-alive-interval"] {
            map.remove(key);
        }
        if settings.extra_str("interfaceMode") == Some("自定义") || settings.extra_str("interfaceMode") == Some("清空") {
            map.remove("interface-name");
        }
        if network.dns != "profile" { map.remove("dns"); }
        else {
            if settings.extra_str("dns.listen").is_none() {
                if let Some(dns_map) = map.get_mut("dns").and_then(Value::as_mapping_mut) {
                    dns_map.remove("listen");
                }
            }
            if tun {
                let bootstrap = vec!["223.5.5.5".into(), "119.29.29.29".into()];
                let doh_cn = vec![
                    "https://223.5.5.5/dns-query".into(),
                    "https://1.12.12.12/dns-query".into(),
                ];
                let needs_safe_dns = match map.get("dns") {
                    None => true,
                    Some(v) => v.get("enable").and_then(Value::as_bool) == Some(false),
                };
                if needs_safe_dns {
                    let mut safe_dns = Mapping::new();
                    safe_dns.insert("enable".into(), Value::Bool(true));
                    safe_dns.insert("ipv6".into(), Value::Bool(false));
                    safe_dns.insert("enhanced-mode".into(), Value::String("fake-ip".into()));
                    safe_dns.insert("fake-ip-range".into(), Value::String("198.18.0.1/16".into()));
                    safe_dns.insert(
                        "fake-ip-filter".into(),
                        yaml_seq(vec![
                            "+.lan".into(),
                            "+.local".into(),
                            "+.home.arpa".into(),
                            "+.msftconnecttest.com".into(),
                            "+.msftncsi.com".into(),
                            "captive.apple.com".into(),
                            "time.*.com".into(),
                            "time.*.gov".into(),
                            "time.*.apple.com".into(),
                            "+.ntp.org".into(),
                            "localhost.ptlogin2.qq.com".into(),
                        ]),
                    );
                    safe_dns.insert("default-nameserver".into(), yaml_seq(bootstrap.clone()));
                    safe_dns.insert("proxy-server-nameserver".into(), yaml_seq(doh_cn.clone()));
                    safe_dns.insert("direct-nameserver".into(), yaml_seq(doh_cn.clone()));
                    safe_dns.insert("nameserver".into(), yaml_seq(doh_cn));
                    map.insert("dns".into(), Value::Mapping(safe_dns));
                } else if let Some(dns_map) = map.get_mut("dns").and_then(Value::as_mapping_mut) {
                    let sanitize_key = |m: &mut Mapping, key: &str, fallback: &[String], prefer_doh: bool| {
                        let cleaned: Vec<String> = m
                            .get(key)
                            .and_then(Value::as_sequence)
                            .map(|seq| {
                                seq.iter()
                                    .filter_map(|v| v.as_str().map(str::trim))
                                    .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("system"))
                                    .map(str::to_string)
                                    .collect()
                            })
                            .unwrap_or_default();
                        let has_non_udp53 = cleaned.iter().any(|s| {
                            s.starts_with("https://") || s.starts_with("tls://") || s.starts_with("quic://")
                        });
                        let final_list = if cleaned.is_empty() {
                            fallback.to_vec()
                        } else if prefer_doh && !has_non_udp53 {
                            let mut merged = fallback.to_vec();
                            merged.extend(cleaned);
                            merged
                        } else {
                            cleaned
                        };
                        m.insert(Value::String(key.into()), yaml_seq(final_list));
                    };
                    sanitize_key(dns_map, "default-nameserver", &bootstrap, false);
                    sanitize_key(dns_map, "proxy-server-nameserver", &doh_cn, true);
                    sanitize_key(dns_map, "nameserver", &doh_cn, false);
                }
            }
        }
        if settings.extra_bool("sniffer.enable", false) { map.remove("sniffer"); }
        if settings.extra_bool("ntp.enable", false) { map.remove("ntp"); }
        // Avoid sharing selections across profiles, preserving other cache settings.
        let mut options = map.remove("profile").and_then(|v| v.as_mapping().cloned()).unwrap_or_default();
        options.insert(Value::String("store-selected".into()), Value::Bool(false));
        map.insert(Value::String("profile".into()), Value::Mapping(options));
        if network.process_mode != "profile" { map.remove("find-process-mode"); }

        for patch in crate::plugins::enabled_yaml_patches() {
            apply_yaml_patch(map, patch);
        }
        crate::plugin_runtime::run_config_build_hooks(map);

        let extra_rules = settings.extra_lines("rules.extra");
        if !extra_rules.is_empty() {
            let mut rules = map
                .remove("rules")
                .and_then(|v| v.as_sequence().cloned())
                .unwrap_or_default();
            let extra_vals: Vec<Value> = extra_rules.into_iter().map(Value::String).collect();
            if settings.extra_str("rules.position") == Some("配置规则之后") {
                let match_pos = rules.iter().position(|r| {
                    r.as_str().is_some_and(|s| s.trim_start().to_ascii_uppercase().starts_with("MATCH,"))
                });
                if let Some(pos) = match_pos {
                    for (i, item) in extra_vals.into_iter().enumerate() {
                        rules.insert(pos + i, item);
                    }
                } else {
                    rules.extend(extra_vals);
                }
            } else {
                let mut combined = extra_vals;
                combined.extend(rules);
                rules = combined;
            }
            map.insert(Value::String("rules".into()), Value::Sequence(rules));
        }

        if !network.hosts.is_empty() {
            let mut hosts = map.remove("hosts").and_then(|v| v.as_mapping().cloned()).unwrap_or_default();
            for (name, addr) in &network.hosts {
                hosts.insert(Value::String(name.clone()), Value::String(addr.to_string()));
            }
            map.insert(Value::String("hosts".into()), Value::Mapping(hosts));
        }
    }
    chain::apply(&mut document, chain_config);
    serde_yaml::to_string(&document).unwrap_or_else(|_| profile.to_string())
}

pub fn config_path() -> PathBuf {
    crate::kernel::data_dir().join("config.yaml")
}

pub fn write(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    std::fs::write(path, content).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            mixed_port: 7890,
            controller_port: 47891,
            ..Settings::default()
        }
    }

    #[test]
    fn the_default_config_exposes_the_controller() {
        let yaml = build(None, &settings(), None, false);
        assert!(yaml.contains("external-controller: 127.0.0.1:47891"));
        assert!(yaml.contains("mixed-port: 7890"));
        assert!(yaml.contains("MATCH,PROXY"));
    }

    #[test]
    fn a_profile_keeps_the_engine_settings() {
        let yaml = build(
            Some("proxies:\n  - name: A\n    type: ss\n"),
            &settings(),
            None,
            false,
        );
        assert!(yaml.contains("external-controller"));
        assert!(yaml.contains("name: A"));
        assert!(!yaml.contains("MATCH,PROXY"));
    }

    #[test]
    fn lan_is_local_by_default_and_profiles_cannot_expand_access() {
        let profile = Some("allow-lan: true\nbind-address: '*'\nlan-allowed-ips: ['0.0.0.0/0']\nlisteners: []\nproxies: []\n");
        let mut s = settings();
        let local: serde_yaml::Value = serde_yaml::from_str(&build(profile,&s,None,false)).unwrap();
        assert_eq!(local["allow-lan"],false);
        assert_eq!(local["bind-address"],"127.0.0.1");
        assert!(local.get("listeners").is_none());
        s.network.share_lan=true;
        assert!(build(profile,&s,None,false).contains("allow-lan: false"));
        s.network.lan_clients.push("192.168.20.40".parse().unwrap());
        let shared: serde_yaml::Value = serde_yaml::from_str(&build(profile,&s,None,false)).unwrap();
        assert_eq!(shared["allow-lan"],true);
        assert_eq!(shared["external-controller"],"127.0.0.1:47891");
        assert_eq!(shared["lan-allowed-ips"].as_sequence().unwrap().len(),2);
        assert_eq!(shared["lan-allowed-ips"][1],"192.168.20.40/32");
    }

    #[test]
    fn local_hosts_override_exact_matches_and_retain_other_entries() {
        let mut s = settings();
        let profile = Some("hosts: {a.example: 192.0.2.1, b.example: 192.0.2.2}\nfind-process-mode: off\n");
        s.network.hosts.insert("a.example".into(),"2001:db8::1".parse().unwrap());
        let p:serde_yaml::Value = serde_yaml::from_str(&build(profile,&s,None,false)).unwrap();
        assert_eq!(p["hosts"]["a.example"],"2001:db8::1");
        assert_eq!(p["hosts"]["b.example"],"192.0.2.2");
        assert_eq!(p["find-process-mode"],"off");
        s.network.process_mode="always".into();
        let p:serde_yaml::Value = serde_yaml::from_str(&build(profile,&s,None,false)).unwrap();
        assert_eq!(p["find-process-mode"],"always");
    }

    #[test]
    fn dns_policy_config_is_accepted_by_bundled_mihomo() {
        let mut s = settings();
        s.network.process_mode="strict".into();
        s.network.hosts.insert("a.example".into(),"192.0.2.1".parse().unwrap());
        s.network.share_lan = true;
        s.network.lan_clients.push("192.168.20.40".parse().unwrap());
        s.network.dns = "fake-ip".into();
        s.network.servers = vec!["https://192.0.2.1/dns-query".into(),"tls://192.0.2.2".into()];
        s.network.policies.insert("+.example.invalid".into(),"192.0.2.3".into());
        s.network.validate().unwrap();
        let yaml = build(None,&s,None,false);
        let parsed: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(parsed["dns"]["nameserver-policy"]["+.example.invalid"], "192.0.2.3");
        s.network.dns = "profile".into();
        assert!(!build(None,&s,None,false).contains("nameserver-policy"));
        #[cfg(any(windows, target_os = "macos"))]
        {
            let name = if cfg!(windows) { "mihomo.exe" } else { "mihomo" };
            let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join(name);
            if cfg!(windows) || binary.is_file() {
                let dir = std::env::temp_dir().join(format!("novaclash-dns-{}", uuid::Uuid::new_v4()));
                std::fs::create_dir(&dir).unwrap();
                let file = dir.join("test.yaml");
                std::fs::write(&file, yaml).unwrap();
                let status = std::process::Command::new(binary).arg("-t").arg("-d").arg(&dir).arg("-f").arg(&file).status().unwrap();
                assert_eq!(file.parent(), Some(dir.as_path()));
                assert_eq!(dir.parent(), Some(std::env::temp_dir().as_path()));
                std::fs::remove_file(&file).unwrap();
                let _ = std::fs::remove_dir(&dir);
                assert!(status.success());
            }
        }
    }

    #[test]
    fn profile_dns_listen_is_stripped_by_default() {
        let profile = Some("dns:\n  enable: true\n  listen: 127.0.0.1:1053\n  enhanced-mode: fake-ip\nproxies: []\n");
        let s = settings();
        let parsed: serde_yaml::Value = serde_yaml::from_str(&build(profile, &s, None, false)).unwrap();
        assert_eq!(parsed["dns"]["enable"], true);
        assert_eq!(parsed["dns"]["enhanced-mode"], "fake-ip");
        assert!(parsed["dns"].get("listen").is_none());
    }

    #[test]
    fn profile_dns_is_inherited_unless_overridden() {
        let profile = Some("dns:\n  enable: false\nipv6: true\nmode: global\nproxies: []\n");
        let mut s = settings();
        let original: serde_yaml::Value = serde_yaml::from_str(&build(profile, &s, None, false)).unwrap();
        assert_eq!(original["dns"]["enable"], false);
        assert_eq!(original["ipv6"], false);
        assert_eq!(original["mode"], "rule");
        s.network.dns = "redir-host".into();
        s.network.servers = vec!["192.0.2.1".parse().unwrap()];
        s.network.ipv6 = true;
        s.network.stack = "mixed".into();
        s.network.mtu = Some(1400);
        let custom: serde_yaml::Value = serde_yaml::from_str(&build(profile, &s, None, true)).unwrap();
        assert_eq!(custom["dns"]["nameserver"][0], "192.0.2.1");
        assert_eq!(custom["dns"]["ipv6"], true);
        assert_eq!(custom["tun"]["stack"], "mixed");
        assert_eq!(custom["tun"]["mtu"], 1400);
    }

    #[test]
    fn a_chain_lands_in_the_config() {
        let chain_config = chain::Chain {
            kind: chain::LandingKind::Socks5,
            server: "10.0.0.1".to_string(),
            port: 1080,
            entry: "A".to_string(),
            username: String::new(),
            password: String::new(),
            udp: true,
            tls: false,
        };
        let yaml = build(
            Some("proxies:\n  - name: A\n    type: ss\ngroups: []\n"),
            &settings(),
            Some(&chain_config),
            false,
        );
        assert!(yaml.contains(chain::FRONT));
        assert!(yaml.contains(chain::EXIT));
    }

    #[test]
    fn a_broken_profile_is_passed_through_untouched() {
        let yaml = build(Some(": not yaml ["), &settings(), None, false);
        assert!(yaml.contains("not yaml"));
    }
}
#[cfg(test)]
mod tun_tests {
    use super::*;

    #[test]
    fn tun_is_written_only_when_asked() {
        let off = build(None, &Settings::default(), None, false);
        assert!(!off.contains("tun:"));

        let on = build(None, &Settings::default(), None, true);
        assert!(on.contains("tun:"));
        #[cfg(not(target_os = "macos"))]
        assert!(on.contains("device: NovaClash"));
        assert!(on.contains("auto-route: true"));
    }

    #[test]
    fn sniffer_ntp_and_extra_rules_validate_with_mihomo() {
        let mut s = Settings::default();
        s.extra.insert("sniffer.enable".into(), serde_json::json!(true));
        s.extra.insert("sniffer.overrideDest".into(), serde_json::json!(true));
        s.extra.insert("sniffer.HTTP.ports".into(), serde_json::json!("80,8080-8880"));
        s.extra.insert("sniffer.TLS.ports".into(), serde_json::json!("443"));
        s.extra.insert("sniffer.QUIC.ports".into(), serde_json::json!("443"));
        s.extra.insert("ntp.enable".into(), serde_json::json!(true));
        s.extra.insert("ntp.server".into(), serde_json::json!("time.apple.com"));
        s.extra.insert("ntp.port".into(), serde_json::json!(123));
        s.extra.insert("ntp.interval".into(), serde_json::json!(30));
        s.extra.insert("rules.position".into(), serde_json::json!("配置规则之后"));
        s.extra.insert("rules.extra".into(), serde_json::json!("DOMAIN-SUFFIX,example.org,DIRECT"));
        let yaml = build(None, &s, None, false);
        let parsed: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
        assert_eq!(parsed["sniffer"]["enable"], true);
        assert_eq!(parsed["ntp"]["enable"], true);
        assert_eq!(parsed["rules"][0], "DOMAIN-SUFFIX,example.org,DIRECT");
        assert_eq!(parsed["rules"][1], "MATCH,PROXY");
        #[cfg(any(windows, target_os = "macos"))]
        {
            let name = if cfg!(windows) { "mihomo.exe" } else { "mihomo" };
            let binary = Path::new(env!("CARGO_MANIFEST_DIR")).join("resources").join(name);
            if cfg!(windows) || binary.is_file() {
                let dir = std::env::temp_dir().join(format!("novaclash-ext-{}", uuid::Uuid::new_v4()));
                std::fs::create_dir(&dir).unwrap();
                let file = dir.join("test.yaml");
                std::fs::write(&file, yaml).unwrap();
                let status = std::process::Command::new(binary)
                    .arg("-t")
                    .arg("-d")
                    .arg(&dir)
                    .arg("-f")
                    .arg(&file)
                    .status()
                    .unwrap();
                let _ = std::fs::remove_file(&file);
                let _ = std::fs::remove_dir(&dir);
                assert!(status.success());
            }
        }
    }
}
