//! Diagnostic bundle contract: the masking pass and the file manifest.
//!
//! Contract: `docs\contract-spec.md` §8. The masking rules are ported one-for-one from the shipped C#
//! implementation so a bundle produced by either side reads the same:
//!
//! - `secret` values (JSON and YAML) and `Authorization: Bearer …` → `<secret>` / `<token>`
//! - public IPv4 → `<public-ip>`, private IPv4 → `<lan-ip>`
//! - loopback, `0.0.0.0`, `255.255.255.255` and the documented `192.168.137.x` hotspot prefix stay readable
//! - `<drive>:\Users\<name>` → `%USERPROFILE%`

use std::sync::OnceLock;

use regex::{Captures, Regex};

pub const MASK_SECRET: &str = "<secret>";
pub const MASK_TOKEN: &str = "<token>";
pub const MASK_PUBLIC_IP: &str = "<public-ip>";
pub const MASK_LAN_IP: &str = "<lan-ip>";
pub const MASK_USER_PATH: &str = "%USERPROFILE%";

/// Prefix of the hotspot subnet the contract keeps verbatim, so port and bind lines stay readable.
pub const HOTSPOT_PREFIX: &str = "192.168.137.";

/// The shipped bundle's file list (name, description), in manifest order.
pub const MANIFEST: &[(&str, &str)] = &[
    ("VERSION.txt", "product version"),
    ("status.redacted.json", "service status (lease id / phase / recovery state)"),
    ("state.redacted.json", "system takeover journal"),
    ("state.last.redacted.json", "last completed journal"),
    ("localegress.redacted.json", "user config"),
    ("controller.redacted.json", "loopback controller endpoint (secret masked)"),
    ("generated.redacted.yaml", "rendered mihomo config"),
    ("listeners.txt", "local TCP listeners, read-only"),
    ("routes.txt", "IPv4 route table"),
    ("service.txt", "service state"),
    ("proxy.txt", "WinHTTP proxy (HKCU is per user, not included)"),
    ("guard.redacted.json", "user-session proxy guard lease (this account only)"),
    ("logs\\watcher.log", "tail of the service log"),
    ("logs\\guard.log", "tail of the proxy guard log"),
    ("logs\\upstream-switch.log", "tail of the upstream switch log"),
    ("manifest.txt", "this list, with sizes"),
    ("README.txt", "what was masked and how"),
];

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Redaction {
    pub text: String,
    pub secrets: usize,
    pub ips: usize,
    pub paths: usize,
}

/// How an IPv4 address is treated by the bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ipv4Class {
    /// Printed as-is: `127.0.0.0/8`, `0.0.0.0`, `255.255.255.255`, `192.168.137.0/24`.
    Kept,
    /// Replaced with `<lan-ip>`.
    Private,
    /// Replaced with `<public-ip>`.
    Public,
}

/// Classify a dotted quad. Anything that is not four octets is `Public` (conservative, same as C#).
pub fn classify_ipv4(ip: &str) -> Ipv4Class {
    let parts: Vec<&str> = ip.split('.').collect();
    if parts.len() != 4 || parts.iter().any(|p| p.is_empty() || p.len() > 3) {
        return Ipv4Class::Public;
    }
    let mut octets = [0u16; 4];
    for (i, part) in parts.iter().enumerate() {
        match part.parse::<u16>() {
            Ok(v) if v <= 255 => octets[i] = v,
            _ => return Ipv4Class::Public,
        }
    }
    let (a, b) = (octets[0], octets[1]);
    if a == 127 || ip == "0.0.0.0" || ip == "255.255.255.255" || ip.starts_with(HOTSPOT_PREFIX) {
        return Ipv4Class::Kept;
    }
    let private = a == 10
        || (a == 192 && b == 168)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 169 && b == 254)
        || (a == 100 && (64..=127).contains(&b));
    if private {
        Ipv4Class::Private
    } else {
        Ipv4Class::Public
    }
}

fn re_json_secret() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?i)("secret"\s*:\s*")[^"]*(")"#).expect("json secret regex"))
}

fn re_yaml_secret() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r#"(?im)^(\s*secret\s*:\s*)(".*?"|[^\s#]+)"#).expect("yaml secret regex"))
}

fn re_bearer() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(authorization\s*:\s*bearer\s+)[A-Za-z0-9\-._=]+").expect("bearer regex")
    })
}

fn re_user_path() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // The separators are `\\+` because a path inside a JSON string arrives escaped (`C:\\Users\\name`),
    // and that is exactly the shape `status.json` holds. Forward slashes are accepted for completeness.
    RE.get_or_init(|| {
        Regex::new(r#"(?i)[A-Z]:(?:\\+|/+)Users(?:\\+|/+)[^\\/\s"']+"#).expect("user path regex")
    })
}

fn re_ipv4() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b(?:\d{1,3}\.){3}\d{1,3}\b").expect("ipv4 regex"))
}

