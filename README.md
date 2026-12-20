# LocalEgress

**Local egress governance layer for Windows.** It turns any local SOCKS5/HTTP proxy into a system-wide egress: TUN capture, rule-based routing (domestic direct / global / full direct), system-proxy governance, self-healing, and one-command diagnostics.

LocalEgress is **not** a proxy client: it does not provide nodes, subscriptions, or protocols. It sits between your existing local proxy app and Windows.

## Status

- **M0 (P0)**: ✅ complete (2026-12-08) — configuration-driven portable package, verified on a real machine.
- **M1**: ✅ complete — Windows service, CLI, tray status light; switch, reboot, uninstall/reinstall acceptance passed.
- **M2**: ✅ rules presets + `rules test`, upstream fallbacks (`fallback` group), conflict detection.
- **M3**: ✅ WinForms GUI (tray, overview, upstream, logs, settings); replaces the standalone tray at logon.
- **M4**: ✅ portable packaging (`scripts/package.ps1`), `VERSION`/`update.json` + `update-check`, GitHub Actions workflow, docs.
- **M5**: ✅ 1.0.0 release package produced.
- **1.0.2**: TLS fix (exit IP works), exit/direct IP cards, live speed meter with sparkline, redesigned overview, DPI awareness.
- **1.0.3**: rebuilt upstream/settings pages, 30-second safe rollback for config changes, timed pause + floating meter, upstream quality timeline, leak/consistency checks.
- **1.1.0**: optional loopback REST controller (secret + ACL) and the Connections page (who uses traffic / why a site is proxied).
- **1.1.1**: quality-page bandwidth sampling, 60 s upstream-port tray alert, ownership-based IPv6 check.
- **1.1.2**: strict ProgramData ACL (SYSTEM + Administrators only), single-instance GUI, upstream auto-discovery with a confirmed allowlist and rollback.
- **1.1.3**: per-session proxy lease journal, recovery-required state instead of silent cleanup, poisoned-route journal.
- **1.1.4**: dual-core egress separation, hotspot compatibility mode (TUN yielded while a Windows Mobile Hotspot is up) with a phone proxy entry on the hotspot address, poison `<gateway>/32 -> TUN` route removed, interface pinned to the physical adapter.
- **1.1.5**: exit-IP country/region badge (keyless geo estimate, silent failure), read-only local listener inventory on the upstream page, runtime interface rewire through `PUT /configs?force=true`, docs mojibake cleanup.
- **1.1.6**: one visible lease (service lease in `status.json`, the user-session guard publishes its own and flags mismatches), `recoveryBlocked` reason plus a single "retry recovery" entry that only asks the service, redacted `diag` bundle, recognised listener ports first, shorter exit-IP subtitle.
- **1.1.7**: the same redacted bundle from the checks page (one `Core` implementation behind both, no duplicate), the last uncapped log (`upstream-switch.log`) rotates like the others with `log_keep` clamped to 1–20, `package.ps1` gate that aborts on owner/identity/profile paths/secrets, preview-first `rollback.ps1`, and `docs/contract-spec.md` freezing the behaviour a rewrite must match.
- Stack is .NET Framework 4.8 `csc` because no .NET SDK is available on the machine (see `docs/architecture.md`).

## Commands

```powershell
bin\app\LocalEgress.exe status
bin\app\LocalEgress.exe install
bin\app\LocalEgress.exe uninstall
bin\app\LocalEgress.exe doctor
bin\app\LocalEgress.exe diag --out D:\diag
bin\app\LocalEgress.exe verify
bin\app\LocalEgress.exe rules test domain www.qq.com
bin\app\LocalEgress.exe apply
bin\app\LocalEgress.exe version
bin\app\LocalEgress.exe update-check
```

Package a portable release:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\package.ps1
```

Preview a rollback from an earlier installation copy (add `-Apply` to execute):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\rollback.ps1 -BackupPath C:\ProgramData\LocalEgress\backup_before_rollback_<stamp>
```

The behavioural contract a reimplementation has to satisfy is `docs/contract-spec.md`.

## Quick start

```powershell
# 1. put a verified mihomo core into bin\mihomo (or run scripts\fetch-core.ps1 -FromLocal <path>)
# 2. edit config\localegress.json (upstream port is the only required change)
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1 -DryRun
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\install.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\status.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\verify.ps1
```

Full guide: [docs/quickstart.md](docs/quickstart.md).

## Layout

```
config/localegress.json   single source of truth
scripts/common.ps1        config loader, logging, mihomo config renderer
scripts/watcher.ps1       compatibility entry point; delegates TUN ownership to the Windows service
scripts/proxy-guard.ps1   system-proxy governor (user session)
scripts/install.ps1       install the Windows service and per-user proxy tasks
scripts/uninstall.ps1     release recorded leases before removing tasks/service
scripts/status.ps1        one-screen status
scripts/verify.ps1        acceptance checks (PASS/FAIL)
scripts/fetch-core.ps1    obtain mihomo core with SHA256 verification
bin/mihomo/               core binaries (not committed)
```

## Scope and non-goals

- Windows 10 22H2 / Windows 11 23H2+, x64.
- Upstream: local SOCKS5 or HTTP only (optional auth).
- No nodes, subscriptions, or node speed tests, or streaming unlock. A live interface speed meter is built in.
- No process injection, no anti-cheat compatibility claims.

## License

MIT for this project. mihomo is GPL-3.0 and is **not** bundled; it is obtained separately with checksum verification. See `NOTICE` in the release package for details.
