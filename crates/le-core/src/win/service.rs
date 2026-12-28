//! Read-only service status through the SCM (`OpenSCManagerW` / `QueryServiceStatusEx`).
//!
//! Contract §3 (`service` field) and §10: the shipped build ran `Get-Service LocalEgress` and parsed the
//! localized string. This asks the SCM directly, which also works from a session where the PowerShell
//! module path is broken.

use std::fmt;
use std::time::{Duration, Instant};

use windows_sys::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatusEx, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_STATUS_PROCESS_INFO, SERVICE_CONTINUE_PENDING, SERVICE_PAUSED,
    SERVICE_PAUSE_PENDING, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_START_PENDING, SERVICE_STOP_PENDING, SERVICE_STOPPED, SERVICE_STATUS_PROCESS,
    StartServiceW,
};

use super::{wide_str, WinError};

/// `ERROR_SERVICE_DOES_NOT_EXIST`.
const ERROR_SERVICE_DOES_NOT_EXIST: u32 = 1060;
/// `ERROR_ACCESS_DENIED`: the caller is not elevated and cannot start the service. The caller decides
/// whether to fall back to an elevated helper.
const ERROR_ACCESS_DENIED: u32 = 5;

/// The states the SCM reports, in the vocabulary of `Get-Service`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceState {
    NotInstalled,
    Stopped,
    StartPending,
    StopPending,
    Running,
    ContinuePending,
    PausePending,
    Paused,
    Unknown(u32),
}

impl ServiceState {
    pub fn from_current_state(state: u32) -> Self {
        match state {
            SERVICE_STOPPED => Self::Stopped,
            SERVICE_START_PENDING => Self::StartPending,
            SERVICE_STOP_PENDING => Self::StopPending,
            SERVICE_RUNNING => Self::Running,
            SERVICE_CONTINUE_PENDING => Self::ContinuePending,
            SERVICE_PAUSE_PENDING => Self::PausePending,
            SERVICE_PAUSED => Self::Paused,
            other => Self::Unknown(other),
        }
    }

    /// The text stored in `status.json` / shown by the GUI.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "NotInstalled",
            Self::Stopped => "Stopped",
            Self::StartPending => "StartPending",
            Self::StopPending => "StopPending",
            Self::Running => "Running",
            Self::ContinuePending => "ContinuePending",
            Self::PausePending => "PausePending",
            Self::Paused => "Paused",
            Self::Unknown(_) => "Unknown",
        }
    }

    pub fn is_running(self) -> bool {
        self == Self::Running
    }

    /// Whether a transition is in flight and the answer will change shortly.
    pub fn is_transitional(self) -> bool {
        matches!(self, Self::StartPending | Self::StopPending | Self::ContinuePending | Self::PausePending)
    }
}

impl fmt::Display for ServiceState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown(code) => write!(f, "Unknown({code})"),
            other => f.write_str(other.as_str()),
        }
    }
}

/// An SCM handle that closes itself.
struct ScHandle(SC_HANDLE);

impl Drop for ScHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle came from an Open call and is closed exactly once.
            unsafe { CloseServiceHandle(self.0) };
        }
    }
}

/// Query one service's current state. `None` maps to [`ServiceState::NotInstalled`], never an error, because
/// "the service is not installed" is a normal answer for a portable build.
pub fn query(name: &str) -> Result<ServiceState, WinError> {
    let target = name.trim();
    if target.is_empty() {
        return Err(WinError::new(0, "service name is empty"));
    }
    let name_wide = wide_str(target);

    // SAFETY: null machine/database names mean the local SCM; the returned handle is owned by `manager`.
    let manager = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
    if manager.is_null() {
        return Err(WinError::last("OpenSCManagerW(local)"));
    }
    let manager = ScHandle(manager);

    // SAFETY: `manager` is a live SCM handle and `name_wide` is NUL-terminated.
    let service = unsafe { OpenServiceW(manager.0, name_wide.as_ptr(), SERVICE_QUERY_STATUS) };
    if service.is_null() {
        let err = WinError::last(format!("OpenServiceW({target})"));
        if err.code() == ERROR_SERVICE_DOES_NOT_EXIST {
            return Ok(ServiceState::NotInstalled);
        }
        return Err(err);
    }
    let service = ScHandle(service);

    // SAFETY: SERVICE_STATUS_PROCESS is plain old data; all-zero is a valid initial value.
    let mut status: SERVICE_STATUS_PROCESS = unsafe { std::mem::zeroed() };
    let mut needed: u32 = 0;
    let size = std::mem::size_of::<SERVICE_STATUS_PROCESS>() as u32;
    let buffer = (&mut status as *mut SERVICE_STATUS_PROCESS).cast::<u8>();
    // SAFETY: the buffer is valid for `size` bytes and `needed` receives the real size.
    let ok = unsafe { QueryServiceStatusEx(service.0, SC_STATUS_PROCESS_INFO, buffer, size, &mut needed) };
    if ok == 0 {
        return Err(WinError::last(format!("QueryServiceStatusEx({target})")));
    }
    Ok(ServiceState::from_current_state(status.dwCurrentState))
}

