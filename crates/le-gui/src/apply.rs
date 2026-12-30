//! Every write the window is allowed to make, and the proof it actually happened.
//!
//! The pipeline is fixed and the same for every operation:
//!
//! 1. read the file as a JSON **value** (an object built by a newer build keeps its unknown keys —
//!    re-serialising a typed struct would silently drop them);
//! 2. apply the edit, then `LocalEgressConfig::validate()` gates the write; a rejected config means
//!    **nothing** is written and the caller gets the reason;
//! 3. `fsx::atomic_write` replaces the file (temp + `MoveFileExW(WRITE_THROUGH)`);
//! 4. if a field is something mihomo itself owns (`mode`, `ipv6`, `tun.enable`), patch it and demand the
//!    `GET /configs` read-back agrees — a `204` is never success;
//! 5. anything only the service can apply (upstream definition, rules rendering, hotspot port, log
//!    limits) is reported as **pending** with the reason. Nothing here stops or restarts the service: a
//!    failure stays visible instead of turning into an invisible restart.
//!
//! No command below can read the controller secret: it is used inside `ControllerClient` and only
//! `Expectation`s, field names and values cross back out.


use le_core::config::{FallbackUpstream, LocalEgressConfig, RulesPreset, UpstreamKind};
use le_core::controller::{ControllerClient, Expectation};
use le_core::fsx::{atomic_write, local_stamp};
use le_core::render;
use le_core::rendered;
use le_core::AppPaths;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Upper bound on the fallback list: a config file is not a place for a hundred endpoints.
pub const MAX_FALLBACKS: usize = 8;

/// `liveState` values the view maps to a dot and a sentence.
pub const LIVE_VERIFIED: &str = "verified";
pub const LIVE_UNCHANGED: &str = "unchanged";
pub const LIVE_PENDING: &str = "pending";

/// The one mode every preset runs in. A preset is a rule list, not a mihomo mode: `mode: global` makes the
/// core ignore `rules:` and follow its built-in `GLOBAL` group, which is why 2.0.1's "global" still dialled
/// direct. Rendering and verification therefore both pin this value.
pub const LIVE_MODE: &str = "rule";

/// What a write did, in terms the view can render without guessing.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WriteReport {
    pub config_path: String,
    /// Dotted names of the fields this call actually changed.
    pub changed: Vec<String>,
    /// Live facts mihomo confirmed, e.g. `mode=global`.
    pub verified: Vec<String>,
    /// One of the `LIVE_*` constants.
    pub live_state: String,
    /// The sentence shown under the buttons; never empty.
    pub live_detail: String,
    /// Fields written to the file that only take effect after the service re-renders the YAML.
    pub pending: Vec<String>,
    pub checked_at: String,
}

/// `POST /configs` read-back summary, for the "Reload config" button.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReloadReport {
    pub config_path: String,
    pub verified: Vec<String>,
    pub summary: String,
    pub checked_at: String,
}

// ---------------------------------------------------------------------------
// request shapes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UpstreamEdit {
    /// `socks5` or `http`.
    pub kind: String,
    pub host: String,
    /// Deliberately `i64`: a number out of range must produce a sentence, not a deserialisation error.
    pub port: i64,
    /// One endpoint per line, `socks5 1.2.3.4:1080` or bare `1.2.3.4:1080`.
    pub fallbacks: Vec<String>,
    pub auto_detect: bool,
    /// Service-side port migration toggle.
    pub auto_follow: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SettingsEdit {
    pub preset: String,
    pub proxy_mode: String,
    pub ipv6: bool,
    pub disable_ipv6_on_tun: bool,
    pub hotspot_compat: bool,
    pub hotspot_proxy_port: i64,
    pub auto_clear_residual_proxy: bool,
    pub log_rotate_mb: i64,
    pub log_keep: i64,
    /// Agent compatibility: keep the listed AI/agent domains out of fake-ip.
    pub agent_compat: bool,
    /// One raw domain per line, as the textarea holds them; normalization happens on render.
    pub agent_compat_domains: Vec<String>,
    /// H2 设置: patch policy (ask first / auto) and audit trigger & expiry. `None` leaves that key untouched.
    /// There is deliberately no strong-kill auto flag: j4.8 always asks the operator first.
    pub auto_patch: Option<bool>,
    pub audit_enabled: Option<bool>,
    pub audit_max_age_s: Option<i64>,
    pub audit_debounce_s: Option<i64>,
}

// ---------------------------------------------------------------------------
// upstream
// ---------------------------------------------------------------------------

/// Write the upstream definition and **apply it**: upstream is not a `/configs` field, mihomo learns it from
/// the rendered YAML, so a write that stops at "pending" leaves the user looking at a new endpoint in the form
/// while traffic still leaves through the old one.
///
/// The pipeline is the preset's, step for step, and every step is why the next can be trusted:
/// 1. `validate()` → `fsx::atomic_write` `config\localegress.json`
/// 2. `render_for` + `commit()` → `bin\mihomo\config.generated.yaml` with the strict ACL
/// 3. `PUT /configs?force=true`
/// 4. `GET /configs` read-back of `interface-name` and `mode: "rule"` — a `204` is never success
/// 5. `DELETE /connections`, so sockets opened against the old upstream do not keep it alive
///
/// Any failure returns what was written and which step refused, and never restarts the service: a silent
/// restart is what makes a broken upstream look like a working one.
pub fn save_upstream(paths: &AppPaths, edit: &UpstreamEdit) -> Result<WriteReport, String> {
    let kind = parse_kind(if edit.kind.trim().is_empty() { "socks5" } else { &edit.kind })?;
    let host = parse_host(&edit.host)?;
    let port = parse_port(edit.port, "upstream port")?;
    let fallbacks = parse_fallbacks(&edit.fallbacks, kind)?;

    let mut value = read_value(paths)?;
    let before = describe_upstream(&value);
    let mut changed: Vec<String> = Vec::new();

    if before.kind != kind.as_str() {
        changed.push("upstream.type".to_string());
    }
    if before.host != host {
        changed.push("upstream.host".to_string());
    }
    if before.port != port {
        changed.push("upstream.port".to_string());
    }
    let fallback_lines = fallback_signature(&fallbacks);
    if before.fallbacks != fallback_lines {
        changed.push("upstream.fallbacks".to_string());
    }
    if before.auto_detect != edit.auto_detect {
        changed.push("upstream.auto_detect".to_string());
    }

    set_str(&mut value, "upstream.type", kind.as_str());
    set_str(&mut value, "upstream.host", &host);
    set_number(&mut value, "upstream.port", port as i64);
    set_bool(&mut value, "upstream.auto_detect", edit.auto_detect);
    set_bool(&mut value, "upstream.auto_follow", edit.auto_follow);
    let list = fallbacks
        .iter()
        .map(|item| {
            json!({
                "type": item.kind.map(|kind| kind.as_str()).unwrap_or("socks5"),
                "host": item.host,
                "port": item.port,
            })
        })
        .collect::<Vec<_>>();
    set_value(&mut value, "upstream.fallbacks", Value::Array(list));

    let path = commit(paths, value)?;

    let (mut verified, mut detail) = render_reload_verify(paths, &path, "upstream")?;
    verified.push(format!("upstream={} {}:{}", kind.as_str(), host, port));
    if let Err(err) = record_upstream_history(paths, kind.as_str(), &host, port, "") {
        detail.push_str(&format!(" · history not saved: {err}"));
    }

    Ok(WriteReport {
        config_path: path,
        changed,
        verified,
        live_state: LIVE_VERIFIED.to_string(),
        live_detail: detail,
        pending: Vec::new(),
        checked_at: local_stamp(),
    })
}

/// Switch the live upstream to one endpoint — the history list's one-click action.
///
/// Only the three fields that name the endpoint change: the fallback list and the auto-switch flag stay as the
/// user left them, because switching upstream is not a request to forget the failover plan. Everything after
/// the write is [`render_reload_verify`], so "switched" means the read-back echoed the new YAML.
pub fn switch_upstream(
    paths: &AppPaths,
    kind: &str,
    host: &str,
    port: i64,
    label: &str,
) -> Result<WriteReport, String> {
    let kind = parse_kind(if kind.trim().is_empty() { "socks5" } else { kind })?;
    let host = parse_host(host)?;
    let port = parse_port(port, "upstream port")?;

    let mut value = read_value(paths)?;
    let before = describe_upstream(&value);
    let mut changed: Vec<String> = Vec::new();
    if before.kind != kind.as_str() {
        changed.push("upstream.type".to_string());
    }
    if before.host != host {
        changed.push("upstream.host".to_string());
    }
    if before.port != port {
        changed.push("upstream.port".to_string());
    }

    set_str(&mut value, "upstream.type", kind.as_str());
    set_str(&mut value, "upstream.host", &host);
    set_number(&mut value, "upstream.port", port as i64);
    let path = commit(paths, value)?;

    let (mut verified, mut detail) = render_reload_verify(paths, &path, "upstream")?;
    verified.push(format!("upstream={} {}:{}", kind.as_str(), host, port));
    if let Err(err) = record_upstream_history(paths, kind.as_str(), &host, port, label) {
        detail.push_str(&format!(" · history not saved: {err}"));
    }

    Ok(WriteReport {
        config_path: path,
        changed,
        verified,
        live_state: LIVE_VERIFIED.to_string(),
        live_detail: detail,
        pending: Vec::new(),
        checked_at: local_stamp(),
    })
}

// ---------------------------------------------------------------------------
// upstream history
// ---------------------------------------------------------------------------

/// History model and storage live in `le-core` so the service follow path and the GUI share one file
/// format and the same dedupe/cap contract. Re-exported here to keep the existing command surface stable.
pub use le_core::history::{
    read_upstream_history, record_upstream_history, remove_upstream_history, UpstreamHistoryDto,
};

// ---------------------------------------------------------------------------
// custom rules
// ---------------------------------------------------------------------------

/// One rule as the editor holds it. `supported` is the renderer's verdict, not the user's: a stored
/// `domain-keyword` rule is shown, kept, and flagged — never silently dropped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RuleDto {
    /// Contract spelling: `domain` | `domain-suffix` | `process` | `ip-cidr`.
    pub kind: String,
    pub value: String,
    /// `proxy` | `direct` | `block`.
    pub action: String,
    pub note: String,
    pub supported: bool,
    /// The line the service will emit, empty when it will skip the rule.
    pub yaml: String,
}

