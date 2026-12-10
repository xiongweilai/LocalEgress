# Changelog

## 1.1.1 — 2026-12-10

- **Quality page bandwidth**: every 5 min download 1 MB through the upstream and show KB/s (stored in `data\upstream-bandwidth-*.csv`, included in the exported report). This distinguishes a slow node from a broken TUN.
- **Upstream port alert**: when the upstream port stays unreachable for 60 s while the service is supposed to be running, show a tray balloon and an in-app toast.
- IPv6 check now compares the IPv6 egress owner with the IPv4 exit (no-public-IPv6 fast pass) — from the post-1.1.0 work.
## 1.1.0 鈥?2026-12-09

- **Service REST controller (task S)**: optional `controller` config; when enabled, the service renders `external-controller: 127.0.0.1:<port>`, a random 32-byte secret and `find-process-mode: always`. Secret lives in `data\controller.json` with an ACL restricted to SYSTEM + Administrators; loopback only; disabled by default.
- **Connections page**: per-process 鈫?鈫?rates and a connection list with process, destination, matched rule, outbound and 鈥渨hy proxied鈥?
- Security: 401 without the bearer secret, 200 with it; no secret in logs; controller file and generated config ACL-protected.
- CPU impact of `find-process-mode: always`: measured 0.1% vs 0.0% over 30 s.

## 1.0.3 鈥?2026-12-09

- **GUI pages**: rebuilt 涓婃父/璁剧疆 pages with stable value selection (SOCKS5 no longer displays as HTTP), unknown values preserved as 鈥滐紙鏈煡锛歺锛夆€? Chinese names/hints, consistent system font, mono log view.
- **Safe apply**: every config change takes a byte-exact `FileSnapshot`, applies, then asks 鈥滅綉缁滄槸鍚︽甯革紵鈥?with a 30-second countdown; closing/Esc/timeout reverts byte-exactly and re-applies.
- **Timed pause**: tray menu 鈥滅洿杩?5/15/30 鍒嗛挓鈥? countdown on the overview page, persists across GUI restarts, auto-resumes.
- **Floating meter**: always-on-top 鈫?鈫?window sharing the existing SpeedMeter (no extra sampling), position remembered.
- **Quality**: `UpstreamMonitor` probes through the local upstream every 30 s, 24-hour timeline, outage list, export report; CSV kept 30 days.
- **Checks**: one-click TUN / DNS fake-ip / exit-vs-direct / IPv6 leak / system-proxy consistency / DNS servers, with pass/warn/fail/info and copy.
- Packaging 1.0.3.

## 1.0.2 鈥?2026-12-09

- **TLS fix**: `Tls.Enable()` at startup plus `LocalEgress.Gui.exe.config`; "鏈兘鍒涘缓 SSL/TLS 瀹夊叏閫氶亾" is gone.
- **Overview redesign**: status banner, exit IP / direct IP / local tiles, live speed with a 60-second sparkline, collapsible details.
- Exit IP (via proxy) and direct IP (domestic) are probed in the background; failures show a specific reason.
- DPI-awareness manifest for crisp text at 125%/150%.
- Tray shows live speed; new "澶嶅埗鍑哄彛 IP" menu item (disabled when unknown).
- Packaging: GUI `.config` included and checksummed; `config/*.bak_*` excluded; shipped default `rules.direct_processes` is `[]`.
- README scope wording: no node speed tests; the live interface speed meter is built in.

## 1.0.1 鈥?2026-12-08

- Fix GUI freezing: status refresh now runs on a background thread and reads `status.json` instead of calling `sc.exe` and TCP health checks from the UI thread.
- Tray icons are created once and reused (no more GDI handle growth).
- Log view reads only the last 256 KB on a background thread.
- GUI logon task runs with highest privileges (`/rl HIGHEST`) so privileged actions do not raise a UAC prompt on every click.

## 1.0.0 鈥?2026-12-08

- **M1**: Windows service supervisor, CLI (`install/uninstall/start/stop/status/doctor/verify`), tray status light. Real-machine switch, reboot and uninstall/reinstall acceptance passed.
- **M2**: three rule presets (plus browser-only), custom rule validation via `rules test`, upstream fallbacks with mihomo `fallback` group, conflict detection (other TUN/VPN, system proxy, WinHTTP, managed policy).
- **M3**: WinForms GUI with tray, overview, upstream, logs and settings; GUI replaces the standalone tray at logon.
- **M4**: portable packaging (`scripts/package.ps1`), `VERSION`, `update.json` + `update-check`, GitHub Actions workflow, architecture/troubleshooting/security/contributing docs.
- **M5**: versioned release package and final acceptance.

### Known limitations

- Stack is .NET Framework 4.8 (`csc`) because no .NET SDK is available; migration to .NET 8 is planned.
- Crash recovery takes ~17s (target 鈮?0s).
- `rules test` approximates GeoSite/GeoIP; real matching is done by mihomo.
- No installer (portable zip); Windows SmartScreen may warn because the binaries are unsigned.
