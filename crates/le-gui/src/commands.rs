//! The `invoke` surface.
//!
//! Read-only views (`read_*`, `list_*`) are safe by construction: they parse files under the root and
//! enumerate native tables. The write paths (`save_upstream`, `save_settings`, `save_rules`,
//! `set_process_rule`, `set_preset`, `set_paused`, `reload_configs`) all go through [`crate::apply`], which
//! validates, writes atomically and demands a `GET /configs` read-back before it reports anything as applied.
//!
//! Rules that hold for every command below:
//!
//! - nothing here reads `data\controller.json` into a view — the secret never crosses the IPC boundary;
//! - no shell is involved anywhere: the one child process is `schtasks.exe` in [`crate::autostart`], started
//!   with an argument vector (never a command string), and only from the Settings switch;
//! - a failure comes back as `Err(String)` describing what could not be read, never as a panic.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use le_core::fsx::{self, atomic_write};
use le_core::win::{adapter, listeners, process, route, service};
use le_core::config::CoreKind;
use le_core::{version, AppPaths, ControllerClient, LocalEgressConfig, StatusSnapshot};
use tauri::{AppHandle, Manager, State};

use crate::apply::{self, ReloadReport, SettingsEdit, UpstreamEdit, WriteReport};
use crate::diag_export;
use crate::dto::{
    AdapterDto, AdaptersDto, CheckDto, ConfigDto, ConnectionsDto, DiagDto, ListenerDto, LogTailDto,
    RecoveryDto, RouteDto, SnapshotDto, VersionDto,
};
use crate::probe_cmd::{self, EndpointTestDto, LocalProxyDto, ProbeDto, ProbeStore, ResolveDto};

/// The service name the SCM knows, and the log files the tail view may read.
pub const SERVICE_NAME: &str = "LocalEgress";
pub const LOG_NAMES: [&str; 3] = ["watcher.log", "guard.log", "upstream-switch.log"];
pub const LOG_LINES_DEFAULT: u32 = 20;
pub const LOG_LINES_MAX: u32 = 500;
/// `diag --logs` bounds from contract §8.
pub const DIAG_LOGS_DEFAULT: u32 = 200;
pub const DIAG_LOGS_MIN: u32 = 20;
pub const DIAG_LOGS_MAX: u32 = 5000;

/// What the commands need: where the root is, plus the probe cache. Resolved once at startup.
pub struct AppState {
    pub paths: AppPaths,
    pub probe: ProbeStore,
    /// The 15 s sampler behind the Quality view. Owned here so the thread lives exactly as long as the
    /// window does; when the window closes, sampling stops — which the view says out loud.
    pub quality: std::sync::Arc<crate::metrics_cmd::MetricsStore>,
}

impl AppState {
    pub fn discover() -> Self {
        let paths = AppPaths::discover();
        let quality = crate::metrics_cmd::spawn(paths.clone());
        Self { paths, probe: ProbeStore::new(), quality }
    }
}

// ---------------------------------------------------------------------------
// read-only views
// ---------------------------------------------------------------------------

/// Seconds since `status.json` was last written. Missing files and clocks that moved backwards simply
/// return `None`; the view falls back to its existing "no snapshot" wording.
fn status_age_sec(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    SystemTime::now().duration_since(modified).ok().map(|age| age.as_secs())
}

/// v6.1.3: a request file only works while the service is alive to consume it. Probe the SCM before
/// writing, and return a plain Chinese error instead of dropping the request into a black hole.
fn service_gate(probed: Result<service::ServiceState, String>, what: &str) -> Result<(), String> {
    match probed {
        Ok(state) if state.is_running() => Ok(()),
        Ok(state) => Err(format!(
            "服务未运行（当前状态：{state}），无法{what}。请先在总览点「启动服务」，等状态刷新后再试。"
        )),
        Err(err) => Err(format!(
            "无法确认 LocalEgress 服务状态（{err}），未发送{what}请求。请先在总览点「启动服务」。"
        )),
    }
}

fn require_service_running(what: &str) -> Result<(), String> {
    service_gate(service::query(SERVICE_NAME).map_err(|err| err.to_string()), what)
}

#[tauri::command]
pub fn read_snapshot(state: State<'_, AppState>) -> SnapshotDto {
    let paths = &state.paths;
    let status_path = paths.status_file();
    let (status, present, error) = match std::fs::read_to_string(&status_path) {
        Ok(text) => match StatusSnapshot::from_json(&text) {
            Ok(status) => (status, true, String::new()),
            Err(err) => (
                StatusSnapshot::default(),
                false,
                format!("status.json could not be parsed: {err}"),
            ),
        },
        Err(err) => (
            StatusSnapshot::default(),
            false,
            format!("status.json could not be read: {err}"),
        ),
    };
    let service_running = matches!(service::query(SERVICE_NAME), Ok(state) if state.is_running());
    SnapshotDto {
        root: paths.root().display().to_string(),
        version: version::read(paths.root()),
        status,
        status_present: present,
        status_error: error,
        service_running,
        status_age_sec: status_age_sec(&status_path),
    }
}

#[tauri::command]
pub fn read_version(state: State<'_, AppState>) -> VersionDto {
    VersionDto {
        root: state.paths.root().display().to_string(),
        version: version::read(state.paths.root()),
    }
}

/// The listening table, with the three ports this product owns pinned to the top.
///
/// The pin list is read from the config, not from a constant: `11808` is only the reference installation's
/// upstream, and a user who moves the local proxy to another port must see that port pinned (and labelled as
/// the upstream) instead of a hardcoded `11808` that is not even listening.
pub fn pinned_ports(paths: &AppPaths) -> [u16; 3] {
    let cfg = std::fs::read_to_string(paths.config_file())
        .ok()
        .and_then(|text| LocalEgressConfig::from_json(&text).ok())
        .unwrap_or_default();
    [cfg.upstream.port, cfg.controller.port, cfg.supervisor.hotspot_proxy_port]
}

