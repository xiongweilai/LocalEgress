//! Flush the OS resolver cache after agent-compat settings change.
//!
//! Turning the compat mode on can leave a stale `198.18.x.x` fake-ip cached for the domain, so the verify
//! step would still read a fake address even after the new config is live. `ipconfig /flushdns` clears it.
//! The call is fire-and-forget on Windows; on other platforms it is a no-op. No shell is involved: the
//! argument vector is passed straight to `ipconfig.exe`, and a hidden window prevents a flashed black box.

#[cfg(windows)]
pub fn flush_cache() -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    Command::new("ipconfig.exe")
        .arg("/flushdns")
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|err| format!("ipconfig.exe could not be started: {err}"))?;
    Ok(())
}

#[cfg(not(windows))]
pub fn flush_cache() -> Result<(), String> {
    Ok(())
}
