# M0 Report (P0 Complete)

Date: 2026-12-08
Project: D:\LocalEgress
Status: **M0 complete; live switch deferred to M1** (old system still serving traffic)

## Delivered

| Item | Path |
|---|---|
| Single config | `config/localegress.json` |
| Shared helpers (config, log rotation, renderer, probes) | `scripts/common.ps1` |
| Supervisor (config-driven, adopt, backoff, IPv6/DNS fix) | `scripts/watcher.ps1` |
| Proxy governor (managed/respect-user, backup/restore) | `scripts/proxy-guard.ps1` |
| Keepalive + hidden launchers | `scripts/keepalive.ps1`, `*.vbs` |
| Install / uninstall (with -DryRun) | `scripts/install.ps1`, `scripts/uninstall.ps1` |
| Status / acceptance | `scripts/status.ps1`, `scripts/verify.ps1` |
| Core acquisition (local copy + SHA256) | `scripts/fetch-core.ps1` |
| Repo bootstrap for later | `scripts/git-init.ps1` |
| Docs | `README.md`, `docs/quickstart.md` |

## Validated on the real machine

| Test | Result |
|---|---|
| All 9 scripts parse under PowerShell 5.1 | 0 errors |
| Config loads; paths derive from script root | PASS |
| Render mihomo YAML (no BOM) | PASS |
| `mihomo -t` on generated config | PASS (GeoSite cn loaded, 118515 records) |
| `install.ps1 -DryRun` | PASS (3 tasks, no changes) |
| `uninstall.ps1 -DryRun` | PASS |
| `status.ps1` | PASS |
| `verify.ps1` | **10/10 PASS**, exit 0 |
| Shadow adoption (new watcher -Once adopts running mihomo) | PASS (adopted pid 8452, exited cleanly) |
| Portability (copy to D:\LocalEgress-portable-test) | PASS (root auto-detected, `mihomo -t` OK) |
| Environment after tests | Google 200, Baidu 200, proxy=0, Meta Up, 11808 listening |

Measured: TUN adapter `Meta`, default route via `198.18.0.2`, exit IP is IPv4.

## Not done in M0 (by design)

- **Live switch**: old `SpeedLink-*` tasks are still the active supervisor. Switching is the first action of M1, with `rollback.ps1` ready.
- **Uninstall live run**: only dry-run (nothing installed yet).
- **Reboot test**: requires an actual reboot; M1.
- **Core download mode**: `fetch-core.ps1` only supports `-FromLocal` in M0; download needs pinned URLs/hashes (M1).
- **Second physical machine**: portability verified by path copy; a second machine is M1 acceptance.

## Known issues found and fixed during M0

1. `schtasks` queries for non-existent tasks raised native stderr and aborted under `$ErrorActionPreference='Stop'` — fixed in `rollback.ps1` (already in dev folder).
2. `verify.ps1` summary line used a fragile format expression — fixed; exit code now 0.
3. mihomo tried to download `geoip.metadb` on first `-t` — `geoip.metadb` is now copied by `fetch-core.ps1` (optional) and bundled locally in `bin/mihomo`.

## Next: M1

1. .NET 8 service + CLI skeleton (`status`, `doctor` first).
2. Live switch: stop old tasks → `install.ps1` → run acceptance (normal / upstream-down / crash / reboot).
3. Keep `rollback.ps1` tested before every change.
