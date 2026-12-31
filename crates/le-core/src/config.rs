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
    /// The upstream audit ("雷霆检查"). Present since 2.3.0; absent means its defaults.
    pub audit: AuditConfig,
    /// Selectable core. H1 (3.0): new installs and old configs without this field default to `clash-rs`;
    /// an explicit `"core": "mihomo"` is never overwritten by migration.
    pub core: CoreKind,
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
            audit: AuditConfig::default(),
            core: CoreKind::ClashRs,
        }
    }
}

/// Which core binary the service starts. H1: `clash-rs` is the 3.0 default; `mihomo` stays as the
/// explicit one-click rollback channel and is never deleted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CoreKind {
    #[serde(rename = "mihomo")]
    Mihomo,
    #[serde(rename = "clash-rs")]
    ClashRs,
}

impl CoreKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            CoreKind::Mihomo => "mihomo",
            CoreKind::ClashRs => "clash-rs",
        }
    }

    pub fn from_str_lossy(text: &str) -> Self {
        if text.trim().eq_ignore_ascii_case("clash-rs") {
            CoreKind::ClashRs
        } else {
            CoreKind::Mihomo
        }
    }
}

impl Default for CoreKind {
    fn default() -> Self {
        CoreKind::ClashRs
    }
}

impl LocalEgressConfig {
    /// Parse a config file body. Unknown fields and absent optional sections are tolerated.
    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        let cfg: Self = serde_json::from_str(text)?;
        Ok(cfg)
    }

    /// H1/H4: parse a stored config and report every absent field that was migrated to the 3.0 default.
    /// Explicit user choices (`core: "mihomo"`, `agent_compat.enabled: false`) are never overwritten;
    /// the migration is recorded in the watcher log by the caller, not silently applied.
    pub fn from_json_with_migrations(text: &str) -> Result<(Self, Vec<String>), serde_json::Error> {
        let mut cfg: Self = serde_json::from_str(text)?;
        let mut migrations = Vec::new();
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(text) {
            if value.get("core").is_none() {
                cfg.core = CoreKind::ClashRs;
                migrations.push("config-migrate field=core from=absent to=clash-rs".to_string());
            }
            let compat_absent = value
                .get("dns")
                .and_then(|dns| dns.get("agent_compat"))
                .map_or(true, |compat| compat.get("enabled").is_none());
            if compat_absent {
                cfg.dns.agent_compat.enabled = true;
                migrations.push("config-migrate field=dns.agent_compat.enabled from=absent to=true".to_string());
            }
        }
        Ok((cfg, migrations))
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
        self.audit.normalize();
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

/// The TUN device the given core actually creates on this machine.
///
/// `tun.adapter_name` is the app-level name the **mihomo** channel binds (`Meta` by default). The fork never
/// creates that device: [`crate::clashrs::translate`] rewrites `tun.interface-name` into `tun.device-id:
/// LocalEgress-TUN` unconditionally. Every reader that asks "is our tunnel up" — health, the evidence chain,
/// the fingerprint table — has to take the name from the core that is running, or a fork run is judged
/// against a device that does not exist (and a leftover `Meta` adapter is mistaken for ours).
pub fn tun_device_name(core: CoreKind, tun: &TunConfig) -> String {
    match core {
        CoreKind::Mihomo => tun.adapter_name.trim().to_string(),
        CoreKind::ClashRs => crate::clashrs::FORK_TUN_DEVICE_ID.to_string(),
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
fn default_agent_compat_enabled() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentCompatConfig {
    #[serde(default = "default_agent_compat_enabled")]
    pub enabled: bool,
    /// mihomo suffix wildcards (`+.example.com`). Normalized on render; the stored form is kept verbatim.
    pub domains: Vec<String>,
}

/// Built-in AI / agent tool domains that ship with the client. They are fixed and read-only: the user can
/// only append extra domains in `domains`, and these are always active while compat mode is on. Keeping
/// them out of `domains` means an old short stored list can never silently drop a shipped domain.
impl Default for AgentCompatConfig {
    fn default() -> Self {
        Self { enabled: true, domains: Vec::new() }
    }
}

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

/// The `audit` section — the milestone reform's knobs (spec §5 U1/U2/U4/U8).
///
/// An install that predates this section has no `audit` key at all, and `serde(default)` gives it the
/// **new** behaviour: the service starts as an inspector of the upstream instead of a TUN grabber. That is
/// the point of the release, so it is not hidden behind "absent means old"; the escape hatch is explicit —
/// `"enabled": false` restores the 2.2.x start-the-core-immediately flow, and the settings write it as a
/// visible choice rather than a silent fallback.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AuditConfig {
    /// Run the thunder check and gate the core on its verdict. `false` = the pre-2.3 flow.
    pub enabled: Option<bool>,
    /// S1–S3: how long the service waits for the upstream before saying `upstream-down`.
    pub wait_seconds: u64,
    /// P0.2: one probe's budget, and how many times it is retried inside that budget.
    pub probe_timeout_ms: u64,
    pub probe_retry: u32,
    /// S6: minimum gap between two automatic checks; a burst of changes merges into one.
    pub debounce_seconds: u64,
    /// M3/U8: after this age the last report is shown as expired and re-run.
    pub result_max_age_seconds: u64,
    /// P4/U4: key sites whose region is compared with the exit country.
    pub sites: Vec<String>,
    /// J6/U6: patch without asking. Off by default — tell first, act on consent.
    pub auto_patch: bool,
    /// J1: what the service does with the machine. `true` = it stays out of the way — no TUN — while the audit
    /// has not licensed a takeover; a passing audit keeps it standing by. `false` = after a `passed` tier it
    /// builds the tunnel as 2.2.x did.
    ///
    /// R4.2 of the 2.3.0 review: this used to be called `standby_when_passed`, which described only half of
    /// what it does (a leak stands by too). The old key is still read as an alias so an existing install keeps
    /// its choice; the settings page writes the new name.
    #[serde(alias = "standby_when_passed")]
    pub standby_default: Option<bool>,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            enabled: Some(true),
            wait_seconds: crate::audit::DEFAULT_WAIT_SECONDS,
            probe_timeout_ms: crate::audit::DEFAULT_PROBE_TIMEOUT_MS,
            probe_retry: crate::audit::DEFAULT_PROBE_RETRY,
            debounce_seconds: crate::audit::DEFAULT_DEBOUNCE_SECONDS,
            result_max_age_seconds: crate::audit::DEFAULT_RESULT_MAX_AGE_SECONDS,
            sites: vec!["www.google.com".to_string()],
            auto_patch: false,
            standby_default: Some(true),
        }
    }
}

