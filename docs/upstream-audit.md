# Upstream audit ("雷霆检查") — 2.3.1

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
| P3 | DNS ownership — **sentinel** (see below) | a public Chinese resolver (114.114.114.114, 223.5.5.5, 119.29.29.29, …) is in the adapter's resolver list; anything else is `untested(owner-unverified)` |
| P4 | key-site region | the region any key site reports differs from the P1 exit country |
| P5 | WebRTC | a real STUN binding answers with an address that is **not** the P1 exit address. A binding that echoes the P1 exit is a `pass` — the same rule `audit::webrtc_verdict` applies |
| P6 | system proxy residue | the WinINET proxy is on, is all-loopback, and that port is dead |
| P7 | AI-domain fake IP | a domain from `agentCompat` resolves into 198.18.0.0/15 |

`untested` reasons are machine words (`owner-unverified`, `region-not-exposed`, `no-public-ipv6`,
`no-source-replied`, …). They are printed, not hidden.

### Sources and parsing (2.3.1, T1)

The 2.3.0 real-machine run (2026-12-29, 06:14) failed P2/P4/P7 for reasons the evidence lines themselves
showed; the fixes are source and rule changes, each with a sample test:

| probe | 2.3.0 | 2.3.1 | why |
| --- | --- | --- | --- |
| P2 sources | `ipv6.lookup.test-ipv6.com:80/ip/`, `api6.ipify.org:80`, `v6.ident.me:80` | `v6.ident.me:443`, `api6.ipify.org:443`, `ipv6.icanhazip.com:443` — AAAA by DoH through the upstream, then a **pinned direct** TLS read | every plain-HTTP endpoint answers `301` to `https://…` (the probe read the redirect page, `payload:html`), and the local resolver answers these names with `198.18.0.0/15` stubs, so neither by-name nor by-name-over-socks5 can reach an echo |
| P2 parser | IPv4 only | IPv4 **or** IPv6, bracketed, or the first literal in a one-line prose answer; HTML is tagged, never mined | the echo services answer a bare `2607:…` address, which the old parser called "could not be parsed" |
| P4 sources | the key site's 302 `Location` only | key-site redirect first, then `www.cloudflare.com/cdn-cgi/trace` (`loc=`) and `ipinfo.io/country`, both over HTTPS through the upstream | modern Google answers `200`, so P4 was permanently `untested(region-not-exposed)` |
| P7 rule | first **IPv4** answer, `None` otherwise | any answer counts; only a `198.18.0.0/15` answer is a leak; no answer anywhere is `untested` | the field sample resolved to IPv6 only, so a clean reading was reported as `resolve-failed` next to the two addresses |

The TLS path is the only new consumer of `ureq`'s rustls client (`fetch_https_via_proxy` /
`fetch_https_text_via_proxy`, `socks5h` so the **exit** resolves the name). Every other probe keeps its
hand-written plain-HTTP socket. Failure words in evidence are structured (`timeout`, `http-301`,
`payload:html`, `transport:connect-refused`), never a clipped body prefix — 2.3.0 wrote
`response_could_not_be_parsed:_response_h`, half a word.

**P2's reading is direct on purpose (2.3.1).** The AAAA records are fetched over DoH **through the upstream**
(`dns.google/resolve`), because this machine's resolver stubs these names; the echo request itself then goes
**straight out** — `fetch_https_pinned` keeps the name in SNI and `Host:` and pins the connection to that
address. An echo asked *through* the upstream could only ever return the exit's address, which would make every
run a `pass` by construction. So: an address in the machine's own `/64` is a `leak` (v6 leaves the tunnel), an
address outside it is a `pass` (v6 is carried somewhere else), silence everywhere is `untested`
(`no-echo-source`) unless the machine has no public v6 at all (`pass`, `no-public-ipv6`). Evidence carries
`path=direct-v6` so a reader can see which half was direct, and every source keeps its own token
(`host=2a01:…`, `host=doh:timeout`, `host=transport:…`).

**What a P4 `pass` still does not mean:** the region echoes are asked through the same upstream, so they
measure what a big CDN sees, not what every key site sees. P4's rule stays "the region a key site reports
agrees with the P1 exit country"; a run where no region is exposed stays `untested(region-not-exposed)`.

### What this build will not claim

- **P3 is a sentinel probe** (2026-12-29 decision, R1): it can only *prove a leak*. A Chinese public resolver
  in the list is evidence; a foreign-looking list is not proof of ownership, so the rest is
  `untested (owner-unverified)` — and that is the **expected** reading on a clean machine, not a defect and
  not a pass.
- **P4** concludes only from a region a source actually reports (redirect suffix, `loc=`, or a bare country
  code). No region anywhere → `untested` (`region-not-exposed`); the P1 exit country is never substituted for
  a P4 reading.
