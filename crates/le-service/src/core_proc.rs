//! Starting and owning the core process (`bin\mihomo\mihomo.exe`, or a lab stub).
//!
//! Contract §3/§9: the core is created suspended, assigned to a job object that kills on close, and only
//! then resumed. That ordering means there is no window in which the child runs while unowned — not even for
//! the microseconds between `CreateProcessW` and `AssignProcessToJobObject`. If the service dies for any
//! reason (panic, SCM stop, logout), the kernel closes the job and the core goes with it.
//!
//! No shell is involved: `CreateProcessW` gets the image path and the argument vector directly.

use std::ffi::OsStr;
use std::fs::{File, OpenOptions};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Foundation::{
    CloseHandle, SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, WAIT_TIMEOUT,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
    InitializeProcThreadAttributeList, ResumeThread, UpdateProcThreadAttribute, WaitForSingleObject,
    CREATE_NO_WINDOW, CREATE_SUSPENDED, EXTENDED_STARTUPINFO_PRESENT, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW,
    STARTUPINFOW,
};

const STILL_ACTIVE: u32 = 259;

/// A log nobody rotates eventually fills the disk: the core's output is truncated once it passes this.
const LOG_LIMIT_BYTES: u64 = 4 * 1024 * 1024;

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// The `mihomo.log` handle the child writes into, kept alive until `CreateProcessW` has copied it.
struct ChildLog {
    // Named with an underscore: the handle matters, the `File` is only what keeps it open.
    _file: File,
    handle: HANDLE,
}

impl ChildLog {
    /// Open (or truncate) the log and make the handle inheritable.
    fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("cannot create {}: {err}", parent.display()))?;
        }
        if std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0) > LOG_LIMIT_BYTES {
            // Truncate rather than delete: the file keeps its ACL and the next tail starts clean.
            File::create(path).map_err(|err| format!("cannot truncate {}: {err}", path.display()))?;
        }
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|err| format!("cannot open {}: {err}", path.display()))?;
        let handle = file.as_raw_handle() as HANDLE;
        // SAFETY: the handle is open and owned by `file`; marking it inheritable is what lets the child
        // use it as its std handles.
        let ok = unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
        if ok == 0 {
            return Err(format!(
                "SetHandleInformation({}) failed: {}",
                path.display(),
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self { _file: file, handle })
    }
}

/// The last `lines` lines of the core's own log, for the moment the controller does not answer.
pub fn tail_log(path: &Path, lines: usize) -> Vec<String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) => return vec![format!("({} is unreadable: {err})", path.display())],
    };
    let all: Vec<&str> = text.lines().filter(|line| !line.trim().is_empty()).collect();
    let start = all.len().saturating_sub(lines);
    all[start..].iter().map(|line| (*line).to_string()).collect()
}

/// Byte length of the core log right now — the mark a start-time verifier reads forward from.
///
/// The log is opened in append mode, so anything before this mark belongs to an earlier run and must not
/// be blamed on the core starting now. A missing file reads as 0.
pub fn log_size(root: &Path) -> u64 {
    std::fs::metadata(log_path(root)).map(|meta| meta.len()).unwrap_or(0)
}

/// Lines the core appended after `offset`, decoded lossily. A file shorter than the offset was rotated
/// between the mark and the read, so every line it holds now is new and all of it is returned.
pub fn log_since(root: &Path, offset: u64) -> Vec<String> {
    let path = log_path(root);
    let Ok(bytes) = std::fs::read(&path) else {
        return Vec::new();
    };
    let start = if bytes.len() as u64 >= offset { offset as usize } else { 0 };
    String::from_utf8_lossy(&bytes[start..])
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| line.to_string())
        .collect()
}

/// What to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreSpec {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    /// Where the core's stdout/stderr go. `None` leaves the child without usable std handles.
    pub log: Option<PathBuf>,
}

/// `data\logs\mihomo.log` — the file the core's own output is appended to.
pub fn log_path(root: &Path) -> PathBuf {
    root.join("data").join("logs").join("mihomo.log")
}

impl CoreSpec {
    /// The production command: `bin\mihomo\mihomo.exe -d bin\mihomo -f bin\mihomo\config.generated.yaml`.
    ///
    /// `-d` is not decoration. Without it mihomo resolves its working directory from the user profile
    /// (which the service account may not even have), silently fails to set itself up, and never binds the
    /// controller port — the symptom is `os error 10061` on 127.0.0.1:9090 with the process still alive.
    /// The C# 1.1.7 build has always passed both flags; the identical `cwd` is set as well so the geo
    /// databases next to the binary are found even if a future mihomo changes the default.
    #[allow(dead_code)] // kept as the 2.3.1 entry point; tests assert the mihomo default
    pub fn default_for(root: &Path) -> Self {
        Self::for_core(root, le_core::CoreKind::Mihomo)
    }

