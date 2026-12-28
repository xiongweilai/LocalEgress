//! Leftover local system proxy cleanup.
//!
//! The window runs in the user's own logon session, so it can read and write
//! `HKCU\...\Internet Settings` without elevation. The SYSTEM service must never touch another user's
//! registry. A proxy another VPN left pinned to `127.0.0.1` can break the Microsoft Store and linger
//! after that VPN exits; this watchdog closes it only when every gate below holds, and leaves a company
//! or remote proxy untouched:
//!
//! * the setting is on (default on, from the config file);
//! * the LocalEgress service is Running (the TUN is taking over);
//! * WinINET `ProxyEnable` is 1 and `ProxyServer` points at loopback only.
//!
//! The watchdog runs on the GUI side; the service owns no WinINET code.

use std::time::Duration;

use le_core::win::service;
use le_core::{AppPaths, LocalEgressConfig};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::commands::SERVICE_NAME;

/// How often the watchdog re-checks the registry. A leftover proxy is either present or absent; three
/// seconds is fast enough to catch a VPN that re-pins it mid-session without polling aggressively.
pub const POLL: Duration = Duration::from_secs(3);

/// `HKCU` subkey WinINET reads the proxy from.
const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// Payload the watchdog emits to the view when it actually closed a leftover proxy.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClearedProxy {
    /// The loopback endpoint that was closed, e.g. `127.0.0.1:11808`.
    pub endpoint: String,
}

// ---------------------------------------------------------------------------
// loopback parsing (pure, tested without a window)
// ---------------------------------------------------------------------------

/// The first loopback `host:port` in the string, when **every** entry is loopback; `None` otherwise.
///
/// The returned endpoint is what the feedback bar quotes after the proxy is closed. A `None` also means
/// the string is not ours to touch: a single company or remote entry refuses the whole thing.
pub fn first_loopback_endpoint(server: &str) -> Option<String> {
    let trimmed = server.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut first: Option<String> = None;
    for entry in trimmed.split([';', ',']) {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (host, port) = split_host_port(entry)?;
        if !is_loopback_host(host) {
            return None;
        }
        if first.is_none() {
            first = Some(match port {
                Some(port) => format!("{host}:{port}"),
                None => host.to_string(),
            });
        }
    }
    first
}

/// Split one `scheme=host:port` / `host:port` entry into host and optional port.
fn split_host_port(entry: &str) -> Option<(&str, Option<&str>)> {
    // Drop an optional `scheme=` prefix: http=, https=, socks=, socks5=, ftp=, ...
    let body = match entry.split_once('=') {
        Some((scheme, rest)) if scheme.chars().all(|c| c.is_ascii_alphanumeric()) && !rest.is_empty() => rest,
        _ => entry,
    };
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    // IPv6 literal: `[::1]:7890`.
    if let Some(rest) = body.strip_prefix('[') {
        let (host, port) = rest.split_once(']')?;
        let port = port.strip_prefix(':').filter(|p| !p.is_empty());
        return Some((host, port));
    }
    // Bare IPv6 without brackets (`::1`) has no colon-separated port here; keep the whole thing.
    if body.parse::<std::net::Ipv6Addr>().is_ok() {
        return Some((body, None));
    }
    match body.rsplit_once(':') {
        // The trailing segment is a port only when it parses as one; a hostname with a colon keeps the
        // whole body on the host side.
        Some((host, port)) if port.parse::<u16>().is_ok() => Some((host, Some(port))),
        Some((host, _)) => Some((host, None)),
        None => Some((body, None)),
    }
}

/// Is `host` a loopback address or name? `127.0.0.0/8`, `::1`, `localhost`.
fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    if host == "localhost" || host == "::1" {
        return true;
    }
    match host.parse::<std::net::Ipv4Addr>() {
        Ok(ip) => ip.octets()[0] == 127,
        Err(_) => false,
    }
}

