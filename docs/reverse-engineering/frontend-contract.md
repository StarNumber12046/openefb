# efbX frontend contract

These notes describe the HTTP contract that the installed efbX frontend uses
against the local connector. They are recovered from the installed
`efbPro_Connector/WebServer.cs` and `ConnectorApiAccess.cs` and from the
decrypted frontend payload, and they exist so the Rust connector can keep
serving the unchanged web UI.

## Dispatch

The original connector is a raw `HttpListener`. It dispatches on

```csharp
string requestedPath = context.Request.Url.LocalPath.ToLower();
```

so **every API route matches case-insensitively**. The frontend relies on this:
`/efbx/simdata/Setfuel` reaches the same handler as `/efbx/simdata/setfuel`.
The Rust connector lowercases the request path in its dispatcher before it
selects a route.

The connector answers every `OPTIONS` request with `200` and an empty body.
The one exception is `POST /efbx/private-store`, which reports its own
`405` answer.

`POST` requests travel through a dedicated switch. A `POST` to a path that
the switch does not know is never served from the frontend tree; it answers

```json
{"success":false,"error":"unknown_post_endpoint","path":"/<lowercased path>"}
```

with the status `404`. The other methods share one switch, so `GET`, `PUT`
and `DELETE` reach the same handlers; the private store is the only route
that is handled before that switch. The Rust connector reports a registered
route whose handler is not ported yet with `501` and a `not_implemented`
body, so it never looks like an unknown endpoint.

An unregistered `/efbx/` path does not reach the switch at all: the access
policy denies it with `403` and the `page_not_allowed` reason first.

## Cross-origin headers

The connector writes three headers onto **every** response, before it
evaluates the request:

```text
Access-Control-Allow-Origin: *
Access-Control-Allow-Methods: GET, POST, PUT, DELETE, OPTIONS
Access-Control-Allow-Headers: Content-Type, Accept, X-Requested-With, X-EFBX-Discord-UI, Range, If-Range, If-None-Match, If-Modified-Since
```

Two routes replace or remove them:

- `GET /efbx/admin/macent` replaces the origin with
  `https://account.efbx.io`, adds `Access-Control-Allow-Private-Network: true`
  and `Cache-Control: no-store`.
- `POST /efbx/private-store` removes all three headers and adds
  `Cache-Control: no-store` plus `X-Content-Type-Options: nosniff`.

One detail is easy to miss. `ConnectorApiAccess.Check` removes
`Access-Control-Allow-Origin` again for **API routes** while the access policy
is enforced:

```csharp
if (Enforce && EndpointAccessPolicy.IsApiPath(requestPath)
    && requestPath != "/efbx/admin/macent" && !PublicSimBriefRoute(requestPath))
{
    context.Response.Headers.Remove("Access-Control-Allow-Origin");
}
```

The permissive `*` origin therefore survives only on static assets, on the
public SimBrief routes, and while `EFBX_API_ACCESS_MODE=audit` is active. The
denial response removes the origin in every mode. The Rust connector
reproduces this split.

## Shared frontend persistence API

Seven routes are shared by every installed application:

| Route | Method | Purpose |
|---|---|---|
| `/efbx/settings/get` | GET | read the client-safe settings |
| `/efbx/settings/store` | POST | write the settings back |
| `/efbx/simdata/getdata` | GET | read the cached simulator state |
| `/efbx/simdata/storedata` | POST | cache the simulator state |
| `/efbx/private-store` | POST | per-application private key/value store |
| `/efbx/simdata` | GET | live simulator state |
| `/simdata/status` | GET | simulator status |

The frontend reaches them with relative URLs. `js/permStore.js` prefixes the
route with one `../` per directory level, so an application two levels deep
requests `../../efbx/settings/get`. The bootstrap script that the connector
injects into every application HTML attaches the `X-EFBX-Access` token to
these requests, so they are ordinary same-origin API calls.

### `GET /efbx/settings/get`

The connector reads `%APPDATA%\efbX\Settings.json` and then builds the
*client-safe* document:

1. `IncludePrivacyConsent` reads `%APPDATA%\efbX\PrivacyConsent.json` and
   stores it under `privacyConsent`, adding an `analytics` boolean that is
   `true` only when `aggregateUsage` is the boolean `true`.