#[tauri::command]
pub fn list_listeners(state: State<'_, AppState>) -> Result<Vec<ListenerDto>, String> {
    let pinned = pinned_ports(&state.paths);
    let mut table = listeners::list_tcp_listeners().map_err(|err| err.to_string())?;
    listeners::sort_listeners_with(&mut table, &pinned);
    Ok(table.iter().map(|info| ListenerDto::from_core(info, &pinned)).collect())
}

#[tauri::command]
pub fn list_adapters(state: State<'_, AppState>) -> Result<AdaptersDto, String> {
    let table = adapter::list().map_err(|err| err.to_string())?;
    let found = route::default_route().map_err(|err| err.to_string())?;
    let default_index = found.as_ref().map(|route| route.interface_index);
    // The TUN adapter's name comes from the config, so the view can label it `TUN` instead of guessing.
    let tun_name = std::fs::read_to_string(state.paths.config_file())
        .ok()
        .and_then(|text| LocalEgressConfig::from_json(&text).ok())
        .map(|cfg| cfg.tun.adapter_name)
        .unwrap_or_else(|| LocalEgressConfig::default().tun.adapter_name);

    let adapters: Vec<AdapterDto> = table
        .iter()
        .map(|info| AdapterDto::from_core(info, default_index, &tun_name))
        .collect();

    let default_route = found.map(|route| RouteDto {
        interface_index: route.interface_index,
        gateway: route.gateway.to_string(),
        prefix_len: route.prefix_len,
        adapter: table
            .iter()
            .find(|info| info.if_index == route.interface_index)
            .map(|info| info.name.clone())
            .unwrap_or_default(),
    });

    let hotspot = adapters
        .iter()
        .find(|info| info.is_hotspot)
        .map(|info| info.name.clone())
        .unwrap_or_default();

    Ok(AdaptersDto { adapters, default_route, hotspot })
}

/// H2 核心管理: read the running core's own generated config and status from the service layer.
/// No controller socket is touched by the GUI — `tun.enable`, the adapter name and the fake-IP pool are
/// read from the generated YAML the service wrote, so the fingerprint checklist is never guessed.
#[tauri::command]
pub fn read_core_info(state: State<'_, AppState>) -> crate::dto::CoreInfoDto {
    let cfg = std::fs::read_to_string(state.paths.config_file())
        .ok()
        .and_then(|text| LocalEgressConfig::from_json(&text).ok())
        .unwrap_or_default();
    let status: StatusSnapshot = std::fs::read_to_string(state.paths.status_file())
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let core = if status.core_kind.trim().is_empty() {
        cfg.core
    } else {
        CoreKind::from_str_lossy(&status.core_kind)
    };
    let generated = state.paths.generated_config_for(core);
    let text = std::fs::read_to_string(&generated).ok();
    let tun_enable = text.as_deref().map(yaml_tun_enable).unwrap_or(false);
    let fake_ip_pool = text
        .as_deref()
        .and_then(|yaml| le_core::audit::fake_ip_pool_from_core_yaml(core, yaml))
        .unwrap_or_else(|| le_core::audit::fake_ip_pool(core, &cfg.dns.fake_ip_range))
        .label();
    let tun_adapter = match core {
        CoreKind::Mihomo => cfg.tun.adapter_name.trim().to_string(),
        CoreKind::ClashRs => le_core::clashrs::FORK_TUN_DEVICE_ID.to_string(),
    };
    let expected_process = match core {
        CoreKind::Mihomo => "mihomo.exe".to_string(),
        CoreKind::ClashRs => le_core::FORK_CORE_EXE.to_string(),
    };
    let process_name = if status.mihomo_pid != 0 {
        process::process_name(status.mihomo_pid).unwrap_or_default()
    } else {
        String::new()
    };
    let adapter_present = adapter::list()
        .ok()
        .map(|table| table.iter().any(|info| info.name == tun_adapter))
        .unwrap_or(false);
    crate::dto::CoreInfoDto {
        core_kind: core.as_str().to_string(),
        version: version::read(state.paths.root()).unwrap_or_default(),
        controller_ok: status.controller,
        tun_enable,
        tun_adapter,
        adapter_present,
        expected_process: expected_process.clone(),
        process_name,
        process_running: status.mihomo_pid != 0,
        fake_ip_pool,
        config_generated: text.is_some(),
    }
}

/// The `tun.enable` value in the generated YAML the service actually started with, not a config flag.
fn yaml_tun_enable(text: &str) -> bool {
    let mut in_tun = false;
    for line in text.lines() {
        if line.starts_with("tun:") {
            in_tun = true;
            continue;
        }
        if in_tun && !line.is_empty() && !line.starts_with(char::is_whitespace) {
            in_tun = false;
        }
        if in_tun {
            if let Some(value) = line.trim().strip_prefix("enable:") {
                return value.trim().trim_matches('"').eq_ignore_ascii_case("true");
            }
        }
    }
    false
}

#[tauri::command]
pub fn read_config(state: State<'_, AppState>) -> ConfigDto {
    match std::fs::read_to_string(state.paths.config_file()) {
        Ok(text) => match LocalEgressConfig::from_json(&text) {
            Ok(cfg) => ConfigDto::from_core(&cfg),
            Err(err) => ConfigDto::missing(format!("localegress.json could not be parsed: {err}")),
        },
        Err(err) => ConfigDto::missing(format!("localegress.json could not be read: {err}")),
    }
}

