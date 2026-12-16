# The local routes of the connector

The connector of efbX answers a cluster of routes that the frontend of efbX
calls while the pilot uses the application. None of these routes asks the
backend of efbX for the data of the application, and they only read the data of
the installation or the services that the pilot may replace.

The source is the decompiled `WebServer.cs`, `Program.cs`, `FlightTracker.cs`
and `VpilotProcessCaptureManager.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## `POST /efbx/analytics/app-active`

The route tells the connector which application of efbX the pilot opened. The
original answers:

```json
{ "success": true }
```

The route is private to the connector. The original compares the origin of the
request with the address of the request, and it refuses a request of another
origin with `403` and

```json
{ "success": false }
```

The original counts the usage only when the pilot agreed to the collection of
it. The consent lives in the field `aggregateUsage` of the file
`PrivacyConsent.json` of the data of the account:

```json
{ "aggregateUsage": true }
```

A pilot that did not agree receives the same answer, and nothing is counted.
A body that the original cannot read is refused with `400` and

```json
{ "success": false }
```

The body carries two fields:

| The field | The meaning |
| --- | --- |
| `appID` | the identifier of the application or the name of its folder |
| `source` | `openApp`, `appSwitcher` or nothing |

The original counts the opening of an application only when the field `source`
is missing or names `openApp` or `appSwitcher`. Every other value records the
change of the application without counting an opening.

The original resolves the name of the folder of the application out of the
catalogue of the applications, by its identifier or by its folder, and it
accepts the name only when it holds between one and twenty-four characters of
the small letters, the digits, the dash and the underline.

The counters of the original leave the connector when it stops, and they go to
the service of the usage of efbX. The port keeps the counters in the state of
the server and never sends them anywhere.

## `GET /efbx/airlines/logo`

The route publishes the logo of an airline, so that the frontend may show it
next to the flight of the pilot. The identifier of the airline is the field
`icao` of the query.

An identifier that is not three letters or digits is refused with `400` and

```json
{
  "success": false,
  "found": false,
  "error": "invalid_icao",
  "detail": "icao must contain exactly three letters or numbers"
}
```

The original asks the service of efbX for the logo and publishes the bytes of
the answer of the service unchanged. The answer of the service carries:

```json
{
  "success": true,
  "found": true,
  "icao": "DLH",
  "mimeType": "image/png",
  "base64": "…"
}
```

The original keeps the answer of the service in a cache of its own: a logo that
it found is kept for 24 hours and the answer that a logo does not exist is
kept for 15 minutes. A service that cannot be reached is answered with the
bytes that the cache holds, even when they expired. A service that cannot be
reached and a cache that holds nothing are refused with `502` and

```json
{
  "success": false,
  "found": false,
  "icao": "DLH",
  "error": "airline_logo_service_unavailable"
}
```

The answer of a successful request carries `Cache-Control: no-store,
no-cache, must-revalidate, max-age=0` and `Pragma: no-cache`.

### The logo in silver

When the service found a logo, the original adds a second picture of the logo
in silver, so that the frontend may show it on a dark background. The picture
holds 420 by 104 pixels, the logo keeps its proportions and it lies in the
middle of the picture. Every pixel that is not transparent is painted with a
gradient of six stops:

| The place | The colour |
| --- | --- |
| 0.00 | `rgb(102, 108, 115)` |
| 0.23 | `rgb(201, 205, 209)` |
| 0.42 | `rgb(255, 255, 255)` |
| 0.61 | `rgb(147, 153, 159)` |
| 0.79 | `rgb(231, 234, 237)` |
| 1.00 | `rgb(116, 122, 129)` |

The place of a pixel is the sum of its row and its column, divided by the sum
of the width and of the height of the picture, less two. The original adds the
picture to the answer of the service in the fields `silverBase64` and
`silverMimeType`.

The port draws the picture for the logos that it may read and it skips the
logos that are written in SVG, because the port has no renderer of SVG. The
original rasterizes the logos of SVG before it paints them.

## `GET /efbx/audio/vpilot-capture/status`

The route publishes the state of the capture of the transmissions of vPilot:

```json
{
  "mode": "process-loopback",
  "targetProcess": "vPilot.exe",
  "targetProcessId": 1234,
  "monitorRunning": true,
  "captureRunning": true,
  "available": true,
  "helperPath": "C:\\Program Files\\efbX\\efbX.VPilotCapture.exe",
  "lastError": null,
  "lastExitCode": null,
  "lastStdOut": null,
  "lastStdErr": null,
  "lastTransmissionPath": "C:\\Users\\Pilot\\AppData\\Roaming\\efbX\\cache\\audio\\last-transmission.wav"
}
```

The original starts the monitor of the process of vPilot when the connector
starts. The monitor follows the process of vPilot: it starts the helper for
the process that runs and it stops the helper when vPilot ends. The monitor
checks the process every three seconds.

The helper of the original is `efbX.VPilotCapture.exe`, which lives beside the
executable of the connector. The original starts it with the identifier of the
process of vPilot, the word `includetree` and the path of the file of the
transmission.

The original keeps the transmission in the file `last-transmission.wav` of the
folder `cache/audio` of the data of the account and the helper writes it into
the file `last-transmission.active.wav` before it moves it.

## `GET /efbx/audio/vpilot-capture/restart`

The route stops the helper, removes the transmission that it recorded and
starts the helper again for the process of vPilot. It answers:

```json
{
  "started": true,
  "targetProcess": "vPilot.exe",
  "targetProcessId": 1234,
  "captureRunning": true,
  "lastError": null
}
```

A vPilot that does not run is refused with `404` and the same answer, where
`started` is `false` and `lastError` names the process that is missing.

## `GET /efbx/audio/last-transmission`

The route publishes the audio of the last transmission of vPilot with the
content type `audio/wav`. A transmission that the connector never recorded is
refused with `404` and the text

```
No vPilot transmission has been recorded yet.
```

A file that cannot be read is refused with `500` and the text

```
Failed to serve vPilot transmission: …
```

The answer carries `Cache-Control: no-store, no-cache, must-revalidate,
max-age=0` and `Pragma: no-cache`.

## `GET /efbx/fir/lookup`

The route names the flight information region that covers a position of the
earth. The position is the field `lat` and the field `lon` of the query.

A coordinate that the original cannot read, or one that lies outside of the
earth, is refused with `400` and

```json
{ "success": false, "error": "invalid_coordinates" }
```

The boundaries of the regions and the names of the regions live in the
resources of the assembly `efbX.FIR` of the original:

- `efbX.FIR.Boundaries.geojson` holds the boundaries of the regions. Every
  feature carries the identifier of its region in the field `properties.id`
  and the geometry of the region in the field `geometry`.
- `efbX.FIR.FIR_Names.csv` holds the identifier and the name of every region.
  The first line is a heading and every other line holds the two values,
  separated by a comma.

The port ships the same two files in `crates/openefb-server/resources/` and
reads them the same way.

### The regions that the original knows

The original refuses the names when they do not carry the parents of the
Australian regions, and it refuses the boundaries when they do not name a
single major region. The parents of the Australian regions live in a table of
the original, because the boundaries of the Australian regions carry the
identifiers of the divisions and not the identifiers of the major regions. The
parents are `YBBB` (Brisbane) and `YMMM` (Melbourne).

The original resolves the major region of a boundary in this order:

1. the parent of the table of the Australian regions, when the identifier of
   the boundary is one of them;
2. the identifier of the boundary itself, when the names know it;
3. the first part of the identifier of the boundary, before the dash, when the
   names know it;
4. the only region of four characters that begins with the first three
   characters of the identifier, when there is exactly one.

The polygons of the boundaries are grouped by their major region.

### The region that covers a position

The original names the major region with the smallest area that covers the
position, so that a small region wins over the region of the ocean around it.

The area of a polygon is the area of its outer ring, less the area of every
hole of the polygon. The area of a ring is the absolute value of the sum of
the cross products of its points, divided by two.

The original moves a longitude of a boundary over the border of the date line
towards the longitude of the position, so that a region that crosses the
border still covers the position.

The route answers:

```json
{
  "success": true,
  "found": true,
  "icao": "EDMM",
  "name": "Munich FIR",
  "displayName": "EDMM | Munich FIR"
}
```

A position that no region covers is answered with `found` set to `false` and
the three fields empty. The answer carries `Cache-Control: no-store,
no-cache, must-revalidate, max-age=0` and `Pragma: no-cache`.

Boundaries that cannot be read are refused with `503` and

```json
{ "success": false, "error": "fir_data_not_ready", "detail": "…" }
```

## `POST /efbx/mobile-app/qr`

The route asks the portal of the account of efbX for the signed address that
the application of the mobile phone reads with its camera.

A pilot that is not signed in is refused with `401` and

```json
{ "success": false, "error": "not_signed_in" }
```

A body that holds more than 1024 bytes is refused with `413` and

```json
{ "success": false, "error": "request_too_large" }
```

A body that the original cannot read is refused with `400` and

```json
{ "success": false, "error": "invalid_json" }
```

The body carries the field `platform`, which names `ios` or `android`. Every
other value is refused with `400` and

```json
{ "success": false, "error": "invalid_platform" }
```

The original sends the token of the session to the portal of the account in the
header `Authorization` and it renews the token of the session when the portal
refuses it. The answer of the portal carries the signed address in the field
`url`.

The original only accepts an address that:

- uses the secure protocol;
- names the portal of the account;
- carries the path `/` of the portal;
- names the action of the scan in its query and carries a token of the scan.

An address that does not meet these rules is refused with `502` and

```json
{ "success": false, "error": "invalid_mobile_qr_response" }
```

A portal that refuses the request is answered with `401` and the error
`sign_in_required`, or with `502` and the error `mobile_qr_unavailable`. A
portal that cannot be reached is refused with `504` when the request timed
out, and with `502` otherwise.

A successful request is answered with

```json
{
  "success": true,
  "platform": "ios",
  "url": "https://account.efbx.io/?action=mobile-scan&t=…",
  "expiresIn": 900
}
```

and with the header `Cache-Control: no-store`.

## `POST /efbx/flights/current/restart-from-simbrief`

The route ends the flight that the connector follows and starts a new one that
carries the plan of SimBrief that the connector holds. The route answers with
`Cache-Control: no-store, no-cache, must-revalidate, max-age=0` and
`Pragma: no-cache`.

The original refuses the import of a plan while the disembarkation of an
arrival runs, because the aircraft of the arrival is still in the simulator.
The refusal answers `409` with

```json
{
  "success": false,
  "error": "disembarkation_in_progress",
  "detail": "disembarkation in progress, complete disembarkation via eBrief before importing next flight"
}
```

The body of the request may name the identifier of the plan in the field
`requestId`. The original compares it with the identifier of the plan that it
holds and refuses a plan that changed with `409` and

```json
{
  "success": false,
  "error": "simbrief_plan_changed",
  "detail": "The cached SimBrief plan changed before the new tracked flight could be started."
}
```

A connector that holds no plan is refused with `409` and

```json
{ "success": false, "error": "simbrief_plan_not_cached" }
```

The original reads the departure and the arrival of the plan out of the fields
`origin.icao_code` and `destination.icao_code`, and it falls back to the
fields `origin.icao` and `destination.icao`. The call sign comes from
`atc.callsign` or from `general.flight_number`, the registration from
`aircraft.reg`, `aircraft.registration` or `api_params.reg` and the first
officer from `crew.fo`. The values keep their letters and their digits, they
are written in upper case and they are cut at 4, 16 or 64 characters.

A plan without a valid departure or without a valid arrival is refused with
`422` and

```json
{
  "success": false,
  "error": "simbrief_route_invalid",
  "detail": "The imported SimBrief plan does not contain valid departure and arrival ICAOs."
}
```

The original hands the plan to `FlightTracker.RestartCurrentFlightFromSimBrief`,
which refuses a flight that it cannot restart:

| The error | The status | The meaning |
| --- | --- | --- |
| `no_current_flight` | `409` | the connector follows no flight |
| `sim_snapshot_unavailable` | `409` | the connector received no snapshot |
| `sim_snapshot_stale` | `409` | the last snapshot is older than 15 seconds |
| `simbrief_route_invalid` | `422` | the plan names no valid airport |
| `previous_flight_finalisation_failed` | `503` | the ended flight could not be written into the logbook |

The answer of a failure carries the field `previousFlightId`.

A successful request is answered with

```json
{
  "success": true,
  "requestId": "…",
  "previousFlightId": "…",
  "newFlightId": "…",
  "previousFlightLogged": true,
  "departure": "EDMM",
  "arrival": "EDDM",
  "callsign": "DLH400"
}
```

The new flight starts from the last snapshot of the simulator, whose moment
moves to the moment of the restart. The original writes the flight that ended
into the logbook of the account and marks it with the reason
`SIMBRIEF_REIMPORT`.

## The seams of the port

- The route of the usage keeps its counters in `analytics::Usage` of the state
  of the server.
- The route of the logos uses `airline_logo::AirlineLogoService`. The address
  of the service is configurable with `ServerHandle::set_airline_logo_url`, so
  that the tests may point the route at a mock service and so that the service
  may be replaced later.
- The capture of vPilot lives in `vpilot_capture::VpilotCapture`. The folder
  of the cache of the audio follows the data of the account.
- The lookup of the regions lives in `fir_lookup::FirLookup`, which reads the
  two resources of the port once and keeps them.
- The route of the code of the mobile phone uses `mobile_app::MobileQrService`.
  The address of the portal is configurable with
  `ServerHandle::set_mobile_qr_portal`.
- The route of the restart of the flight uses
  `flight_tracker::FlightTracker::restart_from_simbrief`. The port writes the
  flight that ended into the logbook of the account with
  `tracked_logbook::append_flight_of_the_account`, so the field
  `previousFlightLogged` reports that the flight is in the logbook.
