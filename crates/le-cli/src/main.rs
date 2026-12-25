//! `LocalEgress.exe` — the CLI side of the Rust build.
//!
//! Implemented: `version`, `status`, `diag` (plan + real zip), `reload` (`PUT /configs?force=true` with a
//! mandatory read-back).
//!
//! Everything that mutates the machine — routes, adapters, the service, the hotspot — belongs to
//! `le-service` in R2 behind the same contract (`docs\contract-spec.md` of the C# reference tree).

mod bundle;
mod reload;

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime};

use le_core::diag::MANIFEST;
use le_core::win::service::{self, ServiceState};
use le_core::{version, AppPaths, Expectation, LocalEgressConfig, StatusSnapshot};

/// The service registered under SCM; matches `le-service`'s `SERVICE_NAME`.
const SERVICE_NAME: &str = "LocalEgress";
/// How long `service start` waits for the service to report Running before giving up.
const START_TIMEOUT: Duration = Duration::from_secs(15);

const EXIT_OK: u8 = 0;
const EXIT_FAILURE: u8 = 1;
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args.first().map(String::as_str).unwrap_or("help");
    let rest = &args[args.len().min(1)..];

    match command {
        "version" | "--version" | "-V" => cmd_version(),
        "status" => cmd_status(),
        "diag" => cmd_diag(rest),
        "reload" => cmd_reload(rest),
        "render" => cmd_render(rest),
        "service" => cmd_service(rest),
        "help" | "--help" | "-h" => {
            usage();
            ExitCode::from(EXIT_OK)
        }
        other => {
            eprintln!("unknown command: {other}");
            usage();
            ExitCode::from(EXIT_USAGE)
        }
    }
}

fn usage() {
    println!(
        "LocalEgress (Rust build)\n\
         \n\
         usage:\n  \
         LocalEgress version\n  \
         LocalEgress status\n  \
         LocalEgress diag [--out <dir>] [--logs <n>] [--dry-run]\n  \
         LocalEgress reload [--dry-run] [--expect <field>=<json>]...\n  \
         LocalEgress render [--dry-run] [--print] [--out <path>]\n  \
         LocalEgress service start\n\
         \n\
         diag masks the bundle before writing it; --dry-run creates nothing.\n\
         reload verifies the result with GET /configs and never restarts the service on failure.\n\
         render writes bin\\mihomo\\config.generated.yaml; --dry-run prints the masked file instead."
    );
}

