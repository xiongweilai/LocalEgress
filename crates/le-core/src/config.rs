//! `config\localegress.json` — the only file the user edits.
//!
//! Contract: `docs\contract-spec.md` §2 of the C# repository (the C# reference tree). Every default below is
//! copied from that table, not invented. Absent fields fall back to the default; unknown fields are
//! ignored (`serde` does that by default — a newer config written by a newer build must still load).

use serde::{Deserialize, Serialize};

/// `version` must be this. A different number is a hard error when the config is validated.
pub const CONFIG_VERSION: u32 = 1;

/// Placeholder used for `paths.*` when the value is left at `auto`.
pub const AUTO: &str = "auto";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalEgressConfig {
    pub version: u32,
    pub paths: PathsConfig,
    pub upstream: UpstreamConfig,
    pub tun: TunConfig,
    pub ip: IpConfig,
    pub dns: DnsConfig,
    pub rules: RulesConfig,
    pub geo: GeoConfig,
    pub proxy_policy: ProxyPolicyConfig,
    pub supervisor: SupervisorConfig,
    pub governor: GovernorConfig,
    pub doctor: DoctorConfig,
    pub controller: ControllerSection,
}

impl Default for LocalEgressConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            paths: PathsConfig::default(),
            upstream: UpstreamConfig::default(),
            tun: TunConfig::default(),
            ip: IpConfig::default(),
            dns: DnsConfig::default(),
            rules: RulesConfig::default(),
            geo: GeoConfig::default(),
            proxy_policy: ProxyPolicyConfig::default(),
            supervisor: SupervisorConfig::default(),
            governor: GovernorConfig::default(),
            doctor: DoctorConfig::default(),
            controller: ControllerSection::default(),
        }
    }
}

impl LocalEgressConfig {
    /// Parse a config file body. Unknown fields and absent optional sections are tolerated.
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        let cfg: Self = serde_json::from_str(text)?;
        Ok(cfg)
    }

    /// Contract §2: `version` must be `1`.
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.version != CONFIG_VERSION {
            return Err(ConfigError::UnsupportedVersion(self.version));
        }
        if self.upstream.port == 0 {
            return Err(ConfigError::InvalidField("upstream.port must be 1-65535"));
        }
        if !(1280..=9000).contains(&self.tun.mtu) {
            return Err(ConfigError::InvalidField("tun.mtu must be 1280-9000"));
        }
        if let Some(reason) = self.hotspot_port_conflict() {
            return Err(ConfigError::InvalidField(reason));
        }
        Ok(())
    }

    /// Clamp the values the contract says are clamped, so a hand-edited file cannot disable rotation or
    /// keep an unbounded number of copies. Idempotent.
    pub fn normalize(&mut self) {
        if self.version == 0 {
            self.version = CONFIG_VERSION;
        }
        if self.supervisor.log_rotate_mb == 0 {
            self.supervisor.log_rotate_mb = 10;
        }
        self.supervisor.log_keep = self.supervisor.log_keep.clamp(1, 20);
        self.tun.mtu = self.tun.mtu.clamp(1280, 9000);
    }

    /// `hotspot_compat` is `bool?`: absent means enabled (contract §2).
    pub fn hotspot_compat_enabled(&self) -> bool {
        self.supervisor.hotspot_compat.unwrap_or(true)
    }

    /// `interface_rewire` is `bool?`: absent means enabled (contract §6).
    pub fn interface_rewire_enabled(&self) -> bool {
        self.supervisor.interface_rewire.unwrap_or(true)
    }

    /// `upstream.auto_follow` is `bool?`: absent means enabled.
    pub fn auto_follow_enabled(&self) -> bool {
        self.upstream.auto_follow.unwrap_or(true)
    }

    /// `auto_clear_residual_proxy` is `bool?`: absent means enabled (GUI watchdog only).
    pub fn auto_clear_residual_proxy_enabled(&self) -> bool {
        self.supervisor.auto_clear_residual_proxy.unwrap_or(true)
    }

    /// Contract §11: `log_keep` lives in 1-20 regardless of what the file says.
    pub fn effective_log_copies(&self) -> u32 {
        self.supervisor.log_keep.clamp(1, 20)
    }

    /// Contract §2: the phone-facing port is refused when it collides with the upstream or controller.
    pub fn hotspot_port_conflict(&self) -> Option<&'static str> {
        let port = self.supervisor.hotspot_proxy_port;
        if port == 0 {
            return Some("supervisor.hotspot_proxy_port must be 1-65535");
        }
        if port == self.upstream.port {
            return Some("supervisor.hotspot_proxy_port must differ from upstream.port");
        }
        if port == self.controller.port {
            return Some("supervisor.hotspot_proxy_port must differ from controller.port");
        }
        None
    }

    /// Resolve `paths.root` / `paths.data` against the discovered install root (contract §1).
    pub fn resolve_data_dir(&self, root: &std::path::Path) -> std::path::PathBuf {
        match self.paths.data.as_str() {
            AUTO | "" => root.join("data"),
            other => std::path::PathBuf::from(other),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigError {
    UnsupportedVersion(u32),
    InvalidField(&'static str),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::UnsupportedVersion(v) => {
                write!(f, "unsupported config version {v} (expected {CONFIG_VERSION})")
            }
            ConfigError::InvalidField(msg) => write!(f, "invalid config: {msg}"),
        }
    }
}

