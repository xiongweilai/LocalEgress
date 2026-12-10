# LocalEgress

**Local egress governance layer for Windows.** It turns any local SOCKS5/HTTP proxy into a system-wide egress: TUN capture, rule-based routing (domestic direct / global / full direct), system-proxy governance, self-healing, and one-command diagnostics.

LocalEgress is **not** a proxy client: it does not provide nodes, subscriptions, or protocols. It sits between your existing local proxy app and Windows.

## Status

- **M0 (P0)**: 鉁?complete (2026-12-08) 鈥?configuration-driven portable package, verified on a real machine.
- **M1**: 鉁?complete 鈥?Windows service, CLI, tray status light; switch, reboot, uninstall/reinstall acceptance passed.
- **M2**: 鉁?rules presets + `rules test`, upstream fallbacks (`fallback` group), conflict detection.
- **M3**: 鉁?WinForms GUI (tray, overview, upstream, logs, settings); replaces the standalone tray at logon.
- **M4**: 鉁?portable packaging (`scripts/package.ps1`), `VERSION`/`update.json` + `update-check`, GitHub Actions workflow, docs.
- **M5**: 鉁?1.0.0 release package produced.
- **1.0.2**: TLS fix (exit IP works), exit/direct IP cards, live speed meter with sparkline, redesigned overview, DPI awareness.
- **1.0.3**: rebuilt upstream/settings pages, 30-second safe rollback for config changes, timed pause + floating meter, upstream quality timeline, leak/consistency checks.
- **1.1.0**: optional loopback REST controller (secret + ACL) and the Connections page (who uses traffic / why a site is proxied).
- **1.1.1**: quality-page bandwidth sampling, 60 s upstream-port tray alert, ownership-based IPv6 check.
- Stack is .NET Framework 4.8 `csc` because no .NET SDK is available on the machine (see `docs/m1-report.md`).

## Commands

```powershell
bin\app\LocalEgress.exe status
bin\app\LocalEgress.exe install
bin\app\LocalEgress.exe uninstall
bin\app\LocalEgress.exe doctor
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
scripts/watcher.ps1       supervisor: upstream probe, TUN lifecycle, health, self-heal
scripts/proxy-guard.ps1   system-proxy governor (user session)
scripts/install.ps1       register tasks (SYSTEM + user + keepalive)
scripts/uninstall.ps1     remove tasks, restore proxy, clean routes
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
