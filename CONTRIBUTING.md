# Contributing

Thanks for your interest.

1. Open an issue describing the problem or proposal before large changes.
2. Keep the scope: this project is a local egress **governance** layer, not a proxy client. No nodes, subscriptions, or protocol implementations.
3. Build: `powershell -ExecutionPolicy Bypass -File build.ps1` (Windows, .NET Framework 4.8 `csc`; .NET 8 migration is planned).
4. Test on a real Windows machine: run `scripts/verify.ps1` and the acceptance scenarios in `docs/contract-spec.md`.
5. Keep `config/localegress.json` as the single source of truth; do not add a second configuration format.
6. English for code comments and docs; keep log messages stable because they are used in troubleshooting.

## Commit style

Short imperative subject, e.g. `service: add upstream fallbacks`.