impl std::error::Error for ConfigError {}

// ---------------------------------------------------------------------------
// paths
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PathsConfig {
    pub root: String,
    pub data: String,
}

impl Default for PathsConfig {
    fn default() -> Self {
        Self { root: AUTO.into(), data: AUTO.into() }
    }
}

// ---------------------------------------------------------------------------
// upstream
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpstreamKind {
    #[serde(rename = "socks5")]
    Socks5,
    #[serde(rename = "http")]
    Http,
}

impl UpstreamKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            UpstreamKind::Socks5 => "socks5",
            UpstreamKind::Http => "http",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UpstreamConfig {
    #[serde(rename = "type")]
    pub kind: UpstreamKind,
    pub host: String,
    pub port: u16,
    pub udp: bool,
    pub username: String,
    /// DPAPI blob; never decrypted or logged by this layer.
    pub password_dpapi: String,
    pub health_timeout_ms: u32,
    pub auto_detect: bool,
    /// `bool?`: absent means enabled. When on, the service migrates the upstream endpoint on its own
    /// only after both the old port stops answering a real handshake and a new port answers one.
    pub auto_follow: Option<bool>,
    /// Only entries listed here may ever be adopted by auto-detection.
    pub confirmed: Vec<String>,
    pub fallbacks: Vec<FallbackUpstream>,
}

impl Default for UpstreamConfig {
    fn default() -> Self {
        Self {
            kind: UpstreamKind::Socks5,
            // Not a contract default (the table leaves host/port as "—"): the file always carries them.
            // `127.0.0.1:11808` is the reference installation's value and keeps an empty file runnable.
            host: "127.0.0.1".into(),
            port: 11808,
            udp: true,
            username: String::new(),
            password_dpapi: String::new(),
            health_timeout_ms: 800,
            auto_detect: false,
            auto_follow: None,
            confirmed: Vec::new(),
            fallbacks: Vec::new(),
        }
    }
}

/// One entry of `upstream.fallbacks[]`. Rendered as a `fallback` group; only `host`/`port` matter for
/// selection, the rest is optional so an older or newer file still loads.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FallbackUpstream {
    #[serde(rename = "type")]
    pub kind: Option<UpstreamKind>,
    pub host: String,
    pub port: u16,
    pub udp: Option<bool>,
    pub username: String,
    pub password_dpapi: String,
}

// ---------------------------------------------------------------------------
// tun / ip / dns
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TunStack {
    #[serde(rename = "gvisor")]
    Gvisor,
    #[serde(rename = "system")]
    System,
    #[serde(rename = "mixed")]
    Mixed,
}

