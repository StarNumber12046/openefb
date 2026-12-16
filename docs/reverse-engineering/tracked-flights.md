# The tracked flight of the pilot

The connector follows the flight of the pilot while the simulator runs. It
keeps the lifecycle of the flight, the samples of the route and the landings,
and it answers two routes: the flight itself and the live track of its route.

The sources are the decompiled `FlightTracker.cs`, `TrackedFlight.cs`,
`FlightSample.cs`, `FlightSnapshot.cs`, `CurrentFlightTrackResponse.cs` and
`WebServer.cs` of `efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`:

- `FlightTracker.cs:903` — `ProcessSnapshot`, the entry of every snapshot of
  the simulator.
- `FlightTracker.cs:2170` — `StartNewFlight`, the beginning of a flight.
- `FlightTracker.cs:2212` — `UpdateFlightLifecycle`, the moments of the
  flight.
- `FlightTracker.cs:2362` — `ObserveTouchdown`, the landings.
- `FlightTracker.cs:2481` — `UpdateFlightPhase`, the phase of the flight.
- `FlightTracker.cs:2643` — `MaybeAddSample` and `AddSample`, the samples of
  the route.
- `FlightTracker.cs:1201` — `GetCurrentFlightMetadataJson` and
  `GetCurrentFlightJson`, the flight itself.
- `FlightTracker.cs:1278` — `GetCurrentFlightTrackUpdate`, the difference of
  the points of the track.
- `FlightTracker.cs:1341` — `GetCurrentFlightTrack`, the live track.
- `FlightTracker.cs:4901` — `HasAircraftChanged`,
  `ShouldStartNewFlightBecauseTeleport` and `ShouldRebasePreflightPosition`.
- `FlightTracker.cs:5221` — `PrepareRouteForOutput` and the simplification of
  the route.
- `WebServer.cs:28410` — the route of the flight in the switch of the `GET`
  requests.
- `WebServer.cs:34065` — `HandleCurrentFlightTrackRequestAsync`, the route of
  the live track.

## Access

The routes belong to the callers `routemanual` and `pdfviewer`, which may call
`GET /efbx/flights/current` and `GET /efbx/flights/current/track`.

## `GET /efbx/flights/current`

The route answers the flight that the connector follows with
`Cache-Control: no-store` and the content type
`application/json; charset=utf-8`.

The connector answers `{}` when it follows no flight. The empty object carries
no field of the tracker.

The flight itself is the `TrackedFlight` class of the original, with the names
of its properties:

| Field | Type | Note |
| --- | --- | --- |
| `Id` | string | the identifier of the flight |
| `AircraftTitle` | string | the title of the aircraft |
| `DevelopmentTaxiIn` | boolean | whether the flight is a development taxi-in |
| `StartedUtc` | string | the moment of the start of the flight |
| `CompletedUtc` | string | the moment of the end of the flight |
| `OutUtc` | string | the moment of the push-back |
| `OffUtc` | string | the moment of the take-off |
| `OnUtc` | string | the moment of the landing |
| `InUtc` | string | the moment of the arrival |
| `OutLatLon` | number[] | the position of the push-back |
| `InLatLon` | number[] | the position of the arrival |
| `OutIcao` | string | the airport of the push-back |
| `InIcao` | string | the airport of the arrival |
| `ExpectedDep` | string | the expected departure |
| `ExpectedArr` | string | the expected arrival |
| `ExpectedCS` | string | the expected cost index |
| `ExpectedFO` | string | the expected fuel on board |
| `ExpectedTailNumber` | string | the expected tail number |
| `UserFlightNo` | string | the flight number of the pilot |
| `UserTailNumber` | string | the tail number of the pilot |
| `SimBriefFetched` | boolean | whether the plan came from SimBrief |
| `StartedAirborne` | boolean | whether the connector found the aircraft in the air |
| `navlog` | object | the plan of the flight |
| `originLatLong` | number[] | the position of the origin of the plan |
| `destinationLatLong` | number[] | the position of the destination of the plan |
| `MaxEnginesRun` | number | the largest number of engines that ran at the same time |
| `landingEvents` | object[] | the landings of the flight |
| `landings` | number | the number of the landings of the flight |
| `Status` | string | the status of the flight |
| `flightPhase` | string | the phase of the flight |
| `TeleportDetected` | boolean | whether the connector saw the aircraft jump |
| `BreakReason` | string | the reason why the connector broke the flight |
| `Samples` | object[] | the samples of the route of the flight |
| `ConnectionDropped` | boolean | whether the session of the simulator was lost |
| `ConnectionDroppedUtc` | string | the moment of the loss of the session |
| `GsxStandRouteManualOfferClaimed` | boolean | whether the offer of the route manual was claimed |