impl RuleDto {
    /// One stored rule as the editor sees it. The kind is canonicalised only when the renderer can
    /// actually emit it; a legacy rule keeps its original spelling so a save cannot rewrite it.
    fn from_raw(rule: &le_core::CustomRule) -> Self {
        let canonical = le_core::rules::canonical_kind(&rule.kind);
        let supported = le_core::rules::RULE_TYPES.contains(&canonical.as_str());
        let yaml = if supported {
            let mut probe = rule.clone();
            probe.kind = canonical.clone();
            probe.action = le_core::rules::canonical_action(&rule.action);
            probe.yaml_line().unwrap_or_default().trim_start().to_string()
        } else {
            String::new()
        };
        Self {
            kind: if supported { canonical } else { rule.kind.clone() },
            value: rule.value.clone(),
            action: le_core::rules::canonical_action(&rule.action),
            note: rule.note.clone(),
            supported,
            yaml,
        }
    }

    fn to_core(&self) -> le_core::CustomRule {
        // A rule the renderer cannot emit is legacy data the user hand-wrote: keep its spelling
        // verbatim so saving the list does not quietly rewrite what is in the file.
        let kind = if self.supported {
            le_core::rules::canonical_kind(&self.kind)
        } else {
            self.kind.trim().to_string()
        };
        le_core::CustomRule {
            kind,
            value: self.value.trim().to_string(),
            action: le_core::rules::canonical_action(&self.action),
            note: self.note.trim().to_string(),
        }
    }
}

/// The whole Rules view in one read: what is stored, what the editor may change, and the YAML that is
/// about to be generated.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RulesDto {
    pub config_path: String,
    pub present: bool,
    pub preset: String,
    pub rules: Vec<RuleDto>,
    pub preview: String,
    pub error: String,
    /// Types the shipped renderer can emit — the editor offers exactly these.
    pub types: Vec<String>,
    pub max_rules: usize,
}

/// Read `rules.custom` as stored. Unreadable JSON is reported in `error`, not thrown: the view still
/// shows the file path so the user knows what is wrong.
pub fn read_rules(paths: &AppPaths) -> RulesDto {
    let path = paths.config_file();
    let mut dto = RulesDto {
        config_path: path.display().to_string(),
        types: le_core::rules::RULE_TYPES.iter().map(|kind| (*kind).to_string()).collect(),
        max_rules: le_core::rules::MAX_RULES,
        ..RulesDto::default()
    };

    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) => {
            dto.error = format!("config could not be read: {err}");
            dto.preview = le_core::rules::render_preview(&[], "cn-direct");
            return dto;
        }
    };
    let value: Value = match serde_json::from_str(&text) {
        Ok(value) => value,
        Err(err) => {
            dto.error = format!("config could not be parsed: {err}");
            dto.preview = le_core::rules::render_preview(&[], "cn-direct");
            return dto;
        }
    };

    dto.present = true;
    dto.preset = value
        .pointer("/rules/preset")
        .and_then(Value::as_str)
        .unwrap_or("cn-direct")
        .to_string();
    let stored: Vec<Value> = value
        .pointer("/rules/custom")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let parsed: Vec<le_core::CustomRule> = stored.iter().map(le_core::CustomRule::from_json).collect();
    dto.rules = parsed.iter().map(RuleDto::from_raw).collect();
    dto.preview = preview_rules(&dto.rules, &dto.preset);
    dto
}

/// Preview without writing anything: the editor calls this as the list changes, so the fragment on
/// screen is produced by the same function the save path uses. A row still being typed (empty value)
/// is left out instead of being rendered as `DOMAIN-SUFFIX,,PROXY`.
pub fn preview_rules(rules: &[RuleDto], preset: &str) -> String {
    let parsed: Vec<le_core::CustomRule> = rules
        .iter()
        .filter(|rule| !rule.value.trim().is_empty())
        .map(RuleDto::to_core)
        .collect();
    le_core::rules::render_preview(&parsed, preset)
}

/// Replace `rules.custom` with the editor's list.
///
/// Every rule is validated first, and the whole batch is refused if one of them is wrong — a partial
/// save would leave the file with half a policy. Rules are then written through the same
/// `validate()` → `atomic_write` gate as every other edit, and the report is honest about *when* they
/// take effect: the service renders `config.generated.yaml`, so this is `pending`, not live.
pub fn save_rules(paths: &AppPaths, rules: &[RuleDto]) -> Result<WriteReport, String> {
    if rules.len() > le_core::rules::MAX_RULES {
        return Err(format!("at most {} rules", le_core::rules::MAX_RULES));
    }

    let mut parsed: Vec<le_core::CustomRule> = Vec::with_capacity(rules.len());
    for (index, rule) in rules.iter().enumerate() {
        let core = rule.to_core();
        // A legacy rule the renderer cannot emit (`supported == false` as read) is kept verbatim: the
        // editor shows it read-only, and saving must not delete data the user wrote by hand.
        if rule.supported {
            core.validate()
                .map_err(|err| format!("rule {}: {err}", index + 1))?;
        } else {
            if core.value.is_empty() {
                return Err(format!("rule {}: value must not be empty", index + 1));
            }
            if core.value.len() > le_core::rules::MAX_VALUE {
                return Err(format!(
                    "rule {}: value exceeds {} characters",
                    index + 1,
                    le_core::rules::MAX_VALUE
                ));
            }
            if core.note.len() > le_core::rules::MAX_NOTE {
                return Err(format!(
                    "rule {}: note exceeds {} characters",
                    index + 1,
                    le_core::rules::MAX_NOTE
                ));
            }
        }
        parsed.push(core);
    }

    let mut value = read_value(paths)?;
    let before: Vec<Value> = value
        .pointer("/rules/custom")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let after: Vec<Value> = parsed.iter().map(le_core::CustomRule::to_json).collect();

    set_value(&mut value, "rules.custom", Value::Array(after.clone()));
    let path = commit(paths, value)?;

    let changed: Vec<String> = if before == after {
        Vec::new()
    } else {
        vec!["rules.custom".to_string()]
    };

    let mut report = WriteReport {
        config_path: path,
        changed,
        live_state: LIVE_PENDING.to_string(),
        pending: vec!["rules".to_string(), "config.generated.yaml".to_string()],
        checked_at: local_stamp(),
        ..WriteReport::default()
    };
    report.live_detail = match live_snapshot(paths) {
        Ok(Some(snapshot)) => format!(
            "Wrote {} rules. The controller is reachable ({}); they take effect after the service re-renders config.generated.yaml. No reload was triggered, so live connections stay up.",
            parsed.len(),
            describe_live(&snapshot)
        ),
        Ok(None) => format!(
            "Wrote {} rules. The controller did not answer; they apply after the service re-renders.",
            parsed.len()
        ),
        Err(detail) => format!("Wrote {} rules. The controller read-back was unavailable: {detail}", parsed.len()),
    };
    Ok(report)
}

// ---------------------------------------------------------------------------
// preset
// ---------------------------------------------------------------------------

/// Switch the rule preset.
///
/// A preset is a **rule set**, never a mihomo mode. `mode: global` makes mihomo ignore `rules:` entirely and
/// route through its built-in `GLOBAL` group, whose default outbound is `DIRECT` — which is exactly how 2.0.1
/// ended up "switched to global" while every connection still left through the physical NIC. So all three
/// presets render `mode: rule` and differ only in their rule list (see `render::render`), and the reload is
/// verified against `mode: "rule"`, not against a mode named after the preset.
///
/// Order, and each step is why the next can be trusted:
/// 1. write `config\localegress.json` (validate → atomic write)
/// 2. render + commit `bin\mihomo\config.generated.yaml` (invariants → atomic write → strict ACL)
/// 3. `PUT /configs?force=true`
/// 4. `GET /configs` read-back of `interface-name` and `mode: "rule"`
/// 5. `DELETE /connections` — the rule set now decides *new* dials; long-lived connections would otherwise
///    keep the old path for minutes (reported, never fatal)
pub fn set_preset(paths: &AppPaths, preset: &str) -> Result<WriteReport, String> {
    let preset = parse_preset(preset)?;

    let mut value = read_value(paths)?;
    let current = value
        .pointer("/rules/preset")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    set_str(&mut value, "rules.preset", preset.as_str());
    let path = commit(paths, value)?;

    let changed: Vec<String> = if current == preset.as_str() {
        Vec::new()
    } else {
        vec!["rules.preset".to_string()]
    };

    // Render from what is now on disk, so the YAML and the JSON cannot disagree.
    let cfg = read_config(paths)?;
    let setup = render::render_for(paths, &cfg).map_err(|err| {
        format!("Wrote {path}, but rendering config.generated.yaml for the new preset failed: {err}. The old rules are still running; the service was not restarted.")
    })?;
    let generated = setup.target.clone();
    setup.commit().map_err(|err| {
        format!(
            "Wrote {path}, but the rendered result could not be written to {}: {err}.The old rules are still running; the service was not restarted.\
             If you see access denied, run this program as administrator (the file only allows SYSTEM and Administrators to write).",
            generated.display()
        )
    })?;

    let yaml = std::fs::read_to_string(&generated)
        .map_err(|err| format!("rendered {}, but the read-back could not be done: {err}", generated.display()))?;
    let mut expect = vec![expectation("mode", json!(LIVE_MODE))];
    let mut verified = vec![format!("mode={LIVE_MODE}")];
    match rendered::interface_name(&yaml) {
        Some(name) => {
            expect.push(expectation("interface-name", json!(name)));
            verified.push(format!("interface-name={name}"));
        }
        None => verified.push("interface-name is not declared in the rendered config".to_string()),
    }

    let client = match live_client(paths) {
        Ok(Some(client)) => client,
        Ok(None) => {
            return Err(format!(
                "Wrote {path} and rendered {}, but the controller record is unavailable: the mode switch cannot be verified, so it counts as not applied (the service was not restarted).",
                generated.display()
            ))
        }
        Err(detail) => {
            return Err(format!(
                "Wrote {path} and rendered {}, but the controller record could not be used: {detail} (the service was not restarted).",
                generated.display()
            ))
        }
    };

    let snapshot = client.reload_configs(&generated, &expect).map_err(|err| {
        format!(
            "Wrote {path} and rendered {}, but the hot-reload read-back failed: {err}. The old rules are still running; the service was not restarted.",
            generated.display()
        )
    })?;

    // The rule set is live; the connections that were established under the old one are not. A failure here
    // is a warning, not a failed switch — the rules are already in force for every new dial.
    let cleared = match client.close_all_connections() {
        Ok(()) => "old connections cleared".to_string(),
        Err(err) => format!("old connections could not be cleared ({err}); long-lived ones keep the old path until they close"),
    };

    let mut detail = format!("rendered and hot-reloaded in rule mode · {cleared} · controller verified {}", describe_live(&snapshot));
    if !setup.rendered.warnings.is_empty() {
        detail.push_str(&format!(" · render warnings: {}", setup.rendered.warnings.join("; ")));
    }
    if !setup.rendered.dropped.is_empty() {
        detail.push_str(&format!(" · dropped {} node /32 routes", setup.rendered.dropped.len()));
    }

    Ok(WriteReport {
        config_path: path,
        changed,
        verified,
        live_state: LIVE_VERIFIED.to_string(),
        live_detail: detail,
        pending: Vec::new(),
        checked_at: local_stamp(),
    })
}

