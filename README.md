<img src="assets/icon.svg" width="64" height="64" alt="">

# OpenEFB

A Rust/GPUI port of the installed efbX flight-simulator EFB.

The desktop strategy preserves the original efbX web UI: GPUI owns the Windows
window and hosts the existing frontend in a child WebView2 surface. The Rust
connector continues to provide the local HTTP API and static frontend on port
`35810`, so desktop and other clients can use the same multi-device server
model.

## Current foundation

- `crates/openefb-core` — shared identity and the exact Windows single-instance
  mutex behavior,
- `crates/openefb-server` — Axum connector on TCP port `35810`, health/status
  endpoints, safe static-file delivery with the original MIME/cache/range
  behavior, AES-CBC/PKCS7 encrypted `app.bin` archive delivery, the original
  frontend bootstrap/API-access policy, shared persistence and account
  sessions, simulator/aircraft operations, and in-progress GSX orchestration,
- `crates/openefb-shell` — GPUI desktop shell with a persistent WebView2 child,
  original browser arguments, the `efbX-WebView` user-agent marker, resize
  handling, and explicit disposal before the parent HWND is destroyed.

The desktop WebView, disk-backed static delivery, encrypted application
archives, and same-origin frontend session bootstrap are working. The shell
discovers the installed `efbFiles` tree (or uses `OPENEFB_FRONTEND_ROOT`)
without committing proprietary frontend payloads. The authenticated session
supplies the Base64 AES key in memory; the key and decrypted assets are not
written to the repository or persisted.

## Self-hosted cloud service (`openefb-backend`)

The efbX cloud (api2.efbx.io, efbx.io, repo.efbx.io, and related domains) is
replaced by a self-hostable cloud service in `crates/openefb-backend`. It
serves the same wire-compatible routes the Connector calls, so OpenEFB users
no longer depend on efbX accounts. The Connector points at the service with
`OPENEFB_CLOUD_ORIGIN`, which redirects efbX-hosted service origins and the
efbX presence service while preserving their paths. Other partner services
keep their own origins. Per-service `OPENEFB_ORIGIN_*` variables take
precedence.

The backend also accepts the Connector's live presence WebSocket at `/ws`.
Point the Connector at it with `OPENEFB_ORIGIN_PRESENCE` (for example,
`ws://127.0.0.1:8080/ws` for a local development instance). It validates the
local account token and retains the latest presence snapshot in memory.

The Instance operator supplies one efbX account for on-demand ingestion of
efbX-hosted assets (app archives, startup shell pages). That account is never
seen by OpenEFB users. Credentials are read from a local secret file outside
the repo (`OPENEFB_BACKEND_OPERATOR_CREDENTIAL`) and refreshed automatically
through the existing refresh-token flow.

Build and run:

```powershell
cargo build -p openefb-backend
OPENEFB_BACKEND_BIND=127.0.0.1:8080 \
OPENEFB_BACKEND_DATABASE=./openefb-backend.sqlite \
OPENEFB_BACKEND_DISCORD_CLIENT_ID=... \
OPENEFB_BACKEND_DISCORD_CLIENT_SECRET=... \
cargo run -p openefb-backend
```

Discord OAuth2 sign-in replaces password sign-in and sign-up. Configure the
OAuth application of the Instance with `OPENEFB_BACKEND_DISCORD_CLIENT_ID` and
`OPENEFB_BACKEND_DISCORD_CLIENT_SECRET`; register the redirect URI the
Connector uses (`http://localhost:35810/oauth/discord/callback` by default).
Without those variables, the backend refuses the Discord sign-in routes and
explains the setup.

Sign-in is restricted to members of the configured Discord server
(`1500496874153578608` by default, overridable with
`OPENEFB_BACKEND_DISCORD_REQUIRED_GUILD_ID`). The OAuth flow requests the
`guilds` scope so the backend can verify membership before issuing local
tokens.

A Dockerfile is provided in `crates/openefb-backend/Dockerfile`. The service
exposes port 8080 and expects `OPENEFB_BACKEND_OPERATOR_CREDENTIAL` to point at
a JSON file with `access_token` and `refresh_token`.

## Development

```powershell
cargo check --workspace
cargo test --workspace
cargo run -p openefb-shell
```