impl AuditConfig {
    /// `bool?`: absent means enabled — the reform is the default.
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(true)
    }

    /// `bool?`: absent means the service stands by. Named for what it is — the default posture, not a
    /// condition on the tier (see the field's comment).
    pub fn stands_by_default(&self) -> bool {
        self.standby_default.unwrap_or(true)
    }

    /// Clamp to the ranges the service can actually honour, so a hand-edited file cannot make the check
    /// spin (0 s debounce) or wait forever. Idempotent.
    pub fn normalize(&mut self) {
        // One second is the shortest window that still means "wait at all"; a hand-edited 0 would be a
        // deadline in the past, which reads as a refusal rather than a wait.
        self.wait_seconds = self.wait_seconds.clamp(1, 900);
        self.probe_timeout_ms = self.probe_timeout_ms.clamp(1_000, 20_000);
        self.probe_retry = self.probe_retry.min(3);
        self.debounce_seconds = self.debounce_seconds.clamp(5, 600);
        self.result_max_age_seconds = self.result_max_age_seconds.clamp(60, 86_400);
        if self.sites.len() > 8 {
            self.sites.truncate(8);
        }
        for site in &mut self.sites {
            *site = site.trim().to_ascii_lowercase();
        }
        self.sites.retain(|site| !site.is_empty() && site.contains('.'));
        if self.sites.is_empty() {
            self.sites.push("www.google.com".to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tun_device_name_follows_the_core_that_runs() {
        // `adapter_name` is the mihomo channel's device; the fork names its own device and ignores it.
        let mut cfg = LocalEgressConfig::default();
        assert_eq!(tun_device_name(CoreKind::Mihomo, &cfg.tun), "Meta");
        cfg.tun.adapter_name = "MyTun".into();
        assert_eq!(tun_device_name(CoreKind::Mihomo, &cfg.tun), "MyTun");
        assert_eq!(tun_device_name(CoreKind::ClashRs, &cfg.tun), crate::clashrs::FORK_TUN_DEVICE_ID);
    }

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
        assert_eq!(cfg.core, CoreKind::ClashRs, "H1: fork is the 3.0 default core");
        assert!(cfg.dns.agent_compat.enabled, "H4: agent compat defaults on");
    }

    #[test]
    fn an_old_config_without_the_core_field_migrates_to_fork_and_keeps_explicit_choices() {
        // H1 #1: absent `core` migrates to fork and says so; H4: absent compat flag defaults on.
        let (cfg, migrations) = LocalEgressConfig::from_json_with_migrations(r#"{"version":1,"tun":{"mtu":1400}}"#)
            .expect("old config still loads");
        assert_eq!(cfg.core, CoreKind::ClashRs);
        assert!(cfg.dns.agent_compat.enabled);
        assert!(migrations.contains(&"config-migrate field=core from=absent to=clash-rs".to_string()));
        assert!(migrations.contains(&"config-migrate field=dns.agent_compat.enabled from=absent to=true".to_string()));

        // H1 #2: an explicit mihomo choice is never overwritten; explicit compat off stays off.
        let (explicit, migrations) = LocalEgressConfig::from_json_with_migrations(
            r#"{"version":1,"core":"mihomo","dns":{"agent_compat":{"enabled":false}}}"#,
        )
        .expect("explicit choices parse");
        assert_eq!(explicit.core, CoreKind::Mihomo);
        assert!(!explicit.dns.agent_compat.enabled);
        assert!(migrations.is_empty(), "no migration for explicit choices: {migrations:?}");

        let clash = LocalEgressConfig::from_json(r#"{"version":1,"core":"clash-rs"}"#)
            .expect("clash-rs selection parses");
        assert_eq!(clash.core, CoreKind::ClashRs);
        assert_eq!(serde_json::to_string(&clash).expect("serialize").contains("\"core\":\"clash-rs\""), true);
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

    /// The clamp the service runs on every load: a hand-edited window of zero must not become a refusal or a
    /// spin, and the key-site list must not keep blanks or hostnames a redirect can never name.
    #[test]
    fn the_audit_section_is_clamped_to_windows_it_can_honour() {
        let mut cfg = LocalEgressConfig::from_json(
            r#"{"version":1,"audit":{"enabled":false,"wait_seconds":0,"probe_timeout_ms":10,"probe_retry":9,"debounce_seconds":0,"result_max_age_seconds":1,"sites":[" WWW.Google.com ","","no-dot"]}}"#,
        )
        .expect("parse");
        assert!(!cfg.audit.is_enabled(), "an explicit false is the 2.2.x escape hatch");
        cfg.normalize();
        assert_eq!(cfg.audit.wait_seconds, 1);
        assert_eq!(cfg.audit.probe_timeout_ms, 1_000);
        assert_eq!(cfg.audit.probe_retry, 3);
        assert_eq!(cfg.audit.debounce_seconds, 5);
        assert_eq!(cfg.audit.result_max_age_seconds, 60);
        assert_eq!(cfg.audit.sites, vec!["www.google.com".to_string()]);

        // Absent means on: the reform is the shipped default, not a hidden opt-in.
        let shipped = LocalEgressConfig::default();
        assert!(shipped.audit.is_enabled());
        assert!(shipped.audit.stands_by_default(), "a passing audit keeps the TUN down (J1)");
        assert!(!shipped.audit.auto_patch, "a patch needs consent (J6)");
    }

    #[test]
    fn log_copies_and_mtu_are_clamped() {        let mut cfg = LocalEgressConfig::from_json(r#"{"version":1,"supervisor":{"log_keep":0},"tun":{"mtu":64}}"#)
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