/// Run the single masking pass the contract requires. Counters say how many replacements happened.
pub fn redact(input: &str) -> Redaction {
    if input.is_empty() {
        return Redaction::default();
    }

    let mut secrets = 0usize;
    let mut paths = 0usize;
    let mut ips = 0usize;

    let text = re_json_secret()
        .replace_all(input, |caps: &Captures<'_>| {
            secrets += 1;
            format!("{}{MASK_SECRET}{}", &caps[1], &caps[2])
        })
        .into_owned();

    let text = re_yaml_secret()
        .replace_all(&text, |caps: &Captures<'_>| {
            secrets += 1;
            format!("{}{MASK_SECRET}", &caps[1])
        })
        .into_owned();

    let text = re_bearer()
        .replace_all(&text, |caps: &Captures<'_>| {
            secrets += 1;
            format!("{}{MASK_TOKEN}", &caps[1])
        })
        .into_owned();

    let text = re_user_path()
        .replace_all(&text, |_: &Captures<'_>| {
            paths += 1;
            MASK_USER_PATH.to_string()
        })
        .into_owned();

    let text = re_ipv4()
        .replace_all(&text, |caps: &Captures<'_>| {
            let ip = &caps[0];
            match classify_ipv4(ip) {
                Ipv4Class::Kept => ip.to_string(),
                Ipv4Class::Private => {
                    ips += 1;
                    MASK_LAN_IP.to_string()
                }
                Ipv4Class::Public => {
                    ips += 1;
                    MASK_PUBLIC_IP.to_string()
                }
            }
        })
        .into_owned();

    Redaction { text, secrets, ips, paths }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_secret_is_masked_and_counted() {
        let r = redact(r#"{"url":"http://127.0.0.1:9090","secret":"deadbeefcafe","port":9090}"#);
        assert!(!r.text.contains("deadbeefcafe"), "{}", r.text);
        assert_eq!(r.secrets, 1);
        assert!(r.text.contains(&format!("\"secret\":\"{MASK_SECRET}\"")), "{}", r.text);
        assert!(r.text.contains("http://127.0.0.1:9090"), "the url stays readable");
    }

    #[test]
    fn yaml_secret_bearer_and_user_path() {
        let r = redact("secret: abc123\n  authorization: Bearer abc.def-ghi\npath=C:\\Users\\alice\\AppData");
        assert_eq!(r.secrets, 2, "{}", r.text);
        assert_eq!(r.paths, 1, "{}", r.text);
        assert!(!r.text.contains("abc123"));
        assert!(!r.text.contains("abc.def-ghi"));
        assert!(!r.text.contains("alice"));
        assert!(r.text.contains("%USERPROFILE%"), "{}", r.text);
    }

    #[test]
    fn user_paths_are_masked_even_inside_escaped_json_strings() {
        let r = redact(r#"{"lastError":"reading C:\\Users\\alice\\AppData\\Local\\LocalEgress failed"}"#);
        assert_eq!(r.paths, 1, "{}", r.text);
        assert!(!r.text.contains("alice"), "{}", r.text);
        assert!(r.text.contains("%USERPROFILE%"), "{}", r.text);
    }

    #[test]
    fn addresses_are_classified_like_the_shipped_build() {
        assert_eq!(classify_ipv4("127.0.0.1"), Ipv4Class::Kept);
        assert_eq!(classify_ipv4("127.9.9.9"), Ipv4Class::Kept);
        assert_eq!(classify_ipv4("0.0.0.0"), Ipv4Class::Kept);
        assert_eq!(classify_ipv4("255.255.255.255"), Ipv4Class::Kept);
        assert_eq!(classify_ipv4("192.168.137.1"), Ipv4Class::Kept);
        assert_eq!(classify_ipv4("10.20.30.50"), Ipv4Class::Private);
        assert_eq!(classify_ipv4("10.1.2.3"), Ipv4Class::Private);
        assert_eq!(classify_ipv4("172.16.5.5"), Ipv4Class::Private);
        assert_eq!(classify_ipv4("172.32.5.5"), Ipv4Class::Public);
        assert_eq!(classify_ipv4("100.64.0.9"), Ipv4Class::Private);
        assert_eq!(classify_ipv4("169.254.1.1"), Ipv4Class::Private);
        assert_eq!(classify_ipv4("203.0.113.10"), Ipv4Class::Public);
        assert_eq!(classify_ipv4("1.2.3"), Ipv4Class::Public);
        assert_eq!(classify_ipv4("999.1.1.1"), Ipv4Class::Public);
    }

    #[test]
    fn redaction_masks_private_and_public_but_keeps_the_documented_ones() {
        let r = redact("listen 127.0.0.1:9090, lan 10.20.30.50, wan 198.51.100.7, hotspot 192.168.137.1:8899, any 0.0.0.0");
        assert_eq!(r.ips, 2, "{}", r.text);
        assert!(r.text.contains("127.0.0.1:9090"));
        assert!(r.text.contains("192.168.137.1:8899"));
        assert!(r.text.contains("0.0.0.0"));
        assert!(r.text.contains(MASK_LAN_IP));
        assert!(r.text.contains(MASK_PUBLIC_IP));
        assert!(!r.text.contains("10.20.30.50"));
        assert!(!r.text.contains("198.51.100.7"));
    }

    #[test]
    fn empty_input_is_a_no_op() {
        assert_eq!(redact(""), Redaction::default());
    }

    #[test]
    fn manifest_covers_the_contract_files() {
        let names: Vec<&str> = MANIFEST.iter().map(|(n, _)| *n).collect();
        for expected in [
            "VERSION.txt",
            "status.redacted.json",
            "state.redacted.json",
            "localegress.redacted.json",
            "controller.redacted.json",
            "generated.redacted.yaml",
            "listeners.txt",
            "routes.txt",
            "service.txt",
            "proxy.txt",
            "guard.redacted.json",
            "logs\\watcher.log",
            "logs\\guard.log",
            "logs\\upstream-switch.log",
            "manifest.txt",
            "README.txt",
        ] {
            assert!(names.contains(&expected), "manifest is missing {expected}");
        }
    }
}