The connector adds the field `activelyTracking` to the flight. It is `true`
when the connector follows a flight, when the simulator is connected, when the
session was not lost, when a snapshot of the simulator exists and when that
snapshot is at most fifteen seconds old.

The query `includeSamples=false` answers the flight without its `Samples`. The
connector leaves every other field of the flight untouched.

A failure of the connector answers `500` with
`{"error":"failed to read current flight state"}`.

### The samples of the route

Every sample carries the properties of the `FlightSample` class of the
original:

| Field | Type | Note |
| --- | --- | --- |
| `Utc` | string | the moment of the sample |
| `Lat` | number | the latitude in degrees |
| `Lon` | number | the longitude in degrees |
| `AltFt` | number | the altitude in feet |
| `GroundSpeedKt` | number | the ground speed in knots |
| `OnGround` | boolean | whether the aircraft was on the ground |
| `VSFPM` | number | the vertical speed in feet per minute |

## `GET /efbx/flights/current/track`

The route answers the live track of the flight with
`Cache-Control: no-cache, must-revalidate`:

```json
{
  "active": true,
  "flightId": "20240504_120000_a320",
  "revision": "20240504_120000_a320|3|...|cruising|airborne",
  "status": "airborne",
  "flightPhase": "cruising",
  "points": [[51.47, -0.4543, 0.0, true, "2024-05-04T12:00:00.0000000Z"]]
}
```

The connector answers the empty track `{"active":false,"flightId":"",
"revision":"none","status":"","flightPhase":"","points":[]}` when it follows no
flight.

The route carries the header `ETag` with the SHA-256 digest of the revision of
the track, written in the uppercase hexadecimal notation and surrounded by
quotation marks. A request with the header `If-None-Match` and that value
answers `304` with an empty body.

### The difference of the points

The query `delta=1` answers the difference of the points of the track with
`Cache-Control: no-store`. The connector takes the identifier of the flight
from the query `flightId` and the revision that the frontend holds from the
query `baseRevision`.

When the connector does not know the revision, it answers the whole track:

```json
{
  "mode": "snapshot",
  "active": true,
  "flightId": "20240504_120000_a320",
  "revision": "...",
  "status": "airborne",
  "flightPhase": "cruising",
  "totalPoints": 3,
  "points": []
}
```

When it knows the revision, it answers the difference:

```json
{
  "mode": "delta",
  "active": true,
  "flightId": "20240504_120000_a320",
  "revision": "...",
  "status": "airborne",
  "flightPhase": "cruising",
  "baseRevision": "...",
  "start": 1,
  "deleteCount": 0,
  "totalPoints": 3,
  "points": []
}
```

The connector keeps the points that both tracks share at the front and at the
back. The field `start` is the index of the first point that changed, the
field `deleteCount` is the number of the points that the frontend has to
remove and the field `points` holds the points that the frontend has to add.

## The lifecycle of the flight

The connector hands every snapshot of the SimConnect session to
`FlightTracker.ProcessSnapshot`. The snapshot carries the moment, the title of
the aircraft, the position, the altitude, the ground speed, the state of the
ground, the vertical speed, the engines that run, the wind, the position of
the last touchdown and the rate of the last touchdown.

