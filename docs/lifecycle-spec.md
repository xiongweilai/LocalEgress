# LocalEgress runtime state lifecycle and recovery spec

**Version:** discussion draft
**Date:** 2026-12-17
**Scope:** Windows service, mihomo TUN, per-user system proxy, GUI/tray, install and uninstall

## 1. Goal

Every time LocalEgress changes Windows network state it must be able to answer four questions:

1. Which process owns this change?
2. Where is the exact pre-change state stored?
3. Which exit paths undo this change?
4. If the process disappears abruptly, who completes the recovery on the next start?

Every temporary network change is managed as a **takeover lease**. The baseline is saved before the takeover starts; only state that this lease actually created or modified is undone; recovery is repeatable; and the recovery record is not deleted until the result is confirmed.

## 2. What actually changes today

| Item | Current owner | Current behaviour | Current recovery |
|---|---|---|---|
| mihomo process and TUN | LocalEgress service | starts mihomo; records PID, creation time and executable path | a normal stop and the service-start recovery only stop the process that matches this lease; on an identity mismatch the journal is kept and the state becomes `recovery-required` |
| TUN routes and the upstream gateway host route | LocalEgress service | snapshots the routing table before mihomo starts; once the TUN appears, records the new routes by interface index, then adds and verifies the gateway `/32` route with next hop `0.0.0.0` and metric 1 | no longer deletes same-destination routes first; only the entries added in this round are matched by destination/next hop/interface/metric/store. Verified once before and once after release; same-destination routes on other interfaces are left alone |
| TUN adapter IPv6 binding | LocalEgress service | when the config asks for it, reads the original binding state first, then disables IPv6 | modified only when the original state was readable; the current state is compared before restoring and only a disabled state written by LocalEgress is restored |
| DNS cache | service / watchdog / uninstaller | runs `ipconfig /flushdns` | this clears a cache, it is not a persistent setting; the cache itself is not restored |
| Current user's Windows system proxy | `proxy-guard.ps1` in the user session | on every takeover round records whether a value existed, its type and value in `%LOCALAPPDATA%\LocalEgress\proxy-lease.json`, then changes `ProxyEnable`/`ProxyServer` per policy | when the service stops, the current value is compared with what the guardian wrote; if equal, this round's baseline (including `ProxyOverride`) is restored, otherwise the user's change is kept and a conflict is logged. `restore_on_exit` is wired in |
| GUI | current user | closing the main window hides it to the tray | closing the window does not stop the service and does not release the TUN; this is the intended behaviour today |
| App rules, proxy outbound and mode | configuration file | written to `localegress.json` | this is the user's persistent configuration, not temporary state, so it is not rolled back when the takeover stops |

The current source does not modify the physical adapter's IPv4 address, gateway or DNS, and does not touch the Windows firewall on that main path. The hotspot / phone-tethering script has its own lifecycle and is not yet part of the LocalEgress takeover lease.

The old standalone `watcher.ps1` has been reduced to a compatibility entry point: it can only start the Windows service and no longer creates routes or cleans up by process name. `install.ps1` now registers the Windows service and the per-user proxy task instead of creating a second TUN watchdog task.

One more important distinction: **"direct for everything" means the TUN is still running and every rule result is DIRECT; "stop takeover" means the TUN is removed and temporary system state is released.** "Close the window" is a third, separate action that only hides the control UI.

## 3. Unified action semantics

UI and docs use the following action names consistently:

| Action | What the user sees | Network lease |
|---|---|---|
| Close window | the window hides to the tray; the status explicitly says background takeover is still running | kept |
| Direct for everything | the TUN keeps running but all destination traffic goes direct; can switch back at any time | kept |
| Pause takeover | the TUN/routes are released temporarily, the system proxy follows the pause policy shown in the UI; a new lease is requested when the countdown ends | released, then re-requested |
| Stop takeover | the TUN stops and the system state changed by this lease is restored; the service may stay installed | released |
| Exit LocalEgress | first state clearly whether only the GUI exits or the takeover stops too; "exit" must never mean two different things implicitly | chosen by the user |
| Uninstall | stop every owner, finish recovery, then remove tasks, service and program files | released and deleted |