// ---------------------------------------------------------------------------
// one process, one action
// ---------------------------------------------------------------------------

/// The actions the Connections menu may put on a single process. `RESET` removes the custom rule instead of
/// writing one, so the preset decides again.
pub const PROCESS_RULE_ACTIONS: [&str; 4] = ["PROXY", "DIRECT", "REJECT", "RESET"];

/// The images that carry the tunnel itself. Proxying or rejecting them is a loop, so the guard is written
/// here once rather than trusted to every caller.
pub const LOOPBACK_PROTECTED: [&str; 3] = ["xray.exe", "mihomo.exe", "speedlink.exe"];

/// The image name, never the path: mihomo reports `C:\…\chrome.exe`, a rule carries the name only.
fn image_name(raw: &str) -> String {
    raw.trim().rsplit(['\\', '/']).next().unwrap_or_default().trim().to_string()
}

/// True when `process` is one of the images that carry the tunnel (case-insensitive basename).
pub fn is_loopback_protected(process: &str) -> bool {
    let name = image_name(process);
    LOOPBACK_PROTECTED.iter().any(|guarded| guarded.eq_ignore_ascii_case(&name))
}

/// Force one process through `PROXY` / `DIRECT` / `REJECT`, or `RESET` it back to the preset.
///
/// The rule is a normal entry in `rules.custom`, placed by the renderer between L2 and the preset's geo
/// ordering (see `render::render`), so it wins over `GEOSITE,cn` without ever out-ranking the protection
/// layers. An existing rule for the same process is replaced **in place** — the editor's order is the
/// user's order, and appending would leave two rules fighting over one image.
///
/// The write path is the preset's, step for step: `validate()` → atomic write → render + commit → `PUT
/// /configs?force=true` → `GET /configs` read-back → drop that process's stale connections. A rule only
/// decides new dials, so without the last step a browser tab opened before the switch keeps the old path
/// and the menu looks broken.
pub fn set_process_rule(
    paths: &AppPaths,
    process_name: &str,
    action: &str,
) -> Result<WriteReport, String> {
    let action = action.trim().to_ascii_uppercase();
    if !PROCESS_RULE_ACTIONS.contains(&action.as_str()) {
        return Err(format!(
            "{action} is not a process action; expected one of {}",
            PROCESS_RULE_ACTIONS.join(", ")
        ));
    }
    let process = image_name(process_name);
    if process.is_empty() {
        return Err("a process name is required".to_string());
    }
    if is_loopback_protected(&process) {
        return Err(format!(
            "{process} carries the tunnel itself, so its rule cannot be changed here (loopback protection)"
        ));
    }

    let mut value = read_value(paths)?;
    let before: Vec<Value> = value
        .pointer("/rules/custom")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut after: Vec<Value> = before.clone();

    let existing = before.iter().position(|raw| {
        let rule = le_core::CustomRule::from_json(raw);
        rule.kind.eq_ignore_ascii_case("process") && rule.value.eq_ignore_ascii_case(&process)
    });

    match action.as_str() {
        "RESET" => match existing {
            Some(index) => {
                after.remove(index);
            }
            // Nothing to undo is not an error: the menu item is disabled in that case, and a stale window
            // may still ask. Say so instead of writing a file that would not change.
            None => {
                return Ok(WriteReport {
                    config_path: paths.config_file().display().to_string(),
                    changed: Vec::new(),
                    live_state: LIVE_UNCHANGED.to_string(),
                    live_detail: format!("{process} has no custom rule; nothing was written"),
                    checked_at: local_stamp(),
                    ..WriteReport::default()
                })
            }
        },
        _ => {
            let rule = le_core::CustomRule {
                kind: "process".to_string(),
                value: process.clone(),
                action: action.clone(),
                note: String::new(),
            };
            rule.validate().map_err(|err| format!("{process}: {err}"))?;
            match existing {
                Some(index) => after[index] = rule.to_json(),
                None => {
                    if after.len() >= le_core::rules::MAX_RULES {
                        return Err(format!("at most {} rules", le_core::rules::MAX_RULES));
                    }
                    after.push(rule.to_json());
                }
            }
        }
    }

    if before == after {
        return Ok(WriteReport {
            config_path: paths.config_file().display().to_string(),
            changed: Vec::new(),
            live_state: LIVE_UNCHANGED.to_string(),
            live_detail: format!("{process} already reads {action}; nothing was written"),
            checked_at: local_stamp(),
            ..WriteReport::default()
        });
    }

    set_value(&mut value, "rules.custom", Value::Array(after));
    let path = commit(paths, value)?;

    let cfg = read_config(paths)?;
    let setup = render::render_for(paths, &cfg).map_err(|err| {
        format!("Wrote {path}, but rendering config.generated.yaml for {process} failed: {err}. The old rules are still running; the service was not restarted.")
    })?;
    let generated = setup.target.clone();
    setup.commit().map_err(|err| {
        format!(
            "Wrote {path}, but the rendered result could not be written to {}: {err}.The old rules are still running; the service was not restarted.\
             If you see access denied, run this program as administrator (the file only allows SYSTEM and Administrators to write).",
            generated.display()
        )
    })?;

    let yaml = std::fs::read_to_string(&generated).map_err(|err| {
        format!("rendered {}, but the read-back could not be done: {err}", generated.display())
    })?;
    let mut expect = vec![expectation("mode", json!(LIVE_MODE))];
    let mut verified = vec![format!("mode={LIVE_MODE}")];
    match rendered::interface_name(&yaml) {
        Some(name) => {
            expect.push(expectation("interface-name", json!(name)));
            verified.push(format!("interface-name={name}"));
        }
        None => verified.push("interface-name is not declared in the rendered config".to_string()),
    }
    verified.push(format!("rule=PROCESS-NAME,{process},{action}"));

    let client = match live_client(paths) {
        Ok(Some(client)) => client,
        Ok(None) => {
            return Err(format!(
                "Wrote {path} and rendered {}, but the controller record is unavailable: the rule cannot be verified, so it counts as not applied (the service was not restarted).",
                generated.display()
            ))
        }
        Err(detail) => {
            return Err(format!(
                "Wrote {path} and rendered {}, but the controller record could not be used: {detail} (the service was not restarted).",
                generated.display()
            ))
        }
    };

    let snapshot = client.reload_configs(&generated, &expect).map_err(|err| {
        format!(
            "Wrote {path} and rendered {}, but the hot-reload read-back failed: {err}. The old rules are still running; the service was not restarted.",
            generated.display()
        )
    })?;

    // This process only. A failure is a warning, not a failed switch: the rule is already in force for every
    // new dial, and the bulk delete is the fallback that still makes the change visible.
    let cleared = match client.close_connections_for(&process) {
        Ok(0) => format!("{process} had no live connection"),
        Ok(count) => format!("{count} live connection(s) from {process} closed"),
        Err(err) => match client.close_all_connections() {
            Ok(()) => format!(
                "closing {process}'s connections failed ({err}); every connection was dropped instead"
            ),
            Err(bulk) => format!(
                "connections from {process} keep the old path ({err}); closing all of them failed too: {bulk}"
            ),
        },
    };

    let mut detail = format!(
        "{process} -> {action} · rendered and hot-reloaded in rule mode · {cleared} · controller verified {}",
        describe_live(&snapshot)
    );
    if !setup.rendered.warnings.is_empty() {
        detail.push_str(&format!(" · render warnings: {}", setup.rendered.warnings.join("; ")));
    }

    Ok(WriteReport {
        config_path: path,
        changed: vec!["rules.custom".to_string()],
        verified,
        live_state: LIVE_VERIFIED.to_string(),
        live_detail: detail,
        pending: Vec::new(),
        checked_at: local_stamp(),
    })
}

// ---------------------------------------------------------------------------
// pause / resume
// ---------------------------------------------------------------------------

