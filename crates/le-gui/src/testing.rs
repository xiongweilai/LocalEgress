//! Test fixtures: a mutable fake controller and a throwaway root.
//!
//! `MockCore` is a real loopback HTTP server, not a stub: the tests exercise `ControllerClient` through
//! actual sockets, so "204 then GET" is proven end to end. It can also be told to accept a `PATCH` and
//! **not** apply it, which is exactly the lying-server case the contract forbids trusting.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use serde_json::{json, Value};

pub const MOCK_LAB_SECRET: &str = "lab-mock-not-a-real-secret";

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// A fake mihomo controller with a mutable `/configs` snapshot.
pub struct MockCore {
    pub port: u16,
    state: Arc<Mutex<Value>>,
    /// How many times `PUT /configs?force=true` was hit, and the last body it carried: a preset switch has to
    /// prove the *rules* were pushed, not merely that a `mode` patch was accepted.
    reloads: Arc<AtomicU32>,
    last_reload: Arc<Mutex<Value>>,
    /// How many times `DELETE /connections` was hit: a switch that leaves the old long-lived connections
    /// standing is a switch that only applies to the next dial.
    closes: Arc<AtomicU32>,
}

impl MockCore {
    pub fn start(initial: Value) -> Self {
        Self::spawn(initial, false)
    }

    /// Answers `PATCH` with `204` and then reports the **old** snapshot: the read-back must catch it.
    pub fn start_ignoring_patch(initial: Value) -> Self {
        Self::spawn(initial, true)
    }

    fn spawn(initial: Value, ignore_patch: bool) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind mock controller");
        let port = listener.local_addr().expect("mock address").port();
        let state = Arc::new(Mutex::new(initial));
        let shared = Arc::clone(&state);
        let reloads = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&reloads);
        let last_reload = Arc::new(Mutex::new(Value::Null));
        let last = Arc::clone(&last_reload);
        let closes = Arc::new(AtomicU32::new(0));
        let closed = Arc::clone(&closes);
        thread::spawn(move || {
            for incoming in listener.incoming() {
                let Ok(stream) = incoming else { return };
                let state = Arc::clone(&shared);
                let counter = Arc::clone(&counter);
                let last = Arc::clone(&last);
                let closed = Arc::clone(&closed);
                let _ = handle(stream, &state, ignore_patch, &counter, &last, &closed);
            }
        });
        Self { port, state, reloads, last_reload, closes }
    }

    /// `data\controller.json` with a loopback URL and the lab-shaped secret.
    pub fn write_record(&self, root: &Path) {
        let dir = root.join("data");
        std::fs::create_dir_all(&dir).expect("create data dir");
        let body = json!({
            "url": format!("http://127.0.0.1:{}", self.port),
            "secret": MOCK_LAB_SECRET,
            "port": self.port,
        });
        std::fs::write(dir.join("controller.json"), serde_json::to_string(&body).expect("json"))
            .expect("write controller record");
    }

    pub fn state(&self) -> Value {
        self.state.lock().expect("state lock").clone()
    }

    pub fn reloads(&self) -> u32 {
        self.reloads.load(Ordering::SeqCst)
    }

    pub fn last_reload(&self) -> Value {
        self.last_reload.lock().expect("reload lock").clone()
    }

    pub fn closes(&self) -> u32 {
        self.closes.load(Ordering::SeqCst)
    }
}

fn handle(
    mut stream: TcpStream,
    state: &Arc<Mutex<Value>>,
    ignore_patch: bool,
    reloads: &Arc<AtomicU32>,
    last_reload: &Arc<Mutex<Value>>,
    closes: &Arc<AtomicU32>,
) -> std::io::Result<()> {
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            return Ok(());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if let Some(at) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break at;
        }
        if buffer.len() > 64 * 1024 {
            return Ok(());
        }
    };
    let head = String::from_utf8_lossy(&buffer[..head_end]).to_string();
    let mut lines = head.lines();
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let target = parts.next().unwrap_or("/").to_string();
    let path = target.split('?').next().unwrap_or("/").to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = buffer[head_end + 4..].to_vec();
    while body.len() < content_length {
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..read]);
    }

    match (method.as_str(), path.as_str()) {
        ("GET", "/configs") => respond(&mut stream, 200, &state.lock().expect("lock").to_string()),
        ("GET", "/connections") => respond(&mut stream, 200, CONNECTIONS),
        ("PATCH", "/configs") => {
            if !ignore_patch {
                let patch: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let mut guard = state.lock().expect("lock");
                merge(&mut guard, &patch);
            }
            respond(&mut stream, 204, "")
        }
        ("PUT", "/configs") => {
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            *last_reload.lock().expect("reload lock") = body.clone();
            reloads.fetch_add(1, Ordering::SeqCst);
            // A real reload re-applies the whole file, `mode:` included. Reproducing that here is what lets a
            // test start from `mode: global` and prove the switch really moves the core back to rule mode.
            if let Some(mode) = body.get("path").and_then(Value::as_str).and_then(file_mode) {
                state.lock().expect("lock")["mode"] = Value::String(mode);
            }
            respond(&mut stream, 204, "")
        }
        ("DELETE", "/connections") => {
            closes.fetch_add(1, Ordering::SeqCst);
            respond(&mut stream, 204, "")
        }
        _ => respond(&mut stream, 404, r#"{"message":"not found"}"#),
    }
}

/// The `mode:` line of a rendered file, as a reload would apply it.
fn file_mode(path: &str) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    text.lines()
        .find_map(|line| line.trim().strip_prefix("mode:"))
        .map(|value| value.trim().trim_matches('"').to_string())
}

fn respond(stream: &mut TcpStream, status: u16, body: &str) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        204 => "No Content",
        404 => "Not Found",
        _ => "Status",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

fn merge(into: &mut Value, patch: &Value) {
    match (into, patch) {
        (Value::Object(target), Value::Object(source)) => {
            for (key, value) in source {
                merge(target.entry(key.clone()).or_insert(Value::Null), value);
            }
        }
        (slot, value) => *slot = value.clone(),
    }
}

/// Two connections from two processes, one proxied and one direct.
const CONNECTIONS: &str = r#"{
  "downloadTotal": 4096,
  "uploadTotal": 1024,
  "connections": [
    {"metadata":{"host":"example.com","destinationPort":"443","process":"chrome.exe"},"download":3000,"upload":800,"chains":["Node A"],"rule":"DomainSuffix"},
    {"metadata":{"destinationIP":"1.1.1.1","destinationPort":"53","process":"svchost.exe"},"download":96,"upload":24,"chains":["DIRECT"],"rule":"GeoIP"}
  ]
}"#;

/// A throwaway root: `<temp>\le-gui-test-<pid>-<n>`.
pub struct TempRoot {
    path: PathBuf,
}

impl TempRoot {
    pub fn new(tag: &str) -> Self {
        let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "le-gui-{tag}-{}-{sequence}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp root");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A root with a config file already in place.
    pub fn with_config(tag: &str, json_body: &str) -> Self {
        let root = Self::new(tag);
        let dir = root.path.join("config");
        std::fs::create_dir_all(&dir).expect("config dir");
        std::fs::write(dir.join("localegress.json"), json_body).expect("write config");
        root
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// A minimal rendered YAML with a top-level `interface-name`.
pub fn rendered_yaml(interface: &str) -> String {
    format!(
        "mixed-port: 0\nmode: rule\ninterface-name: {interface}\ntun:\n  enable: true\n  stack: gvisor\n"
    )
}