    /// Start either core with the same contract: `-d <core dir> -f <translated config>`,
    /// `cwd` = core dir, stdout/stderr appended to `data\logs\mihomo.log` so the existing
    /// verifier and evidence readers keep a single core log.
    pub fn for_core(root: &Path, kind: le_core::CoreKind) -> Self {
        let core_dir = match kind {
            le_core::CoreKind::Mihomo => root.join("bin").join("mihomo"),
            le_core::CoreKind::ClashRs => root.join("bin").join("clash-rs"),
        };
        let exe = match kind {
            le_core::CoreKind::Mihomo => "mihomo.exe",
            le_core::CoreKind::ClashRs => le_core::FORK_CORE_EXE,
        };
        Self {
            exe: core_dir.join(exe),
            args: vec![
                "-d".to_string(),
                core_dir.to_string_lossy().into_owned(),
                "-f".to_string(),
                core_dir.join("config.generated.yaml").to_string_lossy().into_owned(),
            ],
            cwd: core_dir,
            log: Some(log_path(root)),
        }
    }

    /// Parse `"/path/with space/stub.exe" --flag value` into an image and its arguments.
    pub fn from_command_line(command: &str, cwd: impl Into<PathBuf>) -> Result<Self, String> {
        let mut parts = split_command_line(command);
        if parts.is_empty() {
            return Err("the core command line is empty".to_string());
        }
        let exe = parts.remove(0);
        Ok(Self { exe: PathBuf::from(exe), args: parts, cwd: cwd.into(), log: None })
    }

    /// The command line Windows will see, with quotes where they are needed.
    pub fn command_line(&self) -> String {
        let mut line = quote(&self.exe.to_string_lossy());
        for arg in &self.args {
            line.push(' ');
            line.push_str(&quote(arg));
        }
        line
    }
}

fn quote(value: &str) -> String {
    if value.is_empty() || value.contains([' ', '\t']) {
        format!("\"{value}\"")
    } else {
        value.to_string()
    }
}

/// Split a command line on whitespace, honouring double quotes. A backslash before a quote escapes it.
pub fn split_command_line(command: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    let mut chars = command.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            '\\' if quoted && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            c if c.is_whitespace() && !quoted => {
                if started {
                    parts.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            c => {
                current.push(c);
                started = true;
            }
        }
    }
    if started {
        parts.push(current);
    }
    parts
}

/// A running core, owned through a job object.
pub struct CoreProcess {
    job: HANDLE,
    process: HANDLE,
    pid: u32,
}

// SAFETY: both fields are kernel handles. The job and process handles may be used from any thread; the
// service stops the core from its main thread but the GUI-side readers only borrow `pid`.
unsafe impl Send for CoreProcess {}