/// Pause means "stop taking traffic over": the TUN device is what carries it, so the live change is
/// `tun.enable = false` and the read-back is the only thing that may call that success.
pub fn set_paused(paths: &AppPaths, paused: bool) -> Result<WriteReport, String> {
    let enable = !paused;
    let mut value = read_value(paths)?;
    let was_enabled = value
        .pointer("/tun/enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    set_bool(&mut value, "tun.enabled", enable);
    let path = commit(paths, value)?;

    let changed: Vec<String> = if was_enabled == enable {
        Vec::new()
    } else {
        vec!["tun.enabled".to_string()]
    };

    let client = match live_client(paths) {
        Ok(Some(client)) => client,
        Ok(None) => {
            return Err(format!(
                "Wrote {path}, but the controller record is unavailable: the TUN state cannot be verified, so {} was not applied (the service was not restarted).",
                if paused { "pause" } else { "resume" }
            ))
        }
        Err(detail) => {
            return Err(format!(
                "Wrote {path}, but the controller record could not be used: {detail} (the service was not restarted)."
            ))
        }
    };

    let snapshot = client
        .patch_configs(
            &json!({ "tun": { "enable": enable } }),
            &[expectation("tun.enable", json!(enable))],
        )
        .map_err(|err| {
            format!("Wrote {path}, but the controller read-back failed: {err}. The TUN state is unconfirmed; the service was not restarted.")
        })?;

    Ok(WriteReport {
        config_path: path,
        changed,
        verified: vec![format!("tun.enable={enable}")],
        live_state: LIVE_VERIFIED.to_string(),
        live_detail: format!(
            "{} · controller verified {}",
            if paused { "tunnel paused" } else { "tunnel resumed" },
            describe_live(&snapshot)
        ),
        pending: vec!["proxy policy (service)".to_string()],
        checked_at: local_stamp(),
    })
}

// ---------------------------------------------------------------------------
// settings
// ---------------------------------------------------------------------------

/// Everything the settings view owns. Two of these fields are live (`ipv6`, and `mode` via the preset);
/// the rest are rendered by the service, so they are written and listed as pending.
pub fn save_settings(paths: &AppPaths, edit: &SettingsEdit) -> Result<WriteReport, String> {
    let preset = parse_preset(&edit.preset)?;
    let proxy_mode = parse_proxy_mode(&edit.proxy_mode)?;
    let hotspot_port = parse_port(edit.hotspot_proxy_port, "hotspot proxy port")?;
    let log_keep = clamp_keep(edit.log_keep)?;
    let log_rotate = clamp_rotate(edit.log_rotate_mb)?;

    let mut value = read_value(paths)?;
    let mut changed: Vec<String> = Vec::new();

    let before_preset = value
        .pointer("/rules/preset")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let before_mode = value
        .pointer("/proxy_policy/mode")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let before_ipv6 = value.pointer("/ip/ipv6").and_then(Value::as_bool).unwrap_or(false);
    let before_tun_ipv6 = value
        .pointer("/ip/disable_ipv6_on_tun")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let before_hotspot = value
        .pointer("/supervisor/hotspot_compat")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let before_port = value
        .pointer("/supervisor/hotspot_proxy_port")
        .and_then(Value::as_u64)
        .unwrap_or(8899) as u16;
    let before_clear_proxy = value
        .pointer("/supervisor/auto_clear_residual_proxy")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let before_rotate = value
        .pointer("/supervisor/log_rotate_mb")
        .and_then(Value::as_u64)
        .unwrap_or(10) as u32;
    let before_keep = value
        .pointer("/supervisor/log_keep")
        .and_then(Value::as_u64)
        .unwrap_or(3) as u32;
    let before_compat = value
        .pointer("/dns/agent_compat/enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true); // H4: absent compat flag means on
    let before_compat_domains: Vec<String> = value
        .pointer("/dns/agent_compat/domains")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|item| item.as_str().map(String::from)).collect())
        .unwrap_or_default();

    if before_preset != preset.as_str() {
        changed.push("rules.preset".to_string());
        set_str(&mut value, "rules.preset", preset.as_str());
    }
    if before_mode != proxy_mode {
        changed.push("proxy_policy.mode".to_string());
        set_str(&mut value, "proxy_policy.mode", proxy_mode);
    }
    if before_ipv6 != edit.ipv6 {
        changed.push("ip.ipv6".to_string());
        set_bool(&mut value, "ip.ipv6", edit.ipv6);
    }
    if before_tun_ipv6 != edit.disable_ipv6_on_tun {
        changed.push("ip.disable_ipv6_on_tun".to_string());
        set_bool(&mut value, "ip.disable_ipv6_on_tun", edit.disable_ipv6_on_tun);
    }
    if before_hotspot != edit.hotspot_compat {
        changed.push("supervisor.hotspot_compat".to_string());
        set_bool(&mut value, "supervisor.hotspot_compat", edit.hotspot_compat);
    }
    if before_port != hotspot_port {
        changed.push("supervisor.hotspot_proxy_port".to_string());
        set_number(&mut value, "supervisor.hotspot_proxy_port", hotspot_port as i64);
    }
    // GUI-only preference: the watchdog reads this file itself, so it never reaches the controller and
    // must not be listed as pending service apply.
    if before_clear_proxy != edit.auto_clear_residual_proxy {
        changed.push("supervisor.auto_clear_residual_proxy".to_string());
        set_bool(&mut value, "supervisor.auto_clear_residual_proxy", edit.auto_clear_residual_proxy);
    }
    if before_rotate != log_rotate {
        changed.push("supervisor.log_rotate_mb".to_string());
        set_number(&mut value, "supervisor.log_rotate_mb", log_rotate as i64);
    }
    if before_keep != log_keep {
        changed.push("supervisor.log_keep".to_string());
        set_number(&mut value, "supervisor.log_keep", log_keep as i64);
    }

    // Agent compat is a rendered-DNS field: it reaches the core through the same render + force-reload +
    // read-back path the preset uses, not a controller patch.
    let compat_domains: Vec<String> = edit
        .agent_compat_domains
        .iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();
    // H2 设置: patch policy, audit enablement and expiry/debounce. Strong-kill never has an auto switch.
    let before_auto_patch = value.pointer("/audit/auto_patch").and_then(Value::as_bool).unwrap_or(false);
    let before_audit_enabled = value.pointer("/audit/enabled").and_then(Value::as_bool).unwrap_or(true);
    let before_max_age = value
        .pointer("/audit/result_max_age_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(le_core::audit::DEFAULT_RESULT_MAX_AGE_SECONDS) as i64;
    let before_debounce = value
        .pointer("/audit/debounce_seconds")
        .and_then(Value::as_u64)
        .unwrap_or(le_core::audit::DEFAULT_DEBOUNCE_SECONDS) as i64;
    if let Some(auto_patch) = edit.auto_patch {
        if before_auto_patch != auto_patch {
            changed.push("audit.auto_patch".to_string());
            set_bool(&mut value, "audit.auto_patch", auto_patch);
        }
    }
    if let Some(enabled) = edit.audit_enabled {
        if before_audit_enabled != enabled {
            changed.push("audit.enabled".to_string());
            set_bool(&mut value, "audit.enabled", enabled);
        }
    }
    if let Some(max_age) = edit.audit_max_age_s {
        if !(1..=86400).contains(&max_age) {
            return Err("audit result_max_age_seconds must be 1-86400".to_string());
        }
        if before_max_age != max_age {
            changed.push("audit.result_max_age_seconds".to_string());
            set_number(&mut value, "audit.result_max_age_seconds", max_age);
        }
    }
    if let Some(debounce) = edit.audit_debounce_s {
        if !(0..=3600).contains(&debounce) {
            return Err("audit debounce_seconds must be 0-3600".to_string());
        }
        if before_debounce != debounce {
            changed.push("audit.debounce_seconds".to_string());
            set_number(&mut value, "audit.debounce_seconds", debounce);
        }
    }

    let compat_changed = before_compat != edit.agent_compat || before_compat_domains != compat_domains;
    if before_compat != edit.agent_compat {
        changed.push("dns.agent_compat.enabled".to_string());
        set_bool(&mut value, "dns.agent_compat.enabled", edit.agent_compat);
    }
    if before_compat_domains != compat_domains {
        changed.push("dns.agent_compat.domains".to_string());
        set_value(
            &mut value,
            "dns.agent_compat.domains",
            Value::Array(compat_domains.iter().map(|item| Value::String(item.clone())).collect()),
        );
    }

    let path = commit(paths, value)?;

    // A preset is a rule set, not a mode: go through the same render + force-reload path the overview uses,
    // or this page would reproduce exactly the bug the overview had (the button says global, the rules still say direct).
    let preset_report = if before_preset != preset.as_str() {
        Some(set_preset(paths, preset.as_str())?)
    } else {
        None
    };

    // The compat toggle rewrites the DNS block, so it also needs a re-render, hot reload and read-back.
    let compat_report = if compat_changed {
        Some(render_reload_verify(paths, &path, "dns.agent_compat")?)
    } else {
        None
    };

    // Live fields: only the ones that actually changed, and only mihomo owns them.
    let mut patch = serde_json::Map::new();
    let mut expect = Vec::new();
    let mut verified = Vec::new();
    if before_ipv6 != edit.ipv6 {
        patch.insert("ipv6".to_string(), json!(edit.ipv6));
        expect.push(expectation("ipv6", json!(edit.ipv6)));
        verified.push(format!("ipv6={}", edit.ipv6));
    }

    // Only what the service really applies later. `proxy_policy.mode` is *recorded*, not applied — the Rust
    // service has no WinINET code — so it is listed as pending only when it actually changed, and it says so.
    let mut pending = vec![
        "supervisor.hotspot_compat".to_string(),
        "supervisor.hotspot_proxy_port".to_string(),
        "supervisor.log_rotate_mb".to_string(),
        "ip.disable_ipv6_on_tun".to_string(),
    ];
    if changed.iter().any(|key| key == "proxy_policy.mode") {
        pending.push("proxy_policy.mode (recorded only; this service does not change the system proxy)".to_string());
    }

    if patch.is_empty() {
        // The preset and compat toggle (if either moved) have already been rendered, reloaded and read back.
        let mut verified: Vec<String> = Vec::new();
        let mut live_state = LIVE_UNCHANGED.to_string();
        let mut live_detail =
            "Settings written; nothing in this change needs to reach the controller right away.".to_string();
        let mut merged = false;
        if let Some(report) = &preset_report {
            verified.extend(report.verified.iter().cloned());
            live_state = report.live_state.clone();
            live_detail = report.live_detail.clone();
            merged = true;
        }
        if let Some((compat_verified, compat_detail)) = &compat_report {
            verified.extend(compat_verified.iter().cloned());
            if !merged {
                live_state = LIVE_VERIFIED.to_string();
                live_detail = compat_detail.clone();
            } else {
                live_detail = format!("{live_detail} · {compat_detail}");
            }
        }
        return Ok(WriteReport {
            config_path: path,
            changed,
            verified,
            live_state,
            live_detail,
            pending,
            checked_at: local_stamp(),
        });
    }

    let client = match live_client(paths) {
        Ok(Some(client)) => client,
        Ok(None) => {
            return Err(format!(
                "Wrote {path}, but the controller record is unavailable: {} cannot be verified, so it counts as not applied (the service was not restarted).",
                verified.join(", ")
            ))
        }
        Err(detail) => {
            return Err(format!(
                "Wrote {path}, but the controller record could not be used: {detail} (the service was not restarted)."
            ))
        }
    };
    let payload = Value::Object(patch);
    let snapshot = client.patch_configs(&payload, &expect).map_err(|err| {
        format!("Wrote {path}, but the controller read-back failed: {err}. {} is not confirmed; the service was not restarted.", verified.join(", "))
    })?;

    // Report both halves when the preset moved in the same save: the rules were re-rendered and reloaded,
    // and then ipv6 was patched on top of them.
    let mut live_detail = format!("controller verified {}", describe_live(&snapshot));
    if let Some(report) = &preset_report {
        verified.extend(report.verified.iter().cloned());
        live_detail = format!("{} · preset: {}", live_detail, report.live_detail);
    }
    if let Some((compat_verified, compat_detail)) = &compat_report {
        verified.extend(compat_verified.iter().cloned());
        live_detail = format!("{} · agent-compat: {}", live_detail, compat_detail);
    }

    Ok(WriteReport {
        config_path: path,
        changed,
        verified,
        live_state: LIVE_VERIFIED.to_string(),
        live_detail,
        pending,
        checked_at: local_stamp(),
    })
}

// ---------------------------------------------------------------------------
// reload of the rendered config
// ---------------------------------------------------------------------------

/// Re-apply `bin\mihomo\config.generated.yaml` and require the read-back. This is the operation to press
/// **after** the service has re-rendered the YAML; it never renders anything itself.
pub fn reload_rendered(paths: &AppPaths, extra: &[Expectation]) -> Result<ReloadReport, String> {
    let config = paths.generated_config();
    let yaml = std::fs::read_to_string(&config)
        .map_err(|err| format!("could not read the rendered config {}: {err}", config.display()))?;
    let client = ControllerClient::load(&paths.controller_file())
        .map_err(|err| format!("the controller record is unavailable: {err}"))?;

    let mut expect = Vec::new();
    let mut verified = Vec::new();
    match rendered::interface_name(&yaml) {
        Some(name) => {
            expect.push(expectation("interface-name", json!(name)));
            verified.push(format!("interface-name={name}"));
        }
        None => verified.push("interface-name is not declared in the rendered config".to_string()),
    }
    expect.extend(extra.iter().cloned());

    let snapshot = client.reload_configs(&config, &expect).map_err(|err| {
        format!("reload failed: {err}. Nothing changed; the service was not restarted.")
    })?;

    // The rules the core actually loaded, read back from the same `GET /configs` (v5.0 routing-rules card):
    // a reload that dropped every rule would otherwise still "verify" on the interface name alone.
    match snapshot.get("rules").and_then(|value| value.as_array()) {
        Some(list) => {
            verified.push(format!("rules={}", list.len()));
            let first_type = list
                .first()
                .and_then(|rule| rule.get("type").or_else(|| rule.get("payload")))
                .and_then(|value| value.as_str())
                .unwrap_or("");
            if !first_type.is_empty() {
                verified.push(format!("rules[0]={first_type}"));
            }
        }
        None => verified.push("rules: absent from GET /configs".to_string()),
    }

    Ok(ReloadReport {
        config_path: config.display().to_string(),
        verified,
        summary: describe_live(&snapshot),
        checked_at: local_stamp(),
    })
}

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn parse_kind(raw: &str) -> Result<UpstreamKind, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "socks5" => Ok(UpstreamKind::Socks5),
        "http" => Ok(UpstreamKind::Http),
        other => Err(format!("protocol must be socks5 or http, got {other:?}")),
    }
}

