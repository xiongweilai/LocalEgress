# Changelog

The Rust + Tauri line. The legacy C# 1.1.7 client lives on the `legacy-csharp` branch and is not listed here.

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