The connector listens on all interfaces at TCP port `35810`. The desktop
WebView uses `http://localhost:35810` so the frontend and API remain
same-origin. Set `OPENEFB_FRONTEND_ROOT` to override frontend discovery; the
shell otherwise checks its sibling `efbFiles` directory and then the installed
`%LOCALAPPDATA%\OpenEFB\efbFiles` tree. The implemented endpoint families cover
health/status, frontend delivery, account and settings persistence, airports
and navigation, simulator status, installed aircraft, fuel, payload, doors,
ground equipment, the boot-adjacent store/billing/background/settings-stream
routes, the vPilot bridge, the logbook of the account and its repair, the
manuals of the account, the local chart routes, the public weather relays, and
the in-progress GSX routes. The compatibility baseline
is documented in the
[reverse-engineering findings](docs/reverse-engineering/README.md).

## Documentation

- [Reverse-engineering architecture](docs/reverse-engineering/architecture.md)
- [Process and startup behavior](docs/reverse-engineering/processes-and-startup.md)
- [Persistence and local data](docs/reverse-engineering/persistence-and-data.md)
- [HTTP route inventory](docs/reverse-engineering/route-inventory.md)
- [HTTP and frontend delivery](docs/reverse-engineering/http-and-static-delivery.md)
- [Frontend HTTP contract](docs/reverse-engineering/frontend-contract.md)
- [Application package (`app.bin`) format](docs/reverse-engineering/app-bin-format.md)
- [Installed frontend application payloads](docs/reverse-engineering/frontend-app-payloads.md)
- [Frontend session bootstrap](docs/reverse-engineering/frontend-session-bootstrap.md)
- [Account session and VATSIM OAuth](docs/reverse-engineering/account-session-and-oauth.md)
- [The account bootstrap routes](docs/reverse-engineering/account-bootstrap-routes.md)
- [The boot-adjacent route contracts](docs/reverse-engineering/boot-adjacent-routes.md)
- [The vPilot bridge](docs/reverse-engineering/vpilot-bridge.md)
- [The logbook routes](docs/reverse-engineering/logbook-routes.md)
- [The repair of the logbook](docs/reverse-engineering/logbook-repair.md)
- [The tracked flight of the pilot](docs/reverse-engineering/tracked-flights.md)
- [The visited countries of the logbook](docs/reverse-engineering/visited-countries.md)
- [The import of the logbook of another application](docs/reverse-engineering/volanta-import.md)
- [The manual routes](docs/reverse-engineering/manuals.md)
- [The launcher, the Launchpad and the local installer routes](docs/reverse-engineering/launcher-and-installer.md)
- [The update check and the installer coordination](docs/reverse-engineering/updater.md)
- [The chart routes](docs/reverse-engineering/charts.md)
- [The weather routes](docs/reverse-engineering/weather.md)
- [The performance routes](docs/reverse-engineering/performance.md)
- [The screenshot routes](docs/reverse-engineering/screenshots.md)
- [The electronic briefing routes](docs/reverse-engineering/electronic-briefing.md)
- [The adapters of the aircraft](docs/reverse-engineering/aircraft-adapters.md)
- [The fuel and payload routes](docs/reverse-engineering/fuel-and-payload-routes.md)
- [The door and ground-equipment routes](docs/reverse-engineering/door-and-ground-equipment-routes.md)
- [The GSX Remote API v2](docs/reverse-engineering/gsx-remote-api.md)
- [The local routes of the connector](docs/reverse-engineering/local-routes.md)
- [The sign-in of the account and the connection of VATSIM](docs/reverse-engineering/vatsim.md)
- [The name and the picture of the account](docs/reverse-engineering/identity.md)
- [The pictures of the pilot and of the aircraft](docs/reverse-engineering/images.md)
- [The game of the bird that flies](docs/reverse-engineering/flappybird.md)
- [The connections of the flights of efbX](docs/reverse-engineering/flight-connections.md)
- [The map of the wind of efbX](docs/reverse-engineering/windy.md)
- [The scenery that is installed](docs/reverse-engineering/scenery.md)
- [The navigation of the flight](docs/reverse-engineering/navigation.md)
- [The addresses of the services of efbX](docs/reverse-engineering/origins.md)
- [Reverse-engineering index](docs/reverse-engineering/README.md)
- [Rust monorepo architecture](docs/porting/monorepo-architecture.md)
- [Implementation roadmap](docs/porting/implementation-roadmap.md)
- [Porting progress chart](docs/porting/progress-chart.html) — checklist completion
  over time, backfilled from git history. Regenerate it (and
  `progress-history.json`) with
  `python docs/porting/generate-progress.py` after roadmap changes.

Generated decompilation and reverse-engineering tools live under the ignored
`tools/` directory. Durable findings belong in `docs/`.

Created in [T3 Code](https://t3.codes).
