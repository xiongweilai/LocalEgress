//! `data\controller.json` — the loopback REST endpoint of the mihomo core.
//!
//! Contract: `docs\contract-spec.md` §4 plus invariant 1. Two things this type exists to guarantee:
//!
//! 1. A non-loopback URL is treated as absent (`load` returns `None`) — nobody ever talks to a controller
//!    on a LAN address, and nothing ever binds one to `0.0.0.0`.
//! 2. The bearer secret never reaches a log through `Debug`/`Display`; both print `<secret>`.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::diag;

/// Placeholder used everywhere the secret would otherwise be printed.
pub const SECRET_MASK: &str = "<secret>";

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ControllerConfig {
    pub url: String,
    pub secret: String,
    pub port: u16,
}

impl ControllerConfig {
    pub fn new(url: impl Into<String>, secret: impl Into<String>, port: u16) -> Self {
        Self { url: url.into(), secret: secret.into(), port }
    }

    pub fn from_json(text: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(text)
    }

    /// Read the controller record. Returns `None` when the file is absent/unreadable, when the secret is
    /// empty, or when the URL is not loopback (contract invariant 1: treated as absent, never "fixed").
    pub fn load(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        let cfg = Self::from_json(&text).ok()?;
        if cfg.secret.is_empty() || !cfg.is_loopback() {
            return None;
        }
        Some(cfg)
    }

    /// Only a loopback host is acceptable. `127.0.0.0/8`, `[::1]` and `localhost` qualify.
    pub fn is_loopback(&self) -> bool {
        match host_of(&self.url) {
            Some(host) => is_loopback_host(&host),
            None => false,
        }
    }

    /// The record as it may appear in a diagnostic bundle or a log line.
    pub fn redacted_json(&self) -> serde_json::Value {
        serde_json::json!({
            "url": self.url,
            "secret": SECRET_MASK,
            "port": self.port,
        })
    }

    /// `Authorization: Bearer <secret>` value. Never log the result.
    pub fn authorization_header(&self) -> String {
        format!("Bearer {}", self.secret)
    }

    /// The record as the file stores it.
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "url": self.url,
            "secret": self.secret,
            "port": self.port,
        })
    }
}

/// `ControllerStore.Ensure`: make sure `data\controller.json` exists, points at the loopback controller on
/// `port`, and carries a secret.
///
/// The existing secret is **kept**: rotating it on every render (the pre-1.1.7 behaviour) left the running
/// core and the freshly written file disagreeing, and every request 401'd until the next restart. A record
/// whose URL is not loopback is refused rather than rewritten, because that record was edited by hand and
/// quietly "fixing" it would hide the edit.
pub fn ensure_record(path: &Path, port: u16) -> Result<ControllerConfig, ControllerError> {
    if port == 0 {
        return Err(ControllerError::Record { detail: "controller port is 0".to_string() });
    }
    let existing = std::fs::read_to_string(path).ok().and_then(|text| ControllerConfig::from_json(&text).ok());
    if let Some(current) = &existing {
        if !current.url.trim().is_empty() && !current.is_loopback() {
            return Err(ControllerError::NotLoopback);
        }
    }
    let secret = match existing.as_ref().map(|cfg| cfg.secret.trim().to_string()) {
        Some(secret) if !secret.is_empty() => secret,
        _ => new_secret()?,
    };
    let cfg = ControllerConfig::new(format!("http://127.0.0.1:{port}"), secret, port);
    let body = serde_json::to_vec_pretty(&cfg.to_json())
        .map_err(|err| ControllerError::Json { detail: err.to_string() })?;
    crate::fsx::atomic_write(path, &body).map_err(|err| ControllerError::Record {
        detail: format!("{}: {err}", path.display()),
    })?;
    // This file *is* the secret. A default ACL under ProgramData would let every interactive account read
    // the controller password, so the DACL is narrowed immediately after the replace. Reported, never
    // swallowed: a record that was written but is still world-readable is not a success.
    if let Some(detail) = crate::win::acl::restrict_to_service_if_possible(path) {
        return Err(ControllerError::Record {
            detail: format!("{} was written but its permissions were not restricted: {detail}", path.display()),
        });
    }
    Ok(cfg)
}

/// 16 bytes from the system CSPRNG, lowercase hex — the shape `Guid.NewGuid().ToString("N")` has.
fn new_secret() -> Result<String, ControllerError> {
    use windows_sys::Win32::Security::Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG};
    let mut bytes = [0u8; 16];
    // SAFETY: a null algorithm handle selects the system-preferred RNG; the buffer is 16 valid bytes.
    let status = unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status != 0 {
        return Err(ControllerError::Record {
            detail: format!("BCryptGenRandom failed (NTSTATUS 0x{:08X})", status as u32),
        });
    }
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// No secret in the output — `{:?}` is what ends up in logs and panic messages.
impl fmt::Debug for ControllerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ControllerConfig")
            .field("url", &self.url)
            .field("secret", &format_args!("{SECRET_MASK} ({} chars)", self.secret.chars().count()))
            .field("port", &self.port)
            .finish()
    }
}

impl fmt::Display for ControllerConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (secret {SECRET_MASK}, port {})", self.url, self.port)
    }
}

