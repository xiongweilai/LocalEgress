# Changelog

The Rust + Tauri line. The legacy C# 1.1.7 client lives on the `legacy-csharp` branch and is not listed here.

## 5.1.0 — 2026-12-30

**The exit batch: quitting leaves nothing behind, DNS goes out over the proxy instead of the carrier, a v4-only
tunnel stops swallowing every AAAA, and the window that says goodbye is actually on screen.**

### Fixed — quitting leaves the machine as it found it

- **Quit hands the tunnel back before it leaves.** `quit()` (tray *and* the in-window quit, which used to call
  `app.exit(0)` straight away) writes the same one-shot release the button writes, waits — bounded at 5 s — for
  `standby`, and only then restores a still-live loopback system proxy and exits. 5.0 exited with the service
  still carrying the tunnel, so `LocalEgress-TUN` outlived the window with a default route nothing served:
  "internet only, no LAN".
- **`stop()` cleans up too**: `remove_stale_adapter_detailed`, `flush_dns_cache` (it had no caller at all),
  `adapter=false`, phase back to `standby`, live samples cleared for standby.
- **The exit overlay is drawn before the work.** The window is un-minimised, shown, raised above other windows
  and focused; `app-exiting` is emitted before any release work starts; the 3 s minimum is counted from the
  press rather than from the release, so a slow release extends it instead of eating it. The real reason the
  animation was never visible is simpler and worse: the capability granted only `core:window:allow-start-dragging`,
  so every `listen()` — `plugin:event|listen` — was **denied**, its promise rejected, and the handler that sets
  `exiting` never ran. `core:event:default` is now granted, the overlay's backdrop is an explicit colour
  (`bg-sheet/90` was silently dropped, because `sheet` is a bare `var(--bg)` Tailwind cannot apply opacity to),
  and `data/logs/gui-exit.log` carries the GUI's lines next to the webview's `app-exiting received` line.

### Fixed — DNS

- **Foreign resolvers are DoH over the proxy**: `https://1.1.1.1/dns-query#PROXY`, `https://8.8.8.8/dns-query#PROXY`
  with `respect-rules: true`, so resolver traffic rides the same rules as the answers it returns.
- **Domestic upstreams can no longer be pushed into the proxy**: `223.5.5.5` and `119.29.29.29` are pinned
  `IP-CIDR,…,/32,DIRECT,no-resolve` ahead of the geo rules, which also means a missing `country.mmdb`
  (with its `GEOIP,CN` hole) cannot send them to `MATCH,PROXY`.
- **A leftover `UDP 443 REJECT` no longer kills a domestic app's QUIC**: it now sits after the user's
  `PROCESS-NAME,…,DIRECT` rules (`PROCESS-NAME,Doubao.exe,DIRECT` before it), and before `GEOSITE/GEOIP`.
- **SMHNR (Smart Multi-Homed Name Resolution) is suppressed for the duration of a takeover.** The prior state
  is persisted to `data/smhnr-backup.json` first, `DisableSmartNameResolution=1` is written under
  `HKLM\SOFTWARE\Policies\Microsoft\Windows NT\DNSClient`, and release, rollback, stop and the boot sweep
  restore it symmetrically — deleted when it never existed, a foreign `1` never overwritten. A failure is a log
  line, never a blocked takeover. Real machine, one takeover round trip:
  `19:57:03 smhnr action=suppress result=sealed by=gui` → `19:59:32 smhnr action=restore result=deleted`.

### Fixed — a v4-only tunnel is no longer an IPv6 black hole

- `ipv6: false` no longer writes `"::/0"` into `tun.route-address`, and no longer writes `tun.gateway-v6` or
  `dns.fake-ip-range6`. Before this, AAAA answers were swallowed by a tunnel the machine had no IPv6 egress for:
  1488 `os error 10022` lines in 11 minutes and every dual-stack domestic site timing out at 8 s, while proxy
  sites stayed green because they resolve and connect at the far end. The fork translation layer and the mihomo
  renderer both assert the invariant in `check()`, in both directions.

### Changed — checks that name the next step

- **30 s confirmation bar** after a takeover lands: keep it, release now, or let it release itself and restore
  the proxy — with a UI state machine, cancellation on a manual release, and unit tests for the countdown.