The first snapshot starts a flight. The identifier of the flight is the moment
of the snapshot in the notation `yyyyMMdd_HHmmss` and the title of the
aircraft, cleaned of every character that is not a letter or a digit. The
flight starts with the status `tracking` and the phase `parked`, unless the
aircraft is already in the air. A flight that starts in the air carries the
moment of the snapshot as its push-back and as its take-off, and its status is
`airborne`.

The moments of the flight follow these rules:

1. The push-back (`OutUtc`) is the moment of a snapshot on the ground with a
   ground speed above two knots that follows five seconds of such a speed. The
   flight records the position of that moment.
2. The take-off (`OffUtc`) is the moment of a snapshot that may be in the air
   and that follows two seconds of such snapshots. A snapshot may be in the air
   when the aircraft is not on the ground, when its altitude lies between
   `-1000` and `60000` feet and when its ground speed is at least thirty
   knots. When the flight has no push-back, the take-off also becomes the
   push-back and the flight starts in the air.
3. The landing (`OnUtc`) is the moment of a snapshot on the ground that follows
   three seconds on the ground after the take-off. The status becomes `landed`.
4. The arrival (`InUtc`) is the moment of a snapshot on the ground with a
   ground speed below one knot that follows twenty seconds of such a speed
   after the landing. The status becomes `parked`. The arrival is forgotten
   when the aircraft moves again.
5. The end of the flight (`CompletedUtc`) is the moment of a snapshot on the
   ground with a ground speed below one knot and with every engine stopped
   that follows one second of such a snapshot after the arrival. The status
   becomes `completed`.

The phase of the flight follows the state of the aircraft:

- `parked` when the flight has no push-back, or when the aircraft stands still
  with every engine stopped,
- `taxiing_out` when the aircraft drives on the ground without a take-off,
- `taxiing_in` when the aircraft drives on the ground after the take-off,
- `climbing` when the aircraft is in the air and climbs faster than five
  hundred feet per minute,
- `descending` when the aircraft is in the air and descends faster than five
  hundred feet per minute,
- `cruising` otherwise.

The connector breaks the flight when the simulator loads another aircraft, when
the aircraft jumps to a position that it cannot reach, and when the session of
the simulator stays lost for a minute. The flight then carries
`TeleportDetected`, the reason of the break and the moment of the end of the
flight.

## The landings

The connector records a landing when the snapshot before the contact was in
the air with a ground speed above thirty knots and the aircraft is now on the
ground. The landing carries the moment and the vertical speed of the snapshot
before the contact, the detection method `air_to_ground` and the rate method
`last_airborne_vertical_speed`.

The simulator reports the position and the rate of the last touchdown. The
connector corrects the landing with them when the simulator reports a new
position of the touchdown near the contact. The corrected landing carries the
detection method `sim_touchdown_position`, and the rate of the landing is the
normal speed of the touchdown, written in feet per minute, with the rate method
`sim_touchdown_normal_velocity`.

## The samples of the route

The connector writes at most one sample per second. It writes a sample when the
state of the ground changes, when the aircraft moved at least two metres
horizontally or when its altitude changed by at least ten feet. The altitude
of a sample on the ground is zero.

The live track does not carry every sample. The connector simplifies the route
of the flight and keeps at most 1200 points. The simplification removes the
points that repeat, splits the route into the parts that the aircraft flew on
the ground and the parts that it flew in the air and applies the
Douglas-Peucker algorithm in three dimensions to every part. The ground parts
use a tolerance of `0.0025` nautical miles and the air parts a tolerance of
`0.005` nautical miles. The connector raises the tolerance until the route
fits into the limit of the points.

## The flight of the pilot in the logbook

The connector writes the flight of the pilot into the logbook of the account
when the flight ends. The source is `FlightTracker.cs`:

- `FlightTracker.cs:2705` — `PersistCurrentFlight(finalWrite)`, the write of
  the flight that ended.
- `FlightTracker.cs:2818` — `AppendFlightToLogbook`, the write of the entry.
- `FlightTracker.cs:2842` — `GetLastMovementUtc`, the end of a flight that
  never arrived.
