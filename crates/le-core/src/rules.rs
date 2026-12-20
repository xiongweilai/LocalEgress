//! `rules.custom` — the user's own rules, and the YAML they render to.
//!
//! Contract: `docs\contract-spec.md` §2 (`rules.custom`, "validated by the same rules as the CLI").
//! The shipped 1.1.7 renderer (`Core.cs`, `Render`) walks `cfg.rules.custom` and emits exactly four
//! types — `DOMAIN`, `DOMAIN-SUFFIX`, `PROCESS-NAME`, `IP-CIDR` — with the actions
//! `PROXY` / `DIRECT` / `REJECT`. A rule of any other type is *silently skipped* by that renderer, so
//! this module refuses to create one: a rule that saves but never takes effect is worse than no rule.
//!
//! Values already present in a hand-edited file are a different matter. They are kept verbatim and
//! flagged `supported = false`, so the editor can show "the renderer will not emit this" instead of
//! quietly deleting someone's work.

use serde_json::{Map, Value};

/// Types the shipped renderer emits, in the contract's spelling.
pub const RULE_TYPES: [&str; 4] = ["domain", "domain-suffix", "process", "ip-cidr"];
/// Actions the contract understands. `block` renders as `REJECT`.
/// The only policies mihomo understands. Stored exactly like this: the shipped renderer only
/// upper-cases whatever is stored (`Core.cs`, `r.action.ToUpperInvariant()`), so a stored `block`
/// would be written out as `BLOCK` and the core would refuse the whole config.
pub const RULE_ACTIONS: [&str; 3] = ["PROXY", "DIRECT", "REJECT"];
/// A screenful more than anyone reads; the limit keeps a pasted file from becoming the config.
pub const MAX_RULES: usize = 200;
pub const MAX_VALUE: usize = 128;
pub const MAX_NOTE: usize = 80;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CustomRule {
    /// Raw type as stored. Canonical for rules this build creates; untouched for legacy ones.
    pub kind: String,
    pub value: String,
    pub action: String,
    pub note: String,
}

impl CustomRule {
    /// Read one stored rule. Absent optional fields fall back to the contract's defaults, so a hand
    /// written `{"type":"domain","value":"x.y","action":"direct"}` is complete.
    pub fn from_json(raw: &Value) -> Self {
        let kind = text(raw.get("type"));
        let action = {
            let stored = text(raw.get("action"));
            canonical_action(&stored)
        };
        Self {
            kind,
            value: text(raw.get("value")),
            action,
            note: text(raw.get("note")),
        }
    }

    /// The object written back into `rules.custom`. `note` is only written when it carries something:
    /// the shipped C# model has no such field, so an empty key would be noise in a shared config.
    pub fn to_json(&self) -> Value {
        let mut map = Map::new();
        map.insert("type".to_string(), Value::String(self.kind.clone()));
        map.insert("value".to_string(), Value::String(self.value.clone()));
        map.insert("action".to_string(), Value::String(self.action.clone()));
        if !self.note.is_empty() {
            map.insert("note".to_string(), Value::String(self.note.clone()));
        }
        Value::Object(map)
    }

    /// True when the shipped renderer knows this type.
    pub fn supported(&self) -> bool {
        RULE_TYPES.contains(&self.kind.as_str())
    }

    /// Strict validation for a rule the editor created or changed.
    pub fn validate(&self) -> Result<(), String> {
        if self.kind.trim().is_empty() {
            return Err("rule type must not be empty".to_string());
        }
        if !self.supported() {
            return Err(format!(
                "rule type {} is not supported by the 1.1.7 renderer (only {})",
                self.kind,
                RULE_TYPES.join(" / ")
            ));
        }
        if !RULE_ACTIONS.contains(&self.action.as_str()) {
            return Err(format!(
                "rule policy {} is not valid (must be one of {})",
                self.action,
                RULE_ACTIONS.join(" / ")
            ));
        }
        let value = self.value.trim();
        if value.is_empty() {
            return Err("rule value must not be empty".to_string());
        }
        if value.len() > MAX_VALUE {
            return Err(format!("rule value exceeds {MAX_VALUE} characters"));
        }
        if self.note.len() > MAX_NOTE {
            return Err(format!("note exceeds {MAX_NOTE} characters"));
        }
        match self.kind.as_str() {
            "domain" | "domain-suffix" => validate_domain(value),
            "process" => validate_process(value),
            "ip-cidr" => validate_cidr(value),
            other => Err(format!("rule type {other} is not valid")),
        }
    }