#[tauri::command]
pub fn read_checks(state: State<'_, AppState>) -> Vec<CheckDto> {
    let paths = &state.paths;
    let status = std::fs::read_to_string(paths.status_file())
        .ok()
        .and_then(|text| StatusSnapshot::from_json(&text).ok())
        .unwrap_or_default();

    let mut checks = Vec::new();

    match service::query(SERVICE_NAME) {
        Ok(state) => {
            let (mark, detail) = match state {
                service::ServiceState::Running => ("ok", "Running".to_string()),
                service::ServiceState::NotInstalled => ("unknown", "not installed".to_string()),
                other if other.is_transitional() => ("warn", other.as_str().to_string()),
                other => ("bad", other.as_str().to_string()),
            };
            checks.push(CheckDto::new("service", "Service", mark, detail));
        }
        Err(err) => checks.push(CheckDto::new("service", "Service", "unknown", err.to_string())),
    }

    checks.push(CheckDto::new(
        "controller",
        "Controller",
        if status.controller { "ok" } else { "bad" },
        if status.controller {
            "GET /configs answered".to_string()
        } else {
            "loopback controller did not answer".to_string()
        },
    ));

    let core_detail = match status.mihomo_pid {
        0 => ("bad", "no core process".to_string()),
        pid => match process::process_name(pid) {
            Some(name) => ("ok", format!("{name} · pid {pid}")),
            None => ("bad", format!("pid {pid} is gone")),
        },
    };
    checks.push(CheckDto::new("core", "Core process", core_detail.0, core_detail.1));

    let tun = if status.adapter {
        ("ok", "TUN adapter present".to_string())
    } else if status.hotspot_compat {
        ("warn", "hotspot compatibility mode, TUN off by design".to_string())
    } else if status.service == "tun-start-failed" {
        (
            "bad",
            "TUN adapter missing: the core answered the controller but could not create the adapter \
             (a stale adapter of the same name or a Wintun create failure); restart the service to retry"
                .to_string(),
        )
    } else {
        ("bad", "TUN adapter missing".to_string())
    };
    checks.push(CheckDto::new("tun", "TUN adapter", tun.0, tun.1));

    // v5.1: a second, foreign tunnel being up is the state that printed a clean table while `claude.ai`
    // answered another product's fake IP (`198.18.0.13`) and nothing loaded. It is reported, never touched —
    // the removal stays a consent-gated strong-kill offer (X7).
    match rival_tunnels_detail(paths, &status) {
        Err(err) => checks.push(CheckDto::new("rival-tun", "Rival TUN", "unknown", err)),
        Ok(found) => {
            let (mark, detail) = match found {
                Some(names) => ("bad", names),
                None => ("ok", "no rival TUN adapter is up".to_string()),
            };
            checks.push(CheckDto::new("rival-tun", "Rival TUN", mark, detail));
        }
    }

    checks.push(CheckDto::new(
        "upstream",
        "Upstream",
        if status.upstream { "ok" } else { "bad" },
        if status.active_upstream.is_empty() {
            "no active upstream recorded".to_string()
        } else {
            status.active_upstream.clone()
        },
    ));

    checks.push(CheckDto::new(
        "lease",
        "Lease",
        if status.lease_active() { "ok" } else { "warn" },
        if status.lease_phase.is_empty() {
            "no lease recorded".to_string()
        } else {
            status.lease_phase.clone()
        },
    ));

    checks.push(CheckDto::new(
        "recovery",
        "Recovery gate",
        if status.recovery_is_blocked() { "bad" } else { "ok" },
        if status.recovery_is_blocked() {
            status.recovery_blocked_reason.clone()
        } else {
            "not blocked".to_string()
        },
    ));

    checks.push(CheckDto::new(
        "hotspot",
        "Hotspot compatibility",
        if status.hotspot_compat { "warn" } else { "ok" },
        if status.hotspot_compat {
            if status.hotspot_proxy.is_empty() {
                "enabled, listener not open".to_string()
            } else {
                status.hotspot_proxy.clone()
            }
        } else {
            "off".to_string()
        },
    ));

    // Agent compatibility: under fake-ip the listed AI/agent domains get a 198.18.x.x fake address, which
    // an AI agent's SSRF guard can read as an internal target and block. The check reads the rendered config
    // intent; it does not issue a blocking DNS lookup.
    match std::fs::read_to_string(paths.config_file()) {
        Ok(text) => match LocalEgressConfig::from_json(&text) {
            Ok(cfg) => {
                let test_domain = compat_test_domain(&cfg);
                if cfg.dns.agent_compat.enabled {
                    checks.push(CheckDto::new(
                        "agent-compat",
                        "Agent compat",
                        "ok",
                        format!("compat on: {}", cfg.dns.agent_compat.effective_domains().join(", ")),
                    ));
                } else if cfg.dns.mode.as_str() == "fake-ip" {
                    checks.push(CheckDto::new(
                        "agent-compat",
                        "Agent compat",
                        "warn",
                        format!(
                            "fake-ip active: {test_domain} may resolve to a 198.18.x.x fake address and be blocked by an agent SSRF check; enable Agent compat in Settings"
                        ),
                    ));
                } else {
                    checks.push(CheckDto::new(
                        "agent-compat",
                        "Agent compat",
                        "unknown",
                        "redir-host mode, no fake-ip address to flag".to_string(),
                    ));
                }
            }
            Err(err) => {
                checks.push(CheckDto::new("agent-compat", "Agent compat", "unknown", err.to_string()));
            }
        },
        Err(err) => checks.push(CheckDto::new("agent-compat", "Agent compat", "unknown", err.to_string())),
    }

    checks
}