fn parse_host(raw: &str) -> Result<String, String> {
    let host = raw.trim();
    if host.is_empty() {
        return Err("address must not be empty".to_string());
    }
    if host.len() > 255 {
        return Err("address is too long".to_string());
    }
    if host.contains("://") {
        return Err("put the host only, without a socks5:// prefix".to_string());
    }
    if host.chars().any(|c| c.is_whitespace() || c == '/' || c == '\\') {
        return Err("the address must not contain spaces or path separators".to_string());
    }
    if host.contains(':') && host.parse::<std::net::Ipv6Addr>().is_err() {
        return Err("leave the port out of the address; use the port field".to_string());
    }
    Ok(host.to_string())
}

fn parse_port(raw: i64, field: &str) -> Result<u16, String> {
    if !(1..=65535).contains(&raw) {
        return Err(format!("{field} must be between 1 and 65535, got {raw}"));
    }
    Ok(raw as u16)
}

fn clamp_keep(raw: i64) -> Result<u32, String> {
    if !(1..=20).contains(&raw) {
        return Err(format!("log_keep must be between 1 and 20 (the contract clamp), got {raw}"));
    }
    Ok(raw as u32)
}

fn clamp_rotate(raw: i64) -> Result<u32, String> {
    if !(0..=1024).contains(&raw) {
        return Err(format!("log_rotate_mb must be between 0 and 1024 (0 falls back to 10 MB), got {raw}"));
    }
    if raw == 0 {
        return Ok(10);
    }
    Ok(raw as u32)
}

fn parse_preset(raw: &str) -> Result<RulesPreset, String> {
    match raw.trim() {
        "global" => Ok(RulesPreset::Global),
        "cn-direct" => Ok(RulesPreset::CnDirect),
        "direct" => Ok(RulesPreset::Direct),
        other => Err(format!("preset must be global / cn-direct / direct, got {other:?}")),
    }
}

fn parse_proxy_mode(raw: &str) -> Result<&'static str, String> {
    match raw.trim() {
        "" | "managed" => Ok("managed"),
        "respect-user" => Ok("respect-user"),
        other => Err(format!("proxy policy must be managed or respect-user, got {other:?}")),
    }
}

fn parse_fallbacks(lines: &[String], default_kind: UpstreamKind) -> Result<Vec<FallbackUpstream>, String> {
    let mut out = Vec::new();
    for (index, raw) in lines.iter().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if out.len() >= MAX_FALLBACKS {
            return Err(format!("at most {MAX_FALLBACKS} fallback upstreams"));
        }
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let (kind, endpoint) = match tokens.as_slice() {
            [endpoint] => (default_kind, *endpoint),
            [kind, endpoint] => (parse_kind(kind)?, *endpoint),
            _ => {
                return Err(format!(
                    "fallback upstream line {} should look like `socks5 1.2.3.4:1080`",
                    index + 1
                ))
            }
        };
        let (host, port) = endpoint.rsplit_once(':').ok_or_else(|| {
            format!("fallback upstream line {} has no port", index + 1)
        })?;
        out.push(FallbackUpstream {
            kind: Some(kind),
            host: parse_host(host)?,
            port: parse_port(
                port.parse::<i64>().map_err(|_| {
                    format!("fallback upstream line {} has a non-numeric port", index + 1)
                })?,
                "fallback upstream port",
            )?,
            ..FallbackUpstream::default()
        });
    }
    Ok(out)
}

fn fallback_signature(items: &[FallbackUpstream]) -> String {
    items
        .iter()
        .map(|item| {
            format!(
                "{} {}:{}",
                item.kind.map(|kind| kind.as_str()).unwrap_or("socks5"),
                item.host,
                item.port
            )
        })
        .collect::<Vec<_>>()
        .join("|")
}

struct UpstreamView {
    kind: String,
    host: String,
    port: u16,
    fallbacks: String,
    auto_detect: bool,
}

fn describe_upstream(value: &Value) -> UpstreamView {
    let fallbacks = value
        .pointer("/upstream/fallbacks")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    format!(
                        "{} {}:{}",
                        item.get("type").and_then(Value::as_str).unwrap_or("socks5"),
                        item.get("host").and_then(Value::as_str).unwrap_or(""),
                        item.get("port").and_then(Value::as_u64).unwrap_or(0)
                    )
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .unwrap_or_default();
    UpstreamView {
        kind: value
            .pointer("/upstream/type")
            .and_then(Value::as_str)
            .unwrap_or("socks5")
            .to_string(),
        host: value
            .pointer("/upstream/host")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        port: value
            .pointer("/upstream/port")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u16,
        fallbacks,
        auto_detect: value
            .pointer("/upstream/auto_detect")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    }
}

/// One line of live facts, as the read-back reported them. Never includes a secret.
pub fn describe_live(snapshot: &Value) -> String {
    let text = |pointer: &str| match snapshot.pointer(pointer) {
        Some(Value::String(value)) => value.clone(),
        Some(Value::Bool(value)) => value.to_string(),
        Some(Value::Number(value)) => value.to_string(),
        Some(Value::Null) | None => "-".to_string(),
        Some(other) => other.to_string(),
    };
    format!(
        "interface-name={} tun.enable={} mode={} ipv6={}",
        text("/interface-name"),
        text("/tun/enable"),
        text("/mode"),
        text("/ipv6")
    )
}

fn expectation(pointer: &str, expected: Value) -> Expectation {
    Expectation::new(pointer, expected)
}

fn live_client(paths: &AppPaths) -> Result<Option<ControllerClient>, String> {
    let record = paths.controller_file();
    if !record.exists() {
        return Ok(None);
    }
    match ControllerClient::load(&record) {
        Ok(client) => Ok(Some(client)),
        Err(err) => Err(err.to_string()),
    }
}

/// The controller's current `/configs` view, for the reports that stay `pending`: a write the service applies
/// on its next render still benefits from saying whether the controller can be reached at all.
fn live_snapshot(paths: &AppPaths) -> Result<Option<Value>, String> {
    match live_client(paths)? {
        Some(client) => match client.get_configs() {
            Ok(snapshot) => Ok(Some(snapshot)),
            Err(err) => Err(err.to_string()),
        },
        None => Ok(None),
    }
}