- **P2** needs the machine's own public v6 prefix as the operand. Without one, the probe still reports
  whether a v6 echo answered and says `no-public-ipv6` instead of guessing a prefix; with one and no echo,
  it stays `untested(no-echo-source)` rather than calling silence a pass.
- **P7** never claims a pass on a domain it did not resolve, and never calls a real public answer
  "unmeasurable" — that was the 2.3.0 self-contradiction.

### Sentinels and the tier (R1)

The tier answers "did anything leak", so the sentinel is excluded from the *untested* side and keeps full
weight on the *leak* side:

- every non-sentinel probe `pass` and no `leak` anywhere (sentinel included) → `tier=passed`, and the gold
  capsule may light;
- a sentinel `leak` → `leak-found`, exactly like any other leak;
- any non-sentinel `untested` → `passed-with-untested`, never gold, and the untested rows are named;
- a short or empty report is still `passed-with-untested`: "not measured" is never "all clear".

The table keeps all seven rows. A sentinel row is **never** shown as `pass` and never hidden; when the sentinel
answers `untested`, the panel adds one line saying that this reading can only prove a leak.

**A gold report is not reachable on a v6-carrying WAN while `ip.ipv6=false`** (2026-12-29 decision, R5-1). P2
then reads `leak` on every run — a correct reading, not a probe fault — so `tier` is `leak-found` and the gold
capsule stays dark, no matter how well the other six probes do. That is the shipped product stance: the way to a
gold report is j4.7 (the tunnel carrying IPv6, or an explicit decision that v6-egress is known behaviour), not
a looser verdict rule. Do not "fix" P2 to make the capsule light: this paragraph exists so nobody tries.

## Patch items (J4)

A leak is told first (J3). A patch runs only when the operator asks for it — `auto_patch` is off.

| item | leak | action | status |
| --- | --- | --- | --- |
| j4.1 | P2 | start the core and let the tunnel carry traffic off the physical adapter | **implemented** (consent + re-check + rollback), **gated**: offered only when the tunnel carries IPv6 (`ip.ipv6=true`) |
| j4.2 | P3 | take the resolvers over | proposal only; `patch-result … not-implemented` |
| j4.3 | P6 | clear the dead loopback proxy residue in the user hive | **implemented** (window clears, service re-checks P6) |
| j4.4 | P7 | switch the fake-IP mode off | proposal only; `patch-result … not-implemented` |
| j4.5 | P1/P4/P5 | tell only — nothing is patched | by design |
| j4.6 (proposal) | P5 | WebRTC/UDP out of the tunnel (`docs/雷霆检查-2.3.1-WebRTC补位提案.md`) | proposal only — **this number is the UDP item** |
| j4.7 (proposal) | P2 | make the tunnel carry IPv6 | proposal only — the item that would make P2's leak clearable |

Both the service and the window ask `patchable_when(carry_v6)`: on a v4-only tunnel a p2 leak has no patch, so
j4.1 is neither listed nor run. A request that names it anyway is closed with
`patch-result item=j4.1 result=refused note=v6-not-carried: …` — refused, not failed, because nothing ran.
Field evidence (2.3.1, 07:43) is what set this: the takeover started, verified, re-read the same leak and rolled
back, at the cost of deleting and recreating the shared `Meta` adapter.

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
  "standby_default": true
}
```

`enabled` and `standby_default` are `bool?`: **absent means the new behaviour**, so an install that
predates this section starts as an inspector, not a TUN grabber. The escape hatch is an explicit `false`.

`standby_default` was called `standby_when_passed` in the first 2.3.0 build. The old spelling is still read as
a `serde` alias, so an existing `localegress.json` keeps working unchanged; only the name moved, not the
behaviour (R4.2 — "passed" was always the only state in which the service stands by).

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

Triggers: `service-start` | `manual` | `upstream-change` | `patch-recheck` | `expiry` | `recovery`.
Tiers: `passed` | `passed-with-untested` | `leak-found` | `upstream-down`.

**Encoding (T1.4, 2.3.1).** Every log file is UTF-8, and a **newly created** file starts with a UTF-8 BOM
(`fsx::UTF8_BOM`): the content was already UTF-8, but PowerShell 5.1 and Notepad read a BOM-less file as ANSI,
so a Chinese adapter name in P3's evidence (`192.168.1.1@以太网`) displayed as `192.168.1.1@浠ュお缃?`. The BOM
is written once per file, never on append. A reader that wants the text can use `Get-Content -Encoding UTF8`
on any build; a reader that uses the default now gets the same characters.

### Known leaks (T3.2, 2.3.1)

A leak is permanent until patched, so the same reading returns every check. Each finished report's leaks are
recorded in `data/known-leaks.json`:

```json
[{ "probe": "p5", "fingerprint": "p5|exit-mismatch|public=203.0.113.9;exit=198.51.100.7",
   "evidence": "public=203.0.113.9;exit=198.51.100.7", "firstSeen": "2026-12-29 06:17:00" }]