/// The first compat domain as a bare host for the check message, with `+.` / `*.` stripped; falls back to
/// `claude.ai` when the list is empty.
fn compat_test_domain(cfg: &LocalEgressConfig) -> String {
    let first = cfg.dns.agent_compat.effective_domains().into_iter().next().unwrap_or("claude.ai");
    let stripped = first.strip_prefix("+.").or_else(|| first.strip_prefix("*.")).unwrap_or(first);
    if stripped.is_empty() { "claude.ai".to_string() } else { stripped.to_string() }
}

/// The up, foreign tunnels on this machine, as `Meta (ifIndex 32), …` (v5.1).
///
/// `ok(None)` means "really none"; `Err` means the adapter table could not be read, which is `unknown` — a
/// table that cannot be read must never be reported as "no rival". Ours is resolved through
/// `tun_device_name` for the running core, so the fork's `LocalEgress-TUN` is never mistaken for a rival even
/// though the config still names the mihomo-era `Meta`.
fn rival_tunnels_detail(
    paths: &le_core::AppPaths,
    status: &StatusSnapshot,
) -> Result<Option<String>, String> {
    let cfg = std::fs::read_to_string(paths.config_file())
        .ok()
        .and_then(|text| LocalEgressConfig::from_json(&text).ok())
        .unwrap_or_default();
    let core = le_core::config::CoreKind::from_str_lossy(&status.core_kind);
    let ours = le_core::config::tun_device_name(core, &cfg.tun);
    let table = adapter::list().map_err(|err| err.to_string())?;
    let rivals = adapter::rival_tunnels(&table, &ours, &adapter::RIVAL_TUNNEL_ALLOWED);
    if rivals.is_empty() {
        return Ok(None);
    }
    Ok(Some(
        rivals
            .iter()
            .map(|info| format!("{} (ifIndex {})", info.name, info.if_index))
            .collect::<Vec<_>>()
            .join(", "),
    ))
}

/// Start the LocalEgress service from the Overview self-help button.
///
/// The direct SCM call works when the GUI is already elevated. If the SCM denies access because this caller
/// is not elevated, the action is handed to the on-disk CLI helper (`LocalEgress.exe service start`) through an
/// elevated `runas` launch: UAC prompts once, and the CLI waits out the Running transition.
///
/// The answer says what actually happened, because `StartServiceW` only *asks*: a service that dies in its own
/// startup leaves the SCM at `Stopped` while the call itself succeeded. The old version returned `Ok(())` the
/// moment the request was accepted, so the window printed "starting…" and nothing else ever confirmed it.
#[tauri::command]
pub fn start_service() -> Result<String, String> {
    match service::query(SERVICE_NAME) {
        Ok(service::ServiceState::Running) => return Ok("running".to_string()),
        Ok(service::ServiceState::NotInstalled) => return Err("service is not installed".to_string()),
        Ok(_) => {}
        Err(err) => return Err(err.to_string()),
    }

    match service::start(SERVICE_NAME) {
        Ok(()) => {}
        Err(err) if err.code() == service::ACCESS_DENIED => return launch_elevated_cli_helper(),
        Err(err) => return Err(err.to_string()),
    }

    match service::wait_running(SERVICE_NAME, SERVICE_START_TIMEOUT) {
        Ok(service::ServiceState::Running) => Ok("running".to_string()),
        Ok(other) => Err(format!(
            "the service did not reach Running within {} s (last state: {other})",
            SERVICE_START_TIMEOUT.as_secs()
        )),
        Err(err) => Err(err.to_string()),
    }
}

/// How long a start from this window may take before the answer becomes "it did not come up".
const SERVICE_START_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Flush the OS DNS resolver cache after agent-compat settings are applied.
///
/// A stale fake-ip for a compat domain can survive the config reload; clearing the resolver cache lets the
/// verify step read the freshly rendered real public IP. Failure to start `ipconfig.exe` is reported, but a
/// non-zero exit from the flush itself is not fatal — the cache is advisory only.
#[tauri::command]
pub fn flush_dns_cache() -> Result<(), String> {
    crate::dns::flush_cache()
}

#[cfg(windows)]
fn launch_elevated_cli_helper() -> Result<String, String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let exe = std::env::current_exe()
        .map_err(|err| err.to_string())?
        .with_file_name("LocalEgress.exe");
    if !exe.exists() {
        return Err(format!("elevated helper {} not found", exe.display()));
    }
    let verb: Vec<u16> = "runas".encode_utf16().chain(std::iter::once(0)).collect();
    let target: Vec<u16> = exe.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let params: Vec<u16> = "service start".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: all strings are NUL-terminated and outlive the call; the null working directory inherits ours.
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            params.as_ptr(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize > 32 {
        // The prompt is in front of the user; this window cannot know whether they accept it. Saying so is the
        // only honest answer — the view keeps polling the snapshot for the Running transition either way.
        Ok("elevation-requested".to_string())
    } else {
        Err(format!("elevated launch was refused (ShellExecuteW {})", result as isize))
    }
}

#[cfg(not(windows))]
fn launch_elevated_cli_helper() -> Result<String, String> {
    Err("starting the service is only supported on Windows".to_string())
}