/// Host part of `http://host:port/...`, `https://[::1]:9090`, or a bare `host:port`.
fn host_of(url: &str) -> Option<String> {
    let rest = url.trim();
    let rest = match rest.find("://") {
        Some(idx) => &rest[idx + 3..],
        None => rest,
    };
    if rest.is_empty() {
        return None;
    }
    if let Some(stripped) = rest.strip_prefix('[') {
        // bracketed IPv6: [::1]:9090
        let end = stripped.find(']')?;
        return Some(stripped[..end].to_string());
    }
    let host = rest.split([':', '/']).next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_string())
    }
}

fn is_loopback_host(host: &str) -> bool {
    let host = host.trim().trim_end_matches('.');
    if host.eq_ignore_ascii_case("localhost") || host == "::1" {
        return true;
    }
    if let Some(rest) = host.strip_prefix("127.") {
        // 127.0.0.0/8
        let mut parts = rest.split('.');
        let (a, b, c) = (parts.next(), parts.next(), parts.next());
        let valid = |o: Option<&str>| o.map(|v| v.parse::<u8>().is_ok()).unwrap_or(false);
        return valid(a) && valid(b) && valid(c) && parts.next().is_none();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

    fn sample() -> ControllerConfig {
        ControllerConfig::new("http://127.0.0.1:9090", SECRET, 9090)
    }

    #[test]
    fn debug_and_display_never_print_the_secret() {
        let cfg = sample();
        let debug = format!("{cfg:?}");
        let display = format!("{cfg}");
        assert!(!debug.contains(SECRET), "debug leaked the secret: {debug}");
        assert!(!display.contains(SECRET), "display leaked the secret: {display}");
        assert!(debug.contains(SECRET_MASK));
        assert!(display.contains(SECRET_MASK));
        assert!(debug.contains("127.0.0.1"), "the url may be logged");
        assert!(debug.contains("64 chars"), "length is fine, content is not");
    }

    #[test]
    fn redacted_json_and_header() {
        let cfg = sample();
        let redacted = cfg.redacted_json();
        assert_eq!(redacted["secret"], SECRET_MASK);
        assert!(!redacted.to_string().contains(SECRET));
        assert_eq!(cfg.authorization_header(), format!("Bearer {SECRET}"));
    }

    #[test]
    fn loopback_detection() {
        for url in [
            "http://127.0.0.1:9090",
            "http://127.1.2.3:9090",
            "http://[::1]:9090",
            "http://localhost:9090",
            "127.0.0.1:9090",
            "https://127.0.0.1/",
        ] {
            assert!(ControllerConfig::new(url, SECRET, 9090).is_loopback(), "{url} should be loopback");
        }
        for url in [
            "http://0.0.0.0:9090",
            "http://10.12.34.56:9090",
            "http://10.0.0.5:9090",
            "http://example.com:9090",
            "http://127.0.0.1.evil:9090",
            "",
        ] {
            assert!(!ControllerConfig::new(url, SECRET, 9090).is_loopback(), "{url} must be rejected");
        }
    }

    #[test]
    fn unknown_fields_are_ignored_and_missing_ones_default() {
        let cfg = ControllerConfig::from_json(
            r#"{"url":"http://127.0.0.1:9090","secret":"abc","port":9090,"extra":{"a":1}}"#,
        )
        .expect("parse");
        assert_eq!(cfg.secret, "abc");
        assert!(cfg.is_loopback());

        let cfg = ControllerConfig::from_json(r#"{"secret":"abc"}"#).expect("partial");
        assert_eq!(cfg.port, 0);
        assert!(!cfg.is_loopback(), "an empty url is not loopback");
    }

    #[test]
    fn load_rejects_non_loopback_and_empty_secret() {
        let dir = std::env::temp_dir().join("le-core-controller-test");
        std::fs::create_dir_all(&dir).expect("mkdir");
        let path = dir.join("controller.json");

        std::fs::write(
            &path,
            r#"{"url":"http://127.0.0.1:9090","secret":"deadbeef","port":9090}"#,
        )
        .expect("write");
        let cfg = ControllerConfig::load(&path).expect("loopback record loads");
        assert_eq!(cfg.port, 9090);

        std::fs::write(&path, r#"{"url":"http://0.0.0.0:9090","secret":"deadbeef","port":9090}"#)
            .expect("write");
        assert!(ControllerConfig::load(&path).is_none(), "0.0.0.0 is treated as absent");

        std::fs::write(&path, r#"{"url":"http://127.0.0.1:9090","secret":"","port":9090}"#)
            .expect("write");
        assert!(ControllerConfig::load(&path).is_none(), "empty secret is treated as absent");

        assert!(ControllerConfig::load(&dir.join("missing.json")).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ===========================================================================================
// Client
// ===========================================================================================
//
// Chosen transport: `ureq` (pure Rust) instead of `windows-sys`/WinHTTP.
//
// * No unsafe FFI and no handle lifetime rules to get wrong in a component that runs every second.
// * The agent is built with `.proxy(None)`, so neither WinINET nor `HTTP_PROXY`/`HTTPS_PROXY` is ever
//   consulted: the contract's "Proxy = null" requirement holds by construction rather than by remembering
//   to pass a flag at every call site.
// * `http_status_as_error(false)` is required anyway, because the contract says a `204` from mihomo is
//   not evidence of anything and must be re-read with `GET /configs`.

/// Contract §4: every request times out after 8 s.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(8);
/// Error bodies are trimmed before they are stored, so a huge HTML page never lands in a log line.
const MAX_ERROR_BODY: usize = 512;

#[derive(Debug, Clone, PartialEq)]
pub enum ControllerError {
    MissingSecret,
    NotLoopback,
    Record { detail: String },
    Transport { detail: String },
    Status { code: u16, detail: String },
    Json { detail: String },
    InvalidPath { path: PathBuf },
    /// A `204` was followed by a `GET /configs` that did not match what the caller asked for.
    Verification {
        pointer: String,
        expected: Value,
        actual: Option<Value>,
    },
}

impl fmt::Display for ControllerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ControllerError::MissingSecret => {
                write!(f, "controller record has no secret; refusing to send a request")
            }
            ControllerError::NotLoopback => write!(
                f,
                "controller address is not loopback; refusing to talk to it (invariant 1)"
            ),
            ControllerError::Record { detail } => {
                write!(f, "controller record is unusable: {detail}")
            }
            ControllerError::Transport { detail } => write!(f, "controller transport failed: {detail}"),
            ControllerError::Status { code, detail } => {
                write!(f, "controller returned HTTP {code}: {detail}")
            }
            ControllerError::Json { detail } => write!(f, "controller returned invalid JSON: {detail}"),
            ControllerError::InvalidPath { path } => write!(
                f,
                "reload needs an absolute config path, got {}",
                path.display()
            ),
            ControllerError::Verification {
                pointer,
                expected,
                actual,
            } => match actual {
                Some(actual) => write!(
                    f,
                    "verification failed for {pointer}: expected {expected}, actual {actual}"
                ),
                None => write!(
                    f,
                    "verification failed for {pointer}: expected {expected}, actual <missing>"
                ),
            },
        }
    }
}

impl std::error::Error for ControllerError {}

/// One field that must be true after a mutation, addressed as a JSON pointer (`/tun/enable`).
#[derive(Debug, Clone, PartialEq)]
pub struct Expectation {
    pointer: String,
    expected: Value,
}

impl Expectation {
    /// Accepts both `tun.enable` and `/tun/enable`.
    pub fn new(pointer: impl Into<String>, expected: Value) -> Self {
        let pointer = pointer.into();
        let normalized = if pointer.starts_with('/') {
            pointer
        } else {
            let mut out = String::new();
            for part in pointer.split('.') {
                out.push('/');
                out.push_str(part);
            }
            out
        };
        Self { pointer: normalized, expected }
    }

    pub fn pointer(&self) -> &str {
        &self.pointer
    }

    pub fn expected(&self) -> &Value {
        &self.expected
    }
}

enum Method {
    Get,
    Patch,
    Put,
    Delete,
    Post,
}

/// Loopback-only client for the mihomo controller.
pub struct ControllerClient {
    cfg: ControllerConfig,
    agent: ureq::Agent,
}

impl fmt::Debug for ControllerClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // `ControllerConfig::fmt` already masks the secret.
        f.debug_struct("ControllerClient").field("config", &self.cfg).finish()
    }
}

impl ControllerClient {
    pub fn new(cfg: ControllerConfig) -> Result<Self, ControllerError> {
        if cfg.secret.trim().is_empty() {
            return Err(ControllerError::MissingSecret);
        }
        if !cfg.is_loopback() {
            return Err(ControllerError::NotLoopback);
        }
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .proxy(None) // never WinINET, never HTTP_PROXY / HTTPS_PROXY
                .timeout_global(Some(REQUEST_TIMEOUT))
                .http_status_as_error(false) // 204 / 4xx are data, not errors
                .max_redirects(0) // a controller never redirects
                .build(),
        );
        Ok(Self { cfg, agent })
    }

    /// A bounded client for 1 s live sampling (M5): a dead controller must not stall the heartbeat.
    pub fn with_timeout(path: &Path, timeout: Duration) -> Result<Self, ControllerError> {
        let text = std::fs::read_to_string(path).map_err(|err| ControllerError::Record {
            detail: format!("{}: {err}", path.display()),
        })?;
        let cfg = ControllerConfig::from_json(&text).map_err(|err| ControllerError::Record { detail: err.to_string() })?;
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .proxy(None)
                .timeout_global(Some(timeout))
                .http_status_as_error(false)
                .max_redirects(0)
                .build(),
        );
        Ok(Self { cfg, agent })
    }

    /// Load `data\controller.json` and build a client in one step.
    pub fn load(path: &Path) -> Result<Self, ControllerError> {
        let text = std::fs::read_to_string(path).map_err(|err| ControllerError::Record {
            detail: format!("{}: {err}", path.display()),
        })?;
        let cfg = ControllerConfig::from_json(&text)
            .map_err(|err| ControllerError::Record { detail: format!("{}: {err}", path.display()) })?;
        Self::new(cfg)
    }

    pub fn config(&self) -> &ControllerConfig {
        &self.cfg
    }

    /// `GET /configs` — the read that every mutation must be confirmed with.
    pub fn get_configs(&self) -> Result<Value, ControllerError> {
        let (code, text) = self.send(Method::Get, "/configs", None)?;
        self.expect_success(code, &text, "GET /configs")?;
        self.parse_json(&text, "GET /configs")
    }

    /// `PATCH /configs`, then a full `GET /configs` and the caller's expectations.
    ///
    /// The `204` only means "request accepted": success is decided by the read-back, per contract §4.
    pub fn patch_configs(
        &self,
        patch: &Value,
        expect: &[Expectation],
    ) -> Result<Value, ControllerError> {
        let (code, text) = self.send(Method::Patch, "/configs", Some(patch))?;
        self.expect_success(code, &text, "PATCH /configs")?;
        let snapshot = self.get_configs()?;
        self.verify(&snapshot, expect)?;
        Ok(snapshot)
    }

    /// `PUT /configs?force=true` with the rendered config file, then the same read-back.
    pub fn reload_configs(
        &self,
        yaml_path: &Path,
        expect: &[Expectation],
    ) -> Result<Value, ControllerError> {
        if !yaml_path.is_absolute() {
            return Err(ControllerError::InvalidPath { path: yaml_path.to_path_buf() });
        }
        let payload = serde_json::json!({
            "path": yaml_path.to_string_lossy(),
            "payload": "",
        });
        let (code, text) = self.send(Method::Put, "/configs?force=true", Some(&payload))?;
        self.expect_success(code, &text, "PUT /configs?force=true")?;
        let snapshot = self.get_configs()?;
        self.verify(&snapshot, expect)?;
        Ok(snapshot)
    }

    /// `GET /traffic` — instantaneous `{up, down}` bytes/s from the controller (M1/M4).
    pub fn get_traffic(&self) -> Result<(u64, u64), ControllerError> {
        let (code, text) = self.send(Method::Get, "/traffic", None)?;
        self.expect_success(code, &text, "GET /traffic")?;
        let value = self.parse_json(&text, "GET /traffic")?;
        let read = |key: &str| -> u64 {
            value.get(key).and_then(Value::as_u64).unwrap_or(0)
        };
        Ok((read("up"), read("down")))
    }

    /// `GET /connections` — read-only, used by the upstream discovery in R2.
    pub fn get_connections(&self) -> Result<Value, ControllerError> {
        let (code, text) = self.send(Method::Get, "/connections", None)?;
        self.expect_success(code, &text, "GET /connections")?;
        self.parse_json(&text, "GET /connections")
    }

    /// `GET /proxies/{name}` — one proxy node or group. Used to confirm the active upstream node still
    /// names the endpoint the config points at; `/configs` does not carry the selected proxy server.
    ///
    /// `name` is an internal constant (`Upstream` / `PROXY`), never user input, so it is interpolated
    /// directly into the path without escaping.
    pub fn get_proxy(&self, name: &str) -> Result<Value, ControllerError> {
        let (code, text) = self.send(Method::Get, &format!("/proxies/{name}"), None)?;
        self.expect_success(code, &text, "GET /proxies")?;
        self.parse_json(&text, "GET /proxies")
    }

    /// `DELETE /connections` — drop every established connection.
    ///
    /// New rules only decide *new* dials, and a browser or an IM client holds its sockets for minutes, so a
    /// preset switch without this looks like it did nothing. There is no read-back to assert against (the
    /// core answers `204` and the effect is only visible as entries disappearing from `GET /connections`),
    /// so this reports the status and the caller decides whether a failure is fatal. It is not.
    pub fn close_all_connections(&self) -> Result<(), ControllerError> {
        let (code, text) = self.send(Method::Delete, "/connections", None)?;
        self.expect_success(code, &text, "DELETE /connections")
    }

    /// `DELETE /connections/{id}` for every live connection owned by one image name.
    ///
    /// A per-process rule only decides *new* dials, and the process already holds sockets that keep the old
    /// path — so switching one process from `DIRECT` to `PROXY` looks like a no-op until its connections are
    /// dropped. This closes those rows one by one and reports how many were closed; the caller falls back to
    /// [`Self::close_all_connections`] when a targeted delete fails.
    pub fn close_connections_for(&self, process: &str) -> Result<usize, ControllerError> {
        let payload = self.get_connections()?;
        let mut closed = 0usize;
        for id in connection_ids_for(&payload, process) {
            let (code, text) = self.send(Method::Delete, &format!("/connections/{id}"), None)?;
            self.expect_success(code, &text, "DELETE /connections/{id}")?;
            closed += 1;
        }
        Ok(closed)
    }

    /// `POST /cache/fakeip/flush` — drop the core's in-memory fake-ip mappings.
    ///
    /// Enabling compat keeps a newly listed domain out of fake-ip, but a fake-ip already cached for that name
    /// lingers until the mapping expires; flushing lets the next lookup re-resolve to a real public IP right
    /// away. Best-effort: an older core without the endpoint or a dropped controller returns a non-fatal
    /// error the caller logs and moves on.
    pub fn flush_fakeip_cache(&self) -> Result<(), ControllerError> {
        let (code, text) = self.send(Method::Post, "/cache/fakeip/flush", None)?;
        self.expect_success(code, &text, "POST /cache/fakeip/flush")
    }

    fn endpoint(&self, suffix: &str) -> String {
        format!("{}{}", self.cfg.url.trim_end_matches('/'), suffix)
    }

    fn send(
        &self,
        method: Method,
        suffix: &str,
        body: Option<&Value>,
    ) -> Result<(u16, String), ControllerError> {
        let url = self.endpoint(suffix);
        let authorization = self.cfg.authorization_header();
        // `get` and `patch`/`put` are distinct builder types in ureq (without/with a body), so the
        // request is assembled per method instead of being unified behind one variable.
        let sent = match method {
            Method::Get => self
                .agent
                .get(&url)
                .header("Authorization", &authorization)
                .header("Connection", "close")
                .header("Accept", "application/json")
                .call(),
            Method::Delete => self
                .agent
                .delete(&url)
                .header("Authorization", &authorization)
                .header("Connection", "close")
                .header("Accept", "application/json")
                .call(),
            Method::Post => self
                .agent
                .post(&url)
                .header("Authorization", &authorization)
                .header("Connection", "close")
                .header("Accept", "application/json")
                .send(""),
            Method::Patch | Method::Put => {
                let value = body.ok_or(ControllerError::Json {
                    detail: "missing request body".to_string(),
                })?;
                let payload = serde_json::to_string(value)
                    .map_err(|err| ControllerError::Json { detail: err.to_string() })?;
                let builder = match method {
                    Method::Patch => self.agent.patch(&url),
                    _ => self.agent.put(&url),
                };
                builder
                    .header("Authorization", &authorization)
                    // Connection: close — the contract forbids keep-alive reuse.
                    .header("Connection", "close")
                    .header("Accept", "application/json")
                    .header("Content-Type", "application/json")
                    .send(payload.as_str())
            }
        };
        let mut response = sent.map_err(|err| self.transport_error(&err.to_string()))?;
        let code = response.status().as_u16();
        let text = response
            .body_mut()
            .read_to_string()
            .map_err(|err| self.transport_error(&err.to_string()))?;
        Ok((code, text))
    }

    fn expect_success(&self, code: u16, body: &str, what: &str) -> Result<(), ControllerError> {
        if (200..=299).contains(&code) {
            return Ok(());
        }
        Err(ControllerError::Status {
            code,
            detail: format!("{what} -> {}", self.error_detail(body)),
        })
    }

    fn parse_json(&self, text: &str, what: &str) -> Result<Value, ControllerError> {
        serde_json::from_str(text).map_err(|err| ControllerError::Json {
            detail: format!("{what}: {err} ({})", self.error_detail(text)),
        })
    }

    fn verify(&self, snapshot: &Value, expect: &[Expectation]) -> Result<(), ControllerError> {
        for item in expect {
            let actual = snapshot.pointer(item.pointer()).cloned();
            let matched = match (&actual, item.expected()) {
                (Some(Value::Number(left)), Value::Number(right)) => left.as_f64() == right.as_f64(),
                (Some(left), right) => left == right,
                (None, _) => false,
            };
            if !matched {
                return Err(ControllerError::Verification {
                    pointer: item.pointer().to_string(),
                    expected: item.expected().clone(),
                    actual,
                });
            }
        }
        Ok(())
    }

    /// Every string leaving this module is scrubbed: the diagnostic masking pass plus a literal replace of
    /// the secret, because a server may echo a token in a way no pattern recognises.
    fn scrub(&self, text: &str) -> String {
        let masked = diag::redact(text).text;
        let secret = self.cfg.secret.as_str();
        let masked = if secret.is_empty() {
            masked
        } else {
            masked.replace(secret, SECRET_MASK)
        };
        let mut trimmed: String = masked.chars().take(MAX_ERROR_BODY).collect();
        if masked.chars().count() > MAX_ERROR_BODY {
            trimmed.push('…');
        }
        trimmed
    }

    fn error_detail(&self, body: &str) -> String {
        let trimmed = body.trim();
        if trimmed.is_empty() {
            "<empty body>".to_string()
        } else {
            self.scrub(trimmed)
        }
    }

    fn transport_error(&self, detail: &str) -> ControllerError {
        ControllerError::Transport { detail: self.scrub(detail) }
    }
}