```

- the fingerprint is `<probe>|<reason>|<evidence>` — the same token the row carries, so a changed reading is a
  **new** leak with its own first sighting;
- the file is written when a fingerprint is seen for the first time (`audit-leak-known first-seen=…`) and read
  back at startup, so a restart does not reset "known since";
- the window matches its rows on `probe + evidence` and labels a repeat
  `known, not patched · first seen <time>`; a reading absent from the book is tagged `new`. The row's verdict,
  reason and evidence are unchanged — this is a label, not a second judgement;
- `status.audit.knownLeaks` is the published copy of the book.

### Standby, the old recovery entry, and a failed verify (T2, 2.3.1)

- **One button, one meaning.** In standby (audit active, no tunnel) the TUN row's entry is the audit's patch
  chain, not a core start: the window offers `补位接管` for j4.1/j4.3, and `nothing to patch while standing by`
  when this report has no item this build can patch. A stale `recovery-request.json` written by an older window
  is logged as `recovery phase=redirect reason=audit-standby patchable=…` and consumed without spawning.
- **The old table follows the audit.** While standing by, the controller / core / TUN / recovery rows read
  `audit standby: …` in the neutral tone: no core and no TUN is the expected state, not a fault. Only
  `tun-start-failed` — something spawned and failed — stays red, and the two areas can no longer contradict.
- **A failed verify carries its operands** (`verify result=failed reason=not-serving core-tun=… adapter=…
  up=… ipv4=… baseline=… healed=… waited=…ms`). 2.3.0 wrote `tun-state … reason=verify-failed` and nothing else.
- **A recovery is written down against the audit.** `recovery phase=enter audit-state=… audit-tier=…` before the
  takeover, `recovery phase=exit result=ok|failed …` after it; a successful takeover asks for
  `trigger=recovery` because the table was measured on a path without a tunnel and is no longer evidence about
  this machine.

### What an `upstream-change` really is (S5, R4.3)

A re-check is triggered by a **change of fingerprint**, never by a clock or by a rebuild of the same facts.
The fingerprint (`audit_runner::fingerprint`) is built from exactly these components:

1. `active_upstream` — which upstream the live config designates as active;
2. `preset` — the routing preset in force (`global`, `rule`, `direct`, …);
3. `outbound_interface` — the physical interface the traffic is told to leave by;
4. `upstream` — the boolean "is the upstream socket reachable", which flips on upstream-down/up.

Anything outside that list (a new node label that does not change the four above, a settings write that leaves
them identical, a service restart inside the debounce window) does **not** raise `trigger=upstream-change`.

### The evidence layer (R2)

The same file carries the service's tunnel decisions, one line per fact — written on a best-effort basis: a
failed write never changes a decision.

```
tun-state version=2.3.1 to=not-started reason=service-start
tun-state from=not-started to=starting reason=boot-core-spawn
heal phase=enter trigger=boot-start verdict=checking basis=adapter-table+pnp-table
heal phase=exit trigger=boot-start verdict=clean basis=adapter-none+pnp-none
pnputil cmd=pnputil-remove-device:LocalEgress exit=0 gone=1 waited=512ms verdict=removed out=none
holder pid=4242 path=D:\Other\mihomo\mihomo.exe rule=outside-root verdict=foreign
verify result=ok core-tun=true adapter=if35 baseline=present healed=0
verify result=failed reason=not-serving core-tun=tun.enable=false adapter=absent up=- ipv4=- baseline=none healed=0 waited=15012ms
recovery phase=cooldown-enter wait_ms=9000 since-tun-fail=1200
recovery phase=enter audit-state=leak-found audit-tier=leak-found
recovery phase=exit result=ok reexamine=recovery-recheck
recovery phase=redirect reason=audit-standby audit-state=leak-found patchable=j4.1
audit-recheck-due why=recovery-took-over state=leak-found
core-spawn n=2 pid=5150 gap=9000ms
cutover phase=start existing-core=0
cutover phase=stop request=scm core-exit=job-object
```

`tun-state` uses the service's five internal words — `not-started`, `starting`, `tun-healthy`,
`tun-not-serving`, `start-refused` — which never appear in `status.json`.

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

- **WebRTC / UDP is told, not carried (J4.5, T3).** P5 stays a real STUN binding, and a `direct-udp` answer
  that differs from the P1 exit is a leak this build does not patch: the user is told, and a repeat of the same
  reading is labelled with its first sighting. `docs/雷霆检查-2.3.1-WebRTC补位提案.md` registers the three
  candidate mechanisms (UDP into the TUN, UDP blocking, a browser-side hint) with their costs and rollbacks.
  Nothing from that proposal is implemented.
- P3 is a sentinel by decision (2026-12-29): it can only prove a leak, and `untested(owner-unverified)` is its
  normal reading. j4.2/j4.4 remain proposals awaiting a decision (U10).
- The audit is a report about the upstream, not a guarantee about every application: a process pinned to a
  foreign interface still bypasses it.
