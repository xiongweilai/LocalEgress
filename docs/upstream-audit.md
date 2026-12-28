# Upstream audit ("雷霆检查") — 2.3.0

The service no longer grabs the TUN first and asks questions later. On start it waits for the configured
upstream, runs seven probes **through the path the machine's traffic will really take**, and only then
decides whether to take the machine over. When every probe passes, it deliberately stays out of the way
(no TUN, no route changes) — the upstream is already carrying traffic.

One object in `data/status.json` (`"audit"`) is the single source for the check table, the capsule and the
log. No view recomputes a verdict from other fields.

## States

| state | meaning |
| --- | --- |
| `checking` | waiting for the upstream, or running the probes |
| `passed` | a report finished; no leak, and possibly some `untested` rows |
| `leak-found` | at least one probe found a leak |
| `patching` | a consented patch item is running; a re-check follows |
| `upstream-down` | the upstream never answered inside the wait window |

`phase` refines `checking`: `waiting-upstream` | `probing` | `idle`.
Empty `state` means the audit is switched off (`audit.enabled: false`), which restores the 2.2.x flow.

Transitions are the M2 table in `le_core::audit::transition`; a pair that is not in the table is not written.

## Probes and the three-valued verdict

Every probe answers `pass`, `leak` or `untested`. **`untested` is never rounded up to `pass`** — a probe that
could not measure says so, in the table, in the tier and in the log.

| id | question | `leak` when |
| --- | --- | --- |
| P1 | exit address, asked of two independent sources | the two sources disagree |
| P2 | IPv6 | the machine has a public v6 and a v6 echo returns an address in the same /64 |
| P3 | DNS ownership | a public Chinese resolver (114.114.114.114, 223.5.5.5, 119.29.29.29, …) is in the adapter's resolver list |
| P4 | key-site region | the key site's 302 `Location` carries a country suffix different from the P1 exit country |
| P5 | WebRTC | a real STUN binding answers with the P1 exit address |
| P6 | system proxy residue | the WinINET proxy is on, is all-loopback, and that port is dead |
| P7 | AI-domain fake IP | a domain from `agentCompat` resolves into 198.18.0.0/15 |

`untested` reasons are machine words (`owner-unverified`, `region-not-exposed`, `no-local-ipv6`,
`no-source-replied`, …). They are printed, not hidden.

### What this build will not claim

- **P3** can only prove a leak: a Chinese public resolver in the list is evidence; a foreign-looking list is
  not proof of ownership, so the rest is `untested` (`owner-unverified`). U9 stays open.
- **P4** only concludes from a Google-style country redirect. A site that answers 200 everywhere gives
  `untested` (`region-not-exposed`).
- **P2** needs the machine's own public v6 prefix as the operand. Without one, the probe can only say whether
  a v6 echo answered at all.

## Patch items (J4)

A leak is told first (J3). A patch runs only when the operator asks for it — `auto_patch` is off.

| item | leak | action | status in 2.3.0 |
| --- | --- | --- | --- |
| j4.1 | P2 | start the core and let the existing TUN carry v6 away from the adapter | **implemented** (consent + re-check + rollback) |
| j4.2 | P3 | take the resolvers over | proposal only; `patch-result … not-implemented` |
| j4.3 | P6 | clear the dead loopback proxy residue in the user hive | **implemented** (window clears, service re-checks P6) |
| j4.4 | P7 | switch the fake-IP mode off | proposal only; `patch-result … not-implemented` |
| j4.5 | P1/P4/P5 | tell only — nothing is patched | by design |

A patch that fails its own re-check is rolled back: j4.1 terminates the core it started
(`patch-rollback item=j4.1 core=terminated adapter=released routes=untouched`), and the state returns to
`leak-found` instead of pretending.

## Configuration

`config/localegress.json`:

```json
"audit": {
  "enabled": true,
  "wait_seconds": 120,
  "probe_timeout_ms": 8000,
  "probe_retry": 1,
  "debounce_seconds": 30,
  "result_max_age_seconds": 1800,
  "sites": ["www.google.com"],
  "auto_patch": false,
  "standby_when_passed": true
}
```

`enabled` and `standby_when_passed` are `bool?`: **absent means the new behaviour**, so an install that
predates this section starts as an inspector, not a TUN grabber. The escape hatch is an explicit `false`.

Loaded values are clamped (`AuditConfig::normalize`, run on every service load): `wait_seconds` 1–900,
`probe_timeout_ms` 1000–20000, `probe_retry` ≤ 3, `debounce_seconds` 5–600, `result_max_age_seconds`
60–86400, at most 8 sites, blanks and dotless entries dropped.

## Log

`logs/watcher.log`, one line per fact, `k=v` and no spaces in values:

```
audit-start trigger=service-start id=3
audit-wait reason=port-closed evidence=127.0.0.1:11808
audit-ready evidence=handshake=120ms;exit=203.0.113.7
audit-probe id=3 probe=p1 verdict=pass evidence=sources=…;ip=203.0.113.7;country=SG ms=812 path=upstream-socks5
audit-retry id=3 probe=p4 attempt=2
audit-done id=3 tier=passed-with-untested leaks=0 untested=1
audit-state from=checking to=passed reason=all-passed
patch-enter item=j4.1 by=gui
patch-result item=j4.1 result=rolled-back note=p2-still-leaks
```

Triggers: `service-start` | `manual` | `upstream-change` | `patch-recheck` | `expiry`.
Tiers: `passed` | `passed-with-untested` | `leak-found` | `upstream-down`.

## Window

- **Checks** carries the audit panel: the seven rows with verdict, readings, cost and path; the tier line;
  the trigger and the finish time; `立即检查` (writes `data/audit-request.json`); and, on a leak, the patch
  items that apply. j4.2/j4.4 are listed but disabled and labelled as proposals.
- **Overview** takes its headline from the audit whenever it is active, and the gold capsule follows
  `state=passed && !expired && tier=passed`. In standby the capsule says the upstream is carrying traffic —
  there is no tunnel to describe.
- A patch is confirmed in a card that names the item and says what happens (act, re-check, roll back on
  failure).

## Known limits of this build

- Windows installs are not verified in this milestone's gate: the service and window were built and unit
  tested, not run against a real adapter on a real machine.
- P3's ownership question and j4.2/j4.4 are proposals awaiting a decision (U9/U10).
- The audit is a report about the upstream, not a guarantee about every application: a process pinned to a
  foreign interface still bypasses it.
