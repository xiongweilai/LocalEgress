//! `reload`: hand the rendered config to the core and prove it took effect.
//!
//! Contract: `docs\contract-spec.md` §4. Two rules from there drive this module:
//!
//! 1. The `204` from `PUT /configs?force=true` means "accepted", never "applied". Success is only ever
//!    decided by the `GET /configs` read-back that `ControllerClient::reload_configs` performs.
//! 2. A failed reload is reported and the process exits non-zero. It never falls back to stopping and
//!    starting the service: that would turn a visible failure into an invisible restart.

use std::path::PathBuf;

use le_core::{AppPaths, ControllerClient, ControllerError, Expectation};
use serde_json::Value;

/// What `reload` would do, fully resolved before anything is sent.
pub struct ReloadPlan {
    pub controller_record: PathBuf,
    pub controller_url: String,
    pub config: PathBuf,
    pub expectations: Vec<Expectation>,
    /// Human-readable notes about how the expectations were derived.
    pub notes: Vec<String>,
}

impl ReloadPlan {
    /// The fields worth printing after a successful read-back.
    pub fn summary(snapshot: &Value) -> String {
        let field = |name: &str| match snapshot.get(name) {
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
            None => "-".to_string(),
        };
        let tun = match snapshot.pointer("/tun/enable") {
            Some(Value::Bool(flag)) => flag.to_string(),
            Some(other) => other.to_string(),
            None => "-".to_string(),
        };
        format!(
            "interface-name={} tun.enable={} mixed-port={} allow-lan={} bind-address={}",
            field("interface-name"),
            tun,
            field("mixed-port"),
            field("allow-lan"),
            field("bind-address")
        )
    }
}

/// Resolve the controller record and the rendered config, and derive the expectations.
pub fn plan(paths: &AppPaths, extra: &[Expectation]) -> Result<ReloadPlan, String> {
    let controller_record = paths.controller_file();
    if !controller_record.exists() {
        return Err(format!(
            "no controller record at {}; nothing was sent",
            controller_record.display()
        ));
    }
    let client = ControllerClient::load(&controller_record)
        .map_err(|err| format!("controller record rejected: {err}"))?;

    let config = paths.generated_config();
    let yaml = std::fs::read_to_string(&config)
        .map_err(|err| format!("cannot read {}: {err}", config.display()))?;

    let mut expectations = Vec::new();
    let mut notes = Vec::new();
    match interface_name(&yaml) {
        Some(name) => {
            notes.push(format!(
                "expect interface-name={name}, taken from the rendered config"
            ));
            expectations.push(Expectation::new("interface-name", Value::String(name)));
        }
        None => notes.push(
            "the rendered config carries no interface-name, so the read-back is not checked against one; pass --expect to add a check"
                .to_string(),
        ),
    }
    for item in extra {
        notes.push(format!(
            "expect {}={} (from --expect)",
            item.pointer(),
            item.expected()
        ));
    }
    expectations.extend(extra.iter().cloned());

    Ok(ReloadPlan {
        controller_record,
        controller_url: client.config().url.clone(),
        config,
        expectations,
        notes,
    })
}

/// Send the reload and return the verified snapshot.
pub fn apply(plan: &ReloadPlan) -> Result<Value, ControllerError> {
    let client = ControllerClient::load(&plan.controller_record)?;
    client.reload_configs(&plan.config, &plan.expectations)
}

/// `--expect tun.enable=true` / `--expect interface-name=Ethernet`.
///
/// The value is parsed as JSON when it can be, and kept as a string otherwise, so a bare interface name
/// works without quoting on the command line.
pub fn parse_expectation(raw: &str) -> Result<Expectation, String> {
    let Some((pointer, value)) = raw.split_once('=') else {
        return Err(format!("--expect needs <field>=<json>, got {raw:?}"));
    };
    let pointer = pointer.trim();
    if pointer.is_empty() {
        return Err(format!("--expect needs a field name before '=', got {raw:?}"));
    }
    let value = value.trim();
    if value.is_empty() {
        return Err(format!("--expect needs a value after '=', got {raw:?}"));
    }
    let parsed = serde_json::from_str::<Value>(value)
        .unwrap_or_else(|_| Value::String(value.to_string()));
    Ok(Expectation::new(pointer, parsed))
}

/// `interface-name: Ethernet` at the top level of the rendered YAML.
///
/// A single scalar is all `reload` needs to verify, so this stays a line scan instead of pulling in a
/// YAML parser. The scan itself lives in `le_core::rendered` so the window verifies the same field the
/// same way, and a fix to one is a fix to both.
pub fn interface_name(yaml: &str) -> Option<String> {
    le_core::rendered::interface_name(yaml)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interface_name_reads_a_top_level_scalar() {
        let yaml = "mixed-port: 7890\ninterface-name: Ethernet\n";
        assert_eq!(interface_name(yaml).as_deref(), Some("Ethernet"));
        let yaml = "interface-name: \"Ethernet 2\" # the adapter in use\n";
        assert_eq!(interface_name(yaml).as_deref(), Some("Ethernet 2"));
    }

    #[test]
    fn interface_name_ignores_comments_nesting_and_empties() {
        assert_eq!(interface_name("# interface-name: nope\nmixed-port: 1\n"), None);
        assert_eq!(interface_name("tun:\n  interface-name: nope\n"), None);
        assert_eq!(interface_name("interface-name:\n"), None);
        assert_eq!(interface_name("interface-name: null\n"), None);
        assert_eq!(interface_name("interface-name: ~\n"), None);
    }

    #[test]
    fn expectations_parse_json_and_fall_back_to_strings() {
        let item = parse_expectation("tun.enable=false").expect("bool");
        assert_eq!(item.pointer(), "/tun/enable");
        assert_eq!(item.expected(), &Value::Bool(false));

        let item = parse_expectation("interface-name=Ethernet").expect("string");
        assert_eq!(item.pointer(), "/interface-name");
        assert_eq!(item.expected(), &Value::String("Ethernet".to_string()));

        let item = parse_expectation("/mixed-port=0").expect("number");
        assert_eq!(item.pointer(), "/mixed-port");
        assert_eq!(item.expected(), &Value::from(0));
    }

    #[test]
    fn malformed_expectations_are_rejected() {
        assert!(parse_expectation("tun.enable").is_err());
        assert!(parse_expectation("=true").is_err());
        assert!(parse_expectation("tun.enable=").is_err());
    }

    #[test]
    fn summary_prints_the_fields_the_contract_cares_about() {
        let snapshot = serde_json::json!({
            "interface-name": "Ethernet",
            "tun": {"enable": true},
            "mixed-port": 0,
            "allow-lan": false,
            "bind-address": "127.0.0.1"
        });
        let line = ReloadPlan::summary(&snapshot);
        assert!(line.contains("interface-name=Ethernet"), "{line}");
        assert!(line.contains("tun.enable=true"), "{line}");
        assert!(line.contains("mixed-port=0"), "{line}");
        assert!(line.contains("bind-address=127.0.0.1"), "{line}");
    }
}
