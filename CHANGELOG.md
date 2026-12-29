# Changelog

The Rust + Tauri line. The legacy C# 1.1.7 client lives on the `legacy-csharp` branch and is not listed here.

## 2.3.2 — 2026-12-29

**j4.8: the one item that removes something which is not ours, and only after the operator nods.** (施工包
`展开稿与施工包-强杀对面TUN.md`; mechanism and log contract in `docs/雷霆检查-2.3.2-强杀对面TUN.md`.)

### Added — j4.8 (K1–K7)

- **K1 classification** (`le-service::kill_foreign::classify`): `own` / `foreign` / `unknown`, and `foreign`
  needs **two independent evidence classes** (`name-not-ours`, `foreign-holder`, `route-holds-default`,
  `desc-other-product`). A shared friendly name is not evidence: 2.3.1 field, our tunnel and the other VPN are
  both `Meta`. While our own core runs, **every device is `unknown`** — two identical adapters cannot be told
  apart in the PnP view, and a guess there deletes our own tunnel.
- **K2 gate** (`audit::kill_decision`, pure): only this round's `p2`/`p5` leak triggers; `untested`, the
  sentinel and p7-alone never do. Skips are their own words — `no-leak`, `no-foreign-device`, `upstream-down`,
  `patching`, `silenced`, `cooling`, `capped`.
- **K3 consent**: the service only publishes an offer (`status.json` → `audit.kill`); the window writes
  `data/kill-request.json` (`approved`/`rejected`/`restore`), consumed once. An approval that names a device the
  service did not offer is refused. Nothing here can run on a timer (X8).
- **K4 execution**: snapshot → re-classify → `kill-apply` → `pnputil /remove-device <instance id>` (≤2 attempts)
  → the PnP table asked again → takeover through the same heal/spawn/verify as a normal start → one full
  re-check read back **per item** (`p2:…,p5:…,p7:…`). No process is ever touched (X7).
- **K5 rollback and restore**: a kill that does not clear every triggering leak is rolled back, half-fixed
  included (V3); a failed removal or a dead core leaves `restore=true` and the entry reachable. Restore stops
  our tunnel and clears our state — the removed adapter belongs to the other product and it rebuilds it.
- **K6 timers**: `data/kill-state.json` keeps executions for the 5-minute cooldown and the 3-per-hour cap, keyed
  by **friendly name** (a rebuilt device gets a new guid); a declined device+leak pair is remembered in
  `data/kill-declined.json` and is not offered again this session.
- **K7 evidence lines**: `kill-classify`, `kill-offer`, `kill-skip`, `kill-decision`, `kill-apply`, `kill-exec`,
  `kill-result`, `kill-rollback`, `kill-restore`.
- **Window**: a strong-kill card on the checks page — identity, evidence, trigger evidence, what it can and
  cannot fix (`ip.ipv6=false` ⇒ "this will not clear P2"), what it costs, how many are left this hour, approve
  (two clicks) / not this time / undo the last kill.
- **Version 2.3.2** across the workspace and `scripts/package.ps1`; `docs/雷霆检查-2.3.2-未测试清单.md` lists
  what this commit did **not** verify (B1–B6 have no real-machine evidence yet).

### Fixed — after the review (`审查-j4.8强杀.md`)

- **A rejection lasts the session, not the install.** `data/kill-declined.json` is gone (memory only): a service
  restart asks again, and the card carries a **重新申请** entry (`decision=reoffer`) that clears this leak's
  refusals and lets the same gate decide — cooling and the hourly cap still apply.
- **`foreign-holder` is attributed, not sprayed.** `core_holders` answers a machine-wide question, so the fact is
  attached to a device only when exactly one Wintun device exists (`kill_foreign::holder_is_attributable`). Two
  adapters on one machine can no longer be called another product's on a stranger's process plus one weak
  class; tests cover the two-device shape that used to misfire and the single-device B1 shape.
- **Log names recorded.** The K7 section of the doc now maps every name in the package to the implemented one and
  says which are new (`kill-skip`, `kill-rollback`) and which are not implemented (`decision=expired`).

### Fixed — after the B1 field run (`整改包三-j4.8真机.md`)

The first field run of 2.3.2 (2026-12-29 09:33) produced no card, and the log said why: three Wintun nodes, all
`unknown`, `Meta evidence=none`, `kill-skip reason=no-foreign-device foreign=0`, repeated every ~3 seconds.

