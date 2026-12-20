//! Lab fixture: a stand-in core that speaks just enough mihomo controller to be supervised *and* driven.
//!
//! It is **never** started by the service on its own; the R2/R4 labs copy the built binary to
//! `<lab>\bin\mihomo\mihomo.exe` so the default core command line works unchanged.
//!
//! Two things matter for the lab:
//!
//! * `PATCH /configs` is applied to an in-memory state and `GET /configs` reads that state back, so the
//!   GUI's mandatory read-back verification can succeed honestly. `--ignore-patch` turns the state read
//!   back into a lying controller — the exact case the GUI must report as a failure instead of success.
//! * `GET /connections` returns a small, slowly growing synthetic table, so the overview's rate line and
//!   the connections view have something to draw without a real core.
//!
//! Usage: `mock_core.exe [--port 19090] [--secret <hex>] [--fail] [--ignore-patch]`
//! `--fail` makes every request 503, which is how the lab proves "204/200 is not health".

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::time::Duration;

use serde_json::{json, Map, Value};

const DEFAULT_PORT: u16 = 19090;
pub const LAB_SECRET: &str = "lab-mock-not-a-real-secret";

struct State {
    configs: Value,
    /// Bytes handed out so far; every `/connections` answer moves it, which is what a rate needs.
    download: u64,
    upload: u64,
    /// Sample number, so the synthetic traffic is a curve rather than a flat line.
    tick: u64,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut port = DEFAULT_PORT;
    let mut secret = LAB_SECRET.to_string();
    let mut fail = false;
    let mut ignore_patch = false;
    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "--port" => {
                index += 1;
                port = args.get(index).and_then(|v| v.parse().ok()).unwrap_or(DEFAULT_PORT);
            }
            "--secret" => {
                index += 1;
                if let Some(value) = args.get(index) {
                    secret = value.clone();
                }
            }
            "--fail" => fail = true,
            "--ignore-patch" => ignore_patch = true,
            other => eprintln!("mock_core: ignoring argument {other:?}"),
        }
        index += 1;
    }

    let listener = match TcpListener::bind(("127.0.0.1", port)) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("mock_core: cannot bind 127.0.0.1:{port}: {err}");
            std::process::exit(2);
        }
    };
    println!("mock-core listening on 127.0.0.1:{port}");
    let _ = std::io::stdout().flush();

    let mut state = State {
        configs: json!({
            "port": 7890,
            "socks-port": 7891,
            "mode": "rule",
            "ipv6": false,
            "interface-name": "Meta",
            "tun": {"enable": true, "stack": "gvisor"}
        }),
        download: 48_000_000,
        upload: 9_000_000,
        tick: 0,
    };

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                // One request per connection, handled inline: the fixture has no concurrency needs and a
                // single thread keeps the lifecycle obvious.
                if let Err(err) = handle(stream, &secret, fail, ignore_patch, &mut state) {
                    eprintln!("mock_core: {err}");
                }
            }
            Err(err) => eprintln!("mock_core: accept failed: {err}"),
        }
    }
}

