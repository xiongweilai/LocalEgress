//! End-to-end checks against the real `LocalEgress.exe`, on a lab root under `%TEMP%`.
//!
//! The lab root is injected through `LOCALEGRESS_ROOT` on the child process, so nothing here reads or
//! writes `C:\ProgramData\LocalEgress`. The controller mock binds an ephemeral loopback port: the live
//! core owns 9090 on the reference machine.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::mpsc::{channel, Receiver};
use std::thread::{self, JoinHandle};

const BIN: &str = env!("CARGO_BIN_EXE_LocalEgress");

const FAKE_SECRET: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";
const FAKE_PUBLIC: &str = "203.0.113.45";
const FAKE_LAN: &str = "10.12.34.56";
const FAKE_USER_DIR: &str = concat!("C:", r"\Users\TestUser\AppData\Local\LocalEgress");

fn lab(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("le-r1-cli-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("lab root");
    dir
}

fn run(root: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("LOCALEGRESS_ROOT", root)
        .output()
        .expect("run the CLI")
}

fn write(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("parent directory");
    }
    fs::write(path, text).expect("write fixture");
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// A lab root carrying one of every sensitive sample the contract says must be masked.
fn sensitive_lab(tag: &str, controller_url: &str, controller_port: u16) -> PathBuf {
    let root = lab(tag);
    write(&root.join("VERSION"), "1.1.7\r\n");
    write(
        &root.join("data/status.json"),
        &format!(
            r#"{{
  "time": "2026-12-20T10:00:00",
  "upstream": true,
  "activeUpstream": "socks5 127.0.0.1:11808",
  "outboundInterface": "Ethernet",
  "leaseId": "af3f9239cc984d27ba3a618dc9345077",
  "leasePhase": "ACTIVE",
  "leaseOwner": "LocalEgress service",
  "recoveryBlocked": false,
  "recoveryBlockedReason": "",
  "controller": true,
  "hotspotProxy": "192.168.137.1:8899",
  "lastError": "dial tcp {FAKE_PUBLIC}:443 from {FAKE_LAN} failed while reading {FAKE_USER_DIR}"
}}"#
        ),
    );
    write(&root.join("data/state.json"), "{}");
    write(&root.join("data/state.last.json"), "{}");
    write(
        &root.join("data/controller.json"),
        &format!(
            r#"{{"url":"{controller_url}","secret":"{FAKE_SECRET}","port":{controller_port}}}"#
        ),
    );
    write(
        &root.join("data/logs/watcher.log"),
        &format!(
            "2026-12-20T10:00:00Z  controller secret={FAKE_SECRET}\r\n\
             2026-12-20T10:00:01Z  route 0.0.0.0/0 -> 192.168.137.1 via {FAKE_LAN}\r\n\
             2026-12-20T10:00:02Z  upstream {FAKE_PUBLIC}:443 profile {FAKE_USER_DIR}\r\n"
        ),
    );
    write(
        &root.join("data/logs/guard.log"),
        "2026-12-20T10:00:00Z  guard idle\r\n",
    );
    write(
        &root.join("data/logs/upstream-switch.log"),
        "2026-12-20T10:00:00Z  switch idle\r\n",
    );
    write(
        &root.join("bin/mihomo/config.generated.yaml"),
        &format!(
            "mixed-port: 7890\n\
             external-controller: 127.0.0.1:9090\n\
             secret: {FAKE_SECRET}\n\
             interface-name: Ethernet\n\
             bind-address: 192.168.137.1\n\
             tun:\n  enable: true\n"
        ),
    );
    root
}

fn read_zip(path: &Path) -> (Vec<String>, String) {
    let file = File::open(path).expect("bundle exists");
    let mut archive = zip::ZipArchive::new(file).expect("bundle is a zip");
    let mut names = Vec::new();
    let mut all = String::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).expect("zip entry");
        names.push(
            entry
                .name()
                .map(|name| name.to_string())
                .unwrap_or_else(|_| "<non-utf8-name>".to_string()),
        );
        let mut text = String::new();
        entry.read_to_string(&mut text).expect("entry is text");
        all.push_str(&text);
        all.push('\n');
    }
    (names, all)
}