// ---------------------------------------------------------------------------
// registry + WinINET (Windows only)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod reg {
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        KEY_SET_VALUE, REG_DWORD, REG_SZ,
    };

    use super::INTERNET_SETTINGS;
    use le_core::win::wide_str;

    /// Read `(ProxyEnable, ProxyServer)` from HKCU. A missing value falls back to off / empty; a real
    /// registry failure returns `None` so the watchdog skips the tick rather than guessing.
    pub fn read() -> Option<(i64, String)> {
        let key = open(KEY_READ)?;
        let enable = read_dword(key, "ProxyEnable").unwrap_or(0);
        let server = read_string(key, "ProxyServer").unwrap_or_default();
        // SAFETY: `key` is a live handle owned for the scope of this call.
        unsafe {
            RegCloseKey(key);
        }
        Some((enable, server))
    }

    /// Write `ProxyEnable = 0`, then notify WinINET so the system and browsers pick it up without a
    /// restart. The `ProxyServer` string is left as-is: `ProxyEnable` is the on/off switch WinINET reads
    /// first.
    pub fn disable() -> Result<(), String> {
        let key = open(KEY_SET_VALUE).ok_or_else(|| "could not open Internet Settings".to_string())?;
        let enable: u32 = 0;
        let name = wide_str("ProxyEnable");
        // SAFETY: `key` is open for write; `enable` lives for the call.
        let status = unsafe {
            RegSetValueExW(
                key,
                name.as_ptr(),
                0,
                REG_DWORD,
                (&enable as *const u32).cast::<u8>(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        // SAFETY: close the handle even on the failure path.
        unsafe {
            RegCloseKey(key);
        }
        if status != 0 {
            return Err(format!("RegSetValueExW failed (0x{status:08X})"));
        }
        super::refresh_wininet()?;
        Ok(())
    }

    fn open(sam: u32) -> Option<HKEY> {
        let subkey = wide_str(INTERNET_SETTINGS);
        let mut key: HKEY = std::ptr::null_mut();
        // SAFETY: null machine name means HKCU; `subkey` is NUL-terminated.
        let status = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, sam, &mut key) };
        if status != 0 || key.is_null() {
            return None;
        }
        Some(key)
    }

    fn read_dword(key: HKEY, name: &str) -> Option<i64> {
        let name_w = wide_str(name);
        let mut value: u32 = 0;
        let mut ty = 0u32;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: `value` owns four bytes and `size` starts at that length.
        let status = unsafe {
            RegQueryValueExW(
                key,
                name_w.as_ptr(),
                std::ptr::null(),
                &mut ty,
                (&mut value as *mut u32).cast::<u8>(),
                &mut size,
            )
        };
        if status != 0 || ty != REG_DWORD {
            return None;
        }
        Some(value as i64)
    }

    fn read_string(key: HKEY, name: &str) -> Option<String> {
        let name_w = wide_str(name);
        let mut size = 0u32;
        // SAFETY: null data asks only for the required size.
        let status = unsafe {
            RegQueryValueExW(key, name_w.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), &mut size)
        };
        if status != 0 || size == 0 {
            return None;
        }
        let mut buffer = vec![0u16; (size as usize / 2) + 1];
        let mut ty = 0u32;
        let mut len = size;
        // SAFETY: `buffer` holds at least `len` u16s.
        let status = unsafe {
            RegQueryValueExW(
                key,
                name_w.as_ptr(),
                std::ptr::null(),
                &mut ty,
                buffer.as_mut_ptr().cast::<u8>(),
                &mut len,
            )
        };
        if status != 0 {
            return None;
        }
        if ty != REG_SZ {
            return None;
        }
        let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
        Some(String::from_utf16_lossy(&buffer[..end]))
    }
}

#[cfg(not(windows))]
mod reg {
    pub fn read() -> Option<(i64, String)> {
        None
    }
    pub fn disable() -> Result<(), String> {
        Err("system proxy cleanup is Windows-only".to_string())
    }
}