/// Render the live config, hot-reload the core and **prove** it took the new file: steps 2–5 of the pipeline,
/// shared by the upstream writes.
///
/// `written` is the config path this call already wrote and `subject` names what changed (`upstream`), so a
/// failure can say exactly which step refused and that the previous value is still active. Nothing here
/// restarts the service: an error stays an error.
fn render_reload_verify(
    paths: &AppPaths,
    written: &str,
    subject: &str,
) -> Result<(Vec<String>, String), String> {
    let cfg = read_config(paths)?;
    let setup = render::render_for(paths, &cfg).map_err(|err| {
        format!(
            "Wrote {written}, but rendering config.generated.yaml for the new {subject} failed: {err}. The previous {subject} is still active; the service was not restarted."
        )
    })?;
    let generated = setup.target.clone();
    setup.commit().map_err(|err| {
        format!(
            "Wrote {written}, but the rendered result could not be written to {}: {err}. The previous {subject} is still active; the service was not restarted. If you see access denied, run this program as administrator (the file only allows SYSTEM and Administrators to write).",
            generated.display()
        )
    })?;

    let yaml = std::fs::read_to_string(&generated).map_err(|err| {
        format!("rendered {}, but the read-back could not be done: {err}", generated.display())
    })?;
    let mut expect = vec![expectation("mode", json!(LIVE_MODE))];
    let mut verified = vec![format!("mode={LIVE_MODE}")];
    match rendered::interface_name(&yaml) {
        Some(name) => {
            expect.push(expectation("interface-name", json!(name)));
            verified.push(format!("interface-name={name}"));
        }
        None => verified.push("interface-name is not declared in the rendered config".to_string()),
    }

    let client = match live_client(paths) {
        Ok(Some(client)) => client,
        Ok(None) => {
            return Err(format!(
                "Wrote {written} and rendered {}, but the controller record is unavailable: the new {subject} cannot be verified, so it counts as not applied (the service was not restarted).",
                generated.display()
            ))
        }
        Err(detail) => {
            return Err(format!(
                "Wrote {written} and rendered {}, but the controller record could not be used: {detail} (the service was not restarted).",
                generated.display()
            ))
        }
    };

    let snapshot = client.reload_configs(&generated, &expect).map_err(|err| {
        format!(
            "Wrote {written} and rendered {}, but the hot-reload read-back failed: {err}. The previous {subject} is still active; the service was not restarted.",
            generated.display()
        )
    })?;

    // New dials follow the new file; the sockets that were opened through the old upstream would otherwise
    // keep it alive. A failure here is a warning, not a failed switch: the reload already took effect.
    let cleared = match client.close_all_connections() {
        Ok(()) => "old connections cleared".to_string(),
        Err(err) => format!(
            "old connections could not be cleared ({err}); long-lived ones keep the previous path until they close"
        ),
    };

    // Drop stale fake-ip mappings so a newly listed compat domain re-resolves to a real public IP right
    // away, instead of reusing a cached 198.18.x.x until the mapping expires. Best-effort: an older core
    // without the endpoint or a dropped controller blocks it, and that is a warning, not a failed switch.
    let fakeip = match client.flush_fakeip_cache() {
        Ok(()) => "fake-ip cache flushed".to_string(),
        Err(err) => format!("fake-ip cache flush skipped ({err})"),
    };

    let mut detail = format!(
        "rendered and hot-reloaded in rule mode · {cleared} · {fakeip} · controller verified {}",
        describe_live(&snapshot)
    );
    if !setup.rendered.warnings.is_empty() {
        detail.push_str(&format!(" · render warnings: {}", setup.rendered.warnings.join("; ")));
    }
    Ok((verified, detail))
}

fn read_value(paths: &AppPaths) -> Result<Value, String> {
    let path = paths.config_file();
    match std::fs::read_to_string(&path) {
        Ok(text) => match serde_json::from_str::<Value>(&text) {
            Ok(value @ Value::Object(_)) => Ok(value),
            Ok(_) => Err(format!("{} is not a JSON object", path.display())),
            Err(err) => Err(format!("{} could not be parsed: {err}", path.display())),
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
        Err(err) => Err(format!("{} could not be read: {err}", path.display())),
    }
}

/// The config as a typed value, for the callers that have to *render* it rather than patch one field.
fn read_config(paths: &AppPaths) -> Result<LocalEgressConfig, String> {
    let path = paths.config_file();
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("{} could not be read: {err}", path.display()))?;
    LocalEgressConfig::from_json(&text)
        .map_err(|err| format!("{} could not be parsed: {err}", path.display()))
}

/// Validate, then replace the file. `validate()` is the gate: a config that fails it is never written.
fn commit(paths: &AppPaths, value: Value) -> Result<String, String> {
    let text = serde_json::to_string_pretty(&value)
        .map_err(|err| format!("config could not be serialized: {err}"))?;
    let parsed = LocalEgressConfig::from_json(&text)
        .map_err(|err| format!("config structure is invalid; nothing was written: {err}"))?;
    parsed
        .validate()
        .map_err(|err| format!("config validation failed; nothing was written: {err}"))?;
    let path = paths.config_file();
    atomic_write(&path, text.as_bytes())
        .map_err(|err| format!("could not write {}: {err}", path.display()))?;
    Ok(path.display().to_string())
}

// -- JSON value helpers (they create intermediate objects) -------------------

fn set_str(root: &mut Value, dotted: &str, value: &str) {
    set_value(root, dotted, Value::String(value.to_string()));
}

fn set_bool(root: &mut Value, dotted: &str, value: bool) {
    set_value(root, dotted, Value::Bool(value));
}

fn set_number(root: &mut Value, dotted: &str, value: i64) {
    set_value(root, dotted, Value::Number(value.into()));
}

fn set_value(root: &mut Value, dotted: &str, value: Value) {
    if !root.is_object() {
        *root = json!({});
    }
    let parts: Vec<&str> = dotted.split('.').collect();
    let mut cursor = root;
    for part in &parts[..parts.len() - 1] {
        if !cursor.is_object() {
            *cursor = json!({});
        }
        let map = match cursor.as_object_mut() {
            Some(map) => map,
            None => return,
        };
        cursor = map.entry((*part).to_string()).or_insert_with(|| json!({}));
    }
    if let Some(map) = cursor.as_object_mut() {
        map.insert(parts[parts.len() - 1].to_string(), value);
    }
}