- **p7** reports `foreign-fake-ip` with the sample (`claude.ai=198.18.0.25`) when another TUN's fake-IP pool
  answers, instead of a generic leak.
- **A competing TUN** (`rival-tun`) is a row on the check table, and every `untested` / `leak` row carries a
  one-line next step ("stop the other tool's TUN mode and keep only its 11808 port").
- **The first beat of a fresh service** publishes `takeover.phase: "standby"` explicitly, instead of an empty
  string that the stop path read as "already fine".

## 5.0.0 — 2026-12-30

**State governance closeout: the TUN name follows the core that runs, the takeover moment gets a real first
reading, the sample clock is readable, routing rules are reachable in the five zones, and the exit-IP card stops
printing a literal `{AT}`.**

### Release

- **Version is 5.0.0 everywhere it is read**: `Cargo.toml` (`[workspace.package] version`), `crates/le-gui/tauri.conf.json`,
  and `scripts/package.ps1` no longer hardcodes it — the script parses the workspace version out of `Cargo.toml`, so a
  release can no longer ship a stale number.

### Fixed — the TUN device is named by the running core, not by a leftover field

- `le-core::config::tun_device_name(core, tun)` is the single source of the device name: mihomo keeps
  `tun.adapter_name`, the clash-rs fork always uses `FORK_TUN_DEVICE_ID` (`LocalEgress-TUN`). `expected_tun_adapter_name_for`
  now delegates to it, `LiveState` stores the whole `TunConfig` and resolves the name at read time
  (`tunnel_is_up(core)`), `verify_core_ready` checks the core it is verifying (`ReadyCheck::core`) instead of the boot
  copy, and `release_takeover` cleans the device of the *active* core. Before this, an install whose config still said
  `"Meta"` reported `adapter=false` forever, which kept `status.health` false, which kept the live sampler behind a gate
  that never opened — "no reading", an incomplete evidence chain and a direct-exit label on a taken-over machine.

### Fixed — readings

- **First reading at the moment of takeover**: `handle_takeover` samples once after the re-check and before the final
  publish, so the window no longer spends its first seconds on an empty sample.
- **Sample clock**: the service wrote `YYYY-MM-DD HH:MM:SS` while the view parsed only `HH:MM:SS`, so freshness was
  permanently `NaN` ("data expired") and the curve broke at every point. `clock_time()` writes `HH:MM:SS` into
  `sample.time` (the full stamp stays in `updatedAt`) and `derive.ts` reads the clock tail of either form.
- **Process image**: `image_name_by_pid` (Toolhelp snapshot `PROCESSENTRY32W.szExeFile`) answers when `OpenProcess`
  cannot — an unelevated window could not open a core started by the SYSTEM service, so the column read `—`.

### Changed — five zones

- **Settings header** reads `readCoreInfo()` at mount: `配置文件 {state} · 控制器端口 {port} · 核心 {core}` plus
  `TUN{name}` and `(stack)` only while the running core is mihomo. The literal `TUN Meta (gvisor)` that came from a
  legacy config value is gone.
- **Exit IP card**: the `m.exitIp` template carried `{at}` but was called without it, so the literal placeholder was
  printed; the value and its completion time already have their own line, so the placeholder was removed.
- **Relay center**: `j4.1` / `j4.3` borrowed the strong-kill sentence "没有可杀的理由"; they now have their own gate
  wording (`repair.gate.j41` / `repair.gate.j43`) and `j4.1` says "no patch to apply" when v6 blocks it.
- **Routing rules card** in Core management: preset, rule count against the cap, the first five rules read-only,
  expand/collapse, and one `重载规则` button that reloads through the controller and prints the `GET /configs`
  read-back (`rules=<n>`, `rules[0]=<type>`).

### Stance — IP leaks (scheme B)

- The upstream audit keeps its two-step honesty: **standby only tells**, and after takeover the same probes measure
  again and the window repeats what they read. A probe left `untested` (P3 DNS ownership is a sentinel by design, and
  P2/P5 need a live takeover) stays `untested`; a surviving leak is reported as surviving, with its first sighting.
- No document claims full cure of the leak families. See `docs/v5.0.0-真机验收与未测试清单.md` for what was measured
  on a real install and what was not.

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
