//! The wire shapes between the Rust commands and the React views.
//!
//! These are deliberately *separate* from the `le-core` types: the core structs are the on-disk
//! contract, and a view that renames or trims a field must not force a change there. Everything here is
//! display data — no secret, no path outside the root, no raw `password_dpapi`.

use le_core::win::adapter::AdapterInfo;
use le_core::win::listeners::TcpListenerInfo;
use le_core::StatusSnapshot;
use serde::Serialize;

/// Everything the overview needs, in one round trip.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotDto {
    /// Absolute root the window is reading (`LOCALEGRESS_ROOT` or the exe-relative default).
    pub root: String,
    /// `VERSION` of that root, `None` when the file is missing.
    pub version: Option<String>,
    /// `data\status.json`, every field defaulted by `le-core`.
    pub status: StatusSnapshot,
    /// `false` when the file is absent or unreadable — the view says "no snapshot" instead of "idle".
    pub status_present: bool,
    /// Parse error, shown verbatim; empty when the snapshot loaded.
    pub status_error: String,
    /// Live answer from the SCM, independent of the `service` word inside an old `status.json`.
    pub service_running: bool,
    /// Age of `status.json` in seconds; `None` when the file is missing or its mtime cannot be read.
    pub status_age_sec: Option<u64>,
}

