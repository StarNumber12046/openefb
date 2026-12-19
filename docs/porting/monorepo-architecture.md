# OpenEFB monorepo architecture

This is the Rust/GPUI port workspace. The crate seams mirror the original
efbX architecture rather than placing the connector, desktop shell, and
simulator integrations in one monolithic binary.

The frontend strategy is deliberately different from a conventional native
rewrite: **GPUI hosts the unchanged efbX web UI in WebView2**. Native GPUI
controls are limited to the desktop shell itself. This preserves the original
frontend's behavior and allows the connector to keep serving other devices on
the same local network.

## Crate layout

```text
crates/
  openefb-core/             shared identity, constants, persistence/process guards
  openefb-server/           local HTTP service, API, static delivery, event streams
  openefb-shell/            GPUI application shell and Windows WebView2 adapter
  openefb-efbx-backend/     local replacement of the efbx.io backend API
  openefb-efbx-sync/        tool that syncs the catalogue of the applications
```

## Current seams

### `openefb-core`

Owns the application identity and process-level single-instance guard. The
Windows implementation uses the original `Local\efbX_SingleInstance` named
mutex so the installed connector and this port cannot concurrently mutate the
same `%APPDATA%\efbX` state.

This crate remains small so persistence, settings, and device-identity modules
can be added without forcing the server or UI layers to depend on one another.

### `openefb-server`

Owns the local service surface. It is the Rust replacement for the original
`HttpListener` connector and currently provides:

- `/openefb/health` and `/openefb/status` for process diagnostics,
- a disk-backed frontend tree with safe path containment, original MIME and
  cache policies, single byte ranges, `416` handling, and `HEAD` support,
- encrypted per-application `app.bin` archives with AES-CBC/PKCS7 decoding,
  case-insensitive ZIP lookup, archive-before-disk precedence, and idle cache
  expiry,
- the original same-origin HTML bootstrap, HMAC application tokens, resource
  cookie, 251-route caller policy, and API denial contract,
- account restore and refresh, device identity, VATSIM OAuth, and the
  authenticated application catalogue,
- the shared settings, simulator-data, private-store, airport, and navigation
  lifecycles,
- simulator telemetry and recovery, installed-aircraft discovery,
  aircraft-profile loading, fuel, payload, door, and ground-equipment routes,
- the in-progress GSX command, state, refueling, timeout, and restart
  orchestration.

The frontend root is injected through `ServerConfig`, so the server does not
depend on a particular installation location. The desktop shell discovers the
installed `efbFiles` directory and passes it to the server.

The compatibility target is the 251-route `/efbx/...` contract documented in
the reverse-engineering route inventory. The route and caller policy is
already enforced. Feature route families are implemented in dependency order,
while the frontend and API remain same-origin. The archive key and installed
app catalogue are accepted through mutable server session boundaries so
authentication can rotate them without restarting the listener.

The backend's target interfaces, state ownership, security rules, and
implementation order live with the crate that serves them, in
[`openefb-efbx-backend`](../../crates/openefb-efbx-backend).

### `openefb-shell`

Owns the GPUI window and application loop. On Windows it creates a Wry
WebView2 child inside the GPUI-owned HWND. The adapter currently preserves:

- `%LOCALAPPDATA%\efbX\WebView2UserData` as the persistent profile,
- `--allow-running-insecure-content`,
- `--autoplay-policy=no-user-gesture-required`,
- the ` efbX-WebView` suffix on the actual WebView2 user agent,
- physical-pixel bounds synchronized with the GPUI viewport,
- splash visibility until the first page load finishes,
- explicit WebView disposal before GPUI destroys its parent HWND.

The WebView adapter is deliberately isolated from the connector and simulator
code. If GPUI later proves unsuitable on Windows, an egui, Slint, or native
Win32 host can replace this adapter without changing the HTTP/API contract.

### `openefb-efbx-backend`

Owns the local replacement of the efbX cloud. It serves every route of every
subdomain of `efbx.io` on one address, so the connector switches to it by
replacing the addresses of the services and nothing else:

- the path, the method, the status codes and the shape of the answer of every
  route stay the ones of the service that it replaces,
- the state of the backend lives in one data root of JSON documents and an
  `assets` folder, and every document is written atomically,
- the program of the crate runs the backend on its own, and the connector
  reaches it through `OPENEFB_ORIGIN_EFBX` or through
  `ServerHandle::set_efbx_origin`.

The services of the other providers, like SimBrief, VATSIM, Open-Meteo,
OpenFreeMap, Fenix and GSX, keep their own addresses and stay outside this
crate.

## Porting constraints

- The original web UI remains the primary interface; there is no replacement
  of it with native GPUI modules.
- Proprietary frontend payloads remain external to the repository.
- The `/efbx/...` interface remains a compatibility contract rather than a
  newly designed local API.
- Simulator, aircraft, GSX, and account behavior stays behind explicit
  module interfaces instead of being folded into the UI process.
- Elevation and installer work stay in a separate update coordinator so that
  the request-handling backend does not execute privileged installers.

The detailed backend target is maintained in the crate
[`openefb-efbx-backend`](../../crates/openefb-efbx-backend), and delivery
order is maintained in
[`implementation-roadmap.md`](implementation-roadmap.md).