#[tauri::command]
pub fn read_log_tail(
    state: State<'_, AppState>,
    name: String,
    lines: Option<u32>,
) -> LogTailDto {
    // Whitelist, not a path: the view can never walk out of `data\logs`.
    let Some(file) = LOG_NAMES.iter().find(|known| **known == name).copied() else {
        return LogTailDto {
            name,
            lines: Vec::new(),
            total_lines: 0,
            error: "unknown log file".to_string(),
        };
    };
    let take = lines.unwrap_or(LOG_LINES_DEFAULT).clamp(1, LOG_LINES_MAX) as usize;
    let path = state.paths.logs_dir().join(file);

    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let (lines, total) = tail_lines(&text, take);
            LogTailDto { name: file.to_string(), lines, total_lines: total, error: String::new() }
        }
        Err(err) => LogTailDto {
            name: file.to_string(),
            lines: Vec::new(),
            total_lines: 0,
            error: format!("{}: {err}", path.display()),
        },
    }
}

/// Last `take` lines plus the total count, keeping the newest: logs grow from the bottom.
fn tail_lines(text: &str, take: usize) -> (Vec<String>, usize) {
    let all: Vec<&str> = text.lines().collect();
    let total = all.len();
    let start = total.saturating_sub(take);
    (all[start..].iter().map(|line| (*line).to_string()).collect(), total)
}

// ---------------------------------------------------------------------------
// live traffic and probes
// ---------------------------------------------------------------------------

/// `GET /connections`, folded into per-process totals. `Err` when there is no usable controller record —
/// the view then says "controller unavailable" instead of showing a table of zeroes.
pub fn collect_connections(paths: &AppPaths) -> Result<ConnectionsDto, String> {
    let client = ControllerClient::load(&paths.controller_file())
        .map_err(|err| format!("controller unavailable: {err}"))?;
    let payload = client.get_connections().map_err(|err| err.to_string())?;
    Ok(ConnectionsDto {
        checked_at: fsx::local_stamp(),
        summary: le_core::summarize_connections(&payload),
    })
}

#[tauri::command]
pub fn read_connections(state: State<'_, AppState>) -> Result<ConnectionsDto, String> {
    collect_connections(&state.paths)
}

/// The upstream the probe should tunnel through, straight from the config file.
fn upstream_endpoint(paths: &AppPaths) -> (String, u16) {
    match std::fs::read_to_string(paths.config_file())
        .ok()
        .and_then(|text| LocalEgressConfig::from_json(&text).ok())
    {
        Some(cfg) => (
            cfg.upstream.kind.as_str().to_string(),
            if cfg.upstream.port == 0 { le_core::probe::DEFAULT_PROXY_PORT } else { cfg.upstream.port },
        ),
        None => ("socks5".to_string(), le_core::probe::DEFAULT_PROXY_PORT),
    }
}

#[tauri::command]
pub fn probe_exit_ips(state: State<'_, AppState>, force: Option<bool>) -> ProbeDto {
    let (kind, port) = upstream_endpoint(&state.paths);
    state.probe.probe(&kind, port, force.unwrap_or(false))
}

/// The last probe without touching the network — a freshly opened window shows the previous answer.
#[tauri::command]
pub fn cached_exit_ips(state: State<'_, AppState>) -> Option<ProbeDto> {
    state.probe.snapshot()
}

/// Candidate local proxies, each **proven** by a handshake rather than merely listed.
///
/// The sweep used to return every open well-known port; an idle port that nothing speaks proxy on looked
/// identical to a working one. Now each row carries the protocol that answered, its latency, and `ok`.
#[tauri::command]
pub fn detect_local_proxies() -> Result<Vec<LocalProxyDto>, String> {
    let table = listeners::list_tcp_listeners().map_err(|err| err.to_string())?;
    Ok(probe_cmd::probe_local_proxies(&table))
}

#[tauri::command]
pub fn test_upstream(proto: String, host: String, port: i64) -> Result<EndpointTestDto, String> {
    if !(1..=65535).contains(&port) {
        return Err(format!("port must be between 1 and 65535, got {port}"));
    }
    probe_cmd::test_endpoint(&proto, &host, port as u16)
}

/// Resolve one compat-list entry through the system resolver, for the agent-compat verify button.
#[tauri::command]
pub fn resolve_domain(domain: String) -> ResolveDto {
    probe_cmd::resolve_domain(&domain)
}

// ---------------------------------------------------------------------------
// rules and quality
// ---------------------------------------------------------------------------

/// Stored custom rules plus the YAML fragment they will render to.
#[tauri::command]
pub fn read_rules(state: State<'_, AppState>) -> apply::RulesDto {
    apply::read_rules(&state.paths)
}

/// Preview only: no file is touched, so the editor can call it on every keystroke.
#[tauri::command]
pub fn preview_rules(rules: Vec<apply::RuleDto>, preset: String) -> String {
    apply::preview_rules(&rules, &preset)
}

#[tauri::command]
pub fn save_rules(state: State<'_, AppState>, rules: Vec<apply::RuleDto>) -> Result<WriteReport, String> {
    apply::save_rules(&state.paths, &rules)
}

/// The rolling 24 h window, computed from the sampler's ring buffer. Read-only: the sampler is the only
/// writer, and it writes to `data\metrics\` under the resolved root.
#[tauri::command]
pub fn read_quality(state: State<'_, AppState>) -> crate::metrics_cmd::QualityDto {
    state.quality.quality()
}

// ---------------------------------------------------------------------------
// the write paths (all through `apply`, all read back)
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn save_upstream(state: State<'_, AppState>, edit: UpstreamEdit) -> Result<WriteReport, String> {
    apply::save_upstream(&state.paths, &edit)
}