fn cmd_version() -> ExitCode {
    let paths = AppPaths::discover();
    match version::read(paths.root()) {
        Some(v) => {
            println!("LocalEgress {v}");
            ExitCode::from(EXIT_OK)
        }
        None => {
            eprintln!(
                "no readable VERSION at {}",
                paths.version_file().display()
            );
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

fn cmd_status() -> ExitCode {
    let paths = AppPaths::discover();
    let text = match std::fs::read_to_string(paths.status_file()) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("cannot read {}: {err}", paths.status_file().display());
            return ExitCode::from(EXIT_FAILURE);
        }
    };
    let status = match StatusSnapshot::from_json(&text) {
        Ok(status) => status,
        Err(err) => {
            eprintln!("cannot parse {}: {err}", paths.status_file().display());
            return ExitCode::from(EXIT_FAILURE);
        }
    };

    println!("time        : {}", dash(&status.time));
    println!("service     : {}", dash(&status.service));
    println!("preset      : {}", dash(&status.preset));
    println!(
        "upstream    : {} (active {})",
        yes_no(status.upstream),
        dash(&status.active_upstream)
    );
    println!("adapter     : {}", yes_no(status.adapter));
    println!("health      : {}", yes_no(status.health));
    println!("core pid    : {}", status.mihomo_pid);
    println!(
        "controller  : {}",
        yes_no(status.controller)
    );
    println!("interface   : {}", dash(&status.outbound_interface));
    println!(
        "hotspot     : compat={} proxy={}",
        yes_no(status.hotspot_compat),
        dash(&status.hotspot_proxy)
    );
    println!(
        "lease       : {} {} (owner {})",
        dash(&status.lease_phase),
        dash(&status.lease_id),
        dash(&status.lease_owner)
    );
    if status.recovery_is_blocked() {
        println!("recovery    : BLOCKED — {}", dash(&status.recovery_blocked_reason));
    } else {
        println!("recovery    : clear");
    }
    if !status.last_error.is_empty() {
        println!("last error  : {}", status.last_error);
    }
    if !status.conflicts.is_empty() {
        println!("conflicts   : {}", status.conflicts.join("; "));
    }
    ExitCode::from(EXIT_OK)
}

fn cmd_diag(args: &[String]) -> ExitCode {
    let mut dry_run = false;
    let mut out_dir: Option<PathBuf> = None;
    let mut log_lines: u32 = 200;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => dry_run = true,
            "--out" => match args.get(i + 1) {
                Some(v) => {
                    out_dir = Some(PathBuf::from(v));
                    i += 1;
                }
                None => {
                    eprintln!("--out needs a directory");
                    return ExitCode::from(EXIT_USAGE);
                }
            },
            "--logs" => match args.get(i + 1).and_then(|v| v.parse::<u32>().ok()) {
                Some(n) => {
                    log_lines = n.clamp(20, 5000);
                    i += 1;
                }
                None => {
                    eprintln!("--logs needs a number");
                    return ExitCode::from(EXIT_USAGE);
                }
            },
            other => {
                eprintln!("unknown diag option: {other}");
                return ExitCode::from(EXIT_USAGE);
            }
        }
        i += 1;
    }

    let paths = AppPaths::discover();
    let out_dir = out_dir.unwrap_or_else(|| {
        std::env::var_os("USERPROFILE")
            .map(|p| PathBuf::from(p).join("Desktop"))
            .unwrap_or_else(|| paths.root().to_path_buf())
    });

    // Assembly reads and masks only; nothing is created until `write_zip`, which is why a dry run can
    // promise it touched nothing.
    let bundle = bundle::build(&paths, &out_dir, log_lines, SystemTime::now());

    println!("LocalEgress diagnostic bundle");
    println!("  root   : {}", paths.root().display());
    println!("  target : {}", bundle.target.display());
    println!(
        "  redacts: controller secret, bearer tokens, public IPv4, LAN IPv4 (127.x and 192.168.137.x kept), user profile paths"
    );
    println!("  logs   : last {log_lines} lines per log");
    println!(
        "  masked : {} secret(s), {} address(es), {} user path(s)",
        bundle.secrets, bundle.ips, bundle.paths
    );
    println!("  files  : {} of {} present", bundle.files_present(), MANIFEST.len());
    for entry in &bundle.entries {
        let state = if !entry.present {
            "absent"
        } else if entry.generated {
            "made"
        } else {
            "file"
        };
        println!(
            "    {:<30} {:>8} B  {:<6}  {}",
            entry.name,
            entry.bytes(),
            state,
            entry.description
        );
    }

    if dry_run {
        println!("dry run: nothing was written");
        return ExitCode::from(EXIT_OK);
    }

    match bundle::write_zip(&bundle) {
        Ok(()) => {
            let total: usize = bundle.entries.iter().map(|entry| entry.bytes()).sum();
            println!(
                "wrote {} ({} files, {} bytes)",
                bundle.target.display(),
                bundle.entries.len(),
                total
            );
            ExitCode::from(EXIT_OK)
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

fn cmd_reload(args: &[String]) -> ExitCode {
    let mut dry_run = false;
    let mut extra: Vec<Expectation> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => dry_run = true,
            "--expect" => match args.get(i + 1) {
                Some(raw) => match reload::parse_expectation(raw) {
                    Ok(item) => {
                        extra.push(item);
                        i += 1;
                    }
                    Err(err) => {
                        eprintln!("{err}");
                        return ExitCode::from(EXIT_USAGE);
                    }
                },
                None => {
                    eprintln!("--expect needs <field>=<json>");
                    return ExitCode::from(EXIT_USAGE);
                }
            },
            other => {
                eprintln!("unknown reload option: {other}");
                return ExitCode::from(EXIT_USAGE);
            }
        }
        i += 1;
    }

    let paths = AppPaths::discover();
    let plan = match reload::plan(&paths, &extra) {
        Ok(plan) => plan,
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(EXIT_FAILURE);
        }
    };

    println!("LocalEgress reload");
    println!("  controller : {}", plan.controller_url);
    println!("  record     : {}", plan.controller_record.display());
    println!("  config     : {}", plan.config.display());
    for note in &plan.notes {
        println!("  check      : {note}");
    }
    println!("  transport  : 8 s timeout, direct loopback, no proxy, Connection: close");

    if dry_run {
        println!("dry run: nothing was sent");
        return ExitCode::from(EXIT_OK);
    }

    // 204 is acceptance, not evidence: `reload_configs` only returns Ok after the read-back matches.
    match reload::apply(&plan) {
        Ok(snapshot) => {
            println!("verified   : {}", reload::ReloadPlan::summary(&snapshot));
            ExitCode::from(EXIT_OK)
        }
        Err(err) => {
            eprintln!("reload failed: {err}");
            eprintln!("the service was left alone; this command never restarts it");
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

/// `render` — produce the YAML the core is started with, and prove it before writing it.
///
/// `--dry-run` prints the file with the controller secret masked and writes nothing, which is how the lab
/// checks the contract invariants without a machine-wide install. Writing goes through
/// `render::write`, which re-runs the invariant check and refuses a file that fails it.
fn cmd_render(args: &[String]) -> ExitCode {
    let mut dry_run = false;
    let mut print = false;
    let mut out: Option<PathBuf> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dry-run" => dry_run = true,
            "--print" => print = true,
            "--out" => match args.get(i + 1) {
                Some(value) => {
                    out = Some(PathBuf::from(value));
                    i += 1;
                }
                None => {
                    eprintln!("--out needs a file path");
                    return ExitCode::from(EXIT_USAGE);
                }
            },
            other => {
                eprintln!("unknown render option: {other}");
                return ExitCode::from(EXIT_USAGE);
            }
        }
        i += 1;
    }

    let paths = AppPaths::discover();
    let cfg = std::fs::read_to_string(paths.config_file())
        .ok()
        .and_then(|text| LocalEgressConfig::from_json(&text).ok())
        .unwrap_or_default();

    let mut setup = match le_core::render::render_for(&paths, &cfg) {
        Ok(setup) => setup,
        Err(err) => {
            eprintln!("render failed: {err}");
            eprintln!("nothing was written; the previous file is untouched");
            return ExitCode::from(EXIT_FAILURE);
        }
    };
    if let Some(out) = out {
        setup.target = out;
    }

    println!("LocalEgress render");
    println!("  root       : {}", paths.root().display());
    println!("  config     : {}", paths.config_file().display());
    println!("  target     : {}", setup.target.display());
    println!(
        "  interface  : {}",
        setup.rendered.pinned.as_deref().unwrap_or("(auto-detect: tun.auto-detect-interface)")
    );
    println!(
        "  controller : {}",
        match &setup.controller {
            Some(binding) => format!("127.0.0.1:{} (secret {})", binding.port, le_core::render::SECRET_MASK),
            None => "disabled (controller.enabled = false)".to_string(),
        }
    );
    println!(
        "  gateway    : {}",
        setup.gateway.map_or("(unreadable)".to_string(), |gateway| gateway.to_string())
    );
    println!("  node cidrs : {:?}", setup.node_cidrs);
    if !setup.rendered.dropped.is_empty() {
        println!("  dropped    : {:?}", setup.rendered.dropped);
    }
    for warning in &setup.rendered.warnings {
        println!("  warning    : {warning}");
    }
    println!("  size       : {} lines, {} bytes", setup.rendered.path_lines(), setup.rendered.yaml.len());

    if print || dry_run {
        println!("--- masked config.generated.yaml (secret hidden) ---");
        print!("{}", setup.rendered.masked());
        println!("--- end ---");
    }
    if dry_run {
        println!("dry run: nothing was written");
        return ExitCode::from(EXIT_OK);
    }
    match setup.commit() {
        Ok(()) => {
            println!("wrote {} (checked before and after rendering)", setup.target.display());
            println!("the running core keeps the old config until the service renders and restarts it, or `reload` is run");
            ExitCode::from(EXIT_OK)
        }
        Err(err) => {
            eprintln!("{err}");
            ExitCode::from(EXIT_FAILURE)
        }
    }
}

