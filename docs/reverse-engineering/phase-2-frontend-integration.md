# Phase 2 — integration of the installed frontend

This document records the result of running the **unchanged** installed efbX
frontend against the Rust connector. The frontend is not modified: the Rust
connector serves the original `efbFiles` tree, the original encrypted
application archives and the original API surface.

## How the check runs

`tools/work/frontend-integration-check.py` downloads the frontend shell from
the local connector, extracts every same-origin asset reference, fetches it
with the method that the original registers for the path, and classifies
every failure:

| Class | Meaning |
| ----- | ------- |
| `api-not-ported` | the original answers the route itself, so the connector still has to implement it |
| `route-not-ported` | the route is registered but served by the special cases around the request switches |
| `asset-broken` | the file exists in the installation, so the original serves it while the connector does not |
| `missing-in-install` | the file is not part of the installation, so the original answers `404` as well |

The classification compares the request against the route inventory in
`crates/openefb-server/src/endpoint_routes.txt` and against the case labels
of the two request switches of the original, which
`tools/work/extract-switch-routes.py` extracts from the decompiled
`WebServer.cs`.

## The result

Against the running connector on `http://127.0.0.1:35810` with the installed
frontend at `C:\Program Files\efbX\efbFiles`:

```text
GET / -> 200 (657603 bytes)
  content-type: text/html; charset=utf-8
  cache-control: no-store, no-cache, must-revalidate, max-age=0
  bootstrap injected: True
  bootstrap token: present

checked 52 asset references
summary:
  39 api-not-ported
  2 missing-in-install
```

- **No static asset of the installation is broken.** Every file that the
  original serves from the frontend tree is served by the connector with the
  same status, content type and cache policy.
- The two `missing-in-install` references are `/img/scratchpad/ifr.png` and
  `/img/scratchpad/vfr6.png`. The `img/scratchpad` folder is not part of the
  installation, so the original answers `404` for them as well.
- The 39 remaining failures are API routes that the original implements and
  the connector does not serve yet. They are the remaining work of the
  milestones below.

The shared routes answer as expected:

| Route | Answer |
| ----- | ------ |
| `/openefb/status` | `200` with the connector status |
| `/simdata/status` | `200` with the 23 original keys |
| `/efbx/simdata` | `503` because no simulator is connected |
| `/efbx/settings/get` | `200` with the redacted settings document |

## What the integration uncovered

### The boot chain of the frontend

The first run of the check uncovered that the frontend cannot start without
five routes that the original implements: `/efbx/auth/session`,
`/efbx/airports/`, `/efbx/settings/apps`, `/efbx/settings/appids` and
`/efbx/settings/user`. Without them the splash of the frontend stays at
"INITIALISING EFBX" and the page reports that it cannot fetch the airport
data.

The port now answers all five, together with `/efbx/version`, which the
frontend asks for the badge of the installed shell. The contracts are
documented in
[account-bootstrap-routes.md](account-bootstrap-routes.md).

### The navigation pack

The frontend map needs the PMTiles archives of the navigation pack. The
original keeps them in `%LOCALAPPDATA%\efbX\navdata\nav<cycle>.dat` and
serves them from `/efbx/navdata/<archive>.pmtiles`. The format, the key and
the range contract are documented in
[frontend-contract.md](frontend-contract.md#the-navigation-pack) and are
implemented in `crates/openefb-server/src/nav_pack.rs`.

The live check against the installed pack returns `206` with the original
headers and decrypts to the PMTiles header:

```text
HTTP/1.1 206 Partial Content
accept-ranges: bytes
cache-control: private, max-age=3600
access-control-expose-headers: Accept-Ranges, Content-Range, Content-Length
content-type: application/octet-stream
content-length: 32
content-range: bytes 0-31/5669901
```

### The application root

A request for an application folder without a file, such as `/notPrem`,
resolves to the `index.html` entry of the encrypted archive of that folder.
The connector now serves it; before that it answered `404` while the
original returned the document.

### The request switches

The original does not use one route table. `POST` requests travel through one
switch and every other method through a second one; the case labels of the
two switches cover 113 and 122 paths. The remaining registered routes are
handled by the special cases around the switches (`/auth`,
`/efbx/private-store`), by the nested switches of the default branch
(`/efbx/charts`, `/efbx/tiles/*`, `/efbx/sigwx/*`,
`/efbx/weather/precipitation/*`, `/efbx/flight/connections`,
`/efbx/wf2024/*`) or by the frontend tree. The Rust dispatcher reproduces
the shape: `POST` is reported as unknown or not implemented, every other
method falls through to the static delivery, and the known special cases are
answered before it.

The default branch of the second switch also carries the `/efbx/simdata`
handler, which is why the simulator telemetry is available for `GET`, `PUT`
and `DELETE` alike.

## The remaining API surface

The 39 routes that the frontend still asks for are grouped by the milestone
that will implement them:

| Group | Routes |
| ----- | ------ |
| Account and session | `/efbx/auth/retry`, `/efbx/user/logout`, `/efbx/billing/summary`, `/efbx/social/*`, `/efbx/raven/settings`, `/efbx/analytics/app-active`, `/efbx/settings/createuser` |
| Applications | `/efbx/apps/catalogue`, `/efbx/apps/stream`, `/efbx/apps/install/status`, `/efbx/apps/onboarding/*`, `/efbx/apps/install/bin`, `/efbx/apps/uninstall`, `/efbx/apps/retire-routemanual-lite` |
| Data sets | `/efbx/airlines/logo`, `/efbx/backgrounds/state`, `/efbx/scratchpad`, `/efbx/disembarkation/*`, `/efbx/flights/current` |
| Simulator and GSX | `/efbx/gsx/*`, `/efbx/fenix/simbrief/apply`, `/efbx/flights/current/restart-from-simbrief` |
| Integrations | `/efbx/discord/*`, `/efbx/audio/*`, `/efbx/screenshots/*`, `/oauth/vatsim/validate`, `/oauth/vatsim/refresh`, `/efbx/mobile-app/qr` |
| Diagnostics | `/efbx/admin/sessionid`, `/efbx/admin/ipv4`, `/efbx/admin/killgui` |

## Deliberate differences

- The connector adds the `X-efbX-Cache-Mode` header to static responses. It
  documents the cache policy of the original, which the original only
  applies internally.
- The connector reports a registered route whose handler is not ported yet
  with `501` and a `not_implemented` body, while the original answers the
  route. The status makes the remaining work visible without pretending that
  the route does not exist.