/// The image name of a reported process, never the full path: mihomo reports `C:\…\chrome.exe`, and a
/// rule carries the name only.
fn image_name(raw: &str) -> String {
    raw.trim().rsplit(['\\', '/']).next().unwrap_or_default().trim().to_string()
}

/// Ids of the live connections owned by `process`, matched on the image name and case-insensitively.
///
/// The id becomes a URL path segment, so anything that is not a plain token is skipped rather than escaped:
/// the core only ever issues `[0-9A-Za-z-]` ids, and anything else did not come from the core.
pub fn connection_ids_for(payload: &Value, process: &str) -> Vec<String> {
    let wanted = image_name(process);
    if wanted.is_empty() {
        return Vec::new();
    }
    let Some(rows) = payload.get("connections").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    for row in rows {
        let metadata = row.get("metadata");
        let reported = metadata
            .and_then(|meta| meta.get("process"))
            .and_then(Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .or_else(|| metadata.and_then(|meta| meta.get("processPath")).and_then(Value::as_str))
            .map(image_name)
            .unwrap_or_default();
        if !reported.eq_ignore_ascii_case(&wanted) {
            continue;
        }
        let Some(id) = row.get("id").and_then(Value::as_str) else {
            continue;
        };
        if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            continue;
        }
        ids.push(id.to_string());
    }
    ids
}