2. `RemoveRefreshCredentials` removes `refreshToken`, `temp_refreshToken`,
   `vatsimRefreshToken`, `simbrief_refresh_token` and `refresh_token` at
   **every depth**. The comparison is case-insensitive.
3. `RemoveAccountConnectionValues` removes `vatsimAccessToken`,
   `vatsimRefreshToken`, `vatsimUser`, `simbrief_access_token`,
   `simbrief_refresh_token`, `simbrief_expires_in`, `simbrief_token_type` and
   `simbrief_refresh_token_available` from `root`.
4. `ApplyVatsimConnectionToClientSettings` re-adds the account-owned
   `vatsimAccessToken` and `vatsimUser` when the account has a VATSIM
   connection. The refresh token is never re-added.
5. `ApplyNavigraphConnectionToClientSettings` re-adds the Navigraph access
   token when Navigraph is linked and always sets
   `root.simbrief_refresh_token_available` to the connection state.

A missing or empty settings file yields an empty document. A malformed
settings file makes the route fail with `500`.

The response is `application/json` and contains the document without any
indentation.

### `POST /efbx/settings/store`

`TrySaveSettingsJson` parses the body as a JSON object and then:

- refuses to write when the body is not a JSON object,
- refuses to write when the live `Settings.json` exists but cannot be parsed,
- copies the refresh credentials of the live file into the replacement when
  the live file exists, so a frontend that never saw the credentials cannot
  delete them. `vatsimRefreshToken` and `simbrief_refresh_token` are owned by
  their own files and are not copied,
- removes the refresh credentials, the root connection values and every
  `simbrief_refresh_token_available` marker from the replacement,
- writes the document with `Newtonsoft.Json.Formatting.Indented`, two-space
  indentation, the platform newline and no trailing newline, through a
  temporary file that replaces the destination atomically.

A rejected body answers `400` with

```json
{"error":"Settings JSON was invalid and was not saved."}
```

A stored body answers `200` with the plain text

```text
Settings data received and stored successfully.
```

### The `Settings.json` lifecycle

The connector treats `%APPDATA%\efbX\Settings.json` as a durable document
rather than a scratch file. `Program.Main` calls
`WebServer.EnsureSettingsHealthyOnStartup()` before it reads the access code
from the settings, so the repair happens first.

`EnsureSettingsHealthyOnStartup` creates the directory, then:

- keeps a valid file as it is and seeds the backup timestamps from the files
  that already exist,
- copies a file that cannot be parsed to
  `Settings.corrupt.<yyyyMMdd_HHmmssfff>.json` and preserves the original,
- restores the newest valid backup when the file is missing or damaged. The
  last-known-good backup `Settings.backup.json` is preferred, then the
  historical backups in `SettingsBackups` from the newest to the oldest,
- writes `{}` when no valid backup exists.

`MaybeBackupExistingSettingsUnsafe` runs before every write and keeps two
kinds of copy:

| File | Interval | Contents |
| --- | --- | --- |
| `Settings.backup.json` | 5 minutes | the file as it was before the write |
| `SettingsBackups/Settings_<yyyyMMdd_HHmmss>.json` | 1 hour | the file as it was before the write |

The history directory keeps the newest 20 files. The backup timestamps are
seeded from the modification times of the files that already exist, so a
restart does not rewrite them immediately.

`WriteSettingsTextAtomicallyUnsafe` writes a temporary file next to the
destination, validates that the temporary file can be parsed and then moves it
over the destination. A temporary file that cannot be validated is not moved.

### `GET /efbx/simdata/getdata` and `POST /efbx/simdata/storedata`

`storedata` keeps the request body in a single process-wide string and
answers `200` with the plain text

```text
LastState data received and stored successfully.
```

`getdata` returns that string as `application/json`, or `{}` when nothing was
stored yet.

### `POST /efbx/private-store`

The private store is the per-application key/value area that
`js/privateStore.js` exposes as `window.efbxPrivateStore`. The connector
requires all of the following:

- the request method is `POST`,
- the `X-EfbX-Private-Store: 1` header is present,
- the `Origin` or `Referer` header has the same scheme, host and port as the
  request URL,