/// H2 核心管理: the service-collected fingerprint facts. The window only displays these; it never reads
/// the core controller directly and never computes a verdict of its own.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreInfoDto {
    pub core_kind: String,
    pub version: String,
    pub controller_ok: bool,
    pub tun_enable: bool,
    pub tun_adapter: String,
    pub adapter_present: bool,
    pub expected_process: String,
    pub process_name: String,
    pub process_running: bool,
    pub fake_ip_pool: String,
    pub config_generated: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VersionDto {
    pub root: String,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListenerDto {
    pub address: String,
    pub port: u16,
    pub pid: u32,
    /// Empty when the pid could not be resolved to an image name.
    pub process: String,
    /// A port this product pins to the top of the table — the live upstream, the controller, the hotspot.
    pub pinned: bool,
    /// Bound to every interface, which the contract forbids for the hotspot proxy.
    pub wildcard: bool,
}

impl ListenerDto {
    /// Build the row against the *live* pin list, so a moved upstream port stays pinned.
    pub fn from_core(info: &TcpListenerInfo, pinned: &[u16]) -> Self {
        Self {
            address: info.address.clone(),
            port: info.port,
            pid: info.pid,
            process: info.process.clone().unwrap_or_default(),
            pinned: pinned.contains(&info.port),
            wildcard: info.is_wildcard(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdapterDto {
    pub name: String,
    pub description: String,
    pub if_index: u32,
    pub is_up: bool,
    pub is_wireless: bool,
    /// Empty when the adapter has no IPv4 address.
    pub ipv4: String,
    pub prefix_len: u8,
    /// Empty when the adapter has no gateway of record.
    pub gateway: String,
    /// Address inside `192.168.137.0/24` — the ICS soft-AP subnet.
    pub is_hotspot: bool,
    /// The interface the current default route leaves through.
    pub is_default: bool,
    /// `tun` | `loopback` | `hotspot` | `wireless` | `ethernet` | `down`. See [`adapter_kind`].
    pub kind: &'static str,
}

impl AdapterDto {
    pub fn from_core(info: &AdapterInfo, default_index: Option<u32>, tun_name: &str) -> Self {
        Self {
            name: info.name.clone(),
            description: info.description.clone(),
            if_index: info.if_index,
            is_up: info.is_up,
            is_wireless: info.is_wireless,
            ipv4: info.ipv4.map(|ip| ip.to_string()).unwrap_or_default(),
            prefix_len: info.prefix_len,
            gateway: info.gateway.map(|ip| ip.to_string()).unwrap_or_default(),
            is_hotspot: info.is_hotspot(),
            is_default: default_index == Some(info.if_index),
            kind: adapter_kind(info, tun_name),
        }
    }
}

/// What an adapter *is*, not what it links at. `Meta` is a TUN device and `Loopback` is the loopback
/// interface — calling either of them "wired" (which the first R3 build did) is simply wrong.
///
/// Order matters: a down adapter is down, then the two virtual kinds, then the hotspot subnet, and only
/// then the physical media type.
pub fn adapter_kind(info: &AdapterInfo, tun_name: &str) -> &'static str {
    if !info.is_up {
        return "down";
    }
    let name = info.name.to_ascii_lowercase();
    let description = info.description.to_ascii_lowercase();
    if name.contains("loopback") || description.contains("loopback") {
        return "loopback";
    }
    let tun_name = tun_name.trim().to_ascii_lowercase();
    let is_tun = (!tun_name.is_empty()
        && (name == tun_name || description == tun_name || name.contains(&tun_name)))
        || description.contains("wintun")
        || description.contains("tap-windows")
        || name.contains("wintun");
    if is_tun {
        return "tun";
    }
    if info.is_hotspot() {
        return "hotspot";
    }
    if info.is_wireless {
        return "wireless";
    }
    "ethernet"
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RouteDto {
    pub interface_index: u32,
    pub gateway: String,
    pub prefix_len: u8,
    /// Friendly name of `interface_index`, empty when the adapter is gone.
    pub adapter: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AdaptersDto {
    pub adapters: Vec<AdapterDto>,
    pub default_route: Option<RouteDto>,
    /// Name of the adapter currently inside `192.168.137.0/24`, empty when the hotspot is off.
    pub hotspot: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigDto {
    /// `false` when `config\localegress.json` is absent — the defaults below still describe the contract.
    pub present: bool,
    pub error: String,
    pub upstream_kind: String,
    pub upstream_host: String,
    pub upstream_port: u16,
    pub upstream_udp: bool,
    /// `socks5 1.2.3.4:1080` per entry, the way the form edits them.
    pub fallbacks: Vec<String>,
    pub auto_detect: bool,
    /// Service-side upstream port migration on (default). Distinct from `auto_detect`: this follows a port
    /// move only after the old handshake fails and a new one answers.
    pub auto_follow: bool,
    pub tun_enabled: bool,
    pub tun_adapter: String,
    pub tun_stack: String,
    pub tun_mtu: u16,
    pub ipv6: bool,
    pub disable_ipv6_on_tun: bool,
    pub dns_mode: String,
    /// Agent compatibility: keep the listed AI/agent domains out of fake-ip so their real public IP is
    /// returned; resolution rides proxy-bound DoH, traffic still follows the existing rules.
    pub agent_compat: bool,
    pub agent_compat_domains: Vec<String>,
    pub rules_preset: String,
    pub proxy_mode: String,
    pub find_process: bool,
    pub hotspot_compat: bool,
    pub hotspot_proxy_port: u16,
    /// GUI watchdog: close a leftover loopback system proxy while the service is Running.
    pub auto_clear_residual_proxy: bool,
    pub log_rotate_mb: u32,
    pub log_keep: u32,
    pub controller_enabled: bool,
    pub controller_port: u16,
    /// Selected core (`mihomo` | `clash-rs`). H1: absent means `clash-rs`.
    pub core_kind: String,
    /// H2 设置: patch without asking (j4.8 strong-kill is never automatic).
    pub auto_patch: bool,
    pub audit_enabled: bool,
    pub audit_max_age_s: u64,
    pub audit_debounce_s: u64,

}

impl ConfigDto {
    pub fn from_core(cfg: &le_core::LocalEgressConfig) -> Self {
        Self {
            present: true,
            error: String::new(),
            upstream_kind: cfg.upstream.kind.as_str().to_string(),
            upstream_host: cfg.upstream.host.clone(),
            upstream_port: cfg.upstream.port,
            upstream_udp: cfg.upstream.udp,
            fallbacks: cfg
                .upstream
                .fallbacks
                .iter()
                .map(|item| {
                    format!(
                        "{} {}:{}",
                        item.kind.map(|kind| kind.as_str()).unwrap_or(cfg.upstream.kind.as_str()),
                        item.host,
                        item.port
                    )
                })
                .collect(),
            auto_detect: cfg.upstream.auto_detect,
            auto_follow: cfg.auto_follow_enabled(),
            tun_enabled: cfg.tun.enabled,
            tun_adapter: cfg.tun.adapter_name.clone(),
            tun_stack: cfg.tun.stack.as_str().to_string(),
            tun_mtu: cfg.tun.mtu,
            ipv6: cfg.ip.ipv6,
            disable_ipv6_on_tun: cfg.ip.disable_ipv6_on_tun,
            dns_mode: cfg.dns.mode.as_str().to_string(),
            agent_compat: cfg.dns.agent_compat.enabled,
            agent_compat_domains: cfg.dns.agent_compat.domains.clone(),
            rules_preset: cfg.rules.preset.as_str().to_string(),
            proxy_mode: cfg.proxy_policy.mode.as_str().to_string(),
            find_process: cfg.controller.find_process,
            hotspot_compat: cfg.hotspot_compat_enabled(),
            hotspot_proxy_port: cfg.supervisor.hotspot_proxy_port,
            auto_clear_residual_proxy: cfg.auto_clear_residual_proxy_enabled(),
            log_rotate_mb: cfg.supervisor.log_rotate_mb,
            log_keep: cfg.effective_log_copies(),
            controller_enabled: cfg.controller.enabled,
            controller_port: cfg.controller.port,
            core_kind: cfg.core.as_str().to_string(),
            auto_patch: cfg.audit.auto_patch,
            audit_enabled: cfg.audit.is_enabled(),
            audit_max_age_s: cfg.audit.result_max_age_seconds,
            audit_debounce_s: cfg.audit.debounce_seconds,
        }
    }

    /// The same shape with `present == false`, for a missing or unparseable file.
    pub fn missing(error: String) -> Self {
        let mut dto = Self::from_core(&le_core::LocalEgressConfig::default());
        dto.present = false;
        dto.error = error;
        dto
    }
}

/// `GET /connections`, folded by `le_core::connections` and stamped for the view.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionsDto {
    pub checked_at: String,
    #[serde(flatten)]
    pub summary: le_core::ConnectionsSummary,
}

/// One line of the checks view.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckDto {
    pub id: &'static str,
    pub label: &'static str,
    /// `ok` | `warn` | `bad` | `unknown` — the view only maps these to a dot colour.
    pub state: &'static str,
    pub detail: String,
}

impl CheckDto {
    pub fn new(id: &'static str, label: &'static str, state: &'static str, detail: String) -> Self {
        Self { id, label, state, detail }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagDto {
    /// Absolute path of the archive, empty on a dry run.
    pub path: String,
    /// Entries written (or planned, on a dry run).
    pub files: usize,
    /// Entries whose source file was absent.
    pub absent: usize,
    pub secrets: usize,
    pub ips: usize,
    pub masked_paths: usize,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LogTailDto {
    pub name: String,
    pub lines: Vec<String>,
    pub total_lines: usize,
    pub error: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryDto {
    pub requested_at: String,
    /// Where the drop file landed, so the view can show it.
    pub path: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_config_reads_as_the_contract_defaults() {
        let dto = ConfigDto::missing("no file".to_string());
        assert!(!dto.present);
        assert_eq!(dto.error, "no file");
        // The defaults still describe the contract, which is what the view renders.
        assert_eq!(dto.tun_adapter, "Meta");
        assert_eq!(dto.hotspot_proxy_port, 8899);
        assert_eq!(dto.log_rotate_mb, 10);
        assert_eq!(dto.log_keep, 3);
    }

    #[test]
    fn the_controller_secret_never_enters_a_dto() {
        // Not "empty": the field does not exist at the IPC boundary at all, so a view can never read it.
        let dto = ConfigDto::from_core(&le_core::LocalEgressConfig::default());
        let text = serde_json::to_string(&dto).expect("serialize");
        assert!(!text.contains("controllerSecret"), "{text}");
        assert!(!text.contains("controller_secret"), "{text}");
    }

    fn adapter(name: &str, description: &str, wireless: bool, up: bool, ip: &str) -> AdapterInfo {
        AdapterInfo {
            name: name.to_string(),
            description: description.to_string(),
            guid: "{BBBBBBBB-0000-0000-0000-000000000007}".to_string(),
            if_index: 7,
            is_up: up,
            is_wireless: wireless,
            ipv4: if ip.is_empty() {
                None
            } else {
                Some(ip.parse().expect("test address"))
            },
            prefix_len: 24,
            gateway: None,
        }
    }

    #[test]
    fn adapter_kind_labels_tun_and_loopback_instead_of_wired() {
        // The exact two rows that R3 mislabelled as wired.
        assert_eq!(
            adapter_kind(&adapter("Meta", "Meta Tunnel", false, true, "198.18.0.2"), "Meta"),
            "tun"
        );
        assert_eq!(
            adapter_kind(&adapter("Loopback", "Loopback Pseudo-Interface 1", false, true, "127.0.0.1"), "Meta"),
            "loopback"
        );
        // Physical media still read as media.
        assert_eq!(
            adapter_kind(&adapter("Ethernet", "Realtek PCIe GbE Family Controller", false, true, "10.20.30.44"), "Meta"),
            "ethernet"
        );
        assert_eq!(
            adapter_kind(&adapter("WLAN", "Intel(R) Wi-Fi 6 AX201", true, true, "10.20.30.50"), "Meta"),
            "wireless"
        );
        // A soft AP inside the ICS subnet is the hotspot, not a wired link.
        assert_eq!(
            adapter_kind(&adapter("Local Area Connection* 10", "Microsoft Wi-Fi Direct", true, true, "192.168.137.1"), "Meta"),
            "hotspot"
        );
        // Down wins over every other label.
        assert_eq!(
            adapter_kind(&adapter("Meta", "Meta Tunnel", false, false, ""), "Meta"),
            "down"
        );
        // A renamed TUN still matches through the description.
        assert_eq!(
            adapter_kind(&adapter("le-tun", "wintun userspace tunnel", false, true, "198.18.0.2"), "Meta"),
            "tun"
        );
    }

    #[test]
    fn adapter_dto_carries_the_kind_and_the_default_flag() {
        let info = adapter("Meta", "Meta Tunnel", false, true, "198.18.0.2");
        let dto = AdapterDto::from_core(&info, Some(7), "Meta");
        assert_eq!(dto.kind, "tun");
        assert!(dto.is_default);
        let text = serde_json::to_string(&dto).expect("serialize");
        assert!(text.contains("\"kind\":\"tun\""));
    }
}