#[cfg(test)]
mod client_tests {
    //! Loopback mock controller. Deliberately not port 9090: the live core owns that port on the
    //! reference machine, so the tests bind an ephemeral loopback port and exercise the same code path.

    use super::*;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::mpsc::{channel, Receiver};
    use std::thread::{self, JoinHandle};

    const SECRET: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

    /// Targeting one process must match the image name (never the path), ignore case, and drop an id that
    /// would not be a safe URL path segment.
    #[test]
    fn connection_ids_match_on_the_image_name_and_skip_unsafe_ids() {
        let payload = serde_json::json!({
            "connections": [
                {"id": "a1", "metadata": {"process": "C:\\Apps\\Chrome.EXE"}},
                {"id": "b2", "metadata": {"processPath": "C:\\Other\\chrome.exe"}},
                {"id": "c3", "metadata": {"process": "curl.exe"}},
                {"id": "../etc", "metadata": {"process": "chrome.exe"}},
                {"id": "d4", "metadata": {}}
            ]
        });
        assert_eq!(
            connection_ids_for(&payload, "chrome.exe"),
            vec!["a1".to_string(), "b2".to_string()]
        );
        assert!(connection_ids_for(&payload, "").is_empty());
        assert!(connection_ids_for(&serde_json::json!({}), "chrome.exe").is_empty());
    }

