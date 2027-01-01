//! Native Windows layer — the R2 replacement for every `netstat`, `route print`, `sc query` and
//! `netsh` call the shipped PowerShell build makes.
//!
//! Two rules hold across this module:
//!
//! 1. **Nothing here spawns a process.** Enumeration goes straight to `iphlpapi`/`kernel32`, so the hot
//!    path contains no PowerShell launch at all — not "cached", not "rate limited", absent.
//! 2. **Everything that can touch machine state validates in safe Rust first.** `route::add_default`,
//!    `route::delete_default` and `firewall::ensure_hotspot_rules` refuse bad input before the first
//!    syscall, so the tests can prove the refusals on a machine they never modify.
//!
//! Every handle is wrapped in a `Drop` type in the module that owns it; no function here returns a raw
//! `HANDLE` to a caller.

use std::ffi::OsStr;
use std::fmt;
use std::os::windows::ffi::OsStrExt;

use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::System::Diagnostics::Debug::{
    FormatMessageW, FORMAT_MESSAGE_FROM_SYSTEM, FORMAT_MESSAGE_IGNORE_INSERTS,
};

pub mod acl;
pub mod adapter;
pub mod dns_guard;
pub mod dns_policy;
pub mod firewall;
pub mod ipv6_guard;
pub mod listeners;
pub mod mutex;
pub mod netinfo;
pub mod pregate;
pub mod process;
pub mod route;
pub mod service;
pub mod system_proxy;

/// A Win32 failure: the numeric code, what we were doing, and the system text for the code.
#[derive(Clone, PartialEq, Eq)]
pub struct WinError {
    code: u32,
    context: String,
}

impl WinError {
    pub fn new(code: u32, context: impl Into<String>) -> Self {
        Self { code, context: context.into() }
    }

    /// Capture `GetLastError` at the call site, which is the only moment it is still meaningful.
    pub fn last(context: impl Into<String>) -> Self {
        // SAFETY: GetLastError is thread-local and has no preconditions.
        Self::new(unsafe { GetLastError() }, context)
    }

    pub fn code(&self) -> u32 {
        self.code
    }

    pub fn context(&self) -> &str {
        &self.context
    }

    /// `FormatMessageW` text for the code, or `error <n>` when the system has none.
    pub fn system_message(&self) -> String {
        let mut buffer = [0u16; 512];
        // SAFETY: the buffer is valid for `buffer.len()` wide chars and we pass its true length.
        let written = unsafe {
            FormatMessageW(
                FORMAT_MESSAGE_FROM_SYSTEM | FORMAT_MESSAGE_IGNORE_INSERTS,
                std::ptr::null(),
                self.code,
                0,
                buffer.as_mut_ptr(),
                buffer.len() as u32,
                std::ptr::null(),
            )
        };
        if written == 0 {
            return format!("error {}", self.code);
        }
        // SAFETY: FormatMessageW wrote a NUL-terminated string into `buffer`.
        let text = unsafe { from_wide(buffer.as_ptr()) };
        text.trim().trim_end_matches('.').to_string()
    }
}

impl fmt::Display for WinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {} (0x{:08X})", self.context, self.system_message(), self.code)
    }
}

impl fmt::Debug for WinError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WinError {{ code: {}, context: {:?} }}", self.code, self.context)
    }
}

impl std::error::Error for WinError {}

/// NUL-terminated UTF-16 for a Win32 `PCWSTR` argument.
pub fn wide(value: &OsStr) -> Vec<u16> {
    value.encode_wide().chain(std::iter::once(0)).collect()
}

/// NUL-terminated UTF-16 for a string literal or a `String`.
pub fn wide_str(value: &str) -> Vec<u16> {
    wide(OsStr::new(value))
}

/// Read a NUL-terminated wide string. Returns an empty string for a null pointer, so a surprise from the API
/// can never turn into a crash; a missing terminator stops at a sane limit instead of running away.
///
/// # Safety
/// `ptr` must be null or point at a readable, NUL-terminated UTF-16 buffer.
pub unsafe fn from_wide(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    const LIMIT: usize = 32_768;
    let mut len = 0usize;
    // SAFETY: the caller guarantees a readable buffer; the loop stops at the terminator or LIMIT.
    unsafe {
        while len < LIMIT && *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
    }
}

/// Read a NUL-terminated ANSI string (`PSTR`), as `GetAdaptersAddresses` reports `AdapterName`.
///
/// The adapter name is a GUID in braces; it is pure ASCII on every machine this ships to. Invalid bytes are
/// replaced rather than dropped, so an odd OEM string can never make two adapters collide.
///
/// # Safety
/// `ptr` must be null or point at a readable, NUL-terminated byte buffer.
pub unsafe fn from_ansi(ptr: *const u8) -> String {
    if ptr.is_null() {
        return String::new();
    }
    const LIMIT: usize = 1024;
    let mut len = 0usize;
    // SAFETY: the caller guarantees a readable buffer; the loop stops at the terminator or LIMIT.
    unsafe {
        while len < LIMIT && *ptr.add(len) != 0 {
            len += 1;
        }
        String::from_utf8_lossy(std::slice::from_raw_parts(ptr, len)).into_owned()
    }
}

/// The four octets of an IPv4 address held in a `u32` in network byte order.
pub fn ipv4_from_network_order(value: u32) -> [u8; 4] {
    value.to_ne_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_is_nul_terminated_and_round_trips() {
        let buffer = wide_str("Ethernet");
        assert_eq!(*buffer.last().expect("terminator"), 0);
        assert_eq!(unsafe { from_wide(buffer.as_ptr()) }, "Ethernet");
        assert_eq!(unsafe { from_wide(std::ptr::null()) }, "", "a null pointer reads as empty");
    }

    #[test]
    fn network_order_octets_read_left_to_right() {
        // 127.0.0.1 as the API stores it: byte 0 is the first octet on the wire.
        let value = u32::from_ne_bytes([127, 0, 0, 1]);
        assert_eq!(ipv4_from_network_order(value), [127, 0, 0, 1]);
    }

    #[test]
    fn errors_carry_code_context_and_system_text() {
        let err = WinError::new(5, "OpenProcess");
        assert_eq!(err.code(), 5);
        assert_eq!(err.context(), "OpenProcess");
        let text = err.to_string();
        assert!(text.contains("OpenProcess"), "{text}");
        assert!(text.contains("0x00000005"), "{text}");
        assert!(!text.contains("0x00000000 00000005"), "the code is printed once");
    }
}