/// Start the named service through the SCM.
///
/// The direct call succeeds only when the caller is already elevated (or has the right to start the service).
/// A denied call carries [`ERROR_ACCESS_DENIED`] in [`WinError::code`] so the GUI can hand the action to an
/// elevated helper instead of failing the user with a raw SCM message. A missing service reports 1060 the
/// same way [`query`] does, rather than crashing on the absent handle.
pub fn start(name: &str) -> Result<(), WinError> {
    let target = name.trim();
    if target.is_empty() {
        return Err(WinError::new(0, "service name is empty"));
    }
    let name_wide = wide_str(target);

    // SAFETY: null machine/database names mean the local SCM; the returned handle is owned by `manager`.
    let manager = unsafe { OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT) };
    if manager.is_null() {
        return Err(WinError::last("OpenSCManagerW(local)"));
    }
    let manager = ScHandle(manager);

    // SAFETY: `manager` is a live SCM handle and `name_wide` is NUL-terminated.
    let service = unsafe { OpenServiceW(manager.0, name_wide.as_ptr(), SERVICE_START) };
    if service.is_null() {
        let err = WinError::last(format!("OpenServiceW({target})"));
        if err.code() == ERROR_SERVICE_DOES_NOT_EXIST {
            return Err(WinError::new(1060, format!("service {target} not installed")));
        }
        return Err(err);
    }
    let service = ScHandle(service);

    // SAFETY: the service takes no start arguments; the null arg vector is valid for `StartServiceW`.
    let started = unsafe { StartServiceW(service.0, 0, std::ptr::null()) };
    if started == 0 {
        return Err(WinError::last(format!("StartServiceW({target})")));
    }
    Ok(())
}

/// `ERROR_ACCESS_DENIED` code exposed so a caller can tell "need elevation" apart from a real failure.
pub const ACCESS_DENIED: u32 = ERROR_ACCESS_DENIED;

/// Poll the SCM until the service reports `Running`, or the deadline passes.
///
/// `StartServiceW` only *asks*: it returns while the service is still `StartPending`, and a service that dies
/// in its own startup leaves the SCM at `Stopped`. A caller that reports success right after `start()` is
/// therefore reporting a request, not a running service. The returned state is the last one observed, so a
/// timeout can name what the machine actually said.
pub fn wait_running(name: &str, timeout: Duration) -> Result<ServiceState, WinError> {
    let deadline = Instant::now() + timeout;
    let mut last = query(name)?;
    while last != ServiceState::Running && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(250).min(timeout));
        last = query(name)?;
    }
    Ok(last)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_map_one_to_one_and_render() {
        assert_eq!(ServiceState::from_current_state(SERVICE_RUNNING), ServiceState::Running);
        assert_eq!(ServiceState::from_current_state(SERVICE_STOPPED), ServiceState::Stopped);
        assert_eq!(ServiceState::from_current_state(42), ServiceState::Unknown(42));
        assert_eq!(ServiceState::Unknown(42).to_string(), "Unknown(42)");
        assert_eq!(ServiceState::Running.to_string(), "Running");
        assert!(ServiceState::Running.is_running());
        assert!(!ServiceState::Stopped.is_running());
        assert!(ServiceState::StartPending.is_transitional());
        assert!(!ServiceState::Paused.is_transitional());
        assert_eq!(ServiceState::NotInstalled.as_str(), "NotInstalled");
    }

    #[test]
    fn a_service_that_does_not_exist_is_reported_as_not_installed() {
        // Read-only query of a name that is certainly absent.
        assert_eq!(
            query("LocalEgress-R2-Definitely-Not-Installed").expect("SCM reachable"),
            ServiceState::NotInstalled
        );
    }

    #[test]
    fn an_empty_name_is_rejected_without_touching_the_scm() {
        assert!(query("   ").is_err());
    }
}