- `FlightTracker.cs:2860` — `InferArrivalFromLanding`, the airport of a
  landing.
- `FlightTracker.cs:2883` — `InferGroundedFlightArrival`, the airport of a
  flight that stands still after the landing.
- `FlightTracker.cs:2905` — `InferInterruptedInUtc`, the arrival of a flight
  that was interrupted.
- `FlightTracker.cs:2932` — `BuildLogbookEntry`, the fields of the entry.
- `FlightTracker.cs:3022` — `GetEffectiveTouchdownZoneCompliance`, the zone of
  the touchdown.
- `FlightTracker.cs:3040` — `BuildTouchdownRemarks`, the remarks of the
  landing.
- `FlightTracker.cs:997` — `GetEngineClass`, the class of the engines.
- `FlightTracker.cs:3367` — `GetNextLogbookId`, the identifier of the entry.

The connector reads the entries of the logbook and it writes the flight only
when no entry carries the identifier of the flight in its notes. The notes of
the entry are `trackedFlightId:` and the identifier of the flight, so that the
same flight is never written twice. When the logbook does not accept the
flight, the connector keeps the flight of the pilot and writes it again later.

The entry carries the fields of the original:

| Field | Value |
| --- | --- |
| `id` | the largest number of the logbook and one, written with eleven digits |
| `date` | the date of the push-back, of the start or of the end of the flight |
| `flightNo` | the flight number of the pilot, or the one of the plan of SimBrief |
| `aircraftType` | the title of the aircraft |
| `registration` | the registration of the pilot, or the one of the plan of SimBrief |
| `departure` | the airport that lies closest to the position of the push-back |
| `arrival` | the airport that lies closest to the position of the arrival |
| `outZ` and `inZ` | the times of the push-back and of the arrival as `HH:mm` |
| `totalTime` | the hours between the push-back and the arrival, rounded to two decimals |
| `night` | always zero |
| `role` | always `PIC` |
| `engine` | `SE` for one engine, `ME` for more and empty for none |
| `captain` | always `Self` |
| `otherCrew` | the first officer of the plan of SimBrief, when the flight follows the plan |
| `remarks` | the reason of the break, the diversion and the remarks of the landing |
| `notes` | `trackedFlightId:` and the identifier of the flight |
| `routePolyline` | the route of the flight, written as a polyline |
| `routeAltFt` | the altitudes of the route of the flight |

The remarks of the flight name the reason of the break: `Sim connection lost`
for `SIM_CONNECTION_LOST`, `Aircraft changed` for `AIRCRAFT_CHANGE`,
`Teleport detected` for `TELEPORT` and `Flight break - new SimBrief plan` for
`SIMBRIEF_REIMPORT`. A flight that was teleported names the same reason, a
development taxi-in test names `Development taxi-in test` and a flight that
landed somewhere else names `Diversion`.

The remarks of the landing name the wind, the visibility and the zone of the
touchdown: `Wind 250°T/12 kt (XW 5 kt)`, `VIS 9999 m` and `TDZ compliant` or
`Not TDZ compliant`. A landing that followed another landing outside of the
zone within twenty seconds is not compliant.

The airport of the arrival is named when the position of the arrival lies
within twenty nautical miles of an airport. A flight that never arrived names
the airport of its landing when the aircraft stands still after the landing,
when the position of the aircraft and the position of the landing lie within
three nautical miles of each other and when both of them name the same
airport. The arrival of such a flight is the last moment of the aircraft on
the ground after the landing.

The fields of the plan of SimBrief replace the fields of the pilot when the
flight followed the plan, that is when the departure and the arrival of the
flight name the airports of the plan, or when the flight was a diversion.

The connector writes the flight of the pilot into the logbook when the flight
ends and when the pilot restarts the flight from a plan of SimBrief. The
answer of `POST /efbx/flights/current/restart-from-simbrief` then names the
flight that ended in the field `previousFlightId` and it reports in the field
`previousFlightLogged` that the flight is in the logbook.

## The recovery file of the flight