impl TunStack {
    pub fn as_str(&self) -> &'static str {
        match self {
            TunStack::Gvisor => "gvisor",
            TunStack::System => "system",
            TunStack::Mixed => "mixed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TunConfig {
    pub enabled: bool,
    pub adapter_name: String,
    pub stack: TunStack,
    pub mtu: u16,
    pub auto_route: bool,
    pub strict_route: bool,
    pub dns_hijack: Vec<String>,
}

impl Default for TunConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            adapter_name: "Meta".into(),
            stack: TunStack::Gvisor,
            mtu: 1500,
            auto_route: true,
            strict_route: false,
            dns_hijack: vec!["any:53".into()],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct IpConfig {
    pub ipv6: bool,
    pub disable_ipv6_on_tun: bool,
}

impl Default for IpConfig {
    fn default() -> Self {
        Self { ipv6: false, disable_ipv6_on_tun: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DnsMode {
    #[serde(rename = "fake-ip")]
    FakeIp,
}

impl DnsMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            DnsMode::FakeIp => "fake-ip",
        }
    }
}

/// Domains an AI agent / browser tool checks against an SSRF guard: under fake-ip those names resolve to
/// a `198.18.x.x` address, which the guard reads as an internal target and blocks. The compat mode keeps
/// these names out of fake-ip so they resolve to a real public IP; resolution still goes through encrypted
/// DoH bound to the PROXY group, and the traffic still follows the existing rules unchanged.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentCompatConfig {
    pub enabled: bool,
    /// mihomo suffix wildcards (`+.example.com`). Normalized on render; the stored form is kept verbatim.
    pub domains: Vec<String>,
}

/// Built-in AI / agent tool domains that ship with the client. They are fixed and read-only: the user can
/// only append extra domains in `domains`, and these are always active while compat mode is on. Keeping
/// them out of `domains` means an old short stored list can never silently drop a shipped domain.
pub const BUILTIN_AGENT_COMPAT_DOMAINS: [&str; 17] = [
    "+.claude.ai",
    "+.anthropic.com",
    "+.openai.com",
    "+.chatgpt.com",
    "+.oaistatic.com",
    "+.oaiusercontent.com",
    "+.gemini.google.com",
    "+.aistudio.google.com",
    "+.generativelanguage.googleapis.com",
    "+.perplexity.ai",
    "+.cursor.com",
    "+.cursor.sh",
    "+.grok.com",
    "+.x.ai",
    "+.githubcopilot.com",
    "+.huggingface.co",
    "+.poe.com",
];

/// Two-label public suffixes a compat entry must never widen onto (`+.co.uk` would exempt a whole
/// national second-level space from fake-ip). Kept in step with the TypeScript set in `derive.ts`.
pub const AGENT_COMPAT_PUBLIC_SUFFIXES: [&str; 33] = [
    "ac.uk", "co.uk", "gov.uk", "me.uk", "net.uk", "org.uk", "com.cn", "net.cn", "org.cn",
    "gov.cn", "com.tw", "org.tw", "net.tw", "com.hk", "org.hk", "net.hk", "com.au", "net.au",
    "org.au", "co.jp", "or.jp", "ne.jp", "co.kr", "or.kr", "com.br", "com.mx", "com.sg",
    "com.my", "co.in", "com.in", "co.nz", "com.ar", "com.co",
];