    /// The YAML line the service renders for this rule, or `None` when the renderer skips it.
    pub fn yaml_line(&self) -> Option<String> {
        if !self.supported() {
            return None;
        }
        let action = match self.action.as_str() {
            "DIRECT" => "DIRECT",
            "REJECT" => "REJECT",
            _ => "PROXY",
        };
        match self.kind.as_str() {
            "domain" => Some(format!("  - DOMAIN,{},{}", self.value, action)),
            "domain-suffix" => Some(format!("  - DOMAIN-SUFFIX,{},{}", self.value, action)),
            "process" => Some(format!("  - PROCESS-NAME,{},{}", self.value, action)),
            // The shipped renderer appends `no-resolve` to CIDR rules only.
            "ip-cidr" => Some(format!("  - IP-CIDR,{},{},no-resolve", self.value, action)),
            _ => None,
        }
    }
}

/// Canonical type spelling: `DomainSuffix`, `domain_suffix`, `DOMAIN-SUFFIX` → `domain-suffix`.
pub fn canonical_kind(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().replace('_', "-").as_str() {
        "domainsuffix" | "domain-suffix" => "domain-suffix".to_string(),
        "domain" => "domain".to_string(),
        "process" | "processname" | "process-name" => "process".to_string(),
        "ipcidr" | "ip-cidr" => "ip-cidr".to_string(),
        other => other.to_string(),
    }
}

/// One policy spelling, in the form the renderer and mihomo both accept: `proxy`, `PROXY`, `direct`,
/// `block` and `reject` all collapse onto `PROXY` / `DIRECT` / `REJECT`. Anything else is left as it
/// was typed so validation can name it.
pub fn canonical_action(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "direct" => "DIRECT".to_string(),
        "block" | "reject" | "deny" => "REJECT".to_string(),
        "proxy" | "" => "PROXY".to_string(),
        other => other.to_string(),
    }
}

/// Parse a stored array into rules, canonicalising types so the editor shows one spelling.
pub fn parse_list(stored: &[Value]) -> Vec<CustomRule> {
    stored
        .iter()
        .map(|raw| {
            let mut rule = CustomRule::from_json(raw);
            rule.kind = canonical_kind(&rule.kind);
            rule
        })
        .collect()
}

/// The YAML fragment the service is about to generate for the custom block.
///
/// The preset tail (`MATCH`) is included because a rule list without its tail is a half-truth: the
/// order of the custom block relative to `MATCH,DIRECT` is what decides traffic.
pub fn render_preview(rules: &[CustomRule], preset: &str) -> String {
    let mut out = String::new();
    out.push_str("# custom rules (evaluated top to bottom, first match wins)\n");
    out.push_str("rules:\n");
    if rules.is_empty() {
        out.push_str("  # no custom rules\n");
    }
    for (index, rule) in rules.iter().enumerate() {
        match rule.yaml_line() {
            Some(line) => out.push_str(&line),
            None => out.push_str(&format!(
                "  # #{} {} {} is not rendered (the 1.1.7 renderer does not support this type)",
                index + 1,
                rule.kind,
                rule.value
            )),
        }
        if !rule.note.is_empty() {
            out.push_str(&format!("   # {}", rule.note));
        }
        out.push('\n');
    }
    let tail = if preset == "direct" || preset == "browser-only" { "DIRECT" } else { "PROXY" };
    out.push_str(&format!("  - MATCH,{tail}\n"));
    out
}

/// Move one rule to a new index, keeping the rest in order. Returns true when something moved.
pub fn move_rule(rules: &mut [CustomRule], from: usize, to: usize) -> bool {
    if from >= rules.len() || to >= rules.len() || from == to {
        return false;
    }
    let rule = rules[from].clone();
    if from < to {
        for index in from..to {
            rules[index] = rules[index + 1].clone();
        }
    } else {
        for index in (to + 1..=from).rev() {
            rules[index] = rules[index - 1].clone();
        }
    }
    rules[to] = rule;
    true
}

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