The connector writes the flight of the pilot into
`Flights/current_flight_state.json` every five seconds, so that the flight
survives a crash of the connector. It reads the file when it starts.

The sources are the same `FlightTracker.cs`:

- `FlightTracker.cs:273` — the path of the file and of its backup.
- `FlightTracker.cs:2697` — `MaybePersist`, the write every five seconds.
- `FlightTracker.cs:2744` — `QueueCurrentFlightRecovery`, the write of the
  flight in the background.
- `FlightTracker.cs:2806` — `FlushCurrentFlightForShutdown`, the write when
  the connector stops.
- `FlightTracker.cs:4713` — `TryRestoreCurrentFlight`, the read of the file
  when the connector starts.
- `FlightTracker.cs:4671` — `DeleteCurrentFlightStateFiles`, the removal of
  the file when the flight is in the logbook.
- `FlightTracker.cs:4824` — `TryReadTrackedFlight`, the read of one file.

The file carries the flight of the pilot with the names of the properties of
`TrackedFlight.cs`, that is `Id`, `AircraftTitle`, `StartedUtc`,
`CompletedUtc`, `OutUtc`, `OffUtc`, `OnUtc`, `InUtc`, `OutLatLon`,
`InLatLon`, `OutIcao`, `InIcao`, `ExpectedDep`, `ExpectedArr`, `ExpectedCS`,
`ExpectedFO`, `ExpectedTailNumber`, `UserFlightNo`, `UserTailNumber`,
`SimBriefFetched`, `StartedAirborne`, `navlog`, `originLatLong`,
`destinationLatLong`, `MaxEnginesRun`, `landingEvents`, `landings`, `Status`,
`flightPhase`, `TeleportDetected`, `BreakReason`, `Samples`,
`ConnectionDropped`, `ConnectionDroppedUtc` and
`GsxStandRouteManualOfferClaimed`.

The connector reads the file when it starts:

- A file that cannot be read is kept aside, and the connector reads the
  rolling backup `current_flight_state.json.bak` instead. The connector writes
  the content of the backup back into the file when it recovers the flight
  from it.
- A file that carries no identifier or no moment of the start of the flight is
  refused.
- A flight whose status is `completed` goes into the logbook of the account.
  The connector removes the file and its backup when the logbook accepts the
  flight, and it keeps the flight when the logbook does not accept it.
- Every other flight becomes the flight that the connector follows. The last
  sample of the route becomes the snapshot before the one that the simulator
  sends, so that the connector does not treat the first snapshot of the
  simulator as a jump.

The connector removes the file and its backup when the flight of the pilot is
in the logbook of the account, and it writes the file again when it stops.

## The port

The Rust connector keeps the tracker in
`crates/openefb-server/src/flight_tracker.rs`. The server shares the tracker
with the thread of the SimConnect session, which hands it every snapshot that
the adapter publishes.

The port writes the flight of the pilot into the logbook in
`crates/openefb-server/src/tracked_logbook.rs`. The server hands the flight
that ended to that module in `AppState::publish_sim_state`, and the route of
the restart from SimBrief hands it the flight that the restart ends. Both
paths use the same logbook store, so the logbook of the account never carries
the same flight of the pilot twice.

The port keeps the recovery file of the flight in
`crates/openefb-server/src/flight_recovery.rs`. The server writes the file
every five seconds in `ServerHandle::publish_sim_state` and it writes the file
again when the connector stops. It reads the file in
`ServerHandle::set_app_data_root`, which the shell calls when it starts.

The port waits for the airports of the account before it writes a flight that
had already ended into the logbook, because the entry of the logbook names the
airports of the flight. The original binds the storage of the account after the
lookup of the airports is ready, so it does not need to wait. The port keeps
the flight until the lookup of the airports is published.

The port deviates from the original in one place: the original writes the
numbers of the revision of the track with the round-trip format of .NET, which
switches to the scientific notation for very large and very small numbers. The
port writes the shortest representation that reads back to the same number, so
the revision of a track with such a number differs from the revision of the
original. The revision is only compared inside the connector, so the frontend
does not notice the difference.
