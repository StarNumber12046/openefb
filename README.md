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
the in-progress GSX routes.

The services of `efbx.io` are replaced by the crate
`openefb-efbx-backend`, which serves every route of every subdomain of
`efbx.io` on one address. Start the backend in one terminal:

```powershell
cargo run -p openefb-efbx-backend
```

It listens on `http://127.0.0.1:35811/` and keeps its state in
`%LOCALAPPDATA%\openefb\efbx-backend`. Point the app at it in a second
terminal and start the app:

```powershell
$env:OPENEFB_ORIGIN_EFBX = "http://127.0.0.1:35811/"
cargo run -p openefb-shell
```

The path of every address stays the same, so the app reaches the same routes of
the backend as it reaches of the services of `efbx.io`. The services of the
other providers, like SimBrief, VATSIM and Open-Meteo, keep their own
addresses. The backend asks the connector for the identity of the installation
when the portal of the account binds an account, so the connector has to run
on `http://localhost:35810`; the backend reads that address from
`OPENEFB_EFBX_CONNECTOR_ORIGIN` or from `--connector`.

The backend also adopts the session that the installation kept of the original
backend, so the app stays signed in when it switches to the backend. Run it
with `--no-adopt` (or set `OPENEFB_EFBX_ADOPT_SESSIONS=0`) to refuse the
sessions that the backend does not know, the way the original backend does.

### The catalogue of the applications

The backend serves the catalogue of the applications of every account from its
own document `users/<user_id>/apps.json` below the data root, and the catalogue
of the application store from `appstore.json`, which stays global. Place the
documents down and the home screen works — no restart is needed, the backend
reads them on every request:

```json
{
  "apps": {
    "42": { "folderName": "42", "appName": "Route manual" }
  },
  "appOrder": ["42"],
  "orderRevision": "0123…def"
}
```

The tool of the crate `openefb-efbx-sync` writes the catalogue of the account
into its own per-user document and the catalogue of the store into the global
document:

```powershell
cargo run -p openefb-efbx-sync
```

By default the tool derives the user id of the local account from its own
session: the refresh token of `auth.json` is matched against `accounts.json` of
the data root. Use `--user <id>` to write the catalogue for a specific account
instead. The tool keeps the session of the original backend in the document
`auth.json` of the data root, so testing efbX renews the session of
`%APPDATA%\efbX\Settings.json` without taking the session of the tool away.
The first run seeds `auth.json` from the settings of the installed efbX, the
tool renews the session when the original backend refuses it, and a refused
session of the tool falls back to the settings.

On the first start, the backend migrates a legacy global `apps.json` into the
per-user document of the account that synced it, so an existing home screen is
kept. The applications that the pilot adds or removes in the app layer on top
of the placed catalogue.

### The cache of the assets

The original answers every script and stylesheet with `no-store`, so the client
app reads them again on every start. The connector serves the assets of its own
frontend with the headers of a cache and an etag instead: the client app keeps
`js`, `css` and the pictures in its cache, and it reads them again only when
the etag changes, which happens when an archive or a file changes. The
documents of HTML are never cached, because they carry the token of the shell
of the request. Set `OPENEFB_CACHE_ASSETS=0` to answer with the headers of the
original.


### The key of the encrypted archives

The installed efbX keeps its assets (`js`, `css`, `img`) in encrypted
archives (`app.bin`). The app reads them with the AES key that the validation
of the session returns, so every asset of the installed efbX answers `404`
until the backend hands out the key of those archives. Read the key of the
account of efbX once, with the refresh token of the installed session:

```powershell
$root = (Get-Content "$env:APPDATA\efbX\Settings.json" -Raw | ConvertFrom-Json).root
$token = (Invoke-RestMethod "https://api2.efbx.io/auth/refreshTokens.php" -Method Post -Body @{ refresh_token = $root.refreshToken }).token
$key = (Invoke-RestMethod ("https://api2.efbx.io/auth/validate.php?code=" + [uri]::EscapeDataString($token) + "&timeZone=UTC")).aesCode
```

Then name the key in both terminals, so the backend hands it to the accounts
and the connector reads the installed archives with it:

```powershell
$env:OPENEFB_EFBX_AES_CODE = $key   # the backend
$env:EFBX_AES_KEY = $key            # the connector, before the sign-in
```

The backend also reads the key from the file `aes-code.txt` of its data root
(`%LOCALAPPDATA%\openefb\efbx-backend\aes-code.txt`), so the key does not have
to live in the environment of every terminal. The key of the accounts of a
backend without a configured key is a fresh Base64 key, and the app then reads
only the archives that it installs itself.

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
- [Rust monorepo architecture](docs/porting/monorepo-architecture.md)
- [Implementation roadmap](docs/porting/implementation-roadmap.md)
- [Porting progress chart](docs/porting/progress-chart.html) — checklist completion
  over time, backfilled from git history. Regenerate it (and
  `progress-history.json`) with
  `python docs/porting/generate-progress.py` after roadmap changes.

Generated decompilation and reverse-engineering tools live under the ignored
`tools/` directory. Durable findings belong in `docs/`.

Created in [T3 Code](https://t3.codes).
