# Security Policy

## Scope

LocalEgress is a local traffic-routing and governance tool. It does not provide nodes, subscriptions, or remote services. It never injects into other processes.

## Privileges

- The supervisor runs as a Windows service (`LocalSystem`) because it creates a TUN adapter and manages routes.
- The GUI runs as the current user; privileged actions are delegated to the CLI through UAC (`runas`).
- The governor runs as the current user because it writes `HKCU` and refreshes WinINET.
- No network listener is opened by LocalEgress; mihomo's TUN has no LAN inbound.

## Data

- No telemetry, no analytics, no remote logging.
- Logs may contain host names and paths; `doctor` bundles are created locally. Redact before sharing.
- Proxy credentials are stored in the config as `password_dpapi` (DPAPI-encrypted) when configured through the GUI; avoid plaintext passwords.

## Reporting a vulnerability

Open a private security advisory (GitHub) or contact the maintainer. Please do not file public issues for privilege-escalation or proxy-bypass problems.