- the content type is `application/json`,
- the request body is at most 64 KiB,
- the body is a JSON object that nests at most 32 levels deep,
- a signed-in account with a non-empty access code exists,
- the `userId` of the body matches the authenticated user id exactly,
- the `appFolder` of the body matches the `FolderName` of an installed
  application with an ordinal (case-sensitive) comparison,
- the `action` is `get`, `set` or `remove`, and `set` carries a `value`
  property,
- the `key` is 1 to 128 characters and is not `__proto__`, `prototype` or
  `constructor`.

The document lives at

```text
%APPDATA%\efbX\PrivateAppData\<SHA256(userId) uppercase hex>\<SHA256(appId) uppercase hex>.json
```

where `appId` is the property name of the application in the catalogue. The
file is limited to 1 MiB, is written with `Newtonsoft.Json.Formatting.None`
and is replaced atomically.

Answers:

| Situation | Status | Body |
|---|---|---|
| success | 200 | `{"ok":true,"found":…,"value":…}` or `{"ok":true,"removed":…}` |
| wrong method | 405 | `{"ok":false,"error":"method_not_allowed"}` |
| missing marker or foreign origin | 403 | `{"ok":false,"error":"same_origin_required"}` |
| wrong content type | 415 | `{"ok":false,"error":"json_required"}` |
| oversized body | 413 | `{"ok":false,"error":"request_too_large"}` |
| malformed body | 400 | `{"ok":false,"error":"invalid_json_or_store_data_preserved"}` |
| trailing content after the object | 400 | `{"ok":false,"error":"invalid_json"}` |
| invalid payload | 400 | `{"ok":false,"error":"invalid_request"}` |
| no session | 401 | `{"ok":false,"error":"sign_in_required"}` |
| different user | 409 | `{"ok":false,"error":"user_changed_reinitialise_app"}` |
| unknown application | 404 | `{"ok":false,"error":"app_not_installed"}` |
| store limit or data conflict | 409 | `{"ok":false,"error":"store_limit_session_or_data_conflict"}` |
| storage failure | 500 | `{"ok":false,"error":"private_store_unavailable"}` |

### `GET /efbx/admin/macent`

The route answers `{"macEnt":"<installation identity>"}` and bypasses the
normal API authorization. It is the route the account portal uses to read the
installation identity, which is why its origin is restricted.

## The simulator routes

### `GET /efbx/simdata`

The original keeps the telemetry of the aircraft in the static `Location`
class and the connection state in the static `Data` class. The route is the
default branch of the shared switch, so `GET`, `PUT` and `DELETE` all reach
it and the path matches without regard to case.

The connector computes the freshness of the snapshot and writes the cache
headers before it decides on an answer:

```csharp
bool fresh = DateTime.UtcNow - Location.UpdateTime <= TimeSpan.FromSeconds(2.0);
context.Response.Headers["Cache-Control"] = "no-store, no-cache, must-revalidate, max-age=0";
context.Response.Headers["Pragma"] = "no-cache";
```

It then answers:

| Situation | Status | Body |
|---|---|---|
| the simulator runs, the aircraft has a title and the snapshot is fresh | 200 | the telemetry document |
| `Location.title` is `null` | 404 | `{"error":"no data yet"}` |
| everything else | 503 | `{"error":"simulator not running or data stale"}` |

All three answers carry the two cache headers and the `application/json`
content type.

`Location.title` starts as the string `None` and not as `null`, and
`Location.UpdateTime` starts as `DateTime.MinValue`. A connector that has not
received an aircraft report yet therefore answers `503` and not `404`. The
`404` answer needs an adapter that explicitly publishes a missing title.

The telemetry document is written in the declaration order of the original:

```text
Title, Simulator, AircraftFolder, AircraftProfile, AircraftIdentity,
AircraftCfgGeneral, GsxAircraftConfig, GsxVersion, Notifications,
Pmdg737MainCargoHydraulicWaitDirection, Doors, DoorDiagnostics, Latitude,
Longitude, VertSpeed, Heading, HeadingTrue, Track, TrackTrue, Pressure,
VisibilityM, Speed, GroundSpeed, MagVar, Pitch, Roll, FOB, GW, WeightBalance,
AGL, Day, Year, ZuluTime, GearPCT, AltitudeAMSL, IndicatedAltitude, OnGround,
ParkingBrakeSet, SimRate, SimRateActive, EnginesRunning, FuelingStatus,
FinalLoadsheet, PmdgElectricalPower, PmdgCduConnection, Pmdg737,
PmdgConnections, GroundEquipmentConnections, GsxLVars
```

The `WeightBalance` section repeats the weights in pounds and kilograms and
rounds them with `Math.Round`, which resolves an exact midpoint towards the
even neighbour. The Rust connector reproduces that rule with
`sim_state::round_to_even`, because Rust's `round` resolves a midpoint away
from zero.

The `SimRate` is the simulation rate of the simulator, with a rate of zero or
less replaced by one. `SimRateActive` is `true` when that rate differs from
one by more than `0.01`.

### `GET /simdata/status`

The route always answers `200` with a status document. The frontend polls it
to learn whether a simulator is running, so it never refuses the request.

The document is written in the declaration order of the original:

```text
userGroup, isPremium, isFounder, gsxRemoteRunning, gsxRemoteAvailable,
gsxRemoteV2Connected, gsxRemoteV2Running, gsxRemoteV2Available,
gsxRemoteV2Port, couatlRunning, couatlAddonsiniExists, UiVerbosityIs2,
couatlRemoteServerPort, couatlRemoteServerPortFound,
flightSimulator2024Running, flightSimulator2020Running,
anyFlightSimulatorRunning, flightSimulatorWindow,
flightSimulatorWindowMinimized, simConnected, loadedIn, couatlStarted,
menuOpen
```

The values come from five different places:

| Value | Source |
|---|---|
| `userGroup` | the version check of the account, `-1` before it ran |
| `isPremium`, `isFounder` | the flags of the validated account session |
| `gsxRemote*`, `couatlStarted`, `menuOpen` | the GSX remote API client |
| `couatlRunning` | a process whose name starts with `couatl64_MSFS` |
| `couatlAddonsiniExists`, `UiVerbosityIs2`, `couatlRemoteServerPort*` | `%APPDATA%\Virtuali\CouatlAddons.ini` |
| `flightSimulator2024Running` | a process named `FlightSimulator2024` |
| `flightSimulator2020Running` | a process named `FlightSimulator` |
| `anyFlightSimulatorRunning` | the two process checks combined |
| `flightSimulatorWindow` | the visible window whose title contains `Microsoft Flight Simulator` |
| `flightSimulatorWindowMinimized` | that window, when it is minimized |
| `simConnected` | the SimConnect session, when the snapshot is younger than two seconds |
| `loadedIn` | the position of the aircraft |

`loadedIn` is `true` when the simulator is connected and the aircraft is at a
position that is neither the origin of the world nor below a thousand feet:

```csharp
double num = Math.Round(Location.latitude, 2);
double lonRounded = Math.Round(Location.longitude, 3);
bool isZeroOrigin = num == 0.0 && (lonRounded == 0.0 || lonRounded == 90.0);
bool isLowAltitude = Location.AltitudeAMSL < -1000.0;
bool loadedIn = simConnected && !isZeroOrigin && !isLowAltitude;
```

The `CouatlAddons.ini` file holds the settings of the GSX installation. The
original ignores empty lines, comments and section headers and only reads the
`ui_verbosity` and `remote_server_port` keys. The port defaults to `8744` and
is only replaced by a value between `1` and `65535`.

## The navigation pack

The original downloads an encrypted navigation pack and serves the PMTiles
archives inside it from `/efbx/navdata/<archive>.pmtiles`.

### Where the pack lives

`%LOCALAPPDATA%\efbX\navdata\nav<cycle>.dat` holds the downloaded packages.
The original picks the package with the highest AIRAC cycle and falls back to
the legacy `navigation.dat` file of `efbFiles\routemanual`. A package that
does not parse is skipped and the next candidate is tried.

### The pack format

The first 4096 bytes hold the index:

| Offset | Size | Meaning |
| ------ | ---- | ------- |
| 0      | 8    | the ASCII magic `EFBNAV01` |
| 8      | 4    | the little endian length of the JSON index (2 to 4084) |
| 12     | n    | the UTF-8 JSON index |

The index is read with case-insensitive property names and holds the version
(`1`), the chunk size (`65536`), the Base64 nonce prefix (8 bytes) and the
archive table:

```json
{
  "version": 1,
  "chunkSize": 65536,
  "noncePrefix": "NlzO1fCZ26Y=",
  "archives": {
    "airways": { "offset": 4096, "size": 115148147, "firstChunk": 0, "chunkCount": 1758 }
  }
}
```

Every archive must satisfy the same bounds as the original: the offset is at
least 4096, the size is positive, the first chunk is not negative, the chunk
count matches the size and the encrypted bytes fit into the file.

### The encrypted chunks

Each archive is stored as 64 KiB plaintext chunks. The chunk `i` starts at
`offset + i * 65552` and holds the ciphertext followed by the 16 byte
authentication tag. The nonce is the 8 byte prefix of the index followed by
the big endian global chunk number, and the associated data is

```text
<archive>:<global chunk number>:<archive size>
```

The key is fixed in the connector and is not tied to the efbX account:

```text
Bh42ehkoQ+vByinZWHByaMx9fo8/7ar33xWOqLb/E+Q=
```

The original uses `new AesGcm(key, 16)`, so the 32 byte key selects AES-256
and keeps the standard 16 byte tag.

### The route

`GET` and `HEAD` are the only accepted methods. The answer carries

```text
Accept-Ranges: bytes
Cache-Control: private, max-age=3600
Access-Control-Expose-Headers: Accept-Ranges, Content-Range, Content-Length
Content-Type: application/octet-stream
```

Only `bytes=<start>-<end>` and `bytes=<start>-` are accepted. Every other
range form, including a suffix range, answers `416` with
`Content-Range: bytes */<size>`. A valid range answers `206` with
`Content-Range: bytes <start>-<end>/<size>`; without a range the original
answers `200`. The length of the archive is the length of the plaintext, not
the length of the encrypted one.

### The removed navigation search

`GET /efbx/navigation/search` answers a fixed payload, because the original
removed the search when the navigation data moved into the pack:

```json
{"ready":false,"loading":false,"available":false,"error":"Waypoint and navaid search is unavailable until a replacement navigation source is installed.","results":[]}
```

## Rust implementation status

`crates/openefb-server/src/frontend_api.rs` implements the shared routes,
and `crates/openefb-server/src/connector_http.rs` implements the dispatch
and header rules:

- the dispatcher lowercases the request path before it selects a route,
- the preflight middleware answers `OPTIONS` with an empty `200`,
- the cross-origin middleware reproduces the universal headers, the device
  identity override and the removal of the permissive origin for API routes,
- the settings routes reproduce the redaction, the privacy consent, the
  credential preservation and the atomic indented write,
- the simulator data cache and the private store reproduce the original
  paths, limits and answers.

`crates/openefb-server/src/sim_state.rs` keeps the simulator state in one
place. The adapter publishes a snapshot and the server serves it. The module
also reproduces the rounding rule of .NET and the defaults of the static
`Location` and `Data` classes of the original.

`crates/openefb-server/src/sim_probe.rs` reproduces the process, window and
`CouatlAddons.ini` probes, and `crates/openefb-server/src/sim_api.rs` serves
the two simulator routes.

`crates/openefb-server/src/app_catalogue.rs` keeps the application
identifier of every installed folder so that the private store can hash the
same value as the original connector.

`crates/openefb-server/src/nav_pack.rs` reads the navigation pack: it parses
the index, selects the installed package and decrypts the AES-GCM chunks.
`crates/openefb-server/src/nav_api.rs` serves the PMTiles archives with the
range handling of the original and answers the removed navigation search.

## Porting consequences

1. The connector must keep answering the shared routes, because the
   unchanged frontend stores its preferences through them.
2. The settings document must never leak the refresh credentials to the
   frontend, and a frontend round-trip must never delete them.
3. The private store must stay same-origin, because it is the only place
   where an application may persist arbitrary data.
4. The route table must stay case-insensitive, because the frontend mixes
   casing freely.