#[test]
fn diag_writes_a_fully_masked_bundle() {
    let root = sensitive_lab("diag", "http://127.0.0.1:9", 9);
    let out = root.join("out");
    let output = run(
        &root,
        &["diag", "--out", out.to_str().expect("utf8 path"), "--logs", "50"],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));

    let zips: Vec<PathBuf> = fs::read_dir(&out)
        .expect("output directory")
        .filter_map(|item| item.ok().map(|entry| entry.path()))
        .filter(|path| path.extension().map(|ext| ext == "zip").unwrap_or(false))
        .collect();
    assert_eq!(zips.len(), 1, "exactly one bundle expected: {zips:?}");

    let (names, all) = read_zip(&zips[0]);
    for required in ["manifest.txt", "README.txt", "logs/watcher.log", "status.redacted.json"] {
        assert!(
            names.iter().any(|name| name == required),
            "{required} missing from {names:?}"
        );
    }

    // 1. every sensitive sample is gone
    for secret in [FAKE_SECRET, FAKE_PUBLIC, FAKE_LAN, "TestUser"] {
        assert!(
            !all.contains(secret),
            "the bundle still contains {secret:?}"
        );
    }
    // 2. the documented exceptions survive, so the bundle stays useful
    for kept in ["127.0.0.1", "0.0.0.0", "192.168.137.1"] {
        assert!(all.contains(kept), "the bundle lost {kept:?}");
    }
    // 3. the masks themselves are visible rather than silently deleted
    assert!(all.contains("<secret>"), "secrets should be masked");
    assert!(all.contains("<public-ip>"), "public addresses should be masked");
    assert!(all.contains("%USERPROFILE%"), "user paths should be masked");

    let printed = stdout(&output);
    assert!(printed.contains("wrote "), "{printed}");
}

#[test]
fn diag_dry_run_creates_nothing() {
    let root = sensitive_lab("diag-dry", "http://127.0.0.1:9", 9);
    let out = root.join("never-created");
    let output = run(
        &root,
        &["diag", "--out", out.to_str().expect("utf8 path"), "--dry-run"],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("dry run"), "{}", stdout(&output));
    assert!(!out.exists(), "a dry run must not create the output directory");
}

#[test]
fn diag_log_tail_respects_the_requested_depth() {
    let root = sensitive_lab("diag-tail", "http://127.0.0.1:9", 9);
    let mut log = String::new();
    for line in 0..80 {
        log.push_str(&format!("2026-12-20T10:00:{line:02}Z  line {line}\r\n"));
    }
    write(&root.join("data/logs/watcher.log"), &log);

    let out = root.join("out");
    let output = run(
        &root,
        &["diag", "--out", out.to_str().expect("utf8 path"), "--logs", "20"],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));

    let zip_path = fs::read_dir(&out)
        .expect("output directory")
        .filter_map(|item| item.ok().map(|entry| entry.path()))
        .find(|path| path.extension().map(|ext| ext == "zip").unwrap_or(false))
        .expect("bundle");
    let file = File::open(zip_path).expect("bundle");
    let mut archive = zip::ZipArchive::new(file).expect("zip");
    let mut entry = archive.by_name("logs/watcher.log").expect("watcher entry");
    let mut text = String::new();
    entry.read_to_string(&mut text).expect("text");
    assert!(text.contains("line 79"), "the newest lines must survive");
    assert!(!text.contains("line 59"), "only the last 20 lines are kept: {text}");
}

// ---------------------------------------------------------------- reload against a mock controller

struct Mock {
    port: u16,
    seen: Receiver<(String, String)>,
    handle: Option<JoinHandle<()>>,
}