    struct Reply {
        status: u16,
        body: String,
    }

    impl Reply {
        fn new(status: u16, body: impl Into<String>) -> Self {
            Self { status, body: body.into() }
        }
    }

    struct Recorded {
        method: String,
        target: String,
        headers: Vec<(String, String)>,
        body: String,
    }

    impl Recorded {
        fn header(&self, name: &str) -> Option<&str> {
            self.headers
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value.as_str())
        }
    }

    struct MockServer {
        port: u16,
        requests: Receiver<Recorded>,
        handle: Option<JoinHandle<()>>,
    }

    impl MockServer {
        fn start(replies: Vec<Reply>) -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock controller");
            let port = listener.local_addr().expect("mock address").port();
            let (tx, requests) = channel();
            let handle = thread::spawn(move || {
                for reply in replies {
                    let Ok((stream, _)) = listener.accept() else { return };
                    let recorded = match stream.try_clone() {
                        Ok(clone) => read_request(clone),
                        Err(_) => return,
                    };
                    let _ = tx.send(recorded);
                    respond(stream, &reply);
                }
            });
            Self { port, requests, handle: Some(handle) }
        }

        fn client(&self) -> ControllerClient {
            ControllerClient::new(ControllerConfig::new(
                format!("http://127.0.0.1:{}", self.port),
                SECRET,
                self.port,
            ))
            .expect("loopback client")
        }

        fn finish(mut self) -> Vec<Recorded> {
            if let Some(handle) = self.handle.take() {
                handle.join().expect("mock thread");
            }
            self.requests.try_iter().collect()
        }
    }

    fn read_request(mut stream: TcpStream) -> Recorded {
        let mut buffer: Vec<u8> = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let read = match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            buffer.extend_from_slice(&chunk[..read]);
            let Some(head_end) = find_double_crlf(&buffer) else { continue };

            let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
            let mut lines = head.split("\r\n");
            let mut request_line = lines.next().unwrap_or_default().split_whitespace();
            let method = request_line.next().unwrap_or_default().to_string();
            let target = request_line.next().unwrap_or_default().to_string();

            let mut headers = Vec::new();
            let mut content_length = 0usize;
            for line in lines {
                let Some((name, value)) = line.split_once(':') else { continue };
                let (name, value) = (name.trim().to_string(), value.trim().to_string());
                if name.eq_ignore_ascii_case("content-length") {
                    content_length = value.parse().unwrap_or(0);
                }
                headers.push((name, value));
            }

            let mut body = buffer[head_end + 4..].to_vec();
            while body.len() < content_length {
                match stream.read(&mut chunk) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => body.extend_from_slice(&chunk[..n]),
                }
            }
            return Recorded {
                method,
                target,
                headers,
                body: String::from_utf8_lossy(&body).into_owned(),
            };
        }
        Recorded {
            method: String::new(),
            target: String::new(),
            headers: Vec::new(),
            body: String::new(),
        }
    }

    fn find_double_crlf(buffer: &[u8]) -> Option<usize> {
        buffer.windows(4).position(|window| window == b"\r\n\r\n")
    }

    fn respond(mut stream: TcpStream, reply: &Reply) {
        let reason = match reply.status {
            200 => "OK",
            204 => "No Content",
            401 => "Unauthorized",
            500 => "Internal Server Error",
            _ => "Status",
        };
        let head = format!(
            "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
            reply.status,
            reason,
            reply.body.len()
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(reply.body.as_bytes());
        let _ = stream.flush();
    }

    #[test]
    fn patch_sends_the_bearer_secret_directly_and_reads_back() {
        let server = MockServer::start(vec![
            Reply::new(204, ""),
            Reply::new(200, r#"{"tun":{"enable":false},"interface-name":"Ethernet"}"#),
        ]);
        let client = server.client();
        let snapshot = client
            .patch_configs(
                &serde_json::json!({"tun": {"enable": false}}),
                &[Expectation::new("tun.enable", serde_json::json!(false))],
            )
            .expect("patch verified");
        assert_eq!(snapshot["interface-name"], "Ethernet");

        let requests = server.finish();
        assert_eq!(requests.len(), 2, "a 204 must always be followed by a GET");

        let patch = &requests[0];
        assert_eq!(patch.method, "PATCH");
        assert_eq!(patch.target, "/configs");
        assert_eq!(
            patch.header("authorization"),
            Some(format!("Bearer {SECRET}").as_str()),
            "the bearer secret must be sent"
        );
        assert_eq!(patch.header("connection"), Some("close"));
        assert!(
            !patch.target.starts_with("http"),
            "origin-form target means the request was not handed to a proxy: {}",
            patch.target
        );
        for (name, _) in &patch.headers {
            let lowered = name.to_ascii_lowercase();
            assert!(
                !lowered.starts_with("proxy"),
                "a proxy header appeared: {name}"
            );
        }

        let read_back = &requests[1];
        assert_eq!(read_back.method, "GET");
        assert_eq!(read_back.target, "/configs");
    }

    #[test]
    fn patch_reports_a_verification_failure_when_the_read_back_disagrees() {
        let server = MockServer::start(vec![
            Reply::new(204, ""),
            Reply::new(200, r#"{"tun":{"enable":true}}"#),
        ]);
        let client = server.client();
        let error = client
            .patch_configs(
                &serde_json::json!({"tun": {"enable": false}}),
                &[Expectation::new("/tun/enable", serde_json::json!(false))],
            )
            .expect_err("204 followed by a different GET must fail");
        match &error {
            ControllerError::Verification { pointer, expected, actual } => {
                assert_eq!(pointer, "/tun/enable");
                assert_eq!(*expected, serde_json::json!(false));
                assert_eq!(*actual, Some(serde_json::json!(true)));
            }
            other => panic!("expected a verification error, got {other:?}"),
        }
        let message = error.to_string();
        assert!(message.contains("expected false"), "{message}");
        assert!(message.contains("actual true"), "{message}");
        let _ = server.finish();
    }

    #[test]
    fn patch_succeeds_when_the_read_back_agrees() {
        let server = MockServer::start(vec![
            Reply::new(204, ""),
            Reply::new(200, r#"{"tun":{"enable":false},"mixed-port":0}"#),
        ]);
        let client = server.client();
        let snapshot = client
            .patch_configs(
                &serde_json::json!({"tun": {"enable": false}, "mixed-port": 0}),
                &[
                    Expectation::new("tun.enable", serde_json::json!(false)),
                    Expectation::new("mixed-port", serde_json::json!(0)),
                ],
            )
            .expect("read back matches");
        assert_eq!(snapshot["tun"]["enable"], false);
        let _ = server.finish();
    }

    #[test]
    fn a_missing_field_fails_verification_instead_of_passing() {
        let server = MockServer::start(vec![Reply::new(204, ""), Reply::new(200, r#"{"tun":{}}"#)]);
        let client = server.client();
        let error = client
            .patch_configs(
                &serde_json::json!({"tun": {"enable": false}}),
                &[Expectation::new("tun.enable", serde_json::json!(false))],
            )
            .expect_err("absent field cannot satisfy the expectation");
        assert!(matches!(
            error,
            ControllerError::Verification { actual: None, .. }
        ));
        let _ = server.finish();
    }

    #[test]
    fn error_bodies_never_contain_the_secret() {
        let body = format!("upstream refused token {SECRET} for 10.12.34.56");
        let server = MockServer::start(vec![Reply::new(401, body)]);
        let client = server.client();
        let error = client.get_configs().expect_err("401 must fail");
        let message = error.to_string();
        let debug = format!("{error:?}");
        assert!(!message.contains(SECRET), "display leaked the secret: {message}");
        assert!(!debug.contains(SECRET), "debug leaked the secret: {debug}");
        assert!(message.contains("401"), "{message}");
        assert!(message.contains(SECRET_MASK), "the secret should be masked, not dropped: {message}");
        assert!(
            !message.contains("10.12.34.56"),
            "the LAN address should be masked as well: {message}"
        );
        let _ = server.finish();
    }

    #[test]
    fn transport_errors_never_contain_the_secret() {
        // Bind and drop to get a port that is certainly closed.
        let port = {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
            listener.local_addr().expect("addr").port()
        };
        let client = ControllerClient::new(ControllerConfig::new(
            format!("http://127.0.0.1:{port}"),
            SECRET,
            port,
        ))
        .expect("client");
        let error = client.get_configs().expect_err("nothing is listening");
        assert!(matches!(error, ControllerError::Transport { .. }));
        assert!(!error.to_string().contains(SECRET));
        assert!(!format!("{error:?}").contains(SECRET));
    }

    #[test]
    fn reload_puts_an_absolute_path_and_verifies_the_interface() {
        let server = MockServer::start(vec![
            Reply::new(204, ""),
            Reply::new(200, r#"{"interface-name":"Ethernet","tun":{"enable":true}}"#),
        ]);
        let client = server.client();
        let config_path = PathBuf::from(r"C:\ProgramData\LocalEgress\bin\mihomo\config.generated.yaml");
        let snapshot = client
            .reload_configs(
                &config_path,
                &[Expectation::new("interface-name", serde_json::json!("Ethernet"))],
            )
            .expect("reload verified");
        assert_eq!(snapshot["tun"]["enable"], true);

        let requests = server.finish();
        assert_eq!(requests[0].method, "PUT");
        assert_eq!(requests[0].target, "/configs?force=true");
        let payload: serde_json::Value =
            serde_json::from_str(&requests[0].body).expect("json body");
        assert_eq!(payload["path"], config_path.to_string_lossy().as_ref());
        assert_eq!(payload["payload"], "");
        assert_eq!(requests[1].method, "GET");
        assert_eq!(requests[1].target, "/configs");
    }

    #[test]
    fn reload_rejects_a_relative_path_without_sending_anything() {
        let server = MockServer::start(Vec::new());
        let client = server.client();
        let error = client
            .reload_configs(Path::new(r"config.generated.yaml"), &[])
            .expect_err("relative path must be refused");
        assert!(matches!(error, ControllerError::InvalidPath { .. }));
        assert!(server.finish().is_empty(), "no request may be sent");
    }

    #[test]
    fn client_refuses_non_loopback_and_empty_secret() {
        let err = ControllerClient::new(ControllerConfig::new(
            "http://10.12.34.56:9090",
            SECRET,
            9090,
        ))
        .expect_err("LAN address must be refused");
        assert!(matches!(err, ControllerError::NotLoopback));

        let err = ControllerClient::new(ControllerConfig::new("http://127.0.0.1:9090", "", 9090))
            .expect_err("empty secret must be refused");
        assert!(matches!(err, ControllerError::MissingSecret));
    }

    #[test]
    fn get_connections_parses_the_payload() {
        let server = MockServer::start(vec![Reply::new(
            200,
            r#"{"uploadTotal":1,"downloadTotal":2,"connections":[]}"#,
        )]);
        let client = server.client();
        let payload = client.get_connections().expect("connections");
        assert_eq!(payload["downloadTotal"], 2);
        assert_eq!(payload["connections"].as_array().map(Vec::len), Some(0));
        let _ = server.finish();
    }

    /// A preset switch only decides *new* dials; the sockets already open keep the old route until they close
    /// on their own. So the client must be able to clear them, on the documented verb and with the secret.
    #[test]
    fn closing_connections_sends_a_delete_and_reports_a_failure() {
        let server = MockServer::start(vec![Reply::new(204, "")]);
        let client = server.client();
        client.close_all_connections().expect("204 is success");
        let requests = server.finish();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "DELETE");
        assert_eq!(requests[0].target, "/connections");
        assert_eq!(
            requests[0].header("authorization"),
            Some(format!("Bearer {SECRET}").as_str()),
            "the delete must carry the same bearer token as every other call"
        );
        assert_eq!(requests[0].body, "");

        let refused = MockServer::start(vec![Reply::new(500, r#"{"message":"boom"}"#)]);
        let error = refused.client().close_all_connections().expect_err("500 is not success");
        let text = error.to_string();
        assert!(text.contains("DELETE /connections"), "{text}");
        assert!(text.contains("500"), "{text}");
        assert!(!text.contains(SECRET), "the error must not carry the secret: {text}");
        let _ = refused.finish();
    }

    #[test]
    fn expectations_normalise_dotted_pointers() {
        assert_eq!(Expectation::new("tun.enable", serde_json::json!(true)).pointer(), "/tun/enable");
        assert_eq!(Expectation::new("/tun/enable", serde_json::json!(true)).pointer(), "/tun/enable");
        assert_eq!(Expectation::new("interface-name", serde_json::json!("a")).pointer(), "/interface-name");
    }

    #[test]
    fn ensure_record_creates_a_loopback_record_with_a_fresh_secret_and_keeps_it_stable() {
        let dir = std::env::temp_dir().join(format!("le-controller-ensure-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("controller.json");

        let first = ensure_record(&path, 9090).expect("create");
        assert_eq!(first.url, "http://127.0.0.1:9090");
        assert_eq!(first.port, 9090);
        assert_eq!(first.secret.len(), 32, "32 hex chars, like a Guid with N format");
        assert!(first.secret.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(first.is_loopback());

        // A second call must not rotate the secret: the running core would 401 until the next restart.
        let second = ensure_record(&path, 9090).expect("reuse");
        assert_eq!(second.secret, first.secret);

        // A port change keeps the secret and moves only the endpoint.
        let third = ensure_record(&path, 9091).expect("port move");
        assert_eq!(third.secret, first.secret);
        assert_eq!(third.url, "http://127.0.0.1:9091");
        let on_disk = ControllerConfig::from_json(&std::fs::read_to_string(&path).expect("read")).expect("parse");
        assert_eq!(on_disk.port, 9091);
        assert!(!std::fs::read_to_string(&path).expect("read").contains("secret\": \"\""));

        // Two fresh records must not share a secret.
        let other = dir.join("other.json");
        let fresh = ensure_record(&other, 9090).expect("second record");
        assert_ne!(fresh.secret, first.secret);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ensure_record_refuses_to_rewrite_a_record_that_points_at_the_lan() {
        let dir = std::env::temp_dir().join(format!("le-controller-lan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("controller.json");
        std::fs::write(
            &path,
            r#"{"url":"http://192.168.77.10:9090","secret":"0123456789abcdef0123456789abcdef","port":9090}"#,
        )
        .expect("seed");

        let err = ensure_record(&path, 9090).expect_err("must refuse to bless a LAN controller");
        assert!(matches!(err, ControllerError::NotLoopback), "{err}");
        let text = std::fs::read_to_string(&path).expect("still there");
        assert!(text.contains("192.168.77.10"), "the hand-edited record is left exactly as it was");

        assert!(matches!(ensure_record(&path, 0), Err(ControllerError::Record { .. })));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

