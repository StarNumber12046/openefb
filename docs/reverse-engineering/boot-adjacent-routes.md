# The boot-adjacent route contracts

The frontend of efbX asks the connector for four more routes as soon as the
account is signed in: the catalogue of the application store, the summary of
the billing account, the state of the home-screen background, and the stream
of the settings. This document records the contracts of those routes as the
original connector implements them, and the decisions that the Rust port
follows.

The sources are the decompiled `WebServer.cs`, `Program.cs`,
`BackgroundSyncCoordinator.cs`, `AirlineBackgroundSelection.cs`,
`AirlineBackgroundAssets.cs` and `ConnectorApiAccess.cs` of
`efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

- All four routes are registered routes of `EndpointAccessPolicy`.
- `/efbx/apps/catalogue` is also part of the rules of the `settingsapp`
  caller; `/efbx/billing/summary` is part of the rules of the `routemanual`
  caller. The connector itself, the shell and the signed-in account may call
  them.
- `/efbx/settings/events` is a *resource route* of `ConnectorApiAccess`. A
  request that does not come from the connector needs the `EFBX-Resources`
  cookie that the injected HTML carries; the `X-EFBX-Access` token of the
  bootstrap page is accepted as well.

## `GET /efbx/apps/catalogue`

The original proxies the store of efbX and removes the retired route manual
from the answer.

1. The response carries `Cache-Control: no-store` on every path.
2. The route needs the access code of the account. The original reads
   `Program.accessCode` first and falls back to `root.accessCode` of
   `Settings.json`. Without one the route answers `401` and
   `{"error":"Not signed in"}`.
3. The stream of the application repository is resolved with
   `Program.GetAppStreamAsync()`. The resolution posts the machine identity
   to the version check of the backend, names the group of the account
   (`public`, `beta`, `alpha` or `dev`) and fails when the device is no
   longer known. A failure answers `503` and
   `{"error":"App catalogue unavailable"}`.
4. The backend is asked with `GET
   https://efbx.io/php/getAppStoreData.php?stream=<escaped stream>` and the
   access code as the bearer token. The status of the backend is forwarded
   and the body is passed through unchanged.
5. A successful answer is parsed as a JSON object. Every entry of the `apps`
   array whose `id` is `RMLITE` or whose `folderName` is `routemanuallite`
   is removed, and the remaining document is written without whitespace.
6. Any failure of the request, of the read, or of the parse answers `503`
   and `{"error":"App catalogue unavailable"}`.

The port keeps the same contract. The two backend URLs are configurable so
that the tests can point the route at a mock backend
(`ServerHandle::set_cloud_endpoints`).

## `GET /efbx/billing/summary`

The original proxies the billing backend and caches the answer in the
settings of the account.

1. The route reads `root.accessCode` of `Settings.json`. It does not use the
   access code of the running session. Without one the route answers `401`
   and `{"success":false,"error":"Not signed in"}`.
2. The backend is asked with `GET
   https://api2.efbx.io/billing/summary-paddle.php` and the access code as
   the bearer token. The status and the body of the backend are forwarded
   with the content type `application/json`.
3. A successful answer that parses as a JSON object is written to
   `root.billing` of `Settings.json`. A failed parse is ignored.
4. A failure of the request answers `500` and
   `{"success":false,"error":"<message>"}`.

The route has no `Cache-Control` header. The sibling route
`/efbx/billing/revision` is not part of this milestone.

## `GET /efbx/backgrounds/state`

The original keeps a coordinator that prepares the background preset of the
airline of the operator and publishes its state.

1. The route refreshes the selection of the background and answers with
   `Cache-Control: no-store`.
2. The selection is read from `Settings.json`: the account is
   `root.loggedInUserID`, the background is
   `<account>.index.backgroundImg` (default `/img/bgpatt.jpg`) and the
   follow-airline flag is `<account>.index.backgroundSyncAirline` (`"1"` or
   `"true"`). The manual location is normalised: the legacy prefixes
   `https://repo.efbx.io/bgs/`, `https://tiles.efbx.io/bgs/` and `img/bgs/`
   become `/img/bgs/`.
3. The preset of the airline is resolved from the callsign of the flight
   plan, the follow-airline flag, the premium flag of the account and the
   manual background. The first three characters of the callsign name the
   airline; a small alias table maps the callsigns that do not use the
   airline code. The preset is only followed when the account asked for it
   and the account is premium. A manual background that is one of the known
   presets is kept when the airline is unknown, and the fifth background of
   British Airways is kept for `BAW`, `SHT` and `CFE`.
4. The payload is
   `{"type":"background_state","epoch":…,"revision":…,"userId":…,"preset":…,"manual":…,"ready":…}`.
   Without a selection the epoch, the user, the preset and the manual are
   `null`, the revision is `0` and the state is not ready.
5. The coordinator keeps the epoch of the process and the revision of the
   selection. A new selection replaces the state, reports the revision as
   not ready and is prepared in the background. The preparation reads
   `bgs/<preset>.jpg` from the `img` package or from `efbFiles`, refuses a
   file that is larger than one mebibyte and refuses a file that is not a
   JPEG. A failed preparation is not retried for thirty seconds.

The port mirrors the coordinator, including the epoch, the revision, the
retry window and the two published states.

## `GET /efbx/settings/events`

The original keeps a server-sent event stream for the frontend.

1. The response is `200` with the content type `text/event-stream`, the
   header `Cache-Control: no-cache` and the header `Connection:
   keep-alive`. The body is sent in chunks.
2. The stream starts with the event `settings_stream_connected` and the
   field `connectedAt`, followed by the event `settings_json_changed` with
   the client-safe settings of the account and the field `changedAt`.
3. The client-safe settings are the settings of the account without the
   refresh credentials and without the connection values of the root, with
   the privacy consent of `PrivacyConsent.json` and with the VATSIM and
   Navigraph connections of the account applied again.
4. The stream continues with the event `background_state` that carries the
   state of the background.
5. Every change of `Settings.json` refreshes the selection of the
   background and publishes the event `settings_json_changed` to every
   connected client. The coordinator of the background publishes the state
   of the selection to the same clients.
6. The stream writes the heartbeat `: heartbeat <timestamp>` every
   twenty-five seconds.

The port publishes the events through a broadcast channel. The timestamps
use the same seven-digit fraction and the `Z` suffix as the original.