fn handle(
    mut stream: TcpStream,
    secret: &str,
    fail: bool,
    ignore_patch: bool,
    state: &mut State,
) -> std::io::Result<()> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));

    let mut buffer = Vec::new();
    let mut chunk = [0u8; 2048];
    let mut head_end = None;
    let mut want = 0usize;
    loop {
        if head_end.is_some() && buffer.len() >= want {
            break;
        }
        let read = stream.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..read]);
        if head_end.is_none() {
            if let Some(pos) = find_head_end(&buffer) {
                head_end = Some(pos);
                want = pos + content_length(&buffer[..pos]);
            }
        }
        if buffer.len() > 256 * 1024 {
            break;
        }
    }
    let split = head_end.unwrap_or(buffer.len());
    let request = String::from_utf8_lossy(&buffer[..split]).to_string();
    let body = String::from_utf8_lossy(buffer.get(split..).unwrap_or(&[])).to_string();

    let mut lines = request.lines();
    let request_line = lines.next().unwrap_or_default().to_string();
    let mut path = request_line.split_whitespace().nth(1).unwrap_or("/").to_string();
    if let Some((head, _query)) = path.split_once('?') {
        path = head.to_string();
    }
    let authorized = request
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("authorization") {
                Some(value.trim().to_string())
            } else {
                None
            }
        })
        .is_some_and(|value| value == format!("Bearer {secret}"));

    if fail {
        return respond(&mut stream, 503, "Service Unavailable", "{}");
    }
    if !authorized {
        return respond(&mut stream, 401, "Unauthorized", r#"{"message":"unauthorized"}"#);
    }

    let method = request_line.split_whitespace().next().unwrap_or("").to_string();
    match (method.as_str(), path.as_str()) {
        ("GET", "/configs") => {
            let text = state.configs.to_string();
            respond(&mut stream, 200, "OK", &text)
        }
        ("GET", "/connections") => {
            let text = connections_payload(state).to_string();
            respond(&mut stream, 200, "OK", &text)
        }
        ("PATCH", "/configs") | ("PUT", "/configs") => {
            // A patch always answers 204, even when it is ignored: the status code proves nothing, and
            // that is precisely why the GUI has to read the value back.
            if !ignore_patch {
                if let Ok(patch) = serde_json::from_str::<Value>(&body) {
                    merge(&mut state.configs, &patch);
                }
            }
            respond(&mut stream, 204, "No Content", "")
        }
        _ => respond(&mut stream, 404, "Not Found", r#"{"message":"not found"}"#),
    }
}

fn find_head_end(buffer: &[u8]) -> Option<usize> {
    buffer
        .windows(4)
        .position(|window| window == b"\r\n\r\n")
        .map(|pos| pos + 4)
}

fn content_length(head: &[u8]) -> usize {
    let text = String::from_utf8_lossy(head);
    text.lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            if name.eq_ignore_ascii_case("content-length") {
                value.trim().parse().ok()
            } else {
                None
            }
        })
        .unwrap_or(0)
}

fn merge(target: &mut Value, patch: &Value) {
    match (target, patch) {
        (Value::Object(left), Value::Object(right)) => {
            for (key, value) in right {
                match left.get_mut(key) {
                    Some(slot) if slot.is_object() && value.is_object() => merge(slot, value),
                    Some(slot) => *slot = value.clone(),
                    None => {
                        left.insert(key.clone(), value.clone());
                    }
                }
            }
        }
        (slot, value) => *slot = value.clone(),
    }
}

/// A tiny synthetic table: three processes, six connections, totals that grow on every read.
fn connections_payload(state: &mut State) -> Value {
    state.tick += 1;
    let t = state.tick as f64;
    let download_wave = 1.0 + 0.55 * (t * 0.7).sin() + 0.28 * (t * 1.9).cos();
    let upload_wave = 1.0 + 0.38 * (t * 0.5).cos();
    state.download += (430_000.0 * download_wave).max(40_000.0) as u64;
    state.upload += (78_000.0 * upload_wave).max(8_000.0) as u64;
    let rows = vec![
        row("chrome.exe", "github.com:443", "DomainSuffix", "Proxy", 420_000, 38_000),
        row("chrome.exe", "api.github.com:443", "DomainSuffix", "Proxy", 96_000, 12_000),
        row("Code.exe", "marketplace.visualstudio.com:443", "DomainKeyword", "Proxy", 88_000, 9_400),
        row("Code.exe", "127.0.0.1:9090", "IPCIDR", "DIRECT", 2_400, 900),
        row("WeChat.exe", "szshort.weixin.qq.com:443", "GeoIP", "DIRECT", 31_000, 7_100),
        row("mihomo.exe", "198.18.0.1:53", "MATCH", "DIRECT", 1_200, 600),
    ];
    json!({
        "downloadTotal": state.download,
        "uploadTotal": state.upload,
        "memory": 8_388_608,
        "connections": rows,
    })
}

fn row(process: &str, destination: &str, rule: &str, outbound: &str, down: u64, up: u64) -> Value {
    let mut metadata = Map::new();
    metadata.insert("process".to_string(), json!(format!("C:\\lab\\{process}")));
    metadata.insert("host".to_string(), json!(destination.split(':').next().unwrap_or("")));
    metadata.insert("destinationPort".to_string(), json!(destination.rsplit(':').next().unwrap_or("443")));
    metadata.insert("network".to_string(), json!("tcp"));
    json!({
        "metadata": metadata,
        "rule": rule,
        "rulePayload": "",
        "chains": [outbound, "GLOBAL"],
        "download": down,
        "upload": up,
    })
}

fn respond(stream: &mut TcpStream, status: u16, reason: &str, body: &str) -> std::io::Result<()> {
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(response.as_bytes())?;
    stream.flush()
}