/// Strict label-level host validation: ASCII labels of letters/digits/hyphens, no empty label, no
/// leading/trailing hyphen, an alphabetic TLD, no IP literal, no bare public suffix.
pub fn is_valid_agent_compat_host(host: &str) -> bool {
    if host.is_empty() || host.len() > 253 || AGENT_COMPAT_PUBLIC_SUFFIXES.contains(&host) {
        return false;
    }
    let labels: Vec<&str> = host.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    for label in &labels {
        if label.is_empty() || label.len() > 63 {
            return false;
        }
        if label.starts_with('-') || label.ends_with('-') {
            return false;
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return false;
        }
    }
    let tld = labels[labels.len() - 1];
    tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

/// Normalize one compat entry into the mihomo suffix wildcard `+.host`. Accepts a bare host,
/// `*.host`, `+.host`, or a full URL (scheme, userinfo, port and path stripped). A query or
/// fragment without a scheme (`claude.ai?x=1`) is a typo, not a URL, and is rejected. Returns
/// `None` for anything failing strict host validation — callers must reject and name it, never
/// persist it where it can poison every later reload.
pub fn normalize_agent_compat_domain(raw: &str) -> Option<String> {
    let lowered = raw.trim().to_lowercase();
    if lowered.is_empty() {
        return None;
    }
    let (is_url, rest) = match lowered.split_once("://") {
        Some((_, rest)) => (true, rest.to_string()),
        None => (false, lowered),
    };
    if !is_url && rest.chars().any(|c| c == '?' || c == '#') {
        return None;
    }
    let host = rest.split('/').next().unwrap_or_default();
    let host = host.split('?').next().unwrap_or_default();
    let host = host.split('#').next().unwrap_or_default();
    let host = match host.rsplit_once('@') {
        Some((_, after)) => after,
        None => host,
    };
    let host = host.split(':').next().unwrap_or_default();
    let host = host.trim_end_matches('.');
    let host = host
        .strip_prefix("+.")
        .or_else(|| host.strip_prefix("*."))
        .unwrap_or(host);
    if !is_valid_agent_compat_host(host) {
        return None;
    }
    Some(format!("+.{host}"))
}

/// Validate a custom compat list: normalized, de-duplicated entries, or the rejected raw pieces.
/// The save path rejects the whole edit when this errs, so a malformed entry never reaches disk.
pub fn validate_agent_compat_domains(raw: &[String]) -> Result<Vec<String>, Vec<String>> {
    let mut valid: Vec<String> = Vec::new();
    let mut invalid: Vec<String> = Vec::new();
    for item in raw {
        let piece = item.trim();
        if piece.is_empty() {
            continue;
        }
        match normalize_agent_compat_domain(piece) {
            Some(norm) => {
                if !valid.contains(&norm) {
                    valid.push(norm);
                }
            }
            None => invalid.push(piece.to_string()),
        }
    }
    if invalid.is_empty() {
        Ok(valid)
    } else {
        Err(invalid)
    }
}

impl AgentCompatConfig {
    /// Effective domain list: the fixed built-in set plus the user's custom additions, de-duplicated.
    /// The built-ins are never overridden or cleared by the stored list; the stored list only appends.
    pub fn effective_domains(&self) -> Vec<&str> {
        let mut seen: Vec<&str> = Vec::new();
        for raw in BUILTIN_AGENT_COMPAT_DOMAINS.iter().copied().chain(self.domains.iter().map(String::as_str)) {
            if !seen.contains(&raw) {
                seen.push(raw);
            }
        }
        seen
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DnsConfig {
    pub mode: DnsMode,
    pub fake_ip_range: String,
    pub direct_dns: Vec<String>,
    pub gateway_route: String,
    pub fake_ip_filter: Vec<String>,
    pub agent_compat: AgentCompatConfig,
}

impl Default for DnsConfig {
    fn default() -> Self {
        Self {
            mode: DnsMode::FakeIp,
            fake_ip_range: "198.18.0.1/16".into(),
            direct_dns: Vec::new(),
            gateway_route: AUTO.into(),
            fake_ip_filter: Vec::new(),
            agent_compat: AgentCompatConfig::default(),
        }
    }
}

// ---------------------------------------------------------------------------
// rules / geo
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RulesPreset {
    #[serde(rename = "cn-direct")]
    CnDirect,
    #[serde(rename = "global")]
    Global,
    #[serde(rename = "direct")]
    Direct,
    #[serde(rename = "browser-only")]
    BrowserOnly,
}

impl RulesPreset {
    pub fn as_str(&self) -> &'static str {
        match self {
            RulesPreset::CnDirect => "cn-direct",
            RulesPreset::Global => "global",
            RulesPreset::Direct => "direct",
            RulesPreset::BrowserOnly => "browser-only",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RulesConfig {
    pub preset: RulesPreset,
    pub direct_processes: Vec<String>,
    pub proxy_processes: Vec<String>,
    /// Rules are kept as raw JSON here; they are validated by the same rules as `le-cli rules test`.
    pub custom: Vec<serde_json::Value>,
    pub traffic_rules: Vec<serde_json::Value>,
}

impl Default for RulesConfig {
    fn default() -> Self {
        Self {
            preset: RulesPreset::CnDirect,
            direct_processes: Vec::new(),
            proxy_processes: Vec::new(),
            custom: Vec::new(),
            traffic_rules: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GeoConfig {
    pub source: String,
    pub auto_update: bool,
}

// ---------------------------------------------------------------------------
// proxy_policy
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyPolicyMode {
    #[serde(rename = "managed")]
    Managed,
    #[serde(rename = "respect-user")]
    RespectUser,
}

impl ProxyPolicyMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            ProxyPolicyMode::Managed => "managed",
            ProxyPolicyMode::RespectUser => "respect-user",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProxyAction {
    #[serde(rename = "on")]
    On,
    #[serde(rename = "off")]
    Off,
    #[serde(rename = "keep")]
    Keep,
}

/// The three `when_*` fields have no documented default in the contract ("—"), so they stay `None` and
/// the caller decides per condition instead of this layer inventing a policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProxyPolicyConfig {
    pub mode: ProxyPolicyMode,
    pub when_tun_healthy: Option<ProxyAction>,
    pub when_tun_down: Option<ProxyAction>,
    pub when_upstream_down: Option<ProxyAction>,
    pub restore_on_exit: bool,
    pub backup_original: bool,
}

impl Default for ProxyPolicyConfig {
    fn default() -> Self {
        Self {
            mode: ProxyPolicyMode::Managed,
            when_tun_healthy: None,
            when_tun_down: None,
            when_upstream_down: None,
            restore_on_exit: true,
            backup_original: true,
        }
    }
}

// ---------------------------------------------------------------------------
// supervisor / governor / doctor / controller section
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SupervisorConfig {
    pub upstream_interval_s: u64,
    pub upstream_fail_threshold: u32,
    pub health_interval_s: u64,
    pub health_target: String,
    pub fail_threshold: u32,
    pub start_timeout_s: u64,
    pub restart_backoff_s: Vec<u64>,
    pub max_failures_in_10min: u32,
    pub log_rotate_mb: u32,
    pub log_keep: u32,
    pub node_cidr_rebuild: bool,
    /// `bool?`: `None` = enabled (contract §2, §5).
    pub hotspot_compat: Option<bool>,
    pub hotspot_proxy_port: u16,
    /// `bool?`: `None` = enabled (contract §6).
    pub interface_rewire: Option<bool>,
    /// `bool?`: `None` = enabled. GUI-only: when the window is up and the service is running, close a
    /// leftover loopback system proxy that another VPN left behind. The service itself never reads this.
    pub auto_clear_residual_proxy: Option<bool>,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            upstream_interval_s: 15,
            upstream_fail_threshold: 3,
            health_interval_s: 60,
            health_target: "1.1.1.1:443".into(),
            fail_threshold: 3,
            start_timeout_s: 14,
            restart_backoff_s: vec![5, 15, 60],
            max_failures_in_10min: 3,
            log_rotate_mb: 10,
            log_keep: 3,
            node_cidr_rebuild: false,
            hotspot_compat: None,
            hotspot_proxy_port: 8899,
            interface_rewire: None,
            auto_clear_residual_proxy: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct GovernorConfig {
    pub poll_ms: u32,
    pub tun_health_interval_s: u64,
    pub flush_dns: bool,
}

impl Default for GovernorConfig {
    fn default() -> Self {
        Self { poll_ms: 2000, tun_health_interval_s: 60, flush_dns: true }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DoctorConfig {
    pub redact_paths: bool,
}

impl Default for DoctorConfig {
    fn default() -> Self {
        Self { redact_paths: true }
    }
}

/// The `controller` section of the config file — not the same thing as `data\controller.json`
/// (see [`crate::controller::ControllerConfig`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControllerSection {
    pub enabled: bool,
    pub port: u16,
    pub find_process: bool,
}

impl Default for ControllerSection {
    fn default() -> Self {
        Self { enabled: false, port: 9090, find_process: true }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_the_contract_table() {
        let cfg = LocalEgressConfig::default();
        assert_eq!(cfg.version, 1);
        assert_eq!(cfg.paths.root, "auto");
        assert!(cfg.upstream.udp);
        assert_eq!(cfg.upstream.health_timeout_ms, 800);
        assert!(cfg.tun.enabled);
        assert_eq!(cfg.tun.adapter_name, "Meta");
        assert_eq!(cfg.tun.stack, TunStack::Gvisor);
        assert_eq!(cfg.tun.mtu, 1500);
        assert!(cfg.tun.auto_route);
        assert!(!cfg.tun.strict_route);
        assert_eq!(cfg.tun.dns_hijack, vec!["any:53".to_string()]);
        assert!(!cfg.ip.ipv6);
        assert!(cfg.ip.disable_ipv6_on_tun);
        assert_eq!(cfg.dns.fake_ip_range, "198.18.0.1/16");
        assert_eq!(cfg.dns.gateway_route, "auto");
        assert_eq!(cfg.rules.preset, RulesPreset::CnDirect);
        assert!(cfg.proxy_policy.restore_on_exit);
        assert!(cfg.proxy_policy.backup_original);
        assert_eq!(cfg.supervisor.upstream_interval_s, 15);
        assert_eq!(cfg.supervisor.upstream_fail_threshold, 3);
        assert_eq!(cfg.supervisor.health_interval_s, 60);
        assert_eq!(cfg.supervisor.health_target, "1.1.1.1:443");
        assert_eq!(cfg.supervisor.start_timeout_s, 14);
        assert_eq!(cfg.supervisor.restart_backoff_s, vec![5, 15, 60]);
        assert_eq!(cfg.supervisor.max_failures_in_10min, 3);
        assert_eq!(cfg.supervisor.log_rotate_mb, 10);
        assert_eq!(cfg.supervisor.log_keep, 3);
        assert!(!cfg.supervisor.node_cidr_rebuild);
        assert_eq!(cfg.supervisor.hotspot_proxy_port, 8899);
        assert_eq!(cfg.governor.poll_ms, 2000);
        assert_eq!(cfg.governor.tun_health_interval_s, 60);
        assert!(cfg.governor.flush_dns);
        assert!(cfg.doctor.redact_paths);
        assert!(!cfg.controller.enabled);
        assert_eq!(cfg.controller.port, 9090);
        assert!(cfg.controller.find_process);
        // optional bools: absent means enabled
        assert!(cfg.hotspot_compat_enabled());
        assert!(cfg.interface_rewire_enabled());
        assert!(cfg.auto_follow_enabled());
        assert!(cfg.auto_clear_residual_proxy_enabled());
    }

    #[test]
    fn effective_compat_domains_are_builtins_plus_custom_without_dupes() {
        let cfg = LocalEgressConfig::default();
        // Default: only the fixed built-in set; nothing is stored as a custom addition.
        assert_eq!(cfg.dns.agent_compat.domains.len(), 0);
        assert_eq!(cfg.dns.agent_compat.effective_domains().len(), BUILTIN_AGENT_COMPAT_DOMAINS.len());

        let mut with_custom = cfg.clone();
        with_custom.dns.agent_compat.domains = vec![
            "+.claude.ai".to_string(), // duplicates a built-in
            "*.extra-agent.com".to_string(),
        ];
        let effective = with_custom.dns.agent_compat.effective_domains();
        assert!(effective.contains(&"+.x.ai"));
        assert!(effective.contains(&"*.extra-agent.com"));
        assert_eq!(effective.iter().filter(|d| **d == "+.claude.ai").count(), 1);
    }

    #[test]
    fn absent_fields_fall_back_and_unknown_fields_are_ignored() {
        let text = r#"{
            "version": 1,
            "future_section": {"whatever": [1, 2, 3]},
            "tun": {"mtu": 1400, "adapter_name": "MetaTest", "unknown_key": true},
            "supervisor": {"log_keep": 7, "log_rotate_mb": 0},
            "upstream": {"host": "127.0.0.1", "port": 1080, "type": "http"}
        }"#;
        let cfg = LocalEgressConfig::from_json(text).expect("tolerant parse");
        assert_eq!(cfg.tun.mtu, 1400);
        assert_eq!(cfg.tun.adapter_name, "MetaTest");
        // untouched fields keep their defaults
        assert_eq!(cfg.tun.stack, TunStack::Gvisor);
        assert!(cfg.tun.enabled);
        assert_eq!(cfg.supervisor.log_keep, 7);
        assert_eq!(cfg.upstream.port, 1080);
        assert_eq!(cfg.upstream.kind, UpstreamKind::Http);
        assert!(cfg.upstream.udp, "absent bool keeps the default");

        let mut normalized = cfg.clone();
        normalized.normalize();
        assert_eq!(normalized.supervisor.log_rotate_mb, 10, "0 falls back to 10");
        assert_eq!(normalized.effective_log_copies(), 7);
    }

    #[test]
    fn log_copies_and_mtu_are_clamped() {
        let mut cfg = LocalEgressConfig::from_json(r#"{"version":1,"supervisor":{"log_keep":0},"tun":{"mtu":64}}"#)
            .expect("parse");
        cfg.normalize();
        assert_eq!(cfg.supervisor.log_keep, 1);
        assert_eq!(cfg.tun.mtu, 1280);
        assert_eq!(cfg.effective_log_copies(), 1);

        let mut high = LocalEgressConfig::default();
        high.supervisor.log_keep = 99;
        assert_eq!(high.effective_log_copies(), 20);
    }

    #[test]
    fn version_and_port_validation() {
        let mut cfg = LocalEgressConfig::default();
        assert!(cfg.validate().is_ok());

        cfg.version = 2;
        assert_eq!(cfg.validate(), Err(ConfigError::UnsupportedVersion(2)));

        let mut cfg = LocalEgressConfig::default();
        cfg.upstream.port = 8899;
        assert!(cfg.validate().is_err(), "hotspot port collides with the upstream port");

        let mut cfg = LocalEgressConfig::default();
        cfg.supervisor.hotspot_proxy_port = 9090;
        assert!(cfg.validate().is_err(), "hotspot port collides with the controller");
    }

    #[test]
    fn data_dir_resolution() {
        let cfg = LocalEgressConfig::default();
        let root = std::path::Path::new(r"C:\ProgramData\LocalEgress");
        assert_eq!(cfg.resolve_data_dir(root), root.join("data"));

        let mut explicit = LocalEgressConfig::default();
        explicit.paths.data = r"D:\elsewhere".into();
        assert_eq!(
            explicit.resolve_data_dir(root),
            std::path::PathBuf::from(r"D:\elsewhere")
        );
    }

    #[test]
    fn optional_bools_round_trip_as_null_when_unset() {
        let cfg = LocalEgressConfig::default();
        let text = serde_json::to_string(&cfg).expect("serialize");
        assert!(text.contains("\"hotspot_compat\":null"));
        assert!(text.contains("\"auto_follow\":null"));
        let back = LocalEgressConfig::from_json(&text).expect("deserialize");
        assert_eq!(back, cfg);
    }
}
