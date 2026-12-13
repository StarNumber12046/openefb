# The logbook routes

The logbook of the account is the list of the flights that the pilot has
flown. The connector keeps it as a JSON document on the disk, answers it to
the frontend and lets the frontend correct the fields of a flight and remove
a flight.

The sources are the decompiled `WebServer.cs`, `FlightTracker.cs`,
`LogbookEntry.cs` and `LandingEvent.cs` of `efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

The routes of the logbook belong to the caller `logbook`:

- `GET /efbx/flights/*`
- `POST /efbx/flights/logbook/*`
- `POST /efbx/flights/updatelogbook`
- `GET /efbx/aircraft/image`

The shell and the connector may call every registered route.

## The file of the logbook

The original keeps the logbook in `Flights/logbook.json` of the folder of
the account (`%APPDATA%\efbX\Users\<account>\Flights`).

- A missing file is an empty logbook. The connector writes `[]` before it
  answers.
- The file is a JSON array of the entries of the logbook.
- The connector keeps a rolling backup in `Flights/Backups/logbook_last_good.json`.
  Every write replaces the file atomically and leaves the previous content in
  the backup.
- A file that cannot be parsed is preserved next to the original with the
  suffix `.corrupt-<timestamp>-<six characters>` and the connector restores
  the rolling backup. When the backup is unreadable as well, a new empty
  logbook is created.

## `GET /efbx/flights/logbook`

The route answers the entries of the logbook.

1. The answer carries `Cache-Control: no-store`.
2. The answer carries the header `X-EfbX-Logbook-Revision`.
3. The body is the JSON array of the entries without whitespace. The
   connector normalises the entries before it answers them, so every field
   of an entry is present.

An entry has these fields:

| Field | Type | Note |
| --- | --- | --- |
| `id` | string | the identifier of the flight |
| `date` | string | the date of the flight, `yyyy-MM-dd` |
| `flightNo` | string | the flight number of the pilot |
| `aircraftType` | string | the type of the aircraft |
| `registration` | string | the registration of the aircraft |
| `departure` | string | the airport of the departure |
| `arrival` | string | the airport of the arrival |
| `outLatLon` | number[] or null | the position of the departure |
| `inLatLon` | number[] or null | the position of the arrival |
| `outZ` | string | the flight level of the departure |
| `inZ` | string | the flight level of the arrival |
| `totalTime` | number | the duration of the flight |
| `night` | number | the night time of the flight |
| `landings` | number | the number of the landings of the flight |
| `role` | string | the role of the pilot |
| `engine` | string | the engines of the aircraft |
| `captain` | string | the captain of the flight |
| `otherCrew` | string | the other crew of the flight |
| `remarks` | string | the remarks of the pilot |
| `notes` | string | the notes of the connector |
| `landingEvents` | array | the landings of the flight |
| `routePolyline` | string | the route of the flight |
| `routeAltFt` | number[] | the altitudes of the route |
| `repairGapIndices` | number[] | the places where the route has gaps |

The value of `landings` is computed from the number of the landing events.
A landing has the fields `Utc`, `RateFpm`, `DetectionMethod`, `RateMethod`,
`LatLon`, `TrackTrueDeg`, `WindDirectionDegTrue`, `WindSpeedKt`,
`VisibilityM`, `AirportIdent`, `RunwayIdent`, `RunwayHeadingDegTrue`,
`CrosswindKt`, `HeadwindKt`, `TouchdownDistanceFromThresholdM`,
`TouchdownLateralOffsetM`, `TouchdownZoneLengthM` and `InTouchdownZone`. The
fields `DetectionMethod` and `RateMethod` are omitted when they are missing.

When the logbook cannot be read, the route answers `503` with
`{"error":"Logbook temporarily unavailable"}`.

## `GET /efbx/flights/logbook/revision`

The route answers `{"revision":"<revision>"}` with `Cache-Control: no-store`.

The revision changes whenever the file of the logbook changes. The original
derives it from the moment of the last write, the length of the file and the
moment of its creation and answers a new GUID for every change.

## `GET /efbx/flights/logbook/import/status`

The route answers the progress of the import of the logbook of another
application:

```json
{
  "jobId": "",
  "source": "Volanta",
  "active": false,
  "completed": false,
  "stage": "Idle",
  "percent": 0,
  "processed": 0,
  "totalFlights": 0,
  "imported": 0,
  "skipped": 0,
  "duplicates": 0,
  "error": "",
  "startedUtc": "",
  "updatedUtc": "2024-05-04T12:00:00.0000000Z"
}
```

## `POST /efbx/flights/logbook/delete`

The body of the request is a JSON object with the field `id`.

1. A body without an identifier answers `400` with
   `{"error":"Missing id."}`.
2. A flight that does not exist answers `404` with
   `{"error":"Logbook entry not found."}`. The original compares the
   identifiers without regard to case.
3. A removed flight answers `200` with `{"success":true,"deleted":true}`.

## `POST /efbx/flights/updatelogbook`

The body of the request is a JSON object with the field `id`, the optional
field `location` and the fields that the pilot wants to change.

1. An empty or malformed body answers `400` with
   `{"error":"Invalid or empty payload."}`.
2. A body without a field besides `id` and `location` answers `400` with
   `{"error":"No update fields supplied."}`.
3. A location that is neither `current` nor `logbook` answers `400` with
   `{"error":"location must be 'current' or 'logbook'."}`.
4. The location `logbook` without an identifier answers `400` with
   `{"error":"Missing id."}`.
5. A flight that does not exist answers `404` with
   `{"error":"Logbook entry not found."}`. The location `current` answers
   `404` with `{"error":"Current flight not found."}` when the connector
   does not track a flight.
6. A changed flight answers `200` with `{"success":true}`.

The connector only changes these fields of the flight:

`flightNo`, `aircraftType`, `registration`, `departure`, `arrival`, `role`,
`engine`, `captain`, `otherCrew` and `remarks`.

The names of the fields are compared without regard to case and the values
are trimmed.

## The port

The Rust connector keeps the logbook in `crates/openefb-server/src/logbook.rs`.
It reads the file of the account, keeps the rolling backup, repairs an
unreadable file, answers the routes with the documents of the original and
changes the entries the way the original changes them.

The routes that the port does not implement yet are the visited countries
(`/efbx/flights/logbook/countries` and `/efbx/flights/logbook/countries/map`),
which need the country boundaries of the original assembly, the import of the
logbook of another application
(`/efbx/flights/logbook/import/volanta` and
`/efbx/flights/logbook/import/volanta/analyze`) and the tracked flights
(`/efbx/flights/current` and `/efbx/flights/current/track`).

The repair of the logbook (`/efbx/flights/logbook/repair`) is described in
[The repair of the logbook](logbook-repair.md).