- **The device↔adapter join never matched.** `Get-NetAdapter` spells the id `SWD\Wintun\{…}` while the PnP table
  spells it `SWD\WINTUN\{…}`; the comparison was `-ceq`, so every device came back with `ifIndex=0` and an empty
  description — `route-holds-default` and `desc-other-product` could not speak at all. Now `-ieq`, and
  `-IncludeHidden` keeps a disconnected adapter in the join.
- **`foreign-holder` is attributed per device by the default route** (`kill_foreign::holder_instance`): a TUN-mode
  core only captures traffic through the adapter that carries `0.0.0.0/0`, and a node without an adapter cannot be
  held. The fact lands on that single adapter; two carriers or none ⇒ nobody. The old "exactly one Wintun device"
  rule meant a three-node machine attributed it to nobody, which is exactly what B1 hit.
- **A residual node is never a target.** `stale-node` is recorded and explained, never counted as a positive class,
  and a node without an adapter is always `unknown`.
- **The offer only names the leak's path** (`audit::kill_offer_target`): `foreign` **and** `carriesDefault`. A
  device with no default route is listed but never offered, and the gate says so in its own word —
  `foreign-no-default-route`. Killing an adapter the traffic never crosses would disconnect somebody's VPN and
  leave the leak in place.
- **`silenced` / `capped` were unreachable**: the "no device to remove" door closed first, so the refusal state and
  its 重新申请 entry could never appear. Those two now pass that door.
- **`kill-classify` / `kill-skip` are written per change** (`ClassifyLog` / `SkipLog`), plus one `class=gone` row
  when a node disappears. A wall of identical rows is not evidence.
- **The checks page names every device it looked at**, with each evidence class in words, "residual node (no
  adapter)" and "carries no default route" spelled out — the card appears even when the gate offered nothing.

## 2.3.1 — 2026-12-29

**After the first real-machine run of 2.3.0: the probes measure again, standby stops looking broken, and a known
WebRTC leak stops reading like news.** (整改施工包二 T1–T5; merge and tags stay frozen.)

### Fixed — probes (T1)

- **P2 has its local operand again**: the adapter walk asked `GetAdaptersAddresses` for `AF_INET` while its
  doc said `AF_UNSPEC`, so `public_ipv6()` was empty on every machine. P2 therefore printed `local=-` and read
  `pass` ("nothing to leak") over a live `2409:…` echo — the exact inversion the probe exists to prevent. The
  walk now asks `AF_UNSPEC`, prints one `/64` per subscriber network, and a regression test fails if a walk
  ever returns IPv4 only.
- **A `/64` prefix counts as the address it prefixes**: `same_prefix64` parsed its operands with
  `parse::<Ipv6Addr>()`, so the evidence line's own `2409:8a50:4a4:4880::/64` never parsed and a same-`/64`
  echo read `pass` (field, 07:29). Both forms are read through one literal helper now, and the sample test
  feeds the exact field pair.
- **P2 asks IPv6 echo services over HTTPS** (`v6.ident.me`, `api6.ipify.org`, `ipv6.icanhazip.com`). Every
  plain-HTTP endpoint used in 2.3.0 answers `301` to `https://…`, so the probe was reading a redirect page —
  the field evidence showed `response_could_not_be_parsed:_response_h` on all three. The TLS path is
  `probe::fetch_https_via_proxy` (`socks5h`, so the exit resolves the name); plain-HTTP probes keep their
  hand-written socket.
- **P2 resolves by DoH and reads direct.** The local resolver answers these three names with `198.18.0.0/15`
  stubs, so neither a by-name connect nor a by-name socks5h request can reach an echo (field: every source
  `transport:io-unexpected-end-of-fi`). 2.3.1 fetches the AAAA records over DoH **through the upstream**
  (`dns.google/resolve`, `probe::resolve_aaaa_via_doh`) and then connects **directly to that address** with the
  name kept in SNI/`Host:` (`probe::fetch_https_pinned`). Asked through the upstream, an echo could only ever
  return the exit address — a `pass` by construction; read direct, an answer in the machine's own `/64` is the
  v6 leak this probe exists to find. Evidence now carries `path=direct-v6`. Verified on the dev machine
  (2026-12-29): `ipv6.icanhazip.com` and `v6.ident.me` both answer `2409:8a50:4a4:4880:…`, i.e. P2 correctly
  reads `leak` while the core keeps `ip.ipv6=false`.
- **The payload parser reads IPv6**: a bare `2607:…`, a bracketed `[…]`, or the first literal in a one-line
  prose answer. HTML is tagged `payload:html` and never mined. 2.3.0 accepted IPv4 only, which is why a correct
  IPv6 echo was reported as unparseable.