The main window must show whether closing the window keeps the takeover, whether the current state is "direct for everything" or "takeover stopped", and whether the proxy is managed by LocalEgress or by the user. "Pause", "stop" and "direct for everything" must not be mixed up.

## 4. Lease record for each takeover

Before a service takeover round starts, a versioned lease record is written atomically into the ProgramData runtime directory protected by a strict ACL. The record currently contains:

- `leaseId`, `phase`, start time;
- the planned mihomo launch marker, PID, process creation time and full executable path;
- the routing table snapshot taken before start, the TUN adapter name and interface index, the list of new routes created by mihomo, and whether this lease added the target `/32`;
- whether the IPv6 binding was read successfully, the original value and whether a change was planned;
- the phases written step by step: `PREPARING`, `APPLYING`, `ACTIVE`, `RESTORING`, `RECOVERY_REQUIRED`.

Each user's HKCU system proxy belongs to that user session. The service no longer reads `LocalSystem`'s HKCU and pretends it is the interactive user state; the per-user proxy guardian manages its own lease, stored in that user's LocalAppData. The guardian task runs with the highest privileges of the current administrator account so it can read the strictly ACL-protected configuration and logs while still operating the HKCU of the same user SID. The service lease and the user proxy lease do not yet share one lease ID or an IPC transaction.

The proxy snapshot records whether the registry value was absent before, plus its content and type. The service no longer deletes pre-existing gateway routes; it adds its own exact route tuples, and the routes mihomo creates when it brings the TUN up are diffed against the pre-start snapshot. Release removes only the complete route entries added by this lease, so no original route has to be rebuilt for this step. If the user changes the IPv6 binding or the proxy during the takeover, the restore first compares the current value: it is restored only while it still matches what LocalEgress wrote; otherwise the user's new setting is kept and logged.

**Never** substitute a permanent "first install backup" for a per-round snapshot. Every lease must be based on the system state as it really was just before that round began.

## 5. Lifecycle state machine

```text
STOPPED
   | user/system start
   v
RECOVERING -- an unfinished old lease exists: verify and clean up first --+
   |                                                                     | failure
   v                                                                     v
PREPARING -- snapshot persisted -- APPLYING -- validation passed -- ACTIVE
   ^                                                                     |
   |                                                          stop / fault
   |                                                                     v
   +---------- recovery done, new lease requested <---------- RESTORING
                                                                         |
                                                                         v
                                                                      STOPPED
```

Key rules:

1. **Record first, then change the system.** The baseline and the plan are persisted atomically before anything is applied, then each item is applied and its result recorded; changing routes before writing `state.json` is not allowed.
2. **A failed start is handled as a rollback.** A failure of the TUN, of the health check or of any applied step goes through the same recovery routine as a normal stop.
3. **Recovery is idempotent.** Running it again after an interrupted `RESTORING` must be safe; already-restored resources are not destroyed twice.
4. **Only clean up resources this lease owns.** Never kill every `mihomo.exe` by process name, never delete routes blindly by gateway address; ownership is confirmed by PID + creation time + executable path, interface index and the complete route entry.
5. **Delete the record only after the recovery result is persisted.** Keep the most recent completed/conflict record so the UI can explain what happened.
6. **One resource, one manager.** The service watches the TUN and system routes; the single user-session proxy guardian watches the HKCU system proxy; the GUI only sends commands and displays state and never seizes resources itself.

The lease states should be at least `PREPARING`, `APPLYING`, `ACTIVE`, `RESTORING`, `RESTORED`, `RECOVERY_REQUIRED`. Applied items and restored items are both written to an atomic journal, and the same `session_id` links service state and user proxy state.

## 6. How exits and faults are handled