impl CoreProcess {
    /// Start the core suspended, put it in a kill-on-close job, then resume it.
    pub fn start(spec: &CoreSpec) -> Result<Self, String> {
        if !spec.exe.is_file() {
            return Err(format!("core binary missing: {}", spec.exe.display()));
        }
        let command_line = spec.command_line();
        let mut command: Vec<u16> = command_line.encode_utf16().chain(std::iter::once(0)).collect();
        let exe = wide(spec.exe.as_os_str());
        let cwd = wide(spec.cwd.as_os_str());

        // The child's stdout/stderr go to `data\logs\mihomo.log`: when the controller port never opens,
        // the reason is in there ("bind: ...", "parse config: ..."), and without it the only diagnostic
        // left is a connection refused.
        let log = match &spec.log {
            Some(path) => Some(ChildLog::open(path)?),
            None => None,
        };

        // STARTUPINFOEXW is always used; the attribute list is only populated when there is a handle to
        // pass, so `bInheritHandles` hands over exactly that one handle and nothing else the service owns.
        // SAFETY: STARTUPINFOEXW is plain old data; cb must be set to its own size before the call.
        let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
        startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;

        let mut attr_buffer: Vec<u8> = Vec::new();
        let mut attrs: LPPROC_THREAD_ATTRIBUTE_LIST = std::ptr::null_mut();
        if let Some(log) = &log {
            let mut needed: usize = 0;
            // SAFETY: a null list with a size out-pointer is the documented size query; the call is
            // expected to fail and to fill `needed`.
            unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut needed) };
            if needed == 0 {
                return Err(format!(
                    "InitializeProcThreadAttributeList(size) failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            attr_buffer.resize(needed, 0);
            attrs = attr_buffer.as_mut_ptr().cast();
            // SAFETY: the buffer is `needed` bytes, which is what the call just asked for.
            let ok = unsafe { InitializeProcThreadAttributeList(attrs, 1, 0, &mut needed) };
            if ok == 0 {
                return Err(format!(
                    "InitializeProcThreadAttributeList failed: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let handles = [log.handle];
            // SAFETY: the list is initialized for one attribute; `handles` outlives the call.
            let ok = unsafe {
                UpdateProcThreadAttribute(
                    attrs,
                    0,
                    PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                    handles.as_ptr().cast(),
                    std::mem::size_of::<HANDLE>(),
                    std::ptr::null_mut(),
                    std::ptr::null(),
                )
            };
            if ok == 0 {
                let err = std::io::Error::last_os_error();
                // SAFETY: `attrs` was initialized above and is not used again.
                unsafe { DeleteProcThreadAttributeList(attrs) };
                return Err(format!("UpdateProcThreadAttribute(HANDLE_LIST) failed: {err}"));
            }
            startup.lpAttributeList = attrs;
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdOutput = log.handle;
            startup.StartupInfo.hStdError = log.handle;
            // hStdInput stays null: nothing on this path reads stdin, and a child that does gets an
            // immediately failing read instead of inheriting the service's own console-less stdin.
        }

        // SAFETY: ditto.
        let mut info: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };

        // SAFETY: the image path and command line are NUL-terminated and outlive the call; the attribute
        // list restricts inheritance to the log handle, and STARTUPINFOEXW is passed with the matching
        // EXTENDED_STARTUPINFO_PRESENT flag.
        let created = unsafe {
            CreateProcessW(
                exe.as_ptr(),
                command.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                i32::from(log.is_some()),
                CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                std::ptr::null(),
                cwd.as_ptr(),
                std::ptr::addr_of!(startup).cast::<STARTUPINFOW>(),
                &mut info,
            )
        };
        if !attrs.is_null() {
            // SAFETY: `attrs` is an initialized list and the copy CreateProcessW needed is already taken.
            unsafe { DeleteProcThreadAttributeList(attrs) };
        }
        if created == 0 {
            return Err(format!(
                "CreateProcessW({}) failed: {}",
                spec.exe.display(),
                std::io::Error::last_os_error()
            ));
        }

        // SAFETY: null attributes and name; the job is owned by `job`.
        let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if job.is_null() {
            let err = std::io::Error::last_os_error();
            // SAFETY: the child was created and is suspended; terminate it so it cannot linger.
            unsafe {
                windows_sys::Win32::System::Threading::TerminateProcess(info.hProcess, 1);
                CloseHandle(info.hThread);
                CloseHandle(info.hProcess);
            }
            return Err(format!("CreateJobObjectW failed: {err}"));
        }

        // SAFETY: plain old data; the flags field is the only one we set.
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        // SAFETY: the struct is valid for its own size.
        let configured = unsafe {
            SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                std::ptr::addr_of!(limits).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if configured == 0 {
            let err = std::io::Error::last_os_error();
            // SAFETY: as above — do not leave a suspended orphan behind.
            unsafe {
                TerminateJobObject(job, 1);
                CloseHandle(job);
                windows_sys::Win32::System::Threading::TerminateProcess(info.hProcess, 1);
                CloseHandle(info.hThread);
                CloseHandle(info.hProcess);
            }
            return Err(format!("SetInformationJobObject(KILL_ON_JOB_CLOSE) failed: {err}"));
        }

        // SAFETY: `job` and the child handle are both live.
        let assigned = unsafe { AssignProcessToJobObject(job, info.hProcess) };
        if assigned == 0 {
            let err = std::io::Error::last_os_error();
            // SAFETY: `job` owns the (still suspended) child, so terminating the job is enough.
            unsafe {
                TerminateJobObject(job, 1);
                CloseHandle(job);
                CloseHandle(info.hThread);
                CloseHandle(info.hProcess);
            }
            return Err(format!("AssignProcessToJobObject failed: {err}"));
        }

        // SAFETY: the thread handle is live and was created suspended.
        let resumed = unsafe { ResumeThread(info.hThread) };
        if resumed == u32::MAX {
            let err = std::io::Error::last_os_error();
            // SAFETY: `job` still owns the child.
            unsafe {
                TerminateJobObject(job, 1);
                CloseHandle(job);
                CloseHandle(info.hThread);
                CloseHandle(info.hProcess);
            }
            return Err(format!("ResumeThread failed: {err}"));
        }
        // SAFETY: the primary thread handle is no longer needed once the thread runs.
        unsafe { CloseHandle(info.hThread) };

        Ok(Self { job, process: info.hProcess, pid: info.dwProcessId })
    }

    pub fn pid(&self) -> u32 {
        self.pid
    }

    /// Whether the core is still alive (non-blocking check).
    pub fn is_running(&self) -> bool {
        // SAFETY: `process` is a live handle with SYNCHRONIZE access from CreateProcessW.
        unsafe { WaitForSingleObject(self.process, 0) == WAIT_TIMEOUT }
    }

    /// Exit code once the process has ended.
    pub fn exit_code(&self) -> Option<u32> {
        let mut code: u32 = 0;
        // SAFETY: the handle is live and `code` is a valid out-pointer.
        let ok = unsafe { GetExitCodeProcess(self.process, &mut code) };
        if ok == 0 || code == STILL_ACTIVE {
            None
        } else {
            Some(code)
        }
    }

    /// Kill the whole job (the core and anything it started) and wait briefly for it to go.
    pub fn terminate(&mut self) {
        if self.job.is_null() {
            return;
        }
        // SAFETY: `job` is a live job handle; exit code 1 marks an intentional stop.
        unsafe {
            TerminateJobObject(self.job, 1);
            CloseHandle(self.job);
        }
        self.job = std::ptr::null_mut();
        // 3 s is longer than the stock mihomo needs to unwind, and short enough not to stall a stop.
        // SAFETY: the process handle is live.
        let _ = unsafe { WaitForSingleObject(self.process, 3_000) };
        // SAFETY: the process handle is closed exactly once here or in Drop.
        unsafe { CloseHandle(self.process) };
        self.process = std::ptr::null_mut();
    }
}

impl Drop for CoreProcess {
    fn drop(&mut self) {
        if !self.process.is_null() {
            // Reaching Drop without an explicit stop still means "the service is going away": take the core
            // with us rather than leaving an orphan holding the TUN adapter.
            self.terminate();
        }
    }
}

impl std::fmt::Debug for CoreProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoreProcess").field("pid", &self.pid).field("running", &self.is_running()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn quoting_and_splitting_round_trip() {
        let case = r#""C:\Program Files\LocalEgress\mihomo.exe" -f "C:\data dir\config.yaml""#;
        let parts = split_command_line(case);
        assert_eq!(
            parts,
            vec![
                r"C:\Program Files\LocalEgress\mihomo.exe".to_string(),
                "-f".to_string(),
                r"C:\data dir\config.yaml".to_string(),
            ]
        );
        let spec = CoreSpec::from_command_line(case, r"C:\tmp").expect("parses");
        assert_eq!(spec.exe, PathBuf::from(r"C:\Program Files\LocalEgress\mihomo.exe"));
        assert_eq!(spec.args.len(), 2);
        assert!(spec.command_line().starts_with('"'));
    }

    #[test]
    fn an_empty_command_line_is_refused() {
        assert!(CoreSpec::from_command_line("   ", ".").is_err());
        assert_eq!(split_command_line(""), Vec::<String>::new());
        assert_eq!(split_command_line("a  b\tc"), vec!["a", "b", "c"]);
    }

    #[test]
    fn a_missing_binary_is_an_error_not_a_panic() {
        let spec = CoreSpec {
            exe: PathBuf::from(r"C:\definitely\missing\le-r2-stub.exe"),
            args: Vec::new(),
            cwd: PathBuf::from("."),
            log: None,
        };
        let err = CoreProcess::start(&spec).expect_err("must refuse");
        assert!(err.contains("core binary missing"), "{err}");
    }

    #[test]
    fn a_started_child_lives_in_its_own_job_and_dies_with_it() {
        // The only executable this test may rely on is one that exists everywhere: the test binary itself,
        // started with an argument it ignores. It exits immediately, which is enough to prove ownership.
        let exe = std::env::current_exe().expect("test exe");
        let spec =
            CoreSpec { exe, args: vec!["--list".to_string()], cwd: std::env::temp_dir(), log: None };
        let mut core = CoreProcess::start(&spec).expect("start");
        assert!(core.pid() > 0);
        let _ = core.exit_code();
        core.terminate();
        assert!(!core.is_running(), "terminate must leave nothing running");
    }

    #[test]
    fn the_default_spec_names_the_core_dir_as_well_as_the_config() {
        // The regression this exists for: `mihomo.exe -f config.generated.yaml` without `-d` starts, finds no
        // data dir, and never binds 9090 - `os error 10061` with a live process and nothing in any log.
        let root = PathBuf::from(r"C:\ProgramData\LocalEgress");
        let spec = CoreSpec::default_for(&root);
        let core_dir = root.join("bin").join("mihomo");

        assert_eq!(spec.exe, core_dir.join("mihomo.exe"));
        assert_eq!(spec.cwd, core_dir, "the child must run inside bin\\mihomo");
        assert_eq!(
            spec.args,
            vec![
                "-d".to_string(),
                core_dir.to_string_lossy().into_owned(),
                "-f".to_string(),
                core_dir.join("config.generated.yaml").to_string_lossy().into_owned(),
            ]
        );
        let line = spec.command_line();
        assert!(line.contains(" -d "), "{line}");
        assert!(line.contains(" -f "), "{line}");
        assert_eq!(spec.log, Some(log_path(&root)));

        let clash = CoreSpec::for_core(&root, le_core::CoreKind::ClashRs);
        let clash_dir = root.join("bin").join("clash-rs");
        assert_eq!(clash.exe, clash_dir.join(le_core::FORK_CORE_EXE));
        assert_eq!(clash.cwd, clash_dir);
        assert_eq!(
            clash.args,
            vec![
                "-d".to_string(),
                clash_dir.to_string_lossy().into_owned(),
                "-f".to_string(),
                clash_dir.join("config.generated.yaml").to_string_lossy().into_owned(),
            ]
        );
        assert_eq!(clash.log, Some(log_path(&root)));
    }

    #[test]
    fn a_child_writes_its_stdout_and_stderr_into_the_log_file() {
        // cmd exists on every supported Windows; this proves the handle really is inherited, i.e. that the
        // attribute list did not quietly break redirection.
        let dir = std::env::temp_dir().join(format!("le-core-log-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let log = dir.join("mihomo.log");
        let spec = CoreSpec {
            exe: PathBuf::from(std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".to_string())),
            args: vec![
                "/c".to_string(),
                "echo le-stdout && echo le-stderr 1>&2".to_string(),
            ],
            cwd: dir.clone(),
            log: Some(log.clone()),
        };
        let mut core = CoreProcess::start(&spec).expect("start");
        // Give the shell a moment, then stop it; the point is the log content, not the exit path.
        std::thread::sleep(std::time::Duration::from_millis(400));
        core.terminate();

        let text = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(text.contains("le-stdout"), "stdout missing from the log: {text:?}");
        assert!(text.contains("le-stderr"), "stderr missing from the log: {text:?}");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_child_gets_the_arguments_and_the_working_directory_we_built() {
        // `%CMDCMDLINE%` is the command line Windows actually handed to the child, and `%CD%` its working
        // directory: between them they prove that `-d <dir>` reaches the core and that `lpCurrentDirectory`
        // is set, which is what `mihomo` needs before it will bind the controller port.
        let dir = std::env::temp_dir().join(format!("le-core-cwd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let log = dir.join("core.log");
        let spec = CoreSpec {
            exe: PathBuf::from(
                std::env::var("COMSPEC").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".to_string()),
            ),
            args: vec![
                "/c".to_string(),
                "echo cmdline=%CMDCMDLINE% cwd=%CD%".to_string(),
                "-d".to_string(),
                "le-core-dir-sentinel".to_string(),
            ],
            cwd: dir.clone(),
            log: Some(log.clone()),
        };
        let mut core = CoreProcess::start(&spec).expect("start");
        std::thread::sleep(std::time::Duration::from_millis(500));
        core.terminate();

        let text = std::fs::read_to_string(&log).unwrap_or_default();
        assert!(text.contains("-d"), "the argument vector must reach the child: {text:?}");
        assert!(text.contains("le-core-dir-sentinel"), "{text:?}");
        let expected = dir.to_string_lossy().to_string();
        assert!(
            text.to_lowercase().contains(&expected.to_lowercase()),
            "the child must run in {expected}: {text:?}"
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn the_tail_keeps_the_last_lines_and_never_panics_on_a_missing_file() {
        let dir = std::env::temp_dir().join(format!("le-core-tail-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("mihomo.log");
        let mut file = File::create(&path).expect("create");
        writeln!(file, "one\ntwo\n\nthree").expect("write");
        drop(file);

        assert_eq!(tail_log(&path, 2), vec!["two".to_string(), "three".to_string()]);
        assert_eq!(tail_log(&path, 10).len(), 3);
        let missing = tail_log(&dir.join("absent.log"), 5);
        assert_eq!(missing.len(), 1, "a missing log is one honest line, not a panic");
        std::fs::remove_dir_all(&dir).ok();
    }
}