/// A domain or suffix: a name, not a URL — no scheme, port, path, wildcard or whitespace.
fn validate_domain(value: &str) -> Result<(), String> {
    if let Some(bad) = value.chars().find(|c| c.is_whitespace() || ",/\\*?\"'()<>|:".contains(*c)) {
        return Err(format!("domain must not contain `{bad}`"));
    }
    if value.starts_with('.') || value.ends_with('.') {
        return Err("domain must not start or end with a dot".to_string());
    }
    if !value.contains('.') {
        return Err("domain needs at least one dot".to_string());
    }
    Ok(())
}

/// A process name, held to the same character set the shipped GUI enforces.
fn validate_process(value: &str) -> Result<(), String> {
    if let Some(bad) = value.chars().find(|c| c.is_whitespace() || ",/\\\"'()\t".contains(*c)) {
        return Err(format!("process name must not contain `{bad}` (image name only, no path)"));
    }
    Ok(())
}

/// `addr/bits`, mirroring `Core.ValidCidr`: the prefix must be numeric and inside the family's width.
fn validate_cidr(value: &str) -> Result<(), String> {
    let mut parts = value.split('/');
    let (Some(address), Some(bits), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err("CIDR must be written as 10.0.0.0/8".to_string());
    };
    let parsed: std::net::IpAddr = address
        .parse()
        .map_err(|_| format!("{address} is not a valid IP address"))?;
    let width = if parsed.is_ipv4() { 32 } else { 128 };
    let bits: u32 = bits.parse().map_err(|_| format!("/{bits} is not a number"))?;
    if bits > width {
        return Err(format!("/{bits} exceeds the maximum prefix {width} for this address family"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rule(kind: &str, value: &str, action: &str) -> CustomRule {
        CustomRule {
            kind: kind.to_string(),
            value: value.to_string(),
            action: action.to_string(),
            note: String::new(),
        }
    }

    #[test]
    fn the_four_renderable_types_pass_and_a_keyword_rule_does_not() {
        assert!(rule("domain-suffix", "github.com", "PROXY").validate().is_ok());
        assert!(rule("domain", "api.example.com", "DIRECT").validate().is_ok());
        assert!(rule("process", "chrome.exe", "DIRECT").validate().is_ok());
        assert!(rule("ip-cidr", "10.20.30.0/24", "DIRECT").validate().is_ok());

        let keyword = rule("domain-keyword", "github", "PROXY");
        let error = keyword.validate().expect_err("a keyword rule cannot be rendered");
        assert!(error.contains("is not supported by the 1.1.7 renderer"), "{error}");
        assert!(!keyword.supported());
    }

    #[test]
    fn types_and_actions_from_other_spellings_are_canonicalised() {
        assert_eq!(canonical_kind("DomainSuffix"), "domain-suffix");
        assert_eq!(canonical_kind("DOMAIN-SUFFIX"), "domain-suffix");
        assert_eq!(canonical_kind("ProcessName"), "process");
        assert_eq!(canonical_kind("IPCIDR"), "ip-cidr");
        assert_eq!(canonical_action("block"), "REJECT");
        assert_eq!(canonical_action("Proxy"), "PROXY");
        assert_eq!(canonical_action("direct"), "DIRECT");
    }

    #[test]
    fn a_domain_value_rejects_scheme_port_path_and_wildcard() {
        for bad in ["http://a.com", "a.com:443", "a.com/x", "*.a.com", "a b.com", ".a.com", "localhost"] {
            assert!(
                rule("domain", bad, "PROXY").validate().is_err(),
                "{bad} should be refused"
            );
        }
    }

    #[test]
    fn a_process_value_rejects_a_path() {
        let error = rule("process", r"C:\lab\chrome.exe", "PROXY")
            .validate()
            .expect_err("a path is not an image name");
        assert!(error.contains("process name"), "{error}");
    }

    #[test]
    fn a_cidr_value_is_checked_against_its_own_family_width() {
        assert!(rule("ip-cidr", "192.168.0.0/16", "DIRECT").validate().is_ok());
        assert!(rule("ip-cidr", "fd00::/8", "DIRECT").validate().is_ok());
        assert!(rule("ip-cidr", "10.0.0.0/33", "DIRECT").validate().is_err());
        assert!(rule("ip-cidr", "10.0.0.0", "DIRECT").validate().is_err());
        assert!(rule("ip-cidr", "10.0.0.0/8/8", "DIRECT").validate().is_err());
        assert!(rule("ip-cidr", "10.0.0.999/8", "DIRECT").validate().is_err());
    }

    #[test]
    fn the_rendered_line_matches_the_shipped_renderer() {
        assert_eq!(
            rule("domain-suffix", "github.com", "PROXY").yaml_line().as_deref(),
            Some("  - DOMAIN-SUFFIX,github.com,PROXY")
        );
        assert_eq!(
            rule("ip-cidr", "10.20.30.0/24", "REJECT").yaml_line().as_deref(),
            Some("  - IP-CIDR,10.20.30.0/24,REJECT,no-resolve")
        );
        assert_eq!(
            rule("process", "chrome.exe", "DIRECT").yaml_line().as_deref(),
            Some("  - PROCESS-NAME,chrome.exe,DIRECT")
        );
        assert!(rule("domain-keyword", "github", "PROXY").yaml_line().is_none());
    }

    #[test]
    fn the_preview_ends_with_the_preset_tail_and_names_unrendered_rules() {
        let rules = vec![
            rule("domain-suffix", "github.com", "PROXY"),
            rule("domain-keyword", "cdn", "PROXY"),
        ];
        let proxy = render_preview(&rules, "cn-direct");
        assert!(proxy.contains("  - DOMAIN-SUFFIX,github.com,PROXY"));
        assert!(proxy.contains("is not rendered"));
        assert!(proxy.trim_end().ends_with("  - MATCH,PROXY"));

        let direct = render_preview(&[], "direct");
        assert!(direct.contains("no custom rules"));
        assert!(direct.trim_end().ends_with("  - MATCH,DIRECT"));
    }

    #[test]
    fn a_note_is_written_back_only_when_it_says_something() {
        let mut with_note = rule("domain", "a.example.com", "DIRECT");
        with_note.note = "work account".to_string();
        let json = with_note.to_json();
        assert_eq!(json.get("note").and_then(Value::as_str), Some("work account"));
        assert_eq!(json.get("type").and_then(Value::as_str), Some("domain"));

        let bare = rule("domain", "a.example.com", "DIRECT").to_json();
        assert!(bare.get("note").is_none());
    }

    #[test]
    fn moving_a_rule_keeps_every_other_rule_in_order() {
        let mut rules = vec![
            rule("domain", "a.example.com", "PROXY"),
            rule("domain", "b.example.com", "PROXY"),
            rule("domain", "c.example.com", "PROXY"),
        ];
        assert!(move_rule(&mut rules, 0, 2));
        let order: Vec<&str> = rules.iter().map(|rule| rule.value.as_str()).collect();
        assert_eq!(order, vec!["b.example.com", "c.example.com", "a.example.com"]);

        assert!(move_rule(&mut rules, 2, 0));
        let order: Vec<&str> = rules.iter().map(|rule| rule.value.as_str()).collect();
        assert_eq!(order, vec!["a.example.com", "b.example.com", "c.example.com"]);

        assert!(!move_rule(&mut rules, 2, 2));
        assert!(!move_rule(&mut rules, 9, 0));
    }

    #[test]
    fn a_stored_rule_without_a_note_or_action_still_reads() {
        let stored = json!({"type": "DomainSuffix", "value": "github.com"});
        let parsed = parse_list(&[stored]);
        assert_eq!(parsed[0].kind, "domain-suffix");
        assert_eq!(parsed[0].action, "PROXY");
        assert_eq!(parsed[0].note, "");
        assert!(parsed[0].validate().is_ok());
    }
}