/// Switch the live upstream to one remembered endpoint.
///
/// The same verified pipeline as saving the form: write, render, `PUT /configs?force=true`, `GET /configs`
/// read-back, then drop the sockets that were opened through the previous upstream. `label` is the display
/// name to remember (`xray.exe`, `Mihomo 7890`); it is never a credential.
#[tauri::command]
pub fn switch_upstream(
    state: State<'_, AppState>,
    kind: String,
    host: String,
    port: i64,
    label: Option<String>,
) -> Result<WriteReport, String> {
    apply::switch_upstream(&state.paths, &kind, &host, port, &label.unwrap_or_default())
}

/// The remembered upstreams, newest first.
#[tauri::command]
pub fn read_upstream_history(state: State<'_, AppState>) -> apply::UpstreamHistoryDto {
    apply::read_upstream_history(&state.paths)
}

/// Forget one remembered endpoint (the `×` on a history row).
#[tauri::command]
pub fn remove_upstream_history(
    state: State<'_, AppState>,
    kind: String,
    host: String,
    port: i64,
) -> Result<apply::UpstreamHistoryDto, String> {
    if !(1..=65535).contains(&port) {
        return Err(format!("port must be between 1 and 65535, got {port}"));
    }
    apply::remove_upstream_history(&state.paths, &kind, &host, port as u16)
}

#[tauri::command]
pub fn save_settings(state: State<'_, AppState>, edit: SettingsEdit) -> Result<WriteReport, String> {
    apply::save_settings(&state.paths, &edit)
}

#[tauri::command]
pub fn set_preset(state: State<'_, AppState>, preset: String) -> Result<WriteReport, String> {
    apply::set_preset(&state.paths, &preset)
}

#[tauri::command]
pub fn set_paused(state: State<'_, AppState>, paused: bool) -> Result<WriteReport, String> {
    apply::set_paused(&state.paths, paused)
}

/// Point one process at `PROXY` / `DIRECT` / `REJECT`, or `RESET` it back to the preset.
///
/// The Connections menu's write path. `process_name` is an image name (`chrome.exe`), never a path, and the
/// loopback guard rejects the images that carry the tunnel. Everything below the argument check happens in
/// [`apply::set_process_rule`]: replace-in-place, atomic write, render, hot-reload, read-back, then close that
/// process's stale connections.
#[tauri::command]
pub fn set_process_rule(
    state: State<'_, AppState>,
    process_name: String,
    action: String,
) -> Result<WriteReport, String> {
    apply::set_process_rule(&state.paths, &process_name, &action)
}

/// Whether `LocalEgress-Gui-Autostart` is registered right now.
///
/// Queried from the scheduler on every call — the config file deliberately holds no copy of this bit, so the
/// switch can never disagree with Task Scheduler.
#[tauri::command]
pub fn get_admin_autostart() -> bool {
    crate::autostart::query()
}

/// Create or delete the logon task, then read it back and report the state the machine actually kept.
#[tauri::command]
pub fn set_admin_autostart(enabled: bool) -> Result<bool, String> {
    crate::autostart::set(enabled)
}

#[tauri::command]
pub fn reload_configs(state: State<'_, AppState>) -> Result<ReloadReport, String> {
    apply::reload_rendered(&state.paths, &[])
}

// ---------------------------------------------------------------------------
// the two actions
// ---------------------------------------------------------------------------

#[tauri::command]
pub fn export_diag(
    state: State<'_, AppState>,
    out: Option<String>,
    logs: Option<u32>,
    dry_run: Option<bool>,
) -> Result<DiagDto, String> {
    let dry_run = dry_run.unwrap_or(false);
    let log_lines = logs.unwrap_or(DIAG_LOGS_DEFAULT).clamp(DIAG_LOGS_MIN, DIAG_LOGS_MAX);
    let out_dir = match out.as_deref().map(str::trim).filter(|text| !text.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => diag_export::default_out_dir(),
    };

    let bundle = diag_export::plan(&state.paths, &out_dir, log_lines, SystemTime::now(), dry_run);
    diag_export::write_zip(&bundle)?;
    Ok(bundle.report())
}

#[tauri::command]
pub fn request_recovery(state: State<'_, AppState>) -> Result<RecoveryDto, String> {
    let path = state.paths.data_dir().join("recovery-request.json");
    let requested_at = fsx::local_stamp();
    // Same shape the C# build wrote: two camelCase fields, nothing naming a resource.
    let body = serde_json::json!({
        "requestedAt": requested_at,
        "requestedBy": "gui",
    });
    let text = serde_json::to_string_pretty(&body).map_err(|err| err.to_string())?;
    atomic_write(&path, text.as_bytes()).map_err(|err| err.to_string())?;
    Ok(RecoveryDto { requested_at, path: path.display().to_string() })
}

#[tauri::command]
pub fn open_root(state: State<'_, AppState>) -> Result<(), String> {
    open_in_explorer(state.paths.root())
}

/// v6.0.3: hand the operator Windows' own adapter list (`ncpa.cpl`), which is where TCP/IPv6 is switched off.
///
/// The IPv6 leak (p2) has no in-app fix while the tunnel is v4-only: offering a takeover there only took over,
/// re-read the same leak and rolled back, so the button looked dead. This is a `ShellExecuteW` on a system
/// applet in the user's own session — no argument is parsed by a shell, and nothing on the machine changes
/// until the operator changes it in Windows.
#[tauri::command]
pub fn open_adapter_settings() -> Result<(), String> {
    open_system_panel("ncpa.cpl")
}

/// "Check now" (M4). The window only drops the request; the service owns the measurement, so the table can
/// never show a value the service did not produce.
#[tauri::command]
pub fn request_audit(state: State<'_, AppState>) -> Result<RecoveryDto, String> {
    require_service_running("立即检查")?;
    write_request(&state.paths, "audit-request.json", serde_json::json!({}))
}

