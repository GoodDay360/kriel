# Kriel

Kriel is a lightweight self-hosted PaaS in a single static binary. It listens on a small public port range, routes traffic to your apps through a built-in proxy, and manages each app as a plain process on the host - with a web dashboard, SQLite storage, release history and rollback, logs, metrics, health checks, scale-to-zero and a documented HTTP API.

It runs on Linux (x86_64, arm64, armv7), macOS (Intel and Apple Silicon) and Windows (x86_64, arm64). No runtime, database server, reverse-proxy service or container runtime is required to run Kriel itself.

## Screenshots

![Kriel dashboard](docs/screenshots/dashboard.png)

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/app-overview.png" alt="App overview with runtime details and website link"></td>
    <td width="50%"><img src="docs/screenshots/app-settings.png" alt="App settings with website field"></td>
  </tr>
</table>

![Live app logs](docs/screenshots/app-logs.png)

## Table of contents

- [Screenshots](#screenshots)
- [What Kriel is (and is not)](#what-kriel-is-and-is-not)
- [Features](#features)
- [Architecture](#architecture)
- [Design constraints](#design-constraints)
- [Quick start](#quick-start)
  - [Linux](#linux)
  - [macOS](#macos)
  - [Windows](#windows)
  - [Configuration and environment precedence](#configuration-and-environment-precedence)
  - [Environment variables](#environment-variables)
- [Firewall and networking](#firewall-and-networking)
- [Deployment modes](#deployment-modes)
  - [Mode 1: single binary (default)](#mode-1-single-binary-default)
  - [Mode 2: separate frontend and backend](#mode-2-separate-frontend-and-backend)
  - [Mode 3: Docker Compose](#mode-3-docker-compose)
- [Apps, deploys and lifecycle](#apps-deploys-and-lifecycle)
  - [Creating an app](#creating-an-app)
  - [Deploy sources](#deploy-sources)
  - [Deploys, releases and rollback](#deploys-releases-and-rollback)
  - [Proxy modes, idle sleep and health checks](#proxy-modes-idle-sleep-and-health-checks)
  - [Restart policy, crashes and the state machine](#restart-policy-crashes-and-the-state-machine)
  - [App environment variables and secrets](#app-environment-variables-and-secrets)
  - [Logs, metrics and live events](#logs-metrics-and-live-events)
- [Auth, security and API](#auth-security-and-api)
  - [API tokens and deploy example](#api-tokens-and-deploy-example)
  - [Audit log and OpenAPI](#audit-log-and-openapi)
- [Systemd import](#systemd-import)
- [Cross-platform feature matrix](#cross-platform-feature-matrix)
- [Development](#development)
  - [Repository layout](#repository-layout)
  - [Running locally](#running-locally)
  - [Tests and template checks](#tests-and-template-checks)
  - [CI and releases](#ci-and-releases)

## What Kriel is (and is not)

Kriel is an app platform for a single machine:

- **Apps are plain OS processes.** Kriel starts, stops, watches, proxies to and collects logs/metrics from normal executables. Each app is a process (or process tree) owned by Kriel.
- **Single static binary with embedded UI.** The frontend is compiled into the server binary, SQLite is compiled in, and the resulting binary drops onto a server with no other Kriel dependencies.
- **Built-in proxy and supervisor.** Kriel's own HTTP/WebSocket/TCP/UDP proxy publishes apps on `KRIEL_PUBLIC_PORT_RANGE`; its own supervisor handles lifecycle, restarts, health checks and idle sleep.

Non-goals and deliberate constraints:

- **No container per app.** Kriel never launches Docker/Podman containers for apps and does not talk to the Docker socket. An app is never wrapped in its own container.
- **No nginx / systemd-socket-proxyd / per-app service units.** Kriel does not generate a reverse-proxy config or a systemd/launchd/Windows service per app. The only optional nginx in the repository is an example for hosting the frontend separately in [deployment mode 2](#mode-2-separate-frontend-and-backend).
- **Kriel itself can be containerized** ([mode 3](#mode-3-docker-compose)), but that container runs Kriel and its apps as processes inside it; it is a packaging choice, not per-app isolation.
- **No process adoption.** Kriel does not adopt processes it did not start. On startup it starts (or arms idle-sleep) apps whose desired state is running; externally started processes are ignored.
- **No firewall management.** Kriel never edits firewall rules. It tells you which single port range to open (also shown in the dashboard).
- **Not a multi-node cluster platform.** State lives in one local SQLite database on one host. High availability is out of scope.
- **No built-in TLS termination.** Kriel serves plain HTTP; put a TLS reverse proxy in front for remote dashboard access or cross-origin frontend deployments.

## Features

- **App management:** create, edit and delete apps; automatic or explicit public/internal ports; per-app data folder; command, working directory, argument template and run-as user; proxy mode; idle sleep; health checks; restart policy; start timeout and grace period; memory/CPU limits where the OS supports them.
- **Deployments:** upload a single executable or an archive (`.zip`, `.tar.gz`, `.tgz`, `.tar.xz`, `.txz`), fetch a single executable (or archive) from an `http(s)://` URL server-side, deploy an existing executable path in place, or roll back to any retained release. Kriel detects executable formats (ELF, Mach-O, PE) and architecture compatibility, safely extracts archives, and lets you pick the entrypoint when an archive has several executables.
- **Safe switching:** a new release starts on a temporary loopback port, is checked for readiness, and only then takes over proxy traffic. If it fails, the old release keeps serving and the deploy is marked failed with a log.
- **Built-in proxy:** HTTP reverse proxy (including WebSocket/HTTP upgrades), explicit WebSocket mode, raw TCP forwarding and UDP relay on public ports; upstream apps only listen on loopback internal ports.
- **Scale to zero:** apps with idle sleep stop after a quiet period and wake on the next request. While an app is cold-starting, incoming connections are held until it is ready or the start attempt fails.
- **Reliability:** health checks (`none`, `tcp`, `http`), restart policies (`never`, `on-failure`, `always`), crash handling, state history and live state events.
- **Self-update:** checks published GitHub releases against the running version (`KRIEL_AUTO_UPDATE=check` by default; `off` or `apply` also available) and shows an update card in Settings with release notes and an Install update button. Installing downloads the matching Linux amd64/armv7 binary, verifies the release `SHA256SUMS`, replaces the executable and restarts Kriel gracefully; container installs and unsupported platforms show a manual-update note instead.
- **Observability:** live app logs over SSE with search/filter/download and rotated on-disk log files; per-app request/latency/status/CPU/memory/threads/FD metrics; host CPU, memory, disk, load and temperature metrics; deploy logs.
- **Configuration in the dashboard:** app environment variables with encrypted secrets at rest, `.env` import/export, a `.env` file inside each app's data folder, read-only view of backend settings, API tokens and audit log.
- **Security and sub-users:** first-run admin setup, Argon2id password hashing, HttpOnly session cookie plus CSRF tokens, scoped API tokens, login rate limiting, encrypted app secrets. The admin can add sub-user accounts and choose each one's permissions: manage services, delete services, game files/mods/backups, API tokens, system settings and managing other sub-users. New sub-users get every permission except managing sub-users.
- **Systemd import (Linux):** scan the three-unit `systemd-socket-proxyd` pattern and turn it into Kriel apps from the CLI or REST API (no dashboard page).
- **Cross-platform:** one shared codebase with a small platform layer for Linux, macOS and Windows; static binaries with a self-contained frontend.
- **Game services (Minecraft):** New Service → Game Service installs Minecraft Java servers with one click, with Fabric or Easy Horizon Server. Fabric installs the matching BellSoft Liberica JRE (JRE only, BellSoft API, including arm32/arm64), the latest Fabric loader, writes `eula.txt` and a proxy-safe `server.properties`, then starts the server. Easy Horizon Server runs the Rust Horizon build with no Java (armv7 Linux only for now) for multiple Minecraft versions; Kriel lists the published Easy Horizon releases, lets you pick or later change the Minecraft version, downloads the matching release, prepares `server.toml` and starts it. Existing Easy Horizon servers keep their `horizon-server-data` folder and migrate to the new `easy-server` launcher on update, with worlds backed up before a version switch. Each game server is a normal supervised process (no Docker) with console stdin, logs, TCP proxy, metrics, a Pterodactyl-style file browser (browse/edit/download/upload/rename/delete/extract archives), world `.zip` upload (extracts and sets the world name), backup downloads, server renaming (moves the server folder and updates release paths), and mods: Modrinth jars on Fabric servers (search defaults to server-side mods only, optional show-all toggle; one-click install, update all and auto-update checks), and uploaded `.hmod` packages on Easy Horizon servers (stored in `horizon-mods/` and enabled in `horizon-mods.txt`). Server files live under a root from `KRIEL_ALLOWED_ROOTS` as `<root>/<server-name>/` (or `KRIEL_DATA_DIR/game-servers/<server-name>/` by default).
- **Self-describing API:** JSON REST API plus SSE stream, with OpenAPI served at `/api/openapi.json`.

## Architecture

```
                         +---------------------------------------------+
  Browser / API client   |                  Kriel                      |
  http://host:8080  ---->|  Dashboard + REST API + SSE                  |
                         |  - embedded frontend (rust-embed) or         |
                         |    KRIEL_SERVE_FRONTEND=false                |
                         |  - cookie sessions / API tokens / CSRF       |
                         |  - writes SQLite, audit log, metrics         |
                         +---------------------+-----------------------+
                                               |
  App traffic                                  | reads config, apps, releases
  http://host:4000-4099 --> [ Public listener ]|
                         |  built-in proxy (HTTP/WS/TCP/UDP)           |
                         |  idle-sleep wake + cold-start holding       |
                         +---------------------+-----------------------+
                                               | 127.0.0.1:<internal_port>
                                               v
                         +---------------------------------------------+
                         |  App process (plain process, not container) |
                         |  - receives port via env/args               |
                         |  - env from dashboard + <data_dir>/.env     |
                         |  - stdout/stderr -> log ring + rotated file |
                         +---------------------------------------------+

  KRIEL_DATA_DIR/
    kriel.db          SQLite: apps, releases, encrypted env, deploys, metrics, audit...
    releases/         retained release files per app
    app-data/         per-app data folders (default <data>/.env lives here)
    uploads/          streamed uploads before deploy
    logs/apps/        per-app rotated stdout/stderr log files
```

Kriel's own process is the only long-running Kriel process. It starts and stops app processes directly. On Linux each child gets `PR_SET_PDEATHSIG` and runs in its own process group; on Windows apps run in a Job Object; on macOS Kriel uses process groups and signals. On startup Kriel recreates runtimes from its database rather than adopting old processes (always-on apps start fresh; idle-sleep apps wait asleep for their first request).

## Design constraints

- **One static binary.** Linux builds use the `musl` targets (`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `armv7-unknown-linux-musleabihf`) and have no dynamic library dependencies. macOS builds link only `/System/Library` and `/usr/lib` dylibs. Windows builds use the static MSVC CRT (`-C target-feature=+crt-static`) and import only Windows system DLLs. The current CI workflow builds and verifies Linux amd64 and armv7 binaries; macOS/Windows targets remain supported by the code and can be re-added to the workflow matrix.
- **SQLite embedded.** Kriel uses `rusqlite` with its `bundled` feature, so SQLite is compiled into the binary. Schema migrations are embedded SQL applied automatically at startup. The database runs in WAL mode, so there is no external database to install, back up or secure separately - back up `KRIEL_DATA_DIR` as a whole.
- **Embedded frontend.** The Vite + SolidJS dashboard is compiled into `frontend/dist`; CI and the Dockerfile stage that bundle into `backend/web-dist`, which `rust-embed` embeds into the backend binary at Rust build time. A backend build therefore needs `backend/web-dist` present (for local builds: build the frontend, then copy `frontend/dist` to `backend/web-dist`). `KRIEL_SERVE_FRONTEND=false` disables serving it for separate-frontend deployments.
- **No per-app runtime helpers.** The proxy, supervisor, health checker, log collector and metrics collector are all part of the Kriel process. Apps need no sidecar, agent or injected library.

## Quick start

Release binaries are named by target:

| Platform | Binary | Notes |
|---|---|---|
| Linux x86_64 | `kriel-server-linux-amd64` | static musl |
| Linux arm64 | `kriel-server-linux-arm64` | static musl |
| Linux armv7 | `kriel-server-linux-armv7` | static musl, hard-float |
| macOS Intel | `kriel-server-macos-amd64` | links only system dylibs |
| macOS Apple Silicon | `kriel-server-macos-arm64` | links only system dylibs |
| Windows x86_64 | `kriel-server-windows-amd64.exe` | static CRT |
| Windows arm64 | `kriel-server-windows-arm64.exe` | static CRT |

The release workflow also publishes `kriel-frontend-<version>.zip` (the built `frontend/dist` bundle) for [mode 2](#mode-2-separate-frontend-and-backend).

The binary's CLI is small: `kriel [--env-file <path>] [run]` (run is the default), `kriel version`/`help`, `kriel import-systemd ...` ([details](#systemd-import)), and on Windows `kriel service install|uninstall|run` ([details](#windows)). All other configuration comes from the environment or the `.env` file.

Every installation uses the same layout, so the service files in this repository work as-is:

| Item | Location |
|---|---|
| Install directory | `/opt/kriel` on Linux and macOS (override with `KRIEL_INSTALL_DIR` or the second `install.sh` argument) |
| Binary | `/opt/kriel/kriel` (`kriel.exe` on Windows, default `%ProgramFiles%\Kriel`) |
| Configuration | `/opt/kriel/.env` (`%ProgramFiles%\Kriel\.env` on Windows), mode 600 |
| Linux unit / macOS plist | copied to `/opt/kriel/kriel.service` and `/opt/kriel/com.kriel.kriel.plist`; install into `/etc/systemd/system/` or `/Library/LaunchDaemons/` |
| macOS daemon log | `/usr/local/var/log/kriel.log` |
| Default data folder | Linux: `/var/lib/kriel` when running as root or when that folder already exists, otherwise `<binary dir>/kriel-data`; macOS: `~/Library/Application Support/Kriel`; Windows: `%ProgramData%\Kriel` |

### Linux

```bash
# Download one of the Linux binaries from the releases page, then either run it directly...
chmod +x kriel-server-linux-amd64
./kriel-server-linux-amd64

# ...or install it to /opt/kriel with its config from backend/.env.template:
./install.sh ./kriel-server-linux-amd64
# custom directory (edit the unit's paths if not /opt/kriel):
./install.sh ./kriel-server-linux-amd64 /srv/kriel
```

`install.sh` copies the binary to `/opt/kriel/kriel` (mode 755), creates `/opt/kriel/.env` from `backend/.env.template` (mode 600) if no `.env` exists yet, creates `/opt/kriel/kriel-data`, and copies `kriel.service` into the install directory. It never uses the network and never overwrites an existing `.env`. Run it from the repository root (or pass the template path as the third argument) so it can find `backend/.env.template`.

Then follow its printed next steps:

```bash
# 1. Review /opt/kriel/.env. Optionally set KRIEL_ADMIN_PASSWORD for first-run account creation.
# 2. Try it in the foreground, or install the systemd unit:
sudo useradd --system --user-group --home-dir /opt/kriel --shell /usr/sbin/nologin kriel
sudo chown -R kriel:kriel /opt/kriel
# recommended: lets the default data dir follow the platform default for user kriel
sudo mkdir -p /var/lib/kriel && sudo chown kriel:kriel /var/lib/kriel
sudo cp /opt/kriel/kriel.service /etc/systemd/system/kriel.service
sudo systemctl daemon-reload
sudo systemctl enable --now kriel.service
journalctl -u kriel -f
```

The unit runs as `User=kriel` (create the user or edit `User=`/`Group=`), `WorkingDirectory=/opt/kriel`, `EnvironmentFile=/opt/kriel/.env`, `ExecStart=/opt/kriel/kriel`, `Restart=on-failure`, `RestartSec=2`, `KillMode=mixed`, `TimeoutStopSec=30`. It expects the `/opt/kriel` layout; if you installed elsewhere, update those paths.

Open `http://127.0.0.1:8080` (or forward it over SSH); open the public app port range in the firewall once if apps should be reachable from outside ([see below](#firewall-and-networking)). On first run, either Kriel created the admin account from `KRIEL_ADMIN_PASSWORD`, or the dashboard asks you to create one.

### macOS

```bash
xattr -d com.apple.quarantine ./kriel-server-macos-arm64 2>/dev/null || true
chmod +x kriel-server-macos-arm64
./install.sh ./kriel-server-macos-arm64
```

`install.sh` installs to `/opt/kriel` like on Linux, creates `.env` from `backend/.env.template`, copies `com.kriel.kriel.plist` into `/opt/kriel`, and tries to create `/usr/local/var/log` for the daemon log. Install the plist as a system LaunchDaemon:

```bash
sudo cp /opt/kriel/com.kriel.kriel.plist /Library/LaunchDaemons/com.kriel.kriel.plist
sudo chown root:wheel /Library/LaunchDaemons/com.kriel.kriel.plist
sudo chmod 644 /Library/LaunchDaemons/com.kriel.kriel.plist
sudo launchctl bootstrap system /Library/LaunchDaemons/com.kriel.kriel.plist
# stop and remove:
sudo launchctl bootout system /Library/LaunchDaemons/com.kriel.kriel.plist
```

The plist runs `/opt/kriel/kriel` with `--env-file /opt/kriel/.env` (launchd has no `EnvironmentFile` directive), `WorkingDirectory=/opt/kriel`, `RunAtLoad=true`, `KeepAlive=true`, and logs stdout/stderr to `/usr/local/var/log/kriel.log`. It runs as root unless you uncomment `UserName`/`GroupName` in the plist and make `/opt/kriel` writable by that user. As root, Kriel's default data dir would be under root's home; set `KRIEL_DATA_DIR` in `/opt/kriel/.env` (for example `/opt/kriel/kriel-data`) if you do not want that. `install.sh` creates `/opt/kriel/kriel-data` for convenience.

macOS Gatekeeper may quarantine a binary downloaded through a browser; `xattr -d com.apple.quarantine` removes the quarantine attribute (binaries built locally with `cargo build` are not quarantined). If the macOS Application Firewall prompts about incoming connections, allow them for the public app ports.

### Windows

```powershell
# Run PowerShell as Administrator for the default Program Files location.
.\install.ps1 .\kriel-server-windows-amd64.exe

# Per-user install without elevation:
.\install.ps1 .\kriel-server-windows-amd64.exe "$env:LOCALAPPDATA\Programs\Kriel"
```

Parameters: `-BinaryPath` (positional 0, required), `-InstallDir` (positional 1, default `$env:ProgramFiles\Kriel`), `-TemplatePath` (positional 2, otherwise looked up in `.\backend\`, next to the script, or next to the binary). The script copies the binary as `kriel.exe`, creates `<InstallDir>\.env` from `backend\.env.template` if missing (never overwrites), and prints the next steps. It does not modify the firewall or install the service by itself.

```powershell
# Try it in the foreground:
& "$env:ProgramFiles\Kriel\kriel.exe"
# Dashboard: http://127.0.0.1:8080

# Install the Windows service (elevated PowerShell). It registers an auto-start
# service named "Kriel" (display name "Kriel PaaS"), running "kriel.exe service run",
# and requests a start:
& "$env:ProgramFiles\Kriel\kriel.exe" service install
Get-Service Kriel
Stop-Service Kriel
& "$env:ProgramFiles\Kriel\kriel.exe" service uninstall

# `service run` is the entry point the Windows Service Control Manager invokes.
# It is intended for debugging; run `kriel.exe` directly for normal console use.
& "$env:ProgramFiles\Kriel\kriel.exe" service run

# Allow the public app port range once (default 4000-4099):
New-NetFirewallRule -DisplayName "Kriel apps" -Direction Inbound -Protocol TCP -LocalPort 4000-4099 -Action Allow
```

A release binary resolves its env file from `<directory of kriel.exe>\.env`, so the installed service reads `%ProgramFiles%\Kriel\.env`. The service runs as LocalSystem by default, writes its backend log to `%ProgramData%\Kriel\logs\kriel.log`, and stores data in `%ProgramData%\Kriel` (`KRIEL_DATA_DIR` overrides it in `.env`). `%ProgramFiles%` requires Administrator; `install.ps1` reports this clearly if elevation is missing. `.env` can contain secrets (`KRIEL_SECRET_KEY`, `KRIEL_ADMIN_PASSWORD`) - restrict its NTFS permissions if other local users have access to the folder. `kriel.exe service ...` is Windows-only; on Linux/macOS the binary explains which OS service file to use instead. Use `kriel version` or `kriel help` to print the version/usage.

### Configuration and environment precedence

Kriel looks for its `.env` file in this order:

1. `--env-file <path>` command-line argument (must exist; startup fails otherwise).
2. `KRIEL_ENV_FILE` environment variable (must exist; startup fails otherwise). This is the only pre-config variable.
3. Development builds (`cargo run` / debug binary): `<cwd>/backend/.env`, then `<cwd>/.env`.
4. Release builds: `.env` next to the running binary (for example `/opt/kriel/.env`).

A missing non-explicit `.env` is fine: all variables have defaults and Kriel starts with them. **Real environment variables always take precedence over values from the `.env` file.** This is why systemd's `EnvironmentFile=` and container `environment:` overrides work: they set real environment variables. Configuration is read-only in the dashboard; edit the `.env` file (or service environment) and restart Kriel to apply changes.

Files:
- Backend template: `backend/.env.template` (all `KRIEL_*` keys, checked by a backend unit test).
- Frontend template: `frontend/.env.template` (all `VITE_*` keys, checked by `npm run check:env`; every value is public and baked into the bundle).

### Environment variables

| Variable | Default | Description |
|---|---|---|
| `KRIEL_ENV_FILE` | unset | Path to the `.env` file (pre-config; overridden by `--env-file`). Must exist when set. |
| `KRIEL_SERVER_HOST` | `127.0.0.1` | IP address the dashboard/API listens on (`127.0.0.1` = local only, `0.0.0.0` = all interfaces; `localhost` is accepted). Keep loopback unless a TLS reverse proxy is in front, or use `0.0.0.0` inside a container. |
| `KRIEL_SERVER_PORT` | `8080` | Port the dashboard/API listens on (1-65535). |
| `KRIEL_DATA_DIR` | empty = platform default | Folder for SQLite, releases, app data, uploads and logs. Relative paths resolve against the current working directory. Platform defaults: Linux `/var/lib/kriel` when running as root or when that folder already exists, otherwise `<binary dir>/kriel-data`; macOS `~/Library/Application Support/Kriel`; Windows `%ProgramData%\Kriel`. |
| `KRIEL_SECRET_KEY` | empty = auto-generate | Master key for encrypting secret app env vars (AES-256-GCM). If set, must be at least 16 characters. If empty on first run, Kriel generates a random key, stores it in the database and prints it once in the startup log; copy that value into `KRIEL_SECRET_KEY` and back it up. Changing or clearing an explicitly set key later makes previously encrypted secrets undecryptable. |
| `KRIEL_PUBLIC_PORT_RANGE` | `4000-4099` | Inclusive range for public app ports. Open this single range in your firewall once. |
| `KRIEL_INTERNAL_PORT_RANGE` | `20000-29999` | Inclusive range for internal app ports, bound on `127.0.0.1` only. Must not overlap `KRIEL_PUBLIC_PORT_RANGE`. |
| `KRIEL_ALLOWED_ROOTS` | empty = defaults | Comma-separated folders the server-side file browser may open, and the allowed roots for Game Service server directories (`<root>/<server-name>/`). Empty means the data dir plus `/opt`, `/srv`, `/usr/local/bin` on Unix for the file browser, and `KRIEL_DATA_DIR/game-servers/` for game servers. |
| `KRIEL_CORS_ORIGINS` | empty | Comma-separated exact frontend origins for mode 2/3 separate-services (for example `https://kriel.example.com`). No wildcards, paths or trailing slashes. When set, cross-origin mode is enabled and cookies default to `SameSite=None; Secure`. |
| `KRIEL_SERVE_FRONTEND` | `true` | Serve the frontend embedded in the binary. Set `false` when hosting `frontend/dist` separately. |
| `KRIEL_COOKIE_SECURE` | empty = auto | `Secure` flag on the session cookie. Auto: `true` when `KRIEL_CORS_ORIGINS` is set, else `false`. Accepts `true/false`, `1/0`, `yes/no`, `on/off`. |
| `KRIEL_COOKIE_SAMESITE` | empty = auto | Session cookie `SameSite`: `Lax`, `Strict` or `None`. Auto: `None` when `KRIEL_CORS_ORIGINS` is set, else `Lax`. `None` requires `KRIEL_COOKIE_SECURE=true`; when `KRIEL_CORS_ORIGINS` is set Kriel requires `None` + `Secure`. |
| `KRIEL_MAX_UPLOAD_SIZE` | `500MB` | Maximum upload size. Suffixes `KB`, `MB`, `GB` (decimal 1000-based) and `KiB`, `MiB`, `GiB` (1024-based) are accepted; minimum 1KB. Larger uploads get `413 payload_too_large`. |
| `KRIEL_KEEP_RELEASES` | `5` | Number of releases kept per app (1-100). The active release is never pruned. |
| `KRIEL_METRICS_RETENTION` | `7d` | How long metrics are retained before deletion, e.g. `7d`, `24h`, `30m` or `90s` (must be > 0). |
| `KRIEL_LOG_RETENTION` | `7d` | Retention for state events, audit log entries and deploy logs, and age threshold for rotated app log files (e.g. `7d`, `24h`). |
| `KRIEL_LOG_LEVEL` | `info` | Backend tracing level: `trace`, `debug`, `info`, `warn` or `error`. |
| `KRIEL_AUTO_UPDATE` | `check` | Self-update mode: `off`, `check` (check on startup and periodically, show an update notice in Settings) or `apply` (also download, verify, install and restart automatically). |
| `KRIEL_UPDATE_INTERVAL` | `6h` | How often Kriel checks GitHub releases for a newer version (for example `6h`, `1d`, `30m`). |
| `KRIEL_ADMIN_USER` | `admin` | Username used only when creating the initial admin account on first run. |
| `KRIEL_ADMIN_PASSWORD` | empty | Password used only to create the initial admin account when no account exists yet (at least 8 characters). If empty, the dashboard opens first-run setup. Once an account exists this variable is ignored; remove it from `.env`. |

Frontend variables (build time only, all public - never put secrets in them):

| Variable | Default | Description |
|---|---|---|
| `VITE_API_BASE_URL` | empty | Base URL of the Kriel API. Empty = same origin as the page (embedded frontend or same-origin reverse proxy). Set to a full URL such as `https://api.example.com` for mode 2. |
| `VITE_DEFAULT_FLAVOR` | `auto` | Default Catppuccin flavor (`auto`, `latte`, `frappe`, `macchiato`, `mocha`). |
| `VITE_DEFAULT_ACCENT` | `mauve` | Default accent color (one of the Catppuccin accent names). |

Each app can also have its own environment variables and a `.env` file in its data folder - see [App environment variables and secrets](#app-environment-variables-and-secrets).

## Firewall and networking

Kriel never modifies your firewall. It listens on:

- **Dashboard/API:** `KRIEL_SERVER_HOST:KRIEL_SERVER_PORT` (default `127.0.0.1:8080`, loopback only).
- **Public app ports:** every port in `KRIEL_PUBLIC_PORT_RANGE` used by an app, exposed through Kriel's proxy.
- **Internal app ports:** `KRIEL_INTERNAL_PORT_RANGE`, bound to `127.0.0.1` only. These must never be opened in the firewall.

Open the public app range once, matching `KRIEL_PUBLIC_PORT_RANGE` (default `4000-4099`):

```bash
# ufw (Debian/Ubuntu)
sudo ufw allow 4000:4099/tcp

# firewalld (RHEL/Fedora etc.)
sudo firewall-cmd --permanent --add-port=4000-4099/tcp
sudo firewall-cmd --reload

# nftables: add to your existing inet filter input chain, for example
sudo nft add rule inet filter input tcp dport 4000-4099 accept
# ...and persist it in your distro's nftables.conf. A standalone snippet:
# table inet filter {
#   chain input {
#     tcp dport 4000-4099 accept comment "Kriel apps"
#   }
# }
```

macOS uses the Application Firewall (System Settings -> Network -> Firewall); there is no ufw/firewalld step. Allow incoming connections for the binary when prompted.

Windows (elevated PowerShell):

```powershell
New-NetFirewallRule -DisplayName "Kriel apps" -Direction Inbound -Protocol TCP -LocalPort 4000-4099 -Action Allow
```

Rules for remote/cloud hosts: open the same range in any cloud security group or upstream firewall/NAT as well.

**Dashboard access.** The dashboard binds to `127.0.0.1` by default. Do not expose it directly; use an SSH tunnel:

```bash
ssh -L 8080:127.0.0.1:8080 user@your-server
# then open http://127.0.0.1:8080 locally
```

If you need remote dashboard access, put a TLS reverse proxy in front of `127.0.0.1:8080` (or bind `KRIEL_SERVER_HOST=0.0.0.0` with `KRIEL_SERVER_PORT=8080` behind a firewall/TLS proxy). Kriel itself serves plain HTTP.

**Warning for ports outside the range.** The dashboard shows a warning (and the exact firewall command) when an app's public port lies outside `KRIEL_PUBLIC_PORT_RANGE` (`public_port_in_range=false`, `port_warning`). Such ports will not match the firewall rule above and are not covered by the documentation's default; either move the app into the range or update both the firewall and `ports:` mapping.

**Ports below 1024.** Binding privileged ports requires extra rights: on Linux root or `CAP_NET_BIND_SERVICE` (for the systemd unit you can grant it with `AmbientCapabilities=CAP_NET_BIND_SERVICE`), on macOS root (or running the daemon as root), and on Windows Administrator (or choose a high port; Windows may also reserve ranges for Hyper-V/WinNAT, check with `netsh interface ipv4 show excludedportrange protocol=tcp`). Prefer the default high range.

**Always-on vs idle sleep.** New apps default to `idle_sleep=true` with `idle_timeout_secs=600` (scale to zero after 10 quiet minutes; set `idle_sleep=false` for always-on services). An always-on running app stays up until stopped or crashed; an idle-sleep app stops its process after the timeout with no active traffic and wakes on the next request, trading cold-start latency for zero idle resource use. Internal app ports stay on `127.0.0.1` in both cases; only Kriel's proxy is reachable publicly.

## External, removable and NTFS data folders

`KRIEL_DATA_DIR` may point at an external/removable mount, including an NTFS volume mounted with `ntfs-3g` or the kernel `ntfs3` driver (for example `KRIEL_DATA_DIR=/mnt/external/data/kriel`).

**Mount requirements for NTFS/FAT/external disks:**

- Mount with executable permission (no `noexec`). Kriel stores uploaded executables and extracted release folders under `KRIEL_DATA_DIR/releases/...` and starts them directly. On a `noexec` mount every deploy fails at spawn with a clear "check ... noexec" error.
- Use permissions that let the Kriel user read/write the whole folder (and create/execute files). NTFS does not store Unix permission bits; Kriel treats files that already report `+x` as executable and makes best-effort `chmod +x` attempts (non-fatal if the driver ignores them).
- SQLite (WAL mode) lives in `KRIEL_DATA_DIR/kriel.db` and needs working file locking and `fsync`/mmap. Most `ntfs-3g`/`ntfs3` mounts work, but SQLite on removable media is riskier than on an internal disk: never yank the disk while Kriel is writing, unmount cleanly, and back up `kriel.db` plus `KRIEL_SECRET_KEY`.
- Make sure the mount is active **before** Kriel starts (e.g. systemd `RequiresMountsFor=/mnt/external`). Otherwise Kriel creates an empty `KRIEL_DATA_DIR` on the root filesystem and starts with a fresh database; when the disk is mounted later the two directories shadow each other.

**If the external disk is unplugged or stops responding:**

- Kriel keeps its own runtime responsive:
  - Database lock waits are bounded (about 0.8 s) and storage errors return `503 storage_unavailable` instead of hanging requests.
  - Per-app log files are written by dedicated background writer threads with a bounded queue; the in-memory log ring and log SSE keep working even if disk writes stall.
  - Host disk usage for the data filesystem is sampled on a dedicated thread and cached, so the dashboard and SSE snapshots never call `statvfs` on a dead mount from a request path.
  - Shutdown (Ctrl+C/SIGTERM) is bounded and closes SSE connections instead of waiting for open browser tabs.
- HTTP handlers that intentionally touch a dead/removable mount (deploy extraction, release listing, file browser) can still return errors or time out; if the kernel blocks a syscall in uninterruptible (`D`) state, that individual worker/thread waits until the kernel gives up, but the remaining server stays responsive and recovers when the filesystem responds again.
- Running apps whose executable, release files or data folder are on the unplugged disk **cannot be protected by Kriel**: they may crash (e.g. `SIGBUS` when paging code from a vanished file), fail health checks, or exit. Kriel marks them crashed/unhealthy and retries according to the restart policy; once the mount is back, start them again (or let `always`/`on-failure` retries succeed before the crash-loop threshold). Apps whose files are entirely on the internal disk are unaffected.
- For production, the safest setup is an internal `KRIEL_DATA_DIR`; use an external NTFS mount only if you accept the removable-media and SQLite risks above.

## Deployment modes

### Mode 1: single binary (default)

The default and recommended mode for most users: Kriel serves the embedded dashboard and the API on the same origin, and proxies app traffic on the public range. No nginx, no extra static host, no CORS configuration. The quick-start service files, `install.sh`/`install.ps1` and `kriel.service` all describe mode 1.

### Mode 2: separate frontend and backend

Use this when you want to host `frontend/dist` on your own web server/CDN and the backend separately, or when you serve the frontend from an external nginx reverse proxy.

1. **Build the frontend** with the API base URL baked in (it is public):

   ```bash
   cp frontend/.env.template frontend/.env
   # edit frontend/.env: set VITE_API_BASE_URL=https://api.example.com (and flavor/accent if wanted)
   cd frontend
   npm ci
   npm run check:env
   npm run build          # output in frontend/dist
   ```

   The release's `kriel-frontend-<version>.zip` is an already-built bundle for same-origin/empty `VITE_API_BASE_URL` use; rebuild with `npm run build` to change the base URL or theme defaults.

2. **Configure the backend** in its `.env`:

   ```dotenv
   KRIEL_SERVE_FRONTEND=false
   KRIEL_CORS_ORIGINS=http://localhost:3000
   ```

   `KRIEL_CORS_ORIGINS` is a comma-separated list of exact origins (`scheme://host[:port]`): no wildcards, paths, trailing slashes or whitespace. It must include the origin from which the browser loads the dashboard.

3. **Serve `frontend/dist`** with any web server. The repository includes `frontend/nginx.conf` for nginx: copy `dist/` to `/usr/share/nginx/html`, install the config as a site/`conf.d` file, and expose port 80 (or map it to 3000 for local testing).

**Cross-origin behavior and cookies.** When `KRIEL_CORS_ORIGINS` is set, Kriel:

- Adds CORS headers (`Access-Control-Allow-Origin` echoing the exact allowlisted Origin, credentials allowed, `Vary: Origin`) to every response for an allowlisted origin, including errors, preflights, SSE streams and upload responses.
- Automatically defaults the session cookie to `SameSite=None; Secure` (both flags are required together). `KRIEL_COOKIE_SECURE` / `KRIEL_COOKIE_SAMESITE` can override, but cross-origin mode requires `None` + `Secure`, and `SameSite=None` is rejected without `Secure`.
- Requires the `X-CSRF-Token` header on mutating cookie-authenticated requests; `Authorization: Bearer` API-token requests are exempt from CSRF.

**HTTPS is required in production** for `SameSite=None; Secure` cookies. For local testing over plain HTTP on `localhost`, Chrome/Firefox treat localhost as a secure context and usually accept the Secure cookie, but Safari and some embedded browsers do not. If the browser rejects the cookie, test over HTTPS (for example a TLS reverse proxy or tunnel) or use the same-origin reverse-proxy setup below.

**Same-origin nginx alternative (no CORS).** To keep one origin, serve the built frontend from nginx and reverse-proxy `/api` to Kriel:

```nginx
# enable the commented /api/ block in frontend/nginx.conf, with:
location /api/ {
    proxy_pass http://127.0.0.1:8080;
    proxy_http_version 1.1;
    proxy_set_header Host $host;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
    proxy_set_header X-Forwarded-Proto $scheme;
    proxy_buffering off;       # required for SSE log/live streams
    proxy_cache off;
    proxy_read_timeout 1h;     # SSE connections stay open
    client_max_body_size 0;    # uploads are size-limited by Kriel itself
}
```

Then leave `KRIEL_CORS_ORIGINS` empty, keep `KRIEL_SERVE_FRONTEND=false`, build the frontend with an empty `VITE_API_BASE_URL` (or rebuild with it empty), and terminate TLS at nginx. Cookies stay same-origin `SameSite=Lax`; the CSRF token still protects mutating requests.

### Mode 3: Docker Compose

Kriel itself can run in one container. Apps still run as plain processes inside that container; no Docker socket is mounted and no sibling containers are created.

```bash
cp backend/.env.template backend/.env    # edit at least the admin/secret settings
docker compose up -d --build
# Dashboard: http://127.0.0.1:8080
```

The `Dockerfile` is multi-stage:

- `frontend-builder` (`node:22-alpine` on the build platform): `npm ci`, builds `frontend/dist` with the build arg `VITE_API_BASE_URL` (empty by default = same origin).
- `frontend` (`nginx:alpine`): `dist` plus `frontend/nginx.conf`; used only by the optional separate-services compose variant below.
- `backend-builder` (`rust:1-alpine` on the build platform with `tonistiigi/xx`): installs the target C toolchain/sysroot with `xx-apk`, copies `backend/` and stages the built `frontend/dist` into `/src/backend/web-dist` (the path `rust-embed` expects), adds the Rust target for `TARGETPLATFORM` (`x86_64-unknown-linux-musl` for amd64, `armv7-unknown-linux-musleabihf` for arm/v7), cross-compiles with `xx-cargo build --release --locked --bin kriel`, and verifies the result with `xx-verify --static`. No arm/v7 Rust base image or QEMU compilation is required.
- `final` (`FROM scratch`): only `/kriel`, with `KRIEL_DATA_DIR=/data`, `KRIEL_SERVER_HOST=0.0.0.0`, `KRIEL_SERVER_PORT=8080`, `EXPOSE 8080 4000-4099`, `VOLUME /data`, `ENTRYPOINT ["/kriel"]`. Scratch has no shell and no CA certificates; Kriel needs neither.

The default `docker-compose.yml` stack contains only the `kriel` service:

- `env_file: backend/.env` plus `environment:` overrides `KRIEL_SERVER_HOST=0.0.0.0`, `KRIEL_SERVER_PORT=8080` and `KRIEL_DATA_DIR=/data` (compose `environment:` wins over `env_file`; real env vars win over env files).
- Ports: `8080:8080` (dashboard/API) and `4000-4099:4000-4099` (public app ports). The mapped app range must match `KRIEL_PUBLIC_PORT_RANGE`; only public ports of apps inside the range mapped here are reachable from the host. If you narrow or widen the Kriel range, edit the `ports:` mapping to match.
- Volume `kriel-data:/data` for SQLite, releases, app data and logs. `docker compose down -v` deletes it.
- `restart: unless-stopped`, `init: true`, `stop_grace_period: 30s`.
- Compose publishes the dashboard on all host interfaces (`8080:8080`); if you do not want remote LAN access, change it to `127.0.0.1:8080:8080` or put a host firewall in front.

Container caveats:

- Apps are processes in the same container, sharing its PID view and filesystem. `run_as_user`, logs and metrics work as inside any container; resource limits are subject to the container's own cgroup limits (cgroup v2 writes may be unavailable or fail gracefully inside the container). On Linux use the native binary if you need reliable per-app cgroup limits.
- The **existing path** deploy source refers to a path inside the container. Host files are not visible unless bind-mounted (there is a commented example in `docker-compose.yml`; enter the in-container path in the dashboard).
- **Host metrics** (CPU, memory, disk, load, temperature) show the container's view of its cgroup/filesystem rather than the whole machine, and some sensors may be unavailable (`temp_c` null).
- For long-lived production servers, prefer the native binary with systemd/launchd/Windows service unless you specifically want Kriel in a container.

**Optional separate-services Compose variant (mode 2 in Compose).** At the bottom of `docker-compose.yml` there is a commented-out `kriel-backend` + `kriel-frontend` pair. Comment out/remove the default `kriel` service first (both stacks publish host ports 8080 and 4000-4099), then uncomment the block. `kriel-backend` runs the final image with `KRIEL_SERVE_FRONTEND=false`, `KRIEL_CORS_ORIGINS=http://localhost:3000`, `KRIEL_DATA_DIR=/data`; `kriel-frontend` builds the `frontend` stage with `VITE_API_BASE_URL=http://localhost:8080` and publishes `3000:80`. Cross-origin cookies need HTTPS in production; local `http://localhost` works only in browsers that accept Secure cookies on localhost (see [mode 2](#mode-2-separate-frontend-and-backend)).

**Docker images are built by CI and published to GHCR on pushes to `build`:** `ghcr.io/<owner>/kriel:<version>` and `ghcr.io/<owner>/kriel:latest` for `linux/amd64` and `linux/arm/v7` (Buildx; the backend cross-compiles on the build platform via `tonistiigi/xx`). You can also build locally:

```bash
docker buildx build --platform linux/amd64,linux/arm/v7 -t kriel .
```

## Apps, deploys and lifecycle

### Creating an app

In the dashboard, create an app with a name and optionally tune:

- `public_port` / `internal_port`: omitted values are picked automatically (first free public port in `KRIEL_PUBLIC_PORT_RANGE`, free internal port in `KRIEL_INTERNAL_PORT_RANGE`). Both are unique across apps. A new app starts in `stopped` with reason "created; waiting for first deploy" and desired state `running`.
- `proxy_mode`: `http` (default; HTTP reverse proxy on the public port) or `tcp` (raw TCP forwarding).
- `idle_sleep`: **default `true`** (scale to zero after `idle_timeout_secs`, default 600s); set `false` for always-on apps.
- Health check: `health_type` `tcp` (default) / `none` / `http`; `health_interval_secs` default 15, `health_timeout_secs` default 3, `health_failure_threshold` default 3. For `http`, `health_path` defaults to `/health` when omitted.
- `restart_policy`: `on-failure` (default), `never` or `always`; `start_timeout_secs` default 30; `grace_secs` default 10.
- `env_port_var` (default `PORT`) and `args_template` (default empty): how the assigned internal port is passed to the app.
- Optional `command`, `working_dir`, `data_dir` (default `<KRIEL_DATA_DIR>/app-data/<app_id>`; relative paths are resolved under `KRIEL_DATA_DIR`), `run_as_user`, and `limits` (`memory_mb`, `cpu_quota_pct`).
- Environment variables, optionally flagged secret.

How the app receives its port and environment:

- Kriel always sets `PORT` to the app's **internal** port, `HOST` to `127.0.0.1`, and `KRIEL_APP_DATA_DIR` to the app's data folder. If `env_port_var` is set to another valid variable name (for example `APP_PORT`), Kriel sets that variable to the internal port as well.
- `args_template` is split into arguments (whitespace-separated; single/double quotes group tokens; no shell expansion) and supports the placeholders `{port}` (internal port), `{host}` (`127.0.0.1`) and `{data_dir}` (the app data folder), for example `--listen {host}:{port} --data {data_dir}`. Use it when an app takes its port on the command line instead of reading an env var.
- The process environment is built fresh: only standard host variables (`PATH`, `HOME`, locale/timezone/temp vars; the usual Windows system variables) are inherited, then `<data_dir>/.env`, then dashboard env vars, then Kriel's injected variables (`PORT`, `HOST`, `KRIEL_APP_DATA_DIR`, `env_port_var`). Dashboard values override data-file values; injected port/host/data vars always win. Stdin is `/dev/null`; stdout/stderr are captured as logs.
- `command` overrides the release executable (empty = run the deployed release). `working_dir` overrides the process working directory; by default upload/archive releases run from their release folder, path releases from the executable's folder (and when `command` is set, from the release folder/executable folder if present, otherwise the app data folder). The working directory must exist.
- `run_as_user` drops privileges to that user on Linux/macOS; it is hidden on Windows. Resource limits use cgroup v2 on Linux and Job Objects on Windows; they are hidden on macOS. Feature notes explain any unsupported field in the app detail.

Per-app data folder: each app gets a persistent folder (default `KRIEL_DATA_DIR/app-data/<app_id>`), available to the app through `KRIEL_APP_DATA_DIR`. A `.env` file placed in that folder is loaded on every start; dashboard variables override it. Changing `data_dir` only changes the folder used from then on; nothing is moved. Deleting an app stops it and deletes its data folder (only when it is under `app-data/`; a custom `data_dir` outside that root is left in place), plus its releases, logs and records - back up anything you need first.

### Deploy sources

Every deploy uploads or references a release, then activates it through the safe-switch flow below.

1. **Executable upload.** Upload one executable (raw `application/octet-stream` or multipart form field `file`). The upload is streamed to disk under `uploads/<upload_id>/`, limited by `KRIEL_MAX_UPLOAD_SIZE` (larger uploads get `413 payload_too_large`), and hashed with SHA-256. Kriel inspects executable formats (ELF, Mach-O, PE) and architecture compatibility with the server host; the upload response includes `executables` with `format`, `arch`, `compatible` and a warning if it cannot run here. The file name is sanitised for storage, the executable bit is set, and deploying moves it into a release folder; it is launched with the app's `args_template`.

2. **Archive upload.** `.zip`, `.tar.gz`/`.tgz`, `.tar.xz`/`.txz` are recognised by extension (or pass `kind=archive`). Kriel validates entries and extracts safely into an upload staging folder: absolute paths, drive prefixes, `..` traversal, NUL/`:` names, links escaping the release folder, oversized totals and excessive entry counts are rejected (extraction limits: up to 10,000 entries and `max(4 x KRIEL_MAX_UPLOAD_SIZE, 256 MiB)` capped at 4 GiB), and Unix permission bits are preserved. It lists files with executable flags and suggests an entrypoint. If the archive contains more than one compatible executable and no `entrypoint` was chosen, the deploy fails with `400 entrypoint_required` and lists the candidates in `details.executables`; the dashboard shows a picker. Otherwise pass `entrypoint` (relative path of a recognised executable inside the archive; leading `./` is accepted) when creating the deploy. The chosen entrypoint receives the executable bit and becomes the process executable; other files stay alongside it in the release folder. An archive with no recognised executable (ELF, Mach-O or PE) cannot be created as a deploy release: the deploy request returns a validation error suggesting a compiled executable.

3. **URL download.** Instead of uploading a file, give Kriel an `http://` or `https://` URL (`POST /api/deploys/fetch-url` with `{"url": "...", "kind": "executable" | "archive", "filename": "..."}`). The backend downloads it server-side with Kriel's pure-Rust HTTP/TLS stack (no `curl`/`wget`, validated `webpki-roots` certificates), follows up to 5 redirects, and streams it into the same staging folder as an upload while enforcing `KRIEL_MAX_UPLOAD_SIZE` (oversized downloads return `413 payload_too_large`). The filename comes from `filename`, the response `Content-Disposition` header, or the final URL path. The result is an ordinary `UploadInfo` (executable or archive) that is committed with `POST /api/apps/{id}/deploys` exactly like an uploaded file. The dashboard offers this under **Single executable** in the new-app wizard and in the app's Deploys tab. Only `http`/`https` URLs without embedded credentials are accepted; anyone holding an admin session or a deploy-scoped API token can make the server fetch URLs, so only issue tokens to trusted CI systems.

4. **Existing path.** Point Kriel at an executable already on the server (`POST /api/apps/{id}/deploys/path` with `{"path": ...}`). Kriel records the path as a release and starts it in place - no copy is made. The file browser (limited to `KRIEL_ALLOWED_ROOTS`) and executable check endpoint help pick a compatible binary. If the file later disappears, the release is marked `missing` and cannot be started until restored or redeployed. The existing-path source uses host paths; inside Docker they are container paths (bind-mount host folders to use them).

A release records version number, source type, entrypoint/path, SHA-256, size, note and creation time. The release directory or referenced path is what Kriel launches.

### Deploys, releases and rollback

- Deploys run asynchronously: `POST` commits the release (for uploads, the upload is consumed and its files move to `releases/<app_id>/<release_id>/`), returns `202` with a `Deploy` record in `running` status, and runs the activation pipeline in the background. Poll `GET /api/apps/{id}/deploys/{deploy_id}` for the timestamped log and final `succeeded`/`failed` status; `error` carries the failure message. Completion/failure is also pushed on the live stream (`event: deploy`).
- **Safe switch:** if the app currently has a ready process, Kriel leaves it serving and starts the candidate release on a temporary free loopback port (not the live internal port) and waits for readiness within `start_timeout_secs`. On success it switches the proxy target to the candidate, promotes the new process, then stops the old one gracefully (`grace_secs`); deploy logs record every step. On candidate failure (exit during startup, readiness timeout, spawn error) the candidate is stopped, the old process keeps serving, the proxy target is not switched, and the deploy is marked `failed`. **Fixed-port fallback:** if the candidate fails because it tried to bind the app's normal internal port while the old process held it (an app that ignores `PORT`, `Address already in use`), Kriel automatically stops the old process and retries the new release on the normal internal port, then promotes it; if the retry also fails, the app is marked `crashed` and the restart policy restores the previous release.
- If the app is not currently ready:
  - desired state `running` (for example `crashed`): Kriel starts the candidate on the app's internal port, waits for readiness, and promotes it to `running`/`healthy`.
  - desired state `stopped`: Kriel starts the candidate for validation, waits for readiness, then stops it again and records the new active release; the app remains `stopped` with reason `deployed vN; app is stopped`.
  - `asleep` (idle-sleep app): Kriel starts the candidate, validates readiness, stops it, and records the new active release with state `asleep` ("deployed vN; sleeping until next request") until the next traffic wakes it.
- **Rollback:** `POST /api/apps/{id}/rollback/{release_id}` creates a `rollback` deploy that activates the retained release using the same safe-switch pipeline: the old release starts as candidate on a temporary port (if the app is serving), is checked for readiness, and takes over; failure keeps the current process serving. Rollbacks do not prune releases.
- **Release retention:** on upload/path deploys, Kriel prunes old releases down to `KRIEL_KEEP_RELEASES` (default 5, range 1-100) using newest-first order, deleting old upload/archive release folders and DB rows. The active release is never pruned, so if you roll back to an old release the total can temporarily be `KRIEL_KEEP_RELEASES + 1`. Path releases have no release folder to delete, only their DB row. App data folders are not touched by deploys or pruning.
- **History:** `GET /api/apps/{id}/releases` and `GET /api/apps/{id}/deploys` list newest first. Uploads that are never turned into a deploy expire after 24 hours (temporary files under `uploads/` are cleaned up).

### Proxy modes, idle sleep and health checks

- **HTTP mode (`proxy_mode=http`, default):** Kriel runs a streaming HTTP reverse proxy on the public port and forwards requests to `127.0.0.1:<internal_port>`. It preserves the method, path, query, request/response streaming (including SSE) and non-hop-by-hop headers; strips hop-by-hop headers; keeps the original `Host`; and adds `X-Forwarded-For`, `X-Forwarded-Proto: http`, `X-Forwarded-Host` and `X-Real-IP`. WebSocket/HTTP `Upgrade` connections (101 Switching Protocols) are tunnelled bidirectionally. If the app cannot be reached after startup, the proxy returns `502`; if waking/starting the app fails (or it is stopped/crashed), it returns `503` JSON `{"error":{"code":"start_failed"|"app_stopped"|"crash_loop", ...}}`. Kriel does not terminate TLS - use an external TLS proxy for HTTPS.
- **WebSocket mode (`proxy_mode=ws`):** explicit WebSocket/HTTP-upgrade mode. It uses the same streaming HTTP proxy as `http` (which already tunnels `Upgrade`/101 connections), kept as a distinct value so WebSocket services can be selected explicitly in the dashboard/API.
- **TCP mode (`proxy_mode=tcp`):** Kriel forwards raw TCP connections from the public port to `127.0.0.1:<internal_port>` using a bidirectional byte copy. Use this for databases, game servers, custom protocols or any non-HTTP service. Idle detection is based on active connections rather than HTTP requests; if the app cannot be woken, the connection is closed.
- **UDP mode (`proxy_mode=udp`):** Kriel binds a UDP socket on the public port and relays datagrams to `127.0.0.1:<internal_port>`, keeping one ephemeral upstream socket per client address (NAT-style sessions, 60s idle timeout). First packets wake idle apps through the normal supervisor. Use this for UDP game servers or custom protocols; startup readiness still waits for the internal TCP port when `health_type` is `tcp`/`http` (use `health_type=none` for UDP-only apps).
- **Idle sleep / scale to zero:** with `idle_sleep=true`, after `idle_timeout_secs` with no activity the app is put to sleep: once in-flight requests/connections have drained, Kriel stops the process and marks the app `asleep` while keeping its desired state running. On the next request/connection Kriel wakes it once (concurrent callers coalesce on the same startup), starts a fresh process and holds incoming traffic until the process is ready. Cold starts are recorded in metrics (`cold_start_ms`) and state events (`asleep` -> `starting` with reason "cold start: request waiting" -> `healthy`/`running`). Idle-sleep apps that have not been requested yet begin `asleep` on Kriel startup. Apps that need to stay warm (schedulers, workers, long-lived TCP peers) should leave idle sleep off.
- **Health checks:** `health_type=none` disables periodic health checking after startup; `tcp` checks by connecting to the internal port; `http` sends `GET <health_path>` to the internal port. Periodic checks run every `health_interval_secs` with `health_timeout_secs` per attempt. After `health_failure_threshold` consecutive failures a `healthy` app becomes `unhealthy` (and recovers to `healthy` when a check passes); `none` apps stay `running`. Health state is reported in the dashboard and state events; an `unhealthy` state does not by itself restart the process - a crash/exit is what triggers restart policy handling. During startup (start, wake, restart, deploy candidate) Kriel waits for the app to become ready within `start_timeout_secs`: for `health_type=http` this requires `GET health_path` to return 2xx; for `tcp` and `none` it requires the internal port to accept TCP connections. Every app must therefore listen on the assigned internal port for startup to succeed.

### Restart policy, crashes and the state machine

App states reported in `AppSummary.runtime.state` (and streamed as state events):

| State | Meaning |
|---|---|
| `stopped` | Process is not running and desired state is stopped. |
| `starting` | Process was launched and Kriel is waiting for the internal port (or HTTP health check) to become ready. |
| `running` | Process is up and healthy; used for apps with `health_type=none` (no periodic health checks). |
| `healthy` | Process is up and the startup/periodic health check passes (`health_type` `tcp` or `http`). |
| `unhealthy` | Process is up but periodic health checks failed `health_failure_threshold` times in a row. |
| `asleep` | Idle-slept app: process stopped to save resources, desired state running; next traffic wakes it. |
| `crashed` | Process exited unexpectedly or startup failed. While a backoff restart is scheduled the reason says `restarting in Ns`; after more than 5 failures in a rolling 60-second window the app enters a terminal crash loop and is no longer restarted automatically until you start/restart it or successfully deploy. |

Every transition stores a `StateEvent` (state, previous state, reason, timestamp) in history (`GET /api/apps/{id}/events`) and on the live stream (`event: state`).

- `restart_policy=never`: process exits/start failures are not restarted; with desired state running the app ends in `crashed` with the exit reason. Starting it manually clears the crash state.
- `restart_policy=on-failure` (default): only non-zero exits and signals (or failed starts) are restarted; a clean exit (`code 0`) with desired state running is recorded as `crashed` with its exit reason and is not restarted.
- `restart_policy=always`: clean and non-clean exits are restarted alike.
- **Backoff and crash loop:** each restart attempt waits an exponential delay (1s, 2s, 4s, 8s, 16s) while the state is `crashed` with reason `restarting in Ns`. The failures are counted in a sliding 60-second window; on the 6th failure (`> 5` in 60s) the app enters a terminal crash loop, stays `crashed` with reason `crash loop detected: more than 5 failures in 60 seconds; not restarting`, and an audit entry `app.crash_loop` is written (audit also logs `app.crashed` on unexpected exits and `app.start_failed` on failed starts). A manual start, restart or successful deploy clears the crash counter. Proxy requests to a terminal crash-looped app get `503` (`crash_loop`).
- During backoff restarts the app shows `crashed` with the scheduled restart reason; the dashboard's restart action does a graceful stop and a fresh start waiting for readiness.
- **Startup behavior:** when Kriel starts it does not adopt existing processes. It rebinds every app's proxy listener, marks never-started apps' initial state, starts fresh processes for apps with desired state `running` and `idle_sleep=false`, and leaves `idle_sleep=true` apps in `asleep` until first request (or marks them `crashed` with the failure reason and applies the restart policy if the release cannot start). Apps with desired state `stopped` stay stopped. Externally started processes are ignored; if an old leftover process still holds a public or internal port, binding/start fails with the error shown in the app's `proxy_error`/state reason until you stop it.
- **Child process cleanup:** on Linux every child is placed in its own process group and gets `PR_SET_PDEATHSIG=SIGTERM`, so it is signalled if Kriel dies; on Windows apps run in a Job Object configured to kill the whole tree when Kriel's handle closes or on force kill; on macOS Kriel uses process groups and stops apps gracefully on SIGTERM (a hard-killed macOS Kriel cannot use `PR_SET_PDEATHSIG`, so leftovers may need manual cleanup). Normal shutdown (Ctrl-C/SIGINT, SIGTERM from systemd/launchd or a process manager, or Windows service stop) stops every app gracefully; during shutdown the per-app grace is capped at 5 seconds per app so a slow app cannot stall the process indefinitely. Deleting an app also stops it with a grace capped at 5 seconds.

`desired_state` is what you asked for (`running`/`stopped`); `runtime.state` is what is actually happening. Starting waits for readiness and returns `503` on failure; stopping is graceful: Kriel sends a stop signal to the process group (SIGTERM on Unix, CTRL_BREAK/termination on Windows), waits `grace_secs`, then force-kills leftovers.

### App environment variables and secrets

- Variables set in the dashboard are stored in SQLite. Flagging one as secret encrypts its value at rest with AES-256-GCM (key derived via SHA-256 from the master key). The API and UI mask secret values as `"••••••••"` with `masked: true`; sending the mask back leaves the stored secret unchanged.
- Each app's data folder can contain a `.env` file (e.g. `<data_dir>/.env`). It is loaded on every app start, including edits made directly on disk. Dashboard values override data-file values with the same key; keys that exist only in the data file are shown with `source: "data_file"` and are read-only from the dashboard's dashboard-value editor. `GET /api/apps/{id}/env` merges both sources; `source: "both"` means the key exists in both.
- `PUT /api/apps/{id}/env` replaces the dashboard-managed set; `POST /api/apps/{id}/env/import` parses `.env` text (merge by default, `replace: true` to replace, `secrets` flag for imported vars); `GET /api/apps/{id}/env/export` returns a plain-text `.env` attachment with **real values** (not masked). Changing env restarts a running app.
- Secrets are only as safe as the master key and the data folder: protect `.env`/`KRIEL_DATA_DIR` file permissions and back up the database together with the key. Exported `.env` files contain secrets in clear text.

### Logs, metrics and live events

- **App logs:** Kriel captures stdout and stderr separately line by line (line length capped at 16K characters), keeps the most recent 5000 lines in memory per app, and writes them to rotated files under `KRIEL_DATA_DIR/logs/apps/<app_id>.log` (5 MiB per file, base plus two rotations; rotated files older than `KRIEL_LOG_RETENTION` are pruned). Query with `GET /api/apps/{id}/logs?stream=&search=&limit=&since_seq=` (oldest to newest), follow live with SSE `GET /api/apps/{id}/logs/stream` (`event: ready` then `event: log`), and download with `GET /api/apps/{id}/logs/download`. Stream, search and sequence filters apply to all three.
- **Per-app metrics:** every app samples into 10-second buckets, rolled up to 60-second and 3600-second resolutions. `GET /api/apps/{id}/metrics?range=` accepts `15m`/`1h` (10s buckets), `24h` (60s), `7d` (3600s): request and error counts, bytes in/out, active connections, status code breakdown, latency p50/p95/p99, CPU %, memory bytes, open FDs, threads, uptime, starts, cold start ms, sleep/wake events. Raw and rolled-up rows are pruned according to `KRIEL_METRICS_RETENTION`.
- **Host metrics:** `GET /api/host/metrics?range=` returns CPU %, memory used/total, disk used/total, load average and temperature (nullable when no sensor is readable). The disk figures always describe the filesystem containing `KRIEL_DATA_DIR` (e.g. `/mnt/external/data/kriel` on an external mount), shown as **Data disk** in the dashboard; `meta.data_dir` exposes the path. In containers these reflect the container/cgroup view.
- **Live stream:** `GET /api/stream` (SSE) sends an immediate `event: snapshot` with host live stats and all app summaries, then a fresh snapshot every 2 seconds plus `event: state` and `event: deploy` notifications. SSE frames are `event: <name>\ndata: <json>\n\n`; reconnects just resubscribe (no replay).
- **Deploy logs:** each deploy records timestamped log lines; fetch with `GET /api/apps/{id}/deploys/{deploy_id}`. Deploy logs and state events are retained per `KRIEL_LOG_RETENTION`; an app's last deploy status is also on the deploy list.
- **Audit log:** auth, app, env, deploy, token and settings actions append to `audit_log`; `GET /api/audit?limit=` returns newest first. Entries are pruned by `KRIEL_LOG_RETENTION`.

## Auth, security and API

- **First-run setup:** when no user exists, `GET /api/meta` reports `setup_required: true` and the dashboard shows a setup screen to create the admin username/password (`POST /api/auth/setup`). Alternatively set `KRIEL_ADMIN_USER`/`KRIEL_ADMIN_PASSWORD` before first start; Kriel then creates the account at startup and logs that you should remove the password from `.env`. After an account exists `KRIEL_ADMIN_PASSWORD` is ignored (and a warning is logged if still set).
- **Passwords and sessions:** passwords are hashed with Argon2id. Login creates a random session token stored hashed (SHA-256) in SQLite with a 7-day expiry and sets the `kriel_session` cookie (`HttpOnly`, `Path=/`, `SameSite=Lax` by default or `SameSite=None; Secure` in cross-origin mode). Logout deletes the session; changing the password invalidates other sessions.
- **CSRF:** every mutating request (`POST`/`PUT`/`PATCH`/`DELETE`) authenticated by cookie must include `X-CSRF-Token` matching the `csrf_token` returned by login/setup/me; otherwise `403 csrf_failed`. `Authorization: Bearer` API-token requests are exempt from CSRF and limited to their scopes.
- **Login rate limit:** 5 failed login attempts per IP within 5 minutes triggers `429 rate_limited` with `Retry-After`; a successful login clears the counter.
- **API tokens:** create tokens in the dashboard Settings -> API tokens (scope `deploy`). A token (`kriel_...`) is shown once, stored hashed with a prefix for identification, and can be revoked. `deploy` scope allows upload, deploy (upload/path), rollback, reading apps/releases/deploys/meta/health - nothing that changes app config, env, tokens or settings. `last_used_at` is recorded. See below for the exact routes.
- **Secrets:** secret app env vars are encrypted at rest (AES-256-GCM); the master key comes from `KRIEL_SECRET_KEY` or is auto-generated and stored in the database with a one-time log message. Back up the key and data folder together; changing or clearing an explicitly set key makes existing encrypted values unreadable. Dashboard/API keeps secret values masked unless you explicitly reveal them with the eye button in the env editor (`GET /api/apps/{id}/env?reveal=true`, admin session only and audited as `env.revealed`) or export the app's `.env`.
- **Errors:** all non-2xx responses are JSON `{ "error": { "code": "...", "message": "...", "details": ... } }` with codes such as `validation_error`, `unauthorized`, `forbidden`, `csrf_failed`, `not_found`, `conflict`, `port_in_use`, `payload_too_large`, `rate_limited`, `entrypoint_required`. CORS headers (when the Origin is allowlisted) are present on every response, including errors, SSE and preflights.
- **Network exposure:** keep `KRIEL_SERVER_HOST` on loopback and use SSH tunneling or a TLS reverse proxy for remote dashboard access; public app ports are plain HTTP/TCP unless you terminate TLS in front. Do not expose internal app ports.

The API is documented at runtime by OpenAPI JSON: `GET /api/openapi.json` (generated with utoipa; a snapshot lives in `docs/openapi.yaml`). Public routes are `GET /api/health` (`{ "status": "ok", "version": "..." }`), `GET /api/meta`, `GET /api/openapi.json`, and the auth endpoints (`POST /api/auth/login`, `POST /api/auth/setup`, `POST /api/auth/logout`, `GET /api/auth/me`, which check the session cookie themselves). All other `/api/` routes require a dashboard session (plus `X-CSRF-Token` for mutations) or a scoped Bearer token on the deploy routes listed in `docs/CONTRACT.md`. Responses include `X-Content-Type-Options: nosniff`, `Referrer-Policy: same-origin` and `X-Frame-Options: DENY` security headers.

### API tokens and deploy example

Create a token with the `deploy` scope in the dashboard (or `POST /api/tokens` with a session/CSRF token). Deploy an executable from CI:

```bash
export KRIEL_URL=http://127.0.0.1:8080
export KRIEL_TOKEN=kriel_...        # shown once when created
export APP_ID=app_...               # from the dashboard URL or GET /api/apps

# 1. Upload a single executable (streamed; filename is optional, kind defaults by extension)
curl -sS -X POST "$KRIEL_URL/api/deploys/upload?filename=myapp&kind=executable" \
  -H "Authorization: Bearer $KRIEL_TOKEN" \
  -H "Content-Type: application/octet-stream" \
  --data-binary @./myapp
# -> UploadInfo {"upload_id":"...","kind":"executable", ...}

# 2. Create a deploy from the uploaded release (returns 202 with a Deploy record)
curl -sS -X POST "$KRIEL_URL/api/apps/$APP_ID/deploys" \
  -H "Authorization: Bearer $KRIEL_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"upload_id":"<upload_id>","note":"ci build 123"}'

# 3. Poll the deploy until status is succeeded/failed (log included in detail)
curl -sS "$KRIEL_URL/api/apps/$APP_ID/deploys/<deploy_id>" \
  -H "Authorization: Bearer $KRIEL_TOKEN"
```

Uploading an archive works the same way (upload without `kind`, or `kind=archive`; the filename extension determines `.zip`/`.tar.gz`/`.tgz`/`.tar.xz`/`.txz`). If the archive has multiple compatible executables, add `"entrypoint":"path/inside/archive"` to the deploy body. Raw uploads also accept a multipart form with the `file` field.

Fetch a single executable from a URL instead of uploading it (the response is an `UploadInfo`; commit it with the same deploy endpoint as above):

```bash
curl -sS -X POST "$KRIEL_URL/api/deploys/fetch-url" \
  -H "Authorization: Bearer $KRIEL_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"url":"https://downloads.example.com/myapp-linux-amd64","kind":"executable"}'
```

Deploy an existing executable path on the server instead:

```bash
curl -sS -X POST "$KRIEL_URL/api/apps/$APP_ID/deploys/path" \
  -H "Authorization: Bearer $KRIEL_TOKEN" \
  -H "Content-Type: application/json" \
  -d '{"path":"/opt/myapp/bin/server","note":"host build"}'
```

Roll back to a retained release (`GET /api/apps/{id}/releases` lists them):

```bash
curl -sS -X POST "$KRIEL_URL/api/apps/$APP_ID/rollback/<release_id>" \
  -H "Authorization: Bearer $KRIEL_TOKEN"
```

A `deploy` token can call: `POST /api/deploys/upload`, `POST /api/apps/{id}/deploys`, `POST /api/apps/{id}/deploys/path`, `POST /api/apps/{id}/rollback/{release_id}`, `GET /api/apps`, `GET /api/apps/{id}`, `GET /api/apps/{id}/deploys`, `GET /api/apps/{id}/deploys/{deploy_id}`, `GET /api/apps/{id}/releases`, `GET /api/meta`, `GET /api/health`. All other routes need a dashboard session (and CSRF for mutations).

### Audit log and OpenAPI

`GET /api/audit?limit=` returns audit entries `{ id, at, actor, action, target, detail }` newest first (dashboard Settings -> Audit). Actions record auth/setup, app create/update/delete/start/stop/restart, env updates/imports/exports, deploy requests/successes/failures/rollbacks, token create/delete, systemd imports and system events (process crashes, start failures, crash loops, policy restarts, systemd import). The live API schema is at `/api/openapi.json`; `docs/openapi.yaml` is an informational snapshot.

## Systemd import

On Linux, Kriel can scan an existing three-unit systemd deployment pattern and propose equivalent Kriel apps. Use the CLI (or the `GET`/`POST /api/import/systemd` REST endpoints for automation); there is no dashboard import page:

```bash
# Dry run (default): list proposals found in the scan directory (default /etc/systemd/system)
kriel import-systemd
kriel import-systemd --dir /etc/systemd/system

# Machine-readable JSON output (scan in dry-run mode, result with --apply)
kriel import-systemd --json

# Import all complete units found (or only selected ones with --name):
kriel import-systemd --apply
kriel import-systemd --dir /etc/systemd/system --apply --name demo
```

Dry-run scanning never touches ports or systemd. `--apply` (CLI or API) needs the original units stopped so their ports are free. The CLI loads the backend config like `kriel run`, prints a dry-run summary when `--apply` is absent (exit 0; warnings are printed), exits non-zero on non-Linux platforms or if any import fails with `--apply`, and with `--apply` creates the apps, applies imported env, records the existing executable path as release v1, and leaves each app desired-running with idle sleep (state `asleep` until the first request). `--name` may be repeated to select proposals; without it `--apply` imports every complete unit set found.

The scanner matches complete triples named `<base>-proxy.socket`, `<base>-proxy.service` and `<base>.service` (for example the pattern `systemd-socket-proxyd` uses):

- **`<base>-proxy.socket`**: reads `[Socket] ListenStream=` for the public port (`4002`, `0.0.0.0:4002`, `[::]:4002`, etc.). Loopback-only listen addresses produce a warning because Kriel binds all interfaces on the public port; multiple `ListenStream` entries warn and use the first TCP port; Unix sockets are ignored. Missing TCP port warns and leaves the public port for Kriel to auto-assign.
- **`<base>-proxy.service`**: reads `ExecStart=.../systemd-socket-proxyd` for the `127.0.0.1:<internal_port>` target and `--exit-idle-time=10min` (systemd durations like `600s`, `10m`, `1h 30min`). `infinity` maps to 600s with a warning. The proposal uses `proxy_mode: "tcp"`, `idle_sleep: true` and that idle timeout.
- **`<base>.service`**: reads `ExecStart=` for the executable (must be an absolute path) and its arguments into `args_template`, replacing occurrences of the internal port with `{port}` (standalone argument, `=<port>` suffix, or `127.0.0.1:<port>` suffix); `Environment=` entries (except `PORT`, `HOST`, `KRIEL_APP_DATA_DIR`, which Kriel injects; `PORT=<n>` is used to infer the internal port when the proxy target is missing and a mismatch with the proxy target produces a warning); `WorkingDirectory=` (ignoring `-` prefixes and `~` paths); and `User=` (mapped to `run_as_user`). `--exit-idle-time` and environment parsing strip quotes and systemd exec prefixes (`-`, `@`, `:`, `+`, `!`).

The scan also adds warnings when the executable does not exist, the public port is already used by another Kriel app or lies outside `KRIEL_PUBLIC_PORT_RANGE`, an app with that name already exists, or the internal port will be auto-assigned. Incomplete triples and malformed entries are reported in warnings and skipped; standalone units that are not part of a triple are ignored. The scanner only reads unit files - it never starts, stops, modifies or disables them.

Applying creates each selected app through the normal app-creation path (with the proposed settings and env), records the existing executable path as release v1 and makes it the active release. The imported app has desired state `running` and idle sleep enabled (from `--exit-idle-time`, default 600s), so it begins in state `asleep` ("imported from systemd; idle sleep, waiting for first request") and starts on its first request. `GET /api/import/systemd` returns proposals and warnings; `POST /api/import/systemd` with `{ "names": [...] }` (up to 100 names) applies selected units and reports per-unit errors without aborting the others. Import is Linux-only (`features.systemd_import` reports it in `/api/meta`); the dashboard itself has no import screen. **Stop and disable the original systemd units before importing** (at least stop them): applying binds the same public and internal ports immediately, so import fails with a clear port-in-use error while the old socket/proxy/app units are still listening. Afterwards verify the Kriel app and remove the old units for good.

## Cross-platform feature matrix

| Capability | Linux | macOS | Windows |
|---|---|---|---|
| Release targets | x86_64, aarch64, armv7 (static musl) | x86_64 (Intel), aarch64 (Apple Silicon) | x86_64, aarch64 (MSVC, static CRT) |
| Dashboard/API, proxy, supervisor, SQLite, logs, metrics | yes | yes | yes |
| Idle sleep / cold-start holding | yes | yes | yes |
| Run apps as another user (`run_as_user`) | yes (Linux users) | yes (macOS users) | hidden / unsupported in v1 (feature note shown) |
| Resource limits (`memory_mb`, `cpu_quota_pct`) | cgroup v2 (memory + CPU); degrades gracefully if cgroup write is not permitted, feature note explains | hidden / unsupported (no cgroups or Job Objects; feature note shown) | Job Object (memory + CPU hard cap, per-core %); kill-on-close tree |
| Process tree cleanup | `PR_SET_PDEATHSIG` + process groups | process groups + signals | Job Object with kill-on-close |
| Graceful stop | SIGTERM to process group, SIGKILL after `grace_secs` | SIGTERM to process group, SIGKILL after `grace_secs` | CTRL_BREAK_EVENT / console + terminate tree after `grace_secs` |
| Health checks (none/tcp/http) | yes | yes | yes |
| Systemd import (CLI + REST API) | yes | hidden / unavailable (feature note) | hidden / unavailable (feature note) |
| cgroup v2 detection / host metrics | cgroup v2 where available; `/proc` + `/sys` | sysinfo-based host metrics | sysinfo-based host metrics |
| Firewall helper text in dashboard | ufw/firewalld/nftables guidance | macOS firewall guidance | `New-NetFirewallRule` guidance |
| Ports below 1024 | root or `CAP_NET_BIND_SERVICE` | root | Administrator or avoid (reserved ranges possible) |
| Service integration in this repo | `kriel.service` (systemd) | `com.kriel.kriel.plist` (launchd) | `kriel.exe service install\|uninstall\|run`, `install.ps1` |
| Container image (Kriel itself) | linux/amd64, linux/arm/v7 published; arm64 buildable | n/a | n/a |

Unsupported features are hidden in the dashboard where the platform reports no support (`Meta.features`: `run_as_user`, `resource_limits`, `limits_kind`, `systemd_import`, `cgroup_v2`); app detail `feature_notes` explains any hidden/disabled fields for an app. Where a feature is unavailable (for example cgroup v2 limits without permission), Kriel continues running the app and adds a note instead of failing the start.

## Development

Prerequisites: Rust stable (plus the target for cross builds), Node.js 24 and npm, and for the Dockerfile: Docker with Buildx (the backend stage cross-compiles for `TARGETPLATFORM` with `tonistiigi/xx`; QEMU is only needed if you separately emulate the images). A C compiler is needed to build bundled SQLite (`build-essential`/Xcode CLT/MSVC; `musl-tools` on Linux musl).

### Repository layout

```
backend/                     Cargo workspace (virtual manifest)
  Cargo.toml                 [workspace.package] version is the single source of the release version
  Cargo.lock
  .env.template              backend settings (KRIEL_*); synced by unit test
  crates/kriel/              server binary + library (binary name `kriel`)
    migrations/              embedded SQLite migrations
  crates/kriel-testapp/      tiny helper binary used by integration tests
frontend/                    Vite + SolidJS + Tailwind dashboard
  .env.template              VITE_* settings (public, baked at build time)
  src/lib/types.ts           TypeScript mirror of docs/CONTRACT.md
  src/lib/env.ts             the only module reading import.meta.env
  scripts/check-env.mjs      validates template/src/env.ts/.env consistency
  nginx.conf                 example nginx config for deployment mode 2
docs/CONTRACT.md             shared backend/frontend/API contract
docs/openapi.yaml            informational OpenAPI snapshot (runtime: /api/openapi.json)
.github/workflows/build.yml  CI: test, cross-build, verify links, draft release, Docker image
Dockerfile                   multi-stage image (frontend, static Kriel, scratch final)
docker-compose.yml           mode 3 default stack + commented mode 2 variant
install.sh                   Linux/macOS installer (no network)
install.ps1                  Windows installer (no network)
kriel.service                systemd unit for the /opt/kriel layout
com.kriel.kriel.plist        launchd daemon plist for the /opt/kriel layout
README.md                    this file
```

Backend modules are split so OS-specific code lives behind the `platform` layer (process groups/signals/`PR_SET_PDEATHSIG`/cgroups and `/proc` metrics on Linux; process groups/signals and sysinfo on macOS; Job Objects, console control events and sysinfo on Windows). Shared code is compiled identically on all targets.

### Code knowledge graph (graphify)

A local, queryable code graph lives in `graphify-out/` (git-ignored; includes `graph.html`, `graph.json`, and `GRAPH_REPORT.md`). It is built with `graphify extract . --code-only --cargo` (local AST extraction, no API key) and refreshed incrementally with:

```bash
graphify update .                    # re-extract changed/new code files
graphify query "how does idle sleep wake an app?" --budget 1500
graphify callers AppManager::ensure_awake
graphify outline backend/crates/kriel/src/proxy.rs
```

Use it to recover architecture context quickly in a fresh session or when the conversation is getting long. `graphify-out/` is ignored by git; rebuild it on a new checkout with the extract command above.

### Running locally

```bash
# From the repository root:
cp backend/.env.template backend/.env
cp frontend/.env.template frontend/.env

# Build the frontend once and stage it for rust-embed (required for any cargo build/run):
cd frontend && npm ci && npm run build && rm -rf ../backend/web-dist && cp -R dist ../backend/web-dist && cd ..
cd frontend
npm install        # or npm ci for the exact lockfile
npm run build

# Terminal 1: backend from the backend directory (debug fallback reads backend/.env)
cd backend
cargo run

# Terminal 2: frontend dev server with HMR (proxies /api to http://127.0.0.1:8080)
cd frontend
npm run dev
# open http://127.0.0.1:5173
```

A release build (`cargo build --release --locked --bin kriel`) resolves `.env` next to the binary; debug binaries prefer `backend/.env` from the current directory. The Vite dev server proxies `/api` (REST and SSE) to `http://127.0.0.1:8080` (fixed dev default). Frontend runtime config is read only through `src/lib/env.ts`; `import.meta.env` must not be used elsewhere.

### Tests and template checks

```bash
# Backend (all workspace crates; integration tests spawn the kriel-testapp binary,
# so build the workspace binaries first)
cd backend
cargo build --workspace --locked
cargo test --workspace --locked

# Frontend unit tests, env template check, typecheck + production build
cd frontend
npm test                 # vitest run
npm run check:env        # template keys == src usage == env.ts declarations; .env matches template
npm run build            # tsc --noEmit + vite build

# Linux musl target test (what CI runs for the amd64 release)
cargo test --workspace --locked --target x86_64-unknown-linux-musl
```

Template sync is enforced in both halves:

- `backend/web-dist` must exist before compiling or testing the backend (debug `rust-embed` embeds it too). CI's frontend job uploads `frontend/dist` and each backend job stages it into `backend/web-dist`; Docker does the same during the backend build. Locally run `npm run build` in `frontend/` and copy `frontend/dist` to `backend/web-dist` first.
- Backend: a unit test checks `backend/.env.template` contains exactly the `KRIEL_*` keys declared in `ENV_VARS` (in `src/config.rs`) and that each template key is referenced in source. Add a new setting to `ENV_VARS`, `config.rs`, and `backend/.env.template` together.
- Frontend: `npm run check:env` fails when a `VITE_*` key is used in `src/` but missing from `.env.template`, declared in `env.ts` but missing from the template (or vice versa), `import.meta.env` is used outside `src/lib/env.ts`, or `.env`/`.env.template` are malformed or disagree. Add a new setting to `env.ts`, `.env.template`, and the consuming code together.

### CI and releases

`.github/workflows/build.yml` runs on pushes and pull requests to the `build` branch. The version is never hardcoded: each relevant job reads `version` from `[workspace.package]` in `backend/Cargo.toml` and derives `VERSION` and `RELEASE_TAG=v$VERSION`.

- **`frontend`:** Node 24 with npm cache keyed by `frontend/package-lock.json`; copies `.env.template` to `.env`; `npm ci`; `npm run check:env`; `npm test`; `npm run build`; uploads the `frontend-dist` artifact.
- **`backend` matrix** (after `frontend`, fail-fast false): builds **Linux amd64** (`kriel-server-linux-amd64`, `x86_64-unknown-linux-musl`, runs the full test suite natively with `musl-tools` installed) and **Linux armv7** (`kriel-server-linux-armv7`, `armv7-unknown-linux-musleabihf`, cross-built with `cross`). No other platforms are in the workflow matrix right now. Each job prepares env files from templates, downloads `frontend-dist` into `frontend/dist`, stages it into `backend/web-dist` (inside the workspace so `cross` mounts it), builds `--release --locked --workspace`, and stages the named artifact. The amd64 job builds workspace binaries first (`cargo build --workspace --locked`, so `kriel-testapp` exists) and then runs `cargo test --workspace --locked --target x86_64-unknown-linux-musl`. Link checks fail the job unless Linux binaries are statically linked with no `NEEDED` entries (`readelf -d` + `file`).
- **`release`** (push to `build` only, after both jobs): downloads all `kriel-server-*` artifacts and `frontend-dist`, zips the frontend as `kriel-frontend-<version>.zip`, creates a **draft** GitHub release for `v<version>` if it does not already exist, and uploads/overwrites the two Linux binaries (`kriel-server-linux-amd64`, `kriel-server-linux-armv7`) plus the frontend zip (`gh release upload --clobber`). Review and publish the draft manually. Re-running with the same version updates that release's assets.
- **`docker`** (push to `build` only, after `frontend` + `backend`): builds the multi-arch `Dockerfile` (`linux/amd64`, `linux/arm/v7`) with Buildx and pushes `ghcr.io/<owner>/kriel:<version>` and `ghcr.io/<owner>/kriel:latest` to GitHub Container Registry (requires the repository's `GITHUB_TOKEN` package-write permission, set in the job).
- Pull requests never publish releases or Docker images; pull-request runs are cancelled when superseded, while pushes to `build` are not cancelled.

To build a release locally without CI, build the frontend, then run the same Cargo commands, for example:

```bash
(cd frontend && npm ci && cp .env.template .env && npm run build)
cd backend
cargo build --release --locked --workspace --target x86_64-unknown-linux-musl
# binary: backend/target/x86_64-unknown-linux-musl/release/kriel
```