/// True when `path` is inside `root` (used by the tests to prove nothing escaped the lab root).
#[cfg(test)]
pub fn is_inside(path: &std::path::Path, root: &std::path::Path) -> bool {
    path.starts_with(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{rendered_yaml, MockCore, TempRoot, MOCK_LAB_SECRET};
    use le_core::history::{push_history, HISTORY_MAX, UpstreamHistoryEntry};
    use le_core::AppPaths;
    use serde_json::json;

    fn settings(ipv6: bool) -> SettingsEdit {
        SettingsEdit {
            preset: "cn-direct".to_string(),
            proxy_mode: "managed".to_string(),
            ipv6,
            disable_ipv6_on_tun: true,
            hotspot_compat: true,
            hotspot_proxy_port: 8899,
            auto_clear_residual_proxy: true,
            log_rotate_mb: 10,
            log_keep: 3,
            agent_compat: false,
            agent_compat_domains: Vec::new(),
            auto_patch: None,
            audit_enabled: None,
            audit_max_age_s: None,
            audit_debounce_s: None,
        }
    }

    /// The adapter `render_for` pins on this machine.
    ///
    /// The read-back expectation is taken from `config.generated.yaml`, and the renderer fills that from the
    /// adapter holding the physical default route. The mock therefore has to echo the *same* name, which is
    /// machine-specific (an English build sees `Ethernet`, a localized one sees the local name); hardcoding
    /// one spelling would make the test pass or fail depending on the host's display language.
    fn pinned_adapter() -> String {
        let name = render::outbound_interface(&LocalEgressConfig::default());
        assert!(
            !name.is_empty(),
            "these tests need a physical adapter holding the default route; none was found"
        );
        name
    }

    fn live_state() -> Value {
        json!({
            // The renderer pins the *physical* adapter, so the core must echo that name back; a TUN name here
            // would model the 2.0.0 bug rather than the contract.
            "interface-name": pinned_adapter(),
            "mode": "rule",
            "ipv6": false,
            "mixed-port": 0,
            "tun": {"enable": true}
        })
    }

    #[test]
    fn save_settings_writes_the_file_then_patches_and_verifies_ipv6() {
        let root = TempRoot::with_config("save-settings", r#"{"version":1,"ip":{"ipv6":false}}"#);
        let core = MockCore::start(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());

        let report = save_settings(&paths, &settings(true)).expect("saved and verified");
        assert_eq!(report.live_state, LIVE_VERIFIED);
        assert!(report.verified.contains(&"ipv6=true".to_string()), "{report:?}");
        assert!(report.changed.contains(&"ip.ipv6".to_string()), "{report:?}");
        assert!(report.pending.iter().any(|item| item.contains("hotspot")));
        assert_eq!(core.state()["ipv6"], json!(true), "the mock applied the patch");

        let text = std::fs::read_to_string(paths.config_file()).expect("config");
        let value: Value = serde_json::from_str(&text).expect("json");
        assert_eq!(value["ip"]["ipv6"], json!(true));
        assert_eq!(value["rules"]["preset"], json!("cn-direct"));
        assert!(!text.contains(MOCK_LAB_SECRET), "no secret may reach the config file");
    }

    #[test]
    fn a_204_without_the_patch_is_reported_as_a_failure() {
        let root = TempRoot::with_config("lying-core", r#"{"version":1,"ip":{"ipv6":false}}"#);
        let core = MockCore::start_ignoring_patch(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());

        let error = save_settings(&paths, &settings(true)).expect_err("204 is not success");
        assert!(error.contains("read-back failed"), "{error}");
        assert!(error.contains("expected true"), "{error}");
        assert!(error.contains("actual false"), "{error}");
        assert!(error.contains("service was not restarted"), "{error}");
        assert!(!error.contains(MOCK_LAB_SECRET), "the error must not carry the secret: {error}");
        assert_eq!(core.state()["ipv6"], json!(false), "the mock never applied it");
        // The file is written first and stays written: a failed apply is visible, not rolled back.
        let text = std::fs::read_to_string(paths.config_file()).expect("config");
        assert!(text.contains("\"ipv6\": true"), "{text}");
    }

    #[test]
    fn set_preset_reloads_the_rules_and_clears_the_old_connections() {
        // global starts from a core that 2.0.1 left in `mode: global`; the switch must pull it back to rule mode
        // and prove it by read-back, not by a `PATCH {"mode":"global"}`.
        let root = TempRoot::with_config("preset", r#"{"version":1,"rules":{"preset":"cn-direct"}}"#);
        // The core 2.0.1 left behind, not a fresh one: it is sitting in mihomo's own global mode.
        let mut stuck = live_state();
        stuck["mode"] = json!("global");
        let core = MockCore::start(stuck);
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());

        let report = set_preset(&paths, "global").expect("mode=rule verified");
        assert_eq!(
            report.verified,
            vec!["mode=rule".to_string(), format!("interface-name={}", pinned_adapter())]
        );
        assert!(report.changed.contains(&"rules.preset".to_string()));
        assert_eq!(core.state()["mode"], json!("rule"), "the core must never be left in mihomo's global mode");
        // The rules really were re-rendered and pushed: the generated file carries the new preset and the
        // reload endpoint was hit with it, not just a bare `mode` patch.
        let generated = std::fs::read_to_string(paths.generated_config()).expect("generated");
        assert!(!generated.contains("MATCH,DIRECT"), "global must not keep the direct fallback");
        assert!(!generated.contains("GEOSITE,cn,DIRECT"), "global must not keep the CN direct rule");
        assert!(core.reloads() >= 1, "PUT /configs?force=true was called");
        let reload = core.last_reload();
        assert!(
            reload["path"].as_str().unwrap_or_default().ends_with("config.generated.yaml"),
            "the reload carried the rendered file: {reload}"
        );
        // Old long-lived connections would keep the previous route for minutes; the switch clears them.
        assert_eq!(core.closes(), 1, "DELETE /connections was called exactly once");

        // full direct goes the other way: no PROXY rule survives, and the read-back still stands.
        let direct = set_preset(&paths, "direct").expect("direct verified");
        assert_eq!(direct.verified.first().map(String::as_str), Some("mode=rule"));
        let generated = std::fs::read_to_string(paths.generated_config()).expect("generated");
        let lines: Vec<&str> = generated.lines().collect();
        let start = lines.iter().position(|line| *line == "rules:").expect("rules block");
        let rules: Vec<&str> = lines[start + 1..]
            .iter()
            .filter_map(|line| line.trim_start().strip_prefix("- "))
            .collect();
        assert!(!rules.iter().any(|rule| rule.contains("PROXY")), "{rules:?}");
        assert_eq!(rules.last().copied(), Some("MATCH,DIRECT"));
        assert_eq!(core.closes(), 2, "each switch clears connections once");
        assert!(std::fs::read_to_string(paths.config_file())
            .expect("config")
            .contains("\"direct\""));
    }

    #[test]
    fn set_paused_needs_the_read_back_and_keeps_the_failure_visible() {
        let root = TempRoot::with_config("pause-lying", r#"{"version":1,"tun":{"enabled":true}}"#);
        let core = MockCore::start_ignoring_patch(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());
        let error = set_paused(&paths, true).expect_err("tun.enable stayed true");
        assert!(error.contains("tun/enable"), "{error}");
        assert!(!error.contains(MOCK_LAB_SECRET));

        let root = TempRoot::with_config("pause-honest", r#"{"version":1,"tun":{"enabled":true}}"#);
        let core = MockCore::start(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());
        let report = set_paused(&paths, true).expect("verified");
        assert_eq!(report.verified, vec!["tun.enable=false".to_string()]);
        assert!(report.live_detail.contains("tunnel paused"));
        assert_eq!(core.state()["tun"]["enable"], json!(false));
        let text = std::fs::read_to_string(paths.config_file()).expect("config");
        assert!(text.contains("\"enabled\": false"), "{text}");

        let resume = set_paused(&paths, false).expect("resume verified");
        assert_eq!(resume.verified, vec!["tun.enable=true".to_string()]);
        assert_eq!(core.state()["tun"]["enable"], json!(true));
    }

    #[test]
    fn save_upstream_rejects_a_bad_port_and_writes_nothing() {
        let root = TempRoot::new("bad-port");
        let paths = AppPaths::from_root(root.path());
        let edit = UpstreamEdit {
            kind: "socks5".to_string(),
            host: "127.0.0.1".to_string(),
            port: 70000,
            fallbacks: Vec::new(),
            auto_detect: false,
            auto_follow: false,
        };
        let error = save_upstream(&paths, &edit).expect_err("port out of range");
        assert!(error.contains("between 1 and 65535"), "{error}");
        assert!(!paths.config_file().exists(), "nothing may be written");

        let edit = UpstreamEdit {
            kind: "reality".to_string(),
            host: "127.0.0.1".to_string(),
            port: 1080,
            fallbacks: Vec::new(),
            auto_detect: false,
            auto_follow: false,
        };
        assert!(save_upstream(&paths, &edit).expect_err("kind").contains("socks5 or http"));
        assert!(!paths.config_file().exists());
    }

    #[test]
    fn save_upstream_renders_reloads_and_verifies_instead_of_stopping_at_pending() {
        let root = TempRoot::new("upstream");
        let core = MockCore::start(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());
        let edit = UpstreamEdit {
            kind: "socks5".to_string(),
            host: "127.0.0.1".to_string(),
            port: 11808,
            fallbacks: vec!["socks5 127.0.0.1:1080".to_string(), "127.0.0.1:1081".to_string()],
            auto_detect: true,
            auto_follow: true,
        };
        let report = save_upstream(&paths, &edit).expect("written, rendered, reloaded and verified");
        assert_eq!(report.live_state, LIVE_VERIFIED, "the upstream write is a live change now: {}", report.live_detail);
        assert!(report.pending.is_empty(), "nothing is left waiting for the service: {report:?}");
        assert!(report.changed.contains(&"upstream.port".to_string()), "{report:?}");
        assert!(report.verified.contains(&"upstream=socks5 127.0.0.1:11808".to_string()), "{report:?}");
        assert!(
            report.verified.contains(&format!("interface-name={}", pinned_adapter())),
            "the read-back is what makes this a switch: {report:?}"
        );

        // The pipeline really ran: the rendered file carries the new endpoint, `PUT /configs?force=true` was
        // hit with it, and the sockets opened through the previous upstream were dropped.
        let generated = std::fs::read_to_string(paths.generated_config()).expect("generated");
        assert!(generated.contains("port: 11808"), "{generated}");
        assert!(core.reloads() >= 1, "PUT /configs?force=true was called");
        assert!(
            core.last_reload()["path"].as_str().unwrap_or_default().ends_with("config.generated.yaml"),
            "{}",
            core.last_reload()
        );
        assert_eq!(core.closes(), 1, "DELETE /connections dropped the old upstream's sockets");

        let value: Value =
            serde_json::from_str(&std::fs::read_to_string(paths.config_file()).expect("config"))
                .expect("json");
        assert_eq!(value["upstream"]["fallbacks"].as_array().map(Vec::len), Some(2));
        assert_eq!(value["upstream"]["fallbacks"][1]["type"], json!("socks5"));
        assert_eq!(value["upstream"]["fallbacks"][1]["port"], json!(1081));
        assert_eq!(value["upstream"]["auto_detect"], json!(true));

        // The endpoint that just took effect is remembered, newest first, without any credential.
        let history = read_upstream_history(&paths);
        assert!(history.error.is_empty(), "{}", history.error);
        assert_eq!(history.entries.len(), 1, "{history:?}");
        assert_eq!((history.entries[0].port, history.entries[0].kind.as_str()), (11808, "socks5"));
        let stored = std::fs::read_to_string(root.path().join("data").join("upstream-history.json"))
            .expect("history file");
        assert!(!stored.contains(MOCK_LAB_SECRET), "{stored}");
        assert!(!stored.contains("password"), "no credential belongs in the history: {stored}");

        let broken = UpstreamEdit {
            fallbacks: vec!["socks5 127.0.0.1".to_string()],
            ..edit
        };
        assert!(save_upstream(&paths, &broken).expect_err("no port").contains("no port"));
    }

    #[test]
    fn a_switch_without_a_controller_record_says_what_it_wrote_and_claims_nothing() {
        // No `data\controller.json`: the reload cannot be verified, so the switch must fail loudly instead of
        // reporting a `pending` success the user would read as "done".
        let root = TempRoot::new("switch-nocore");
        let paths = AppPaths::from_root(root.path());
        let error = switch_upstream(&paths, "socks5", "127.0.0.1", 57777, "xray.exe")
            .expect_err("unverifiable");
        assert!(error.contains("controller record is unavailable"), "{error}");
        assert!(error.contains("service was not restarted"), "{error}");
        // It says what it wrote, so the operator can finish the job by hand.
        assert!(error.contains("localegress.json"), "{error}");
        assert!(error.contains("config.generated.yaml"), "{error}");
        // The file keeps the new endpoint (a failed apply is visible, not rolled back) and the history stays
        // empty: an unverified switch must never look like it happened.
        let text = std::fs::read_to_string(paths.config_file()).expect("config");
        assert!(text.contains("57777"), "{text}");
        assert!(read_upstream_history(&paths).entries.is_empty());
    }

    #[test]
    fn switch_upstream_moves_the_live_endpoint_and_keeps_the_failover_plan() {
        let root = TempRoot::with_config(
            "switch",
            r#"{"version":1,"upstream":{"type":"socks5","host":"127.0.0.1","port":11808,
                "auto_detect":true,"fallbacks":[{"type":"socks5","host":"127.0.0.1","port":1080}]}}"#,
        );
        let core = MockCore::start(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());

        let report = switch_upstream(&paths, "socks5", "127.0.0.1", 57777, "xray.exe")
            .expect("switched and verified");
        assert_eq!(report.live_state, LIVE_VERIFIED);
        assert_eq!(report.changed, vec!["upstream.port".to_string()], "{report:?}");
        assert!(core.reloads() >= 1);
        assert_eq!(core.closes(), 1);

        let value: Value =
            serde_json::from_str(&std::fs::read_to_string(paths.config_file()).expect("config"))
                .expect("json");
        assert_eq!(value["upstream"]["port"], json!(57777));
        assert_eq!(
            value["upstream"]["fallbacks"].as_array().map(Vec::len),
            Some(1),
            "switching upstream must not forget the failover list"
        );
        assert_eq!(value["upstream"]["auto_detect"], json!(true));

        let history = read_upstream_history(&paths);
        assert_eq!(history.entries.len(), 1, "{history:?}");
        assert_eq!(history.entries[0].port, 57777);
        assert_eq!(history.entries[0].label, "xray.exe");

        // The `x` on the row forgets exactly that endpoint.
        let after = remove_upstream_history(&paths, "socks5", "127.0.0.1", 57777).expect("removed");
        assert!(after.entries.is_empty(), "{after:?}");
        assert!(read_upstream_history(&paths).entries.is_empty());
    }

    #[test]
    fn history_keeps_the_newest_ten_endpoints_once_each() {
        let mut entries = Vec::new();
        for port in 1..=12u16 {
            push_history(
                &mut entries,
                UpstreamHistoryEntry {
                    kind: "socks5".to_string(),
                    host: "127.0.0.1".to_string(),
                    port,
                    label: format!("p{port}"),
                    last_used_at: format!("2026-12-22 00:00:{port:02}"),
                },
            );
        }
        assert_eq!(entries.len(), HISTORY_MAX, "the cap holds");
        assert_eq!(entries[0].port, 12, "newest first");
        assert_eq!(entries[0].last_used_at, "2026-12-22 00:00:12");
        assert!(entries.iter().all(|item| item.port > 2), "the oldest rows fell off: {entries:?}");

        // Re-using one endpoint moves its row to the front instead of adding a duplicate, and keeps the label
        // recorded the first time (a switch from the list carries none).
        push_history(
            &mut entries,
            UpstreamHistoryEntry {
                kind: "socks5".to_string(),
                host: "127.0.0.1".to_string(),
                port: 5,
                label: String::new(),
                last_used_at: "2026-12-22 01:00:00".to_string(),
            },
        );
        assert_eq!(entries.len(), HISTORY_MAX, "no duplicate row: {entries:?}");
        assert_eq!(entries[0].port, 5);
        assert_eq!(entries[0].label, "p5", "the name survives a label-less re-use");
        assert_eq!(entries.iter().filter(|item| item.port == 5).count(), 1);

        // The kind is part of the identity: the same socket spoken to differently is a different endpoint.
        push_history(
            &mut entries,
            UpstreamHistoryEntry {
                kind: "http".to_string(),
                host: "127.0.0.1".to_string(),
                port: 5,
                label: String::new(),
                last_used_at: "2026-12-22 02:00:00".to_string(),
            },
        );
        assert_eq!(entries.len(), HISTORY_MAX);
        assert_eq!(entries.iter().filter(|item| item.port == 5).count(), 2, "{entries:?}");
    }

    #[test]
    fn unknown_config_keys_survive_a_write() {
        let root = TempRoot::with_config(
            "unknown-keys",
            r#"{"version":1,"future_section":{"keep":true},"ip":{"ipv6":false}}"#,
        );
        let core = MockCore::start(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());
        save_settings(&paths, &settings(true)).expect("saved");
        let value: Value =
            serde_json::from_str(&std::fs::read_to_string(paths.config_file()).expect("config"))
                .expect("json");
        assert_eq!(value["future_section"]["keep"], json!(true), "a newer build's keys survive");
    }

    #[test]
    fn reload_reads_the_interface_name_and_fails_on_a_mismatch() {
        let root = TempRoot::new("reload");
        let paths = AppPaths::from_root(root.path());
        let core = MockCore::start(live_state());
        core.write_record(root.path());

        let error = reload_rendered(&paths, &[]).expect_err("no rendered config yet");
        assert!(error.contains("could not read the rendered config"), "{error}");

        let bin = root.path().join("bin").join("mihomo");
        std::fs::create_dir_all(&bin).expect("bin dir");
        std::fs::write(bin.join("config.generated.yaml"), rendered_yaml(&pinned_adapter()))
            .expect("yaml");
        let report = reload_rendered(&paths, &[]).expect("reload verified");
        let expected = format!("interface-name={}", pinned_adapter());
        // The report also names the rules it read back; the mock answers without a `rules` array, which is
        // reported as such rather than quietly passing as "0 rules".
        assert_eq!(report.verified, vec![expected.clone(), "rules: absent from GET /configs".to_string()]);
        assert!(report.summary.contains(&expected), "{}", report.summary);

        std::fs::write(bin.join("config.generated.yaml"), rendered_yaml("Other Adapter"))
            .expect("yaml");
        let error = reload_rendered(&paths, &[]).expect_err("read-back disagrees");
        assert!(error.contains("interface-name"), "{error}");
        assert!(error.contains("service was not restarted"), "{error}");
    }

    #[test]
    fn every_report_and_file_carries_no_controller_secret() {
        let root = TempRoot::with_config("redaction", r#"{"version":1,"ip":{"ipv6":false}}"#);
        let core = MockCore::start(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());

        let mut rendered = Vec::new();
        rendered.push(serde_json::to_string(&save_settings(&paths, &settings(true)).expect("settings")).expect("json"));
        rendered.push(serde_json::to_string(&set_preset(&paths, "global").expect("preset")).expect("json"));
        rendered.push(serde_json::to_string(&set_paused(&paths, true).expect("pause")).expect("json"));
        let config = std::fs::read_to_string(paths.config_file()).expect("config");
        rendered.push(config);

        for text in rendered {
            assert!(!text.contains(MOCK_LAB_SECRET), "a secret leaked: {text}");
            assert!(!text.contains("Bearer"), "no bearer header may appear: {text}");
        }
    }

    #[test]
    fn a_write_never_leaves_the_root() {
        let root = TempRoot::with_config("inside", r#"{"version":1}"#);
        let core = MockCore::start(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());
        let report = save_settings(&paths, &settings(true)).expect("saved");
        assert!(
            is_inside(std::path::Path::new(&report.config_path), root.path()),
            "{}",
            report.config_path
        );
    }

    // -----------------------------------------------------------------------
    // custom rules
    // -----------------------------------------------------------------------

    fn rule(kind: &str, value: &str, action: &str) -> RuleDto {
        RuleDto {
            kind: kind.to_string(),
            value: value.to_string(),
            action: action.to_string(),
            note: String::new(),
            supported: true,
            yaml: String::new(),
        }
    }

    #[test]
    fn save_rules_writes_the_list_and_stays_pending() {
        let root = TempRoot::with_config(
            "save-rules",
            r#"{"version":1,"rules":{"preset":"cn-direct","custom":[]}}"#,
        );
        let core = MockCore::start(live_state());
        core.write_record(root.path());
        let paths = AppPaths::from_root(root.path());

        let rules = vec![
            rule("DomainSuffix", "example.com", "PROXY"),
            rule("ProcessName", "chrome.exe", "DIRECT"),
            rule("IPCIDR", "10.0.0.0/8", "REJECT"),
        ];
        let report = save_rules(&paths, &rules).expect("saved");

        assert_eq!(report.live_state, LIVE_PENDING, "rules render in the service");
        assert!(report.pending.iter().any(|item| item == "rules"), "{report:?}");
        assert!(
            report.pending.iter().any(|item| item == "config.generated.yaml"),
            "{report:?}"
        );
        assert!(report.live_detail.contains("3 rules"), "{}", report.live_detail);
        assert!(!report.live_detail.contains(MOCK_LAB_SECRET));

        // Types and actions were canonicalised on the way in, so the C# renderer still understands them.
        let text = std::fs::read_to_string(paths.config_file()).expect("config");
        let value: Value = serde_json::from_str(&text).expect("json");
        let stored = value["rules"]["custom"].as_array().expect("array");
        assert_eq!(stored.len(), 3);
        assert_eq!(stored[0]["type"], json!("domain-suffix"), "lower case is what the renderer compares");
        assert_eq!(stored[0]["action"], json!("PROXY"));
        assert_eq!(stored[2]["action"], json!("REJECT"));
        assert_eq!(stored[1]["value"], json!("chrome.exe"));

        // Re-reading gives the editor its own list back, with the exact lines that will be generated.
        let dto = read_rules(&paths);
        assert_eq!(dto.rules.len(), 3);
        assert!(dto.rules.iter().all(|rule| rule.supported));
        assert!(dto.preview.contains("DOMAIN-SUFFIX,example.com,PROXY"), "{}", dto.preview);
        assert!(dto.preview.contains("PROCESS-NAME,chrome.exe,DIRECT"), "{}", dto.preview);
        assert!(dto.preview.contains("IP-CIDR,10.0.0.0/8,REJECT"), "{}", dto.preview);
        assert!(dto.preview.contains("MATCH,PROXY"), "cn-direct ends with MATCH,PROXY");
    }

    #[test]
    fn save_rules_refuses_the_whole_batch_on_one_bad_row_and_writes_nothing() {
        let root = TempRoot::with_config(
            "bad-rules",
            r#"{"version":1,"rules":{"custom":[{"type":"DomainSuffix","value":"keep.me","action":"PROXY"}]}}"#,
        );
        let paths = AppPaths::from_root(root.path());
        let before = std::fs::read_to_string(paths.config_file()).expect("config");

        let rules = vec![
            rule("DomainSuffix", "fine.example", "PROXY"),
            // A type the shipped renderer would silently drop: refused, with the row number.
            rule("DomainKeyword", "ads", "REJECT"),
        ];
        let error = save_rules(&paths, &rules).expect_err("unsupported type is refused");
        assert!(error.contains("rule 2"), "{error}");
        assert!(error.contains("1.1.7"), "{error}");

        // A value that fails validation is refused too, and the file is byte-identical.
        let error = save_rules(&paths, &[rule("IPCIDR", "10.0.0.0", "PROXY")])
            .expect_err("a bare IP is not a CIDR");
        assert!(error.contains("rule 1"), "{error}");
        assert_eq!(std::fs::read_to_string(paths.config_file()).expect("config"), before);
    }

    #[test]
    fn a_stored_rule_the_renderer_cannot_emit_is_kept_and_flagged() {
        let root = TempRoot::with_config(
            "stored-keyword",
            r#"{"version":1,"rules":{"custom":[
                {"type":"DomainKeyword","value":"ads","action":"Block","note":"handwritten"},
                {"type":"DOMAIN-SUFFIX","value":"ok.example","action":"Proxy"}
            ]}}"#,
        );
        let paths = AppPaths::from_root(root.path());

        let dto = read_rules(&paths);
        assert_eq!(dto.rules.len(), 2, "nothing is dropped on read");
        assert!(!dto.rules[0].supported, "the unsupported rule says so");
        assert_eq!(dto.rules[0].note, "handwritten", "the note survives");
        assert!(dto.rules[0].yaml.is_empty(), "and it has no line");
        assert!(dto.rules[1].supported, "upper case is canonicalised, not rejected");

        // Saving the list unchanged is allowed: the user is not forced to delete their own data. The
        // only thing that changes is the policy spelling, which is normalised to what mihomo accepts.
        let report = save_rules(&paths, &dto.rules).expect("kept as is");
        assert_eq!(report.live_state, LIVE_PENDING);
        let text = std::fs::read_to_string(paths.config_file()).expect("config");
        assert!(text.contains("\"DomainKeyword\""), "the unsupported rule is still on disk: {text}");
        assert!(text.contains("\"handwritten\""), "and its note: {text}");
        assert!(text.contains("\"REJECT\""), "policy normalised to what mihomo accepts: {text}");
        assert!(!text.contains("\"Block\""), "BLOCK is never written back: {text}");
        // The preview admits it will be skipped instead of pretending it is active.
        assert!(dto.preview.contains("is not rendered"), "{}", dto.preview);
    }

    #[test]
    fn preview_never_touches_the_file() {
        let root = TempRoot::with_config("preview-only", r#"{"version":1,"rules":{"custom":[]}}"#);
        let paths = AppPaths::from_root(root.path());
        let before = std::fs::read_to_string(paths.config_file()).expect("config");

        let preview = preview_rules(&[rule("DomainSuffix", "cdn.example", "DIRECT")], "direct");
        assert!(preview.contains("DOMAIN-SUFFIX,cdn.example,DIRECT"), "{preview}");
        assert_eq!(std::fs::read_to_string(paths.config_file()).expect("config"), before);
    }
}