fn cmd_service(args: &[String]) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("start") => cmd_service_start(),
        other => {
            eprintln!("usage: LocalEgress service start");
            if let Some(got) = other {
                eprintln!("unknown service subcommand: {got}");
            }
            ExitCode::from(EXIT_USAGE)
        }
    }
}

/// Start the SCM service and wait for it to report Running. Intended for an elevated helper: a plain
/// integrity caller gets access denied from the SCM and reports it, instead of pretending the service is up.
fn cmd_service_start() -> ExitCode {
    match service::query(SERVICE_NAME) {
        Ok(ServiceState::Running) => {
            println!("service already running");
            return ExitCode::from(EXIT_OK);
        }
        Ok(_) => {}
        Err(err) => {
            eprintln!("{err}");
            return ExitCode::from(EXIT_FAILURE);
        }
    }

    if let Err(err) = service::start(SERVICE_NAME) {
        eprintln!("could not start service: {err}");
        return ExitCode::from(EXIT_FAILURE);
    }

    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        match service::query(SERVICE_NAME) {
            Ok(ServiceState::Running) => {
                println!("service is running");
                return ExitCode::from(EXIT_OK);
            }
            Ok(_) => {}
            Err(err) => {
                eprintln!("{err}");
                return ExitCode::from(EXIT_FAILURE);
            }
        }
        if Instant::now() >= deadline {
            eprintln!("service did not report Running within {}s", START_TIMEOUT.as_secs());
            return ExitCode::from(EXIT_FAILURE);
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn yes_no(value: bool) -> &'static str {    if value {
        "yes"
    } else {
        "no"
    }
}

fn dash(value: &str) -> &str {
    if value.is_empty() {
        "-"
    } else {
        value
    }
}

