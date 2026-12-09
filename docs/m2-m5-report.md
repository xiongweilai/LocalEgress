# M2–M5 Report

Date: 2026-12-08
Version: 1.0.0

## M2 — rules and upstreams

- `upstream.fallbacks[]` in config; renderer emits a mihomo `fallback` group when fallbacks exist (DIRECT is only kept in `select` mode to avoid leaks).
- Service treats the upstream as alive if any upstream is reachable; `activeUpstream` and `conflicts` are written to `status.json`.
- Conflict detection: other TUN/TAP adapters, VPN processes, system proxy pointing elsewhere, WinHTTP proxy, `ProxySettingsPerUser=0`. Reported, never auto-fought.
- CLI: `rules test <domain|process|ip> <value>`, `apply`, `version`, `update-check`.
- Verified: rule outputs, fallback render + `mihomo -t`, conflicts none (after fixing a WinHTTP false positive).

## M3 — GUI

- `src/Gui.cs` (WinForms): tray + main window.
- Tabs: Overview (service/upstream/active/TUN/health/proxy/conflicts/exit IP, start/stop/refresh/test exit), Upstream (type/host/port/fallbacks/test/apply), Logs (live tail, open folder, doctor), Settings (preset, proxy mode, IPv6 toggles, apply).
- Privileged actions use UAC (`runas`) to call the CLI; closing the window hides to tray.
- Logon task `LocalEgress-Tray` now runs `LocalEgress.Gui.exe --tray`.
- Screenshot: `LocalEgress-GUI.png` on the Desktop (overview page).

## M4 — release engineering

- `VERSION` 1.0.0, `update.json`, `scripts/package.ps1` (build → stage → SHA256SUMS → zip → zip sha256).
- Package: `dist/LocalEgress-1.0.0.zip` (36 entries, ~0.06 MB, no core; `bin/mihomo/FETCH-CORE.txt`).
- CI: `.github/workflows/build.yml` (build, script parse check, package, artifact).
- Docs: architecture, troubleshooting, SECURITY, CONTRIBUTING, CHANGELOG.

## M5 — release

- `version` 1.0.0, `update-check` up to date.
- `apply` restarts the service and recovers TUN; verify 10/10.
- Final state: service RUNNING, mihomo 1, GUI 1, governor 1, proxy=0, Meta Up, Google/Baidu 200, conflicts none.

## 1.0.1 hotfix — GUI freezing

Symptoms: GUI was unresponsive after reboot.

Root cause:
1. `RefreshStatus()` ran on the UI thread every 2s and called `Probes.Capture("sc.exe")` plus TCP health probes; process spawn blocked the UI thread.
2. Tray icons were recreated on every refresh without disposal (GDI handle growth).

Fix:
- Status refresh moved to a background thread; UI updates via `BeginInvoke`.
- GUI reads `status.json` only (service writes it every tick); no `sc.exe`, no TCP probes.
- Tray icons cached (green/yellow/grey); switch only on color change.
- Log view reads the last 256 KB in the background.
- Timer 3s; logon task uses `/rl HIGHEST` to avoid a UAC prompt per privileged click.

Verified: title 1.0.1, instant tab switch, CPU 0 over 5s, `Responding=True`; package `dist/LocalEgress-1.0.1.zip` (hash in the adjacent `.sha256` file).

## Known limitations

1. Crash recovery ~17s (target ≤10s).
2. `rules test` approximates GeoSite/GeoIP.
3. .NET Framework 4.8 `csc` only (no SDK); no single-file/cross-platform.
4. Portable zip, unsigned (SmartScreen may warn).
5. 24h soak not completed yet.
