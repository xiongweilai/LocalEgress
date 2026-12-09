# M1 Report — .NET Service, CLI, Tray

Date: 2026-12-08
Status: **M1 acceptance complete** — normal / upstream-down / crash / reboot / uninstall-reinstall all passed
Stack: .NET Framework 4.8 (csc, C# 5) — see "Stack decision" below

## Delivered

| Component | Path | Notes |
|---|---|---|
| Core library | `src/Core.cs` | config (JSON), logging, probes, mihomo renderer, state, supervisor state machine |
| Windows service | `src/Service.cs` | `LocalEgress.Service.exe`; `--console [sec] [--keep]` for debugging |
| CLI | `src/Cli.cs` | `LocalEgress.exe` with `install/uninstall/start/stop/status/doctor/verify` |
| Tray | `src/Tray.cs` | green/yellow/grey status light, menu: logs/config/exit |
| Build | `build.ps1` | compiles with `csc`; stops service + tray before build, restarts after |

## Stack decision (deviation from plan, documented)

The machine has no .NET SDK, and the official installer endpoint (`builds.dotnet.microsoft.com`) was unreachable (HTTP 000). The built-in .NET Framework 4.8 `csc.exe` was used instead (C# 5 syntax, zero NuGet dependencies).

Impact:
- Config JSON fields, CLI behaviour, and `verify.ps1` contract are unchanged.
- Migrating to .NET 8 later is mechanical: add `.csproj`, keep the same classes; `JavaScriptSerializer` can be swapped.
- No single-file publish / cross-platform yet (not needed for M1).

## Behaviour (equivalent to the PowerShell prototype)

- Probe upstream; render mihomo config and run `mihomo -t`; start core; wait for adapter.
- Disable TUN adapter IPv6; add gateway /32 route; TCP health check.
- Upstream gone → stop core, delete route, flush DNS.
- Health check every 20s, 3 failures → restart; backoff 5/15/60s; pause after 3 failures in 10 min.
- Adopt an existing mihomo process at startup.
- Write `data/status.json` every tick for CLI/tray.

## Real-machine switch

1. Old `SpeedLink-*` tasks stopped (later **disabled**, so they do not compete at logon).
2. `LocalEgress.exe install` created the service (`AUTO_START`) and governor tasks.
3. Service adopted the running core; `verify.ps1` 10/10 PASS.
4. Tray task registered at logon.

## Acceptance results

| Scenario | Result |
|---|---|
| Normal | verify 10/10; Google 200 |
| Upstream down | port gone 0.92s, TUN removed **2.00s**, proxy off 0.95s, Baidu 200 |
| Upstream back | TUN healthy ~1.9s after port is up |
| Core crash | service restarted mihomo, recovered in **17.3s** (optimisation backlog) |
| Tray | process running, reads `status.json` |
| Reboot | **PASS**: service 19:38:04, tray 19:38:05, governor 19:38:11; TUN takeover 3.3s after upstream port |
| Uninstall live | **PASS**: service/tasks removed, Meta gone, proxy 0, Baidu 200; reinstall recovered TUN in 7s, verify 10/10 |

## Issues found and fixed

| Issue | Fix |
|---|---|
| No SDK / download blocked | use .NET Framework 4.8 `csc` |
| `Timer` ambiguity in tray | explicit `System.Windows.Forms.Timer` |
| Build fails with CS0016 (DLL locked) | build stops service |
| Still locked | tray also loads the DLL; build stops tray too |
| Chinese locale `sc query` matching | stop service unconditionally, then check existence |
| Reconnect click during splash | acceptance script waits for the connect button; product TUN starts 1.9s after port |
| Old tasks could compete after logon | disabled; rollback script re-enables before starting |
| Reinstall did not start the governor | CLI called `install.ps1` with `-SkipStart`; removed the flag and restarted the guard |

## Current commands

```powershell
D:\LocalEgress\bin\app\LocalEgress.exe status
D:\LocalEgress\bin\app\LocalEgress.exe install
D:\LocalEgress\bin\app\LocalEgress.exe uninstall
D:\LocalEgress\bin\app\LocalEgress.exe doctor
D:\LocalEgress\bin\app\LocalEgress.exe verify
```

## Pending

1. Crash recovery optimisation (target ≤10s): skip `mihomo -t` on restart, shorten health wait.
2. M2: rules engine (3 presets + custom validation), multi-upstream/failover, conflict detection.
3. Optional: install .NET 8 SDK and migrate.
4. Minor: `status.json` `proxyServer` may be empty right after a switch (cosmetic).