/// Tell WinINET the proxy settings changed and refresh them, so the system and open browsers re-read
/// the registry without a restart.
#[cfg(windows)]
fn refresh_wininet() -> Result<(), String> {
    use windows_sys::Win32::Networking::WinInet::{
        InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
    };
    // SAFETY: a null session handle applies to the whole session; both options take a null, zero-length
    // buffer. The calls are advisory: a failure here does not roll back the registry write.
    unsafe {
        InternetSetOptionW(std::ptr::null(), INTERNET_OPTION_SETTINGS_CHANGED, std::ptr::null(), 0);
        InternetSetOptionW(std::ptr::null(), INTERNET_OPTION_REFRESH, std::ptr::null(), 0);
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// watchdog
// ---------------------------------------------------------------------------

/// Clear a WinINET proxy that points **only** at loopback and does not answer. Returns the endpoint that was
/// closed, or `None` when the gates refused (proxy off, a corporate/remote entry, or a live endpoint).
///
/// This is J4.3's only mechanism: the service can see the residue but cannot write the user's hive or notify
/// WinINET, so the consented patch runs here, in the session that owns the key.
pub fn clear_dead_loopback() -> Result<Option<String>, String> {
    let Some((enable, server)) = reg::read() else { return Ok(None) };
    if enable != 1 {
        return Ok(None);
    }
    let Some(endpoint) = first_loopback_endpoint(&server) else { return Ok(None) };
    if endpoint_is_alive(&endpoint) {
        // A loopback proxy that answers may be the user's own tool: not ours to close.
        return Ok(None);
    }
    reg::disable()?;
    Ok(Some(endpoint))
}

/// Does the endpoint accept a TCP connection right now?
fn endpoint_is_alive(endpoint: &str) -> bool {
    use std::net::{TcpStream, ToSocketAddrs};
    let with_port = if endpoint.contains(':') { endpoint.to_string() } else { format!("{endpoint}:80") };
    let Ok(mut addresses) = with_port.to_socket_addrs() else { return false };
    match addresses.next() {
        Some(address) => TcpStream::connect_timeout(&address, Duration::from_millis(400)).is_ok(),
        None => false,
    }
}

/// Spawn the watchdog thread. It runs one check before the first sleep, then re-checks every [`POLL`].
pub fn spawn(app: AppHandle, paths: AppPaths) {
    std::thread::spawn(move || {
        loop {
            check_once(&app, &paths);
            std::thread::sleep(POLL);
        }
    });
}

/// One gated check. Every skip is silent; only a real clear reaches the view.
fn check_once(app: &AppHandle, paths: &AppPaths) {
    // Gate a: the setting is on. An unreadable config falls back to on, matching the default.
    let enabled = std::fs::read_to_string(paths.config_file())
        .ok()
        .and_then(|text| LocalEgressConfig::from_json(&text).ok())
        .map(|cfg| cfg.auto_clear_residual_proxy_enabled())
        .unwrap_or(true);
    if !enabled {
        return;
    }

    // Gate b: the service is Running. The cleanup only acts while the TUN is taking over; a stopped or
    // transitional service must not have its machine state touched.
    let running = service::query(SERVICE_NAME).map(|state| state.is_running()).unwrap_or(false);
    if !running {
        return;
    }

    // Gate c: ProxyEnable is on and ProxyServer is loopback-only.
    let Some((enable, server)) = reg::read() else { return };
    if enable != 1 {
        return;
    }
    let Some(endpoint) = first_loopback_endpoint(&server) else { return };

    match reg::disable() {
        Ok(()) => {
            if let Err(err) = app.emit("residual-proxy-cleared", ClearedProxy { endpoint }) {
                eprintln!("LocalEgress GUI: could not announce the cleared proxy: {err}");
            }
        }
        Err(err) => {
            // Leave it for the next tick; do not spam the feedback bar with a transient registry error.
            eprintln!("LocalEgress GUI: could not close the residual system proxy: {err}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_loopback_endpoint_recognises_loopback() {
        assert!(first_loopback_endpoint("127.0.0.1:11808").is_some());
        assert_eq!(first_loopback_endpoint("127.0.0.1:11808").as_deref(), Some("127.0.0.1:11808"));
    }

    #[test]
    fn protocol_prefixed_loopback_entries_are_recognised() {
        let raw = "http=127.0.0.1:7890;https=127.0.0.1:7890";
        assert!(first_loopback_endpoint(raw).is_some());
        assert_eq!(first_loopback_endpoint(raw).as_deref(), Some("127.0.0.1:7890"));
    }

    #[test]
    fn localhost_and_ipv6_loopback_recognised() {
        assert!(first_loopback_endpoint("localhost:7890").is_some());
        assert!(first_loopback_endpoint("[::1]:7890").is_some());
        assert!(first_loopback_endpoint("::1").is_some());
        assert!(first_loopback_endpoint("127.1.2.3:1080").is_some());
    }

    #[test]
    fn a_non_loopback_company_proxy_is_left_alone() {
        assert!(first_loopback_endpoint("10.20.30.44:8080").is_none());
        assert!(first_loopback_endpoint("proxy.corp.local:8080").is_none());
        assert!(first_loopback_endpoint("172.16.0.1:1080").is_none());
        // Mixed: one remote entry means the whole string is refused.
        assert!(first_loopback_endpoint("http=127.0.0.1:7890;https=10.20.30.44:8080").is_none());
    }

    #[test]
    fn an_empty_or_malformed_string_is_not_loopback() {
        assert!(first_loopback_endpoint("").is_none());
        assert!(first_loopback_endpoint("   ").is_none());
        assert!(first_loopback_endpoint(";").is_none());
        assert!(first_loopback_endpoint("http=").is_none());
    }
}
