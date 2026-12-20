//! Reading the rendered `bin\mihomo\config.generated.yaml` — the file the core is actually given.
//!
//! The window and `le-cli reload` both need exactly one fact from it: the `interface-name` the core is
//! supposed to pin, so the `GET /configs` read-back has something to prove. A full YAML parser would be
//! a dependency for one scalar, so this is a deliberate line scan: top-level keys only, comments and
//! document markers skipped, quoted scalars unquoted.

/// `interface-name: Ethernet` at the top level. `None` when absent, empty, or nested.
pub fn interface_name(yaml: &str) -> Option<String> {
    for line in yaml.lines() {
        let line = line.trim_end();
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed == "---" || trimmed == "..." {
            continue;
        }
        // Indented lines belong to a nested block, never to the top level.
        if line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }
        let Some(rest) = line.strip_prefix("interface-name:") else {
            continue;
        };
        let value = rest.split('#').next().unwrap_or("").trim();
        let value = value.trim_matches(['"', '\'']);
        if value.is_empty() || value.eq_ignore_ascii_case("null") || value == "~" {
            return None;
        }
        return Some(value.to_string());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_top_level_scalar() {
        assert_eq!(interface_name("mixed-port: 7890\ninterface-name: Ethernet\n").as_deref(), Some("Ethernet"));
        assert_eq!(
            interface_name("interface-name: \"Ethernet 2\" # the adapter in use\n").as_deref(),
            Some("Ethernet 2")
        );
    }

    #[test]
    fn ignores_comments_nesting_and_empties() {
        assert_eq!(interface_name("# interface-name: nope\nmixed-port: 1\n"), None);
        assert_eq!(interface_name("tun:\n  interface-name: nope\n"), None);
        assert_eq!(interface_name("interface-name:\n"), None);
        assert_eq!(interface_name("interface-name: null\n"), None);
        assert_eq!(interface_name("interface-name: ~\n"), None);
        assert_eq!(interface_name(""), None);
    }
}