- **P4 has a region ladder**: the key site's redirect first, then `www.cloudflare.com/cdn-cgi/trace` (`loc=`)
  and `ipinfo.io/country` over HTTPS through the upstream. Modern Google answers `200`, so the old single
  operand left P4 permanently `untested(region-not-exposed)`. A region no source reports still stays
  `untested`; the P1 exit country is never substituted for a P4 reading.
- **P7 judges on any answer**: any resolved address counts, only a `198.18.0.0/15` answer is a leak, and only
  "no answer at all" is `untested(resolve-failed)`. 2.3.0 kept the first **IPv4** address only, so the field
  sample (`claude.ai`/`anthropic.com` → `2607:6bc0::10`) was reported as unresolvable next to its own two
  addresses. Rule: `audit::p7_verdict`.
- **Evidence keeps a whole word per source**: `sources=host=addr;host=payload:html;…` replaces a clipped blob;
  failures are structured tokens (`timeout`, `http-301`, `payload:html`, `transport:…`).

### Fixed — standby and recovery (T2)

- **One button, one meaning.** In standby the TUN row's entry is the audit's patch chain (`补位接管` → j4.1 /
  j4.3, or `nothing to patch while standing by`), never a core start; a stale `recovery-request.json` is logged
  as `recovery phase=redirect reason=audit-standby patchable=…` and consumed. 2.3.0 let `leak-found` fall
  through to a spawn, so the same button meant "re-heal" or "take over".
- **The old check table follows the audit**: while standing by, controller / core / TUN / recovery read
  `audit standby: …` in the neutral tone. Only `tun-start-failed` (something spawned and failed) stays red.
- **A failed verify carries its operands**: `verify result=failed reason=not-serving core-tun=… adapter=…
  up=… ipv4=… baseline=… healed=… waited=…ms` — 2.3.0 logged `tun-state … reason=verify-failed` and nothing else.
- **A recovery is written against the audit**: `recovery phase=enter audit-state=… audit-tier=…`, then
  `phase=exit result=…`; a successful takeover asks for `trigger=recovery` because a table measured without a
  tunnel is no longer evidence about this machine.
- **The patch entry does not offer a fix it cannot deliver.** 2.3.1 field, 07:43: with `ip.ipv6=false` the j4.1
  takeover started, verified, re-checked `p2 leak`, and honestly rolled back — after deleting and recreating the
  shared `Meta` adapter, which the user's other VPN then rebuilds. `standbyPatch` now takes the core's `ipv6`
  reading and, when the tunnel cannot carry v6, offers nothing for a v6-only leak and says why (j4.7 pending).
- **The window names itself `gui`** in the request files, so the service logs `patch-enter item=… by=gui` —
  the word R5 names — instead of `by=LocalEgress window`.

### Fixed — logs and known leaks (T1.4, T3)

- **Log files are UTF-8 with a BOM on creation.** The bytes were always UTF-8; PowerShell 5.1 read the BOM-less
  file as ANSI, so `以太网` displayed as `浠ュお缃?`. One BOM per file, never on append.
- **Known vs new leaks**: each report's leaks are stored in `data/known-leaks.json` keyed by
  `<probe>|<reason>|<evidence>`; a repeat is labelled `known, not patched · first seen <time>` and a new reading
  keeps `new`. `status.audit.knownLeaks` publishes the book; a restart does not reset it.
- **P5 is told in a sentence**: the WebRTC row now says what the two addresses mean (UDP goes out without the
  tunnel; a page can read the carrier address, not the exit), not just `exit-mismatch`.

### Changed

- Version 2.3.1 across the workspace and `scripts/package.ps1`.
- `docs/upstream-audit.md` documents the 2.3.0→2.3.1 source/rule changes, the failure tokens, the log encoding,
  the known-leak book, the standby recovery semantics and the verify failure fields.
- `docs/雷霆检查-2.3.1-WebRTC补位提案.md` registers the three UDP mechanisms (into the TUN / blocked / browser
  hint) with cost and rollback — **proposal only, zero implementation**.
- `docs/雷霆检查-2.3.0-规格修订注.md` gained the P2/P4/P7 revision notes.

### Not changed

- P5's verdict and evidence format: this build tells, it does not patch UDP (J4.5 / T3.1).
- Merge to `main`, tags and release: still frozen pending the T-package review and the six-step R5 run.