impl Mock {
    fn start(replies: Vec<(u16, String)>) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock");
        let port = listener.local_addr().expect("mock address").port();
        let (tx, seen) = channel();
        let handle = thread::spawn(move || {
            for (status, body) in replies {
                let Ok((mut stream, _)) = listener.accept() else { return };
                let Some((method, target)) = read_head(&mut stream) else { return };
                let _ = tx.send((method, target));
                respond(&mut stream, status, &body);
            }
        });
        Self { port, seen, handle: Some(handle) }
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    fn finish(mut self) -> Vec<(String, String)> {
        if let Some(handle) = self.handle.take() {
            handle.join().expect("mock thread");
        }
        self.seen.try_iter().collect()
    }
}

fn read_head(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(head_end) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&buffer[..head_end]).into_owned();
            let mut parts = head.lines().next().unwrap_or_default().split_whitespace();
            let method = parts.next().unwrap_or_default().to_string();
            let target = parts.next().unwrap_or_default().to_string();
            // Drain any body so the close does not turn into a reset on Windows.
            let content_length = head
                .lines()
                .filter_map(|line| line.split_once(':'))
                .find(|(name, _)| name.trim().eq_ignore_ascii_case("content-length"))
                .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                .unwrap_or(0);
            let mut body = buffer[head_end + 4..].len();
            while body < content_length {
                let read = stream.read(&mut chunk).ok()?;
                if read == 0 {
                    break;
                }
                body += read;
            }
            return Some((method, target));
        }
    }
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        _ => "Status",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Length: {}\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body.as_bytes());
    let _ = stream.flush();
}

#[test]
fn reload_dry_run_sends_no_request() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind idle controller");
    let port = listener.local_addr().expect("address").port();
    let root = sensitive_lab("reload-dry", &format!("http://127.0.0.1:{port}"), port);

    let output = run(&root, &["reload", "--dry-run"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("dry run"), "{}", stdout(&output));

    listener.set_nonblocking(true).expect("nonblocking");
    assert!(
        listener.accept().is_err(),
        "a dry run must not open a connection"
    );
}

#[test]
fn reload_succeeds_only_after_a_matching_read_back() {
    let body = serde_json::json!({
        "interface-name": "Ethernet",
        "tun": {"enable": true},
        "mixed-port": 0,
        "allow-lan": false,
        "bind-address": "127.0.0.1"
    })
    .to_string();
    let mock = Mock::start(vec![(204, String::new()), (200, body)]);
    let root = sensitive_lab("reload-ok", &mock.url(), mock.port);

    let output = run(&root, &["reload"]);
    let requests = mock.finish();
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("verified"), "{}", stdout(&output));
    assert_eq!(requests[0].0, "PUT");
    assert_eq!(requests[0].1, "/configs?force=true");
    assert_eq!(requests[1].0, "GET");
    assert_eq!(requests[1].1, "/configs");
}

#[test]
fn reload_fails_loudly_when_the_read_back_disagrees() {
    let body = serde_json::json!({"interface-name": "SomeOtherAdapter", "tun": {"enable": true}})
        .to_string();
    let mock = Mock::start(vec![(204, String::new()), (200, body)]);
    let root = sensitive_lab("reload-bad", &mock.url(), mock.port);

    let output = run(&root, &["reload"]);
    let requests = mock.finish();
    assert!(!output.status.success(), "a mismatched read-back must fail");
    let message = stderr(&output);
    assert!(message.contains("expected"), "{message}");
    assert!(message.contains("actual"), "{message}");
    assert!(message.contains("SomeOtherAdapter"), "{message}");
    assert!(!message.contains(FAKE_SECRET), "the failure message leaked the secret");
    assert_eq!(requests.len(), 2, "the read-back is not optional");
}

#[test]
fn reload_refuses_a_missing_controller_record() {
    let root = lab("reload-no-record");
    write(&root.join("bin/mihomo/config.generated.yaml"), "interface-name: Ethernet\n");
    let output = run(&root, &["reload"]);
    assert!(!output.status.success());
    assert!(stderr(&output).contains("no controller record"), "{}", stderr(&output));
}

