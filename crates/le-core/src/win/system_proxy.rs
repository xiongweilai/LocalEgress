//! The WinINET proxy of the **logged-on user**, read from the service's own session (spec P6).
//!
//! The service runs as `LocalSystem`, whose `HKEY_CURRENT_USER` is SYSTEM's hive — reading it would answer a
//! question nobody asked and could even call a user's dead proxy "clean". So the lookup walks
//! `HKEY_USERS` for the loaded user hives (`S-1-5-21-…`, the interactive profiles) and reads the first one
//! that carries a `ProxyEnable` value. That is the same key WinINET reads for the person in front of the
//! screen.
//!
//! Read-only on purpose: the only patch action that touches this key (J4.3, "clear a dead loopback
//! residue") belongs to the window, which runs in the user's own session. A service writing another user's
//! hive would be a second writer for the thing the GUI already owns.

use windows_sys::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, HKEY_USERS,
    KEY_READ, REG_DWORD, REG_SZ,
};

use super::wide_str;

/// The Internet Settings subkey, identical under every user hive.
pub const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

/// What WinINET would use right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SystemProxySettings {
    pub enable: i64,
    pub server: String,
    pub auto_config_url: String,
    /// `user` when a loaded user hive answered, `service` when only SYSTEM's own hive had the values.
    pub source: String,
}

impl SystemProxySettings {
    pub fn is_on(&self) -> bool {
        self.enable != 0 && !self.server.trim().is_empty()
    }
}

/// Read the proxy of the logged-on user; falls back to the service account's own hive.
pub fn read() -> Option<SystemProxySettings> {
    for subkey in user_hives() {
        if let Some(found) = read_under(&subkey, "user") {
            return Some(found);
        }
    }
    read_own_hive()
}

/// The service account's own WinINET settings — the honest fallback when no user hive is loaded.
pub fn read_own_hive() -> Option<SystemProxySettings> {
    let key = open(HKEY_CURRENT_USER, "", KEY_READ)?;
    let settings = read_values(key, "service");
    // SAFETY: the handle is live and owned by this call.
    unsafe {
        RegCloseKey(key);
    }
    settings
}

/// `Some` only when the key exists and carries at least `ProxyEnable`; a profile with no Internet Settings
/// key is skipped rather than reported as "proxy off" (that would be a guess about a different user).
fn read_under(sid: &str, source: &str) -> Option<SystemProxySettings> {
    let key = open(HKEY_USERS, sid, KEY_READ)?;
    let settings = read_values(key, source);
    // SAFETY: the handle is live and owned by this call.
    unsafe {
        RegCloseKey(key);
    }
    settings
}

fn read_values(key: HKEY, source: &str) -> Option<SystemProxySettings> {
    let internet = open(key, INTERNET_SETTINGS, KEY_READ)?;
    let enable = read_dword(internet, "ProxyEnable")?;
    let server = read_string(internet, "ProxyServer").unwrap_or_default();
    let auto_config_url = read_string(internet, "AutoConfigURL").unwrap_or_default();
    // SAFETY: the handle is live and owned by this call.
    unsafe {
        RegCloseKey(internet);
    }
    Some(SystemProxySettings { enable, server, auto_config_url, source: source.to_string() })
}

/// Loaded interactive user hives, `S-1-5-21-*`, never the `_Classes` companions.
fn user_hives() -> Vec<String> {
    let Some(root) = open_handle(HKEY_USERS) else { return Vec::new() };
    let mut out = Vec::new();
    let mut index = 0u32;
    loop {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: `name` holds `len` u16s; every other out-parameter is null by contract.
        let status = unsafe {
            RegEnumKeyExW(root, index, name.as_mut_ptr(), &mut len, std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut())
        };
        if status != 0 {
            break;
        }
        let sid: String = String::from_utf16_lossy(&name[..len as usize]);
        if sid.starts_with("S-1-5-21-") && !sid.ends_with("_Classes") {
            out.push(sid);
        }
        index += 1;
        if index > 64 {
            break;
        }
    }
    // SAFETY: the handle is live and owned by this call.
    unsafe {
        RegCloseKey(root);
    }
    out
}

fn open(root: HKEY, subkey: &str, sam: u32) -> Option<HKEY> {
    let path = if subkey.is_empty() { None } else { Some(wide_str(subkey)) };
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: `path` (when present) is NUL-terminated and outlives the call.
    let status = unsafe {
        RegOpenKeyExW(root, path.as_ref().map_or(std::ptr::null(), |value| value.as_ptr()), 0, sam, &mut key)
    };
    if status != 0 || key.is_null() {
        return None;
    }
    Some(key)
}

fn open_handle(root: HKEY) -> Option<HKEY> {
    let mut key: HKEY = std::ptr::null_mut();
    // SAFETY: no subkey is requested; `key` receives the handle.
    let status = unsafe { RegOpenKeyExW(root, std::ptr::null(), 0, KEY_READ, &mut key) };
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
    if status != 0 || ty != REG_SZ {
        return None;
    }
    let end = buffer.iter().position(|c| *c == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reading_the_service_hive_never_panics() {
        // The value itself depends on the machine; the contract is "a definite answer or None".
        let found = read_own_hive();
        if let Some(settings) = found {
            assert!(["user", "service"].contains(&settings.source.as_str()));
            assert!(settings.enable >= 0);
        }
    }

    #[test]
    fn an_enabled_proxy_needs_a_server_string() {
        let off = SystemProxySettings { enable: 0, server: "127.0.0.1:1".into(), ..Default::default() };
        let on = SystemProxySettings { enable: 1, server: "127.0.0.1:1".into(), ..Default::default() };
        let empty = SystemProxySettings { enable: 1, server: String::new(), ..Default::default() };
        assert!(!off.is_on());
        assert!(on.is_on());
        assert!(!empty.is_on());
    }
}