## 2.3.0 — 2026-12-29

**The service stops guessing: it now inspects the upstream before it takes the machine over.**

### Added

- **Upstream audit (七探针 / "thunder check")**: on start the service waits for the configured upstream
  (S1–S4, window 120 s by default), then runs seven probes through the path the traffic will really use —
  exit address from two sources, IPv6, DNS ownership, key-site region, WebRTC via a real STUN binding,
  system-proxy residue, and fake-IP answers for `agentCompat` domains. Every probe answers `pass`, `leak` or
  `untested`; a probe that could not measure never counts as clean.
- **A gate instead of a grab (J1)**: with all seven passing the service stands by — no TUN, no route changes —
  because the upstream is already carrying traffic. A leak or an unreachable upstream is told, not silently
  patched, and the service keeps holding the lease without touching the machine.
- **Consented patch items (J4)**: j4.1 (v6 takeover using the existing core) and j4.3 (clear a dead loopback
  proxy residue) run only on an explicit window request, re-check their own probe immediately, and roll back
  when the leak persists. j4.2 (DNS takeover) and j4.4 (fake-IP switch) are recorded proposals, not actions.
- **`status.json` grew an `"audit"` block** — state, phase, wait seconds, expiry, patch item/note and the last
  report. It is the single source for the capsule, the check table and the log.
- **Checks view** shows the audit table (seven rows, verdict, readings, cost, path), the tier line, the trigger
  and a `立即检查` button; **Overview** takes its headline from the audit and only turns the capsule gold on a
  passed, unexpired, seven-probe report.
- **`docs/upstream-audit.md`** documents the probe rules, states, log lines, config keys and what this build
  refuses to claim.

### Changed

- `config/localegress.json` gained an `audit` section. Absent means the new behaviour: `enabled`,
  `standby_default` are `bool?` and default to on. Values are clamped on every service load.
- **`standby_when_passed` is now `standby_default`** (R4.2). Only the name moved: "stand by" was always the
  answer to a passed report, and the field never meant "stand by while passing". The old spelling is read as a
  `serde` alias, so an existing `localegress.json` keeps working — no migration step, no behaviour change.
- **P3 is a sentinel probe** (R1, decided 2026-12-29, U9): it can only *prove a leak*. On a clean machine its
  `untested(owner-unverified)` reading is the expected one, so it no longer drags the tier down to
  `passed-with-untested`; a sentinel `leak` still carries full weight. The check table keeps all seven rows and
  a sentinel row is never shown as `pass`.
- The supervisor's start path now runs the audit gate before healing and spawning the core; a recovery
  request during standby is consumed without starting a core (the takeover button is j4.1).
- **The evidence layer (R2)**: `watcher.log` gained structured lines for the tunnel's five internal states
  (`tun-state`), the heal decision and the layers it looked at (`heal`), every `pnputil` call with its exit
  code and poll result (`pnputil`), every running core with the rule that classified it (`holder`), the
  verifier's readings or the reason it stood down (`verify`), the recovery cooldown and every spawn
  (`recovery`, `core-spawn`), and overlay start/stop (`cutover`). A failed write changes no decision.
- Version is 2.3.0 across the workspace and the packaging scripts.

### Behaviour change on upgrade

An overlay upgrade from 2.2.x now **finishes in standby** instead of taking the tunnel: the audit runs first,
and with no leak it deliberately leaves the machine alone. The first start after an upgrade therefore shows a
gold capsule reading "the upstream is carrying traffic" and no TUN adapter; `audit.enabled: false` restores the
old grab-first flow, and j4.1 is the consented takeover.

### Verified

- `cargo check --workspace --all-targets` clean; `cargo test -p le-core` 213 passing (24 audit/state-machine
  unit tests + 1 config clamp test), `cargo test -p le-service` 57 passing, frontend `npm test` 30 passing and
  `npm run build` clean.
- Three `le-core` tests still fail in an un-elevated shell (DACL read-back under `win::acl`, `render`,
  `controller`); they need an elevated process and are unrelated to this release.

### Not verified

- A real Windows install: service start, tray, window rendering, TUN behaviour under the new gate, and the
  six-step field walk-through (R5) — see `docs/雷霆检查-2.3.0-R5真机验收.md`.
- j4.2/j4.4 (U10) are proposals awaiting a decision; P3's hard-test method is deliberately out of scope.

## 2.2.16

Refuse to start under a foreign TUN holder, prove the leftover device is gone, and report honestly.
Earlier 2.2.x entries are in the commit history.