/// A user-consented patch (J4). `j4.3` is executed here because it is a WinINET write in the user's own
/// session; everything else is a request the service answers.
#[tauri::command]
pub fn request_patch(state: State<'_, AppState>, item: String) -> Result<RecoveryDto, String> {
    let item = item.trim().to_ascii_lowercase();
    if !["j4.1", "j4.2", "j4.3", "j4.4"].contains(&item.as_str()) {
        return Err(format!("unknown patch item: {item}"));
    }
    let mut cleared = String::new();
    if item == "j4.3" {
        // The residue is only cleared when every gate holds (proxy on, loopback only, silent). The service
        // then re-checks P6 and records the outcome; a refusal here is not an error.
        match crate::sys_proxy::clear_dead_loopback() {
            Ok(Some(endpoint)) => cleared = endpoint,
            Ok(None) => {}
            Err(err) => return Err(format!("could not clear the loopback proxy: {err}")),
        }
    }
    let requested_at = fsx::local_stamp();
    write_request(
        &state.paths,
        "patch-request.json",
        serde_json::json!({
            "item": item,
            "requestedAt": requested_at,
            "requestedBy": "gui",
            "note": if cleared.is_empty() { String::new() } else { format!("cleared {cleared}") },
        }),
    )
}

/// Minimal core switch entry (N1). The GUI only drops a request; the service owns stop, heal,
/// spawn, verify and automatic rollback.
#[tauri::command]
pub fn request_core_switch(state: State<'_, AppState>, target: String) -> Result<RecoveryDto, String> {
    let target = target.trim();
    if !matches!(target, "mihomo" | "clash-rs") {
        return Err(format!("unknown core: {target}"));
    }
    write_request(
        &state.paths,
        "core-switch-request.json",
        serde_json::json!({ "target": target }),
    )
}

/// j4.8 (K3, I1): the operator's answer to a strong-kill offer. The window never touches a device itself — it
/// writes the decision the service offered, and the service does the removal. Four words, one file:
/// `approved` / `rejected` / `restore` / `reoffer`.
#[tauri::command]
pub fn request_kill(
    state: State<'_, AppState>,
    decision: String,
    device: String,
    device_name: String,
) -> Result<RecoveryDto, String> {
    let decision = decision.trim().to_ascii_lowercase();
    if !["approved", "rejected", "restore", "reoffer"].contains(&decision.as_str()) {
        return Err(format!("unknown kill decision: {decision}"));
    }
    let device = device.trim().to_string();
    if decision == "approved" && device.is_empty() {
        // An approval that names no device cannot be matched against the offer the service made (K1.4).
        return Err("a kill decision must name the device it answers".to_string());
    }
    require_service_running("强杀")?;
    write_request(
        &state.paths,
        "kill-request.json",
        serde_json::json!({
            "decision": decision,
            "device": device,
            "deviceName": device_name.trim(),
            "note": String::new(),
        }),
    )
}

/// K1/K2: the operator's active takeover or release intent. The window only drops a one-shot request;
/// the service owns heal → spawn → verify (30 s ceiling), strong-kill consent, rollback and re-check.
#[tauri::command]
pub fn request_takeover(app: AppHandle, state: State<'_, AppState>, intent: String) -> Result<RecoveryDto, String> {
    let intent = intent.trim().to_ascii_lowercase();
    if !matches!(intent.as_str(), "takeover" | "release") {
        return Err(format!("unknown takeover intent: {intent}"));
    }
    require_service_running("接管/释放")?;
    let result = write_request(
        &state.paths,
        "takeover-request.json",
        serde_json::json!({ "intent": intent }),
    )?;
    if intent == "release" {
        if let Ok(Some(endpoint)) = crate::sys_proxy::restore_if_alive(&state.paths) {
            use tauri::Emitter;
            let _ = app.emit("system-proxy-restored", crate::sys_proxy::ClearedProxy { endpoint });
        }
    }
    Ok(result)
}

/// v5.1 P0: the tray's Quit must leave the machine clean, and the only actor allowed to clear the tunnel is
/// the service. This writes the same one-shot release file the button writes, without an AppHandle (the
/// caller is a background thread), so a window that is exiting can still ask for a real release.
pub fn request_release_for_exit(paths: &AppPaths) -> Result<RecoveryDto, String> {
    write_request(
        paths,
        "takeover-request.json",
        serde_json::json!({ "intent": "release" }),
    )
}

fn write_request(paths: &AppPaths, name: &str, body: serde_json::Value) -> Result<RecoveryDto, String> {
    let path = paths.data_dir().join(name);
    let requested_at = fsx::local_stamp();
    let mut body = body;
    if let Some(object) = body.as_object_mut() {
        object.insert("requestedAt".to_string(), serde_json::Value::String(requested_at.clone()));
        object.insert(
            "requestedBy".to_string(),
            // The declared word for "the desktop window asked" (R5 step 3 expects `by=gui`); a prose value
            // made the service log `patch-enter … by=LocalEgress window`, which reads as an unknown actor.
            serde_json::Value::String("gui".to_string()),
        );
    }
    let text = serde_json::to_string_pretty(&body).map_err(|err| err.to_string())?;
    atomic_write(&path, text.as_bytes()).map_err(|err| err.to_string())?;
    Ok(RecoveryDto { requested_at, path: path.display().to_string() })
}

#[tauri::command]
pub fn copy_text(text: String) -> Result<(), String> {
    crate::clipboard::set_text(&text)
}