| Event | Required behaviour |
|---|---|
| User closes the GUI window | hide only; the tray keeps showing whether the service holds the takeover; network state is not restored |
| User really exits the GUI | if the service still holds the takeover, warn explicitly and offer "keep running in background / stop takeover and restore"; never mislead silently |
| User clicks stop takeover | the service runs `RESTORING`: stop the mihomo/TUN it owns, withdraw the routes this lease added, restore the system proxy state this lease still owns, then enter `RESTORED` after confirmation |
| mihomo exits abnormally, health fails | the service immediately removes this lease's TUN routes; if the config enables auto retry, a new lease is created only after the old one is cleaned up |
| Service crashes and SCM restarts it | the first step after the SCM restart is `RECOVERING`: process the old journal, then create a new lease per the auto-takeover policy; never skip recovery and overwrite the old snapshot |
| User proxy guardian is killed | KeepAlive may restart the guardian; after restart it continues or restores using the lease ID and the journal, and must not create a second "original state" snapshot |
| User logs off | the user-session guardian does its best to restore HKCU; if the user hive is already unloaded, the journal stays pending and is restored at that user's next logon before any takeover |
| Normal Windows shutdown | the service stop callback releases the system lease as far as possible; the user-session guardian handles HKCU; if shutdown runs out of time the journal stays for the next start |
| Power loss, forced shutdown, process killed | exit callbacks cannot be relied on; the next service/system start reads the unfinished journal first, compares the current state, restores, and only then may request a new lease |
| Uninstall | block new leases, stop the user guardian and the service, remove tasks/service only after recovery has completed or its failure has been reported explicitly; on failure keep the recovery program and the journal, never delete the evidence first |

Beyond `ServiceBase.OnStop`, system shutdown notifications must also be handled; but every exit callback is only a fast cleanup opportunity - the persistent journal is what recovery relies on after a forced exit. Automatic service restart is a product policy and does not mean an old unfinished state can be treated as a new one.

## 7. Recovery results the user can see

Every stop/recovery operation ends with an explicit result:

- "Takeover stopped; the routes added this round are removed; the system proxy has been restored to enabled/disabled";
- "The system proxy was changed during the takeover; your new setting has been kept";
- "Recovery did not complete: route entries are still present; the recovery record is kept and a retry entry point is offered".

The status page shows at least: takeover state, current lease age, who manages the system proxy, TUN/upstream state, whether items are pending recovery, and the last recovery result. Diagnostic logs are correlated by `session_id` and never record proxy passwords or the controller secret.

## 8. Gap between the current implementation and this spec

The first stage of the lease recovery main path is implemented. The following still needs work:

1. Service and user proxy leases are not yet linked through a common `leaseId`/IPC; the service status page can only say the proxy is managed by the user-mode guardian, not show that user's current HKCU value.
2. Route recovery currently relies on the system PowerShell `Get-NetRoute`/`Remove-NetRoute` to query and remove exact tuples; a failed query keeps the journal and blocks a new takeover, and there is no "retry recovery" button in the GUI yet.
3. The old `state.json` carried no process identity; migration only reclaims exact routes on known interfaces and never guesses and kills an old `mihomo`. If such a process still exists, the service explicitly blocks a new takeover until a human confirms.
4. During logoff the HKCU hive may be unloaded; the next logon's guardian continues with that user's journal. A GUI panel for recovery results and conflict details is not implemented yet.
5. Pause is still implemented by stopping the service; the system proxy lease is released once the guardian sees the service stopped, but the UI does not yet show the concrete result "restored to the original proxy settings". Closing the GUI still only hides the window and does not stop the service.

## 9. Suggested implementation order

1. Use live fault injection to check idempotent recovery across service crash, stop, shutdown and repeated restarts; confirm the network can still be recovered by hand while a journal is pending.
2. Add a local IPC for the user-mode proxy guardian to expose status and manual recovery retry, and link it to the SYSTEM service lease ID.
3. Show the current proxy value, the restore baseline, manual-change conflicts and a retry button in the GUI; tie the "pause takeover" result to the countdown.
4. Review uninstall messaging and the pending-recovery list for the case where the user is logged off and the HKCU hive is not loaded; today only that user's next logon guardian completes it.
