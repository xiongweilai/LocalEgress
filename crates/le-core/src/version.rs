//! `VERSION` — the version of record (`docs\contract-spec.md` §1).
//!
//! The file is text, CRLF, UTF-8 without BOM, e.g. `1.1.7\r\n`. Readers trim both the CR and the LF.

use std::path::Path;

/// Read `<root>\VERSION`, trimmed. `None` when the file is missing, unreadable or empty.
pub fn read(root: &Path) -> Option<String> {
    let path = root.join("VERSION");
    let text = std::fs::read_to_string(path).ok()?;
    parse(&text)
}

/// Parse a `VERSION` body. Accepts `1.1.7`, `1.1.7\r\n` and surrounding whitespace.
pub fn parse(text: &str) -> Option<String> {
    let trimmed = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// The version as a `(major, minor, patch)` triple, when it has that shape.
pub fn as_tuple(version: &str) -> Option<(u32, u32, u32)> {
    let mut parts = version.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_crlf_and_plain_bodies() {
        assert_eq!(parse("1.1.7\r\n").as_deref(), Some("1.1.7"));
        assert_eq!(parse("1.1.7\n").as_deref(), Some("1.1.7"));
        assert_eq!(parse("  1.1.7  ").as_deref(), Some("1.1.7"));
        assert_eq!(parse("\u{feff}1.1.7").as_deref(), Some("1.1.7"));
        assert_eq!(parse(""), None);
        assert_eq!(parse(" \r\n"), None);
    }

    #[test]
    fn reads_from_a_root_directory() {
        let dir = std::env::temp_dir().join("le-core-version-test");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("VERSION"), b"1.1.7\r\n").expect("write");
        assert_eq!(read(&dir).as_deref(), Some("1.1.7"));
        assert_eq!(read(&dir.join("missing")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tuples() {
        assert_eq!(as_tuple("1.1.7"), Some((1, 1, 7)));
        assert_eq!(as_tuple("1.1"), None);
        assert_eq!(as_tuple("1.1.7.1"), None);
        assert_eq!(as_tuple("x.y.z"), None);
    }
}