#[tauri::command]
pub fn hide_window(app: AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

/// Quit from inside the window goes through the same path as the tray: raise, draw the overlay, release,
/// restore the proxy, only then leave. `app.exit(0)` here was a second, silent exit that skipped the animation
/// and — worse — skipped the tunnel hand-back the v5.1 exit path exists for.
#[tauri::command]
pub fn quit_app(app: AppHandle) {
    crate::quit(&app);
}

/// Called by the webview the instant it receives `app-exiting`. It exists for one reason: the overlay is a
/// promise to the user, and the only proof the promise was kept is this line landing next to the GUI's own
/// `quit:` lines in `data/logs/gui-exit.log`. Returns the stamp it wrote, so the frontend can log the same
/// value while developing against a window that is closing anyway.
#[tauri::command]
pub fn note_exit_visible(state: State<'_, AppState>) -> String {
    let stamp = le_core::local_stamp();
    let dir = state.paths.logs_dir();
    let _ = std::fs::create_dir_all(&dir);
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("gui-exit.log"))
    {
        use std::io::Write;
        let _ = writeln!(file, "{stamp}  webview: app-exiting received, overlay on screen");
    }
    stamp
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

/// Hand the folder to Explorer. `ShellExecuteW` is a window-manager call, not a command line: the path
/// is passed as one argument and no shell parses it.
#[cfg(windows)]
fn open_in_explorer(dir: &Path) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: both strings are NUL-terminated and outlive the call; the remaining arguments are null,
    // which `ShellExecuteW` documents as "no parameters / no directory / no show command override".
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW returns a value > 32 on success, an error code <= 32 otherwise.
    if result as isize > 32 {
        Ok(())
    } else {
        Err(format!("could not open {}: ShellExecuteW returned {}", dir.display(), result as isize))
    }
}

#[cfg(not(windows))]
fn open_in_explorer(dir: &Path) -> Result<(), String> {
    Err(format!("opening a directory is only implemented on Windows: {}", dir.display()))
}

/// Hand a system panel (`ncpa.cpl`, …) to Windows. Same call shape as `open_in_explorer`, one narrower
/// argument: a fixed applet file name with no path, parameters or working directory.
#[cfg(windows)]
fn open_system_panel(target: &str) -> Result<(), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let wide: Vec<u16> = std::ffi::OsStr::new(target).encode_wide().chain(std::iter::once(0)).collect();
    let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: both strings are NUL-terminated and outlive the call; the remaining arguments are null,
    // which `ShellExecuteW` documents as "no parameters / no directory / no show command override".
    let result = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            verb.as_ptr(),
            wide.as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        )
    };
    if result as isize > 32 {
        Ok(())
    } else {
        Err(format!("could not open {target}: ShellExecuteW returned {}", result as isize))
    }
}

#[cfg(not(windows))]
fn open_system_panel(target: &str) -> Result<(), String> {
    Err(format!("opening a system panel is only implemented on Windows: {target}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_whitelist_covers_exactly_the_three_contract_logs() {
        assert_eq!(LOG_NAMES, ["watcher.log", "guard.log", "upstream-switch.log"]);
        // A traversal attempt is simply not in the list, so it can never be resolved.
        assert!(!LOG_NAMES.contains(&"..\\..\\config\\localegress.json"));
        assert!(!LOG_NAMES.contains(&"C:\\Windows\\win.ini"));
    }

    #[test]
    fn the_diag_log_bounds_match_the_contract() {
        assert_eq!(DIAG_LOGS_DEFAULT, 200);
        assert_eq!(DIAG_LOGS_MIN, 20);
        assert_eq!(DIAG_LOGS_MAX, 5000);
        assert_eq!(200u32.clamp(DIAG_LOGS_MIN, DIAG_LOGS_MAX), 200);
        assert_eq!(5u32.clamp(DIAG_LOGS_MIN, DIAG_LOGS_MAX), 20);
    }

    #[test]
    fn a_tail_keeps_the_newest_lines_and_reports_the_total() {
        let text: String = (1..=50).map(|n| format!("line {n}\n")).collect();
        let (lines, total) = tail_lines(&text, 3);
        assert_eq!(total, 50);
        assert_eq!(lines, vec!["line 48", "line 49", "line 50"]);
        // Asking for more than the file holds returns the whole file, not a panic.
        let (lines, total) = tail_lines("only\n", 20);
        assert_eq!((lines.len(), total), (1, 1));
        let (lines, total) = tail_lines("", 5);
        assert!(lines.is_empty());
        assert_eq!(total, 0);
    }

    #[test]
    fn v613_service_gate_accepts_only_running_and_explains_refusals_in_chinese() {
        assert!(service_gate(Ok(service::ServiceState::Running), "立即检查").is_ok());
        for state in [
            service::ServiceState::Stopped,
            service::ServiceState::StartPending,
            service::ServiceState::NotInstalled,
            service::ServiceState::Paused,
        ] {
            let err = service_gate(Ok(state), "立即检查").unwrap_err();
            assert!(err.contains("服务未运行"), "{err}");
            assert!(err.contains("无法立即检查"), "{err}");
            assert!(err.contains("启动服务"), "{err}");
        }
        for what in ["立即检查", "强杀", "接管/释放"] {
            let err = service_gate(Err("access denied".to_string()), what).unwrap_err();
            assert!(err.contains("无法确认 LocalEgress 服务状态"), "{err}");
            assert!(err.contains(&format!("未发送{what}请求")), "{err}");
            assert!(err.contains("启动服务"), "{err}");
        }
    }

    #[test]
    fn v613_status_age_is_none_when_the_snapshot_is_missing() {
        let missing = std::env::temp_dir().join("localegress-v613-no-such-status.json");
        let _ = std::fs::remove_file(&missing);
        assert_eq!(status_age_sec(&missing), None);
    }
}
