# The presence of the pilot in the social network of efbX

The connector tells the social network of efbX where the pilot is. It keeps
the flight that ended, so that the presence still names the flight while the
pilot does not fly, and it publishes the state of the pilot in a WebSocket
every minute.

The sources are the decompiled `FlightTracker.cs`, `Program.cs` and
`WebServer.cs` of `efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`:

- `FlightTracker.cs:273` — the path of the file of the presence and of its
  backup.
- `FlightTracker.cs:347` — `GetFlightStateForPresence`, the flight that the
  presence publishes.
- `FlightTracker.cs:1154` — `GetCurrentLogbookStreakDays`, the streak of the
  logbook.
- `FlightTracker.cs:4620` — `RetainCompletedFlightForPresence`, the write of
  the file.
- `FlightTracker.cs:4635` — `TryRestoreRetainedPresenceFlight`, the read of the
  file.
- `FlightTracker.cs:4654` — `ClearRetainedPresenceFlightCore`, the removal of
  the file.
- `FlightTracker.cs:675` — `UpdateLogbookEntryFields`, the refresh of the
  flight when the pilot corrects the entry of the logbook.
- `Program.cs:3082` — `SocialPresenceWebSocketUrl`, the address of the service.
- `Program.cs:9526` — `StartSocialPresenceClient`, the client.
- `Program.cs:9570` — `RunSocialPresenceClientAsync`, the loop of the client.
- `Program.cs:9840` — `SendSocialPresenceStateAsync`, the frame of the state.
- `Program.cs:9975` — `GetCurrentFlightStreakDaysForPresence`.
- `Program.cs:9988` — `BuildSocialPresenceSnapshotJson`, the snapshot.
- `Program.cs:10102` — `ReadCurrentFlightStateForPresence`.
- `Program.cs:10140` — `NormalisePresenceHeading`.
- `WebServer.cs:42579` — `GetSimBriefFlightForPresence`, the facts of the plan.
- `WebServer.cs:43631` — `CreateSocialApiRequest`, the request and its headers.
- `WebServer.cs:43641` — `HandleSocialGetRequestAsync`, the routes of the
  social network.
- `WebServer.cs:28653` — `ForwardCloudResponseAsync`, the answer of the
  backend.

## The flight that the presence keeps

The connector keeps the flight that ended in
`Flights/last_presence_flight_state.json`, with the rolling backup
`last_presence_flight_state.json.bak`. The file carries the flight of the
pilot with the names of the properties of `TrackedFlight.cs`, the same names
that the recovery file of the flight uses.

The connector writes the file when the flight of the pilot ends, that is after
the flight was written into the logbook of the account
(`FlightTracker.PersistCurrentFlight` with `finalWrite: true` calls
`RetainCompletedFlightForPresence`). It removes the file and its backup:

- when the pilot starts the push-back of a new flight
  (`FlightTracker.UpdateFlightLifecycle`),
- when the connector finds the aircraft in the air at the start of a flight
  (`FlightTracker.StartNewFlight`),
- when the pilot restarts the flight from a plan of SimBrief
  (`FlightTracker.RestartCurrentFlightFromSimBrief`),
- when the plan of SimBrief changes (`WebServer`).

The connector reads the file when it starts. A file that cannot be read is
kept aside and the rolling backup is read instead.

The flight that the presence publishes is, in this order:

- the flight that the connector follows, when the flight really started,
- the flight that the presence kept,
- the flight that the connector follows, while it did not really start,
- no flight at all.

## The correction of the logbook

When the pilot corrects an entry of the logbook, the connector copies the
corrections into the flight that the presence keeps, when the notes of the
entry name that flight. The notes of an entry of a flight of the pilot are
`trackedFlightId:<identifier of the flight>`.

The connector copies the flight number of the pilot (`UserFlightNo`), the
registration of the aircraft (`UserTailNumber`), the airport of the departure
(`OutIcao`) and the airport of the arrival (`InIcao`), it writes the file
again and it asks for an immediate update of the presence.

## The client of the presence

The connector opens a WebSocket to the service of the presence and publishes
the state of the pilot in it:

- The address of the service is
  `wss://efbx-presence.katiepilot.workers.dev/ws`.
- The request carries the header `Authorization: Bearer <access code of the
  account>` and the header `X-efbX-Presence-Version: 1`.
- The connector sends the state of the pilot as soon as the connection is
  open.
- The connector publishes the state of the pilot every minute, and it publishes
  it at once when the flight starts, when the plan of SimBrief changes and when
  the identity of the pilot changes.
- The connector keeps the connection alive with a ping every thirty seconds.
- The connector drops the connection when the access code of the account
  changed, and it opens a new connection.
- When the connection breaks, the connector waits a minute and adds a random
  number of seconds between zero and fifteen, so that many connectors do not
  connect at the same moment.
- When the pilot is not signed in, the connector waits five seconds and tries
  again.

## The snapshot of the presence

The snapshot is the JSON object of `Program.BuildSocialPresenceSnapshotJson`:

```json
{
  "type": "presence_update",
  "sentAtUtc": "2024-05-04T14:00:00.0000000Z",
  "simRunning": true,
  "profile": {
    "currentStreak": 3,
    "isPremium": true,
    "isFounder": false
  },
  "flightState": {
    "onGround": false,
    "verticalSpeedFpm": 0
  },
  "position": {
    "latitude": 51.4,
    "longitude": -0.19,
    "altitudeFt": 35000,
    "headingDeg": 359.5,
    "trackDeg": 359,
    "groundSpeedKt": 450
  },
  "flight": {
    "id": "20240504_120000_a320",
    "departure": "EDDM",
    "arrival": "EDDF",
    "aircraftType": "A320",
    "registration": "DAIZA",
    "scheduledOut": "1200",
    "enrouteTime": "0100",
    "scheduledOutEpoch": 1714828800,
    "scheduledInEpoch": 1714832400,
    "estimatedInEpoch": 1714832100,
    "enrouteSeconds": 3600,
    "departureLatitude": 48.3538,
    "departureLongitude": 11.7861,
    "arrivalLatitude": 50.0333,
    "arrivalLongitude": 8.5706,
    "actualOutUtc": "2024-05-04T12:10:00.0000000Z",
    "completedUtc": "2024-05-04T13:00:00.0000000Z",
    "status": "COMPLETED",
    "phase": "PARKED"
  },
  "callsign": "DLH400",
  "vatsimCid": "1234567"
}
```

The rules of the snapshot:

- The state of the simulator is only published when the simulator runs and when
  its last snapshot is not older than ten seconds. Otherwise the fields
  `flightState` and `position` are empty objects.
- The roundings of the original are the roundings to the nearest even number:
  five digits for the position, none for the altitude, the speed and the
  vertical speed, one digit for the heading and the track.
- The heading and the track are wrapped into the interval from zero to three
  hundred and sixty degrees. A value that is not a number becomes zero.
- The flight that the presence publishes names the airport of the departure and
  the airport of the arrival of the flight, or the airports of the plan of
  SimBrief when the flight does not name them.
- The codes of the presence keep the letters, the digits, the hyphen and the
  underline, they are written in upper case and they are cut to their maximum
  length: 96 characters for the identifier of the flight, four for the
  airports, twelve for the type of the aircraft, sixteen for the registration
  and the call sign, thirty-two for the status and the phase.
- The streak of the logbook counts the days of the logbook that follow each
  other and that end today or yesterday.
- The fields `callsign` and `vatsimCid` are only in the snapshot when they
  carry a value.

## The routes of the social network

`GET /efbx/social/presence` and `GET /efbx/social/presence-track` relay the
presence of the social network of efbX.

The connector sends the access code of the account in the header
`Authorization: Bearer <access code>`, the header `Origin` of the connector
and the header `Accept: application/json`. It forwards the state, the content
type and the body of the answer of the backend.

The routes answer:

- `401` with `{"success":false,"error":"not_signed_in"}` when the pilot is not
  signed in,
- `400` with `{"success":false,"error":"invalid_user"}` when the query of
  `/efbx/social/presence-track` does not carry a positive number in the
  parameter `userId`,
- `404` with `{"success":false,"error":"unknown_social_endpoint"}` for an
  endpoint that the original does not know,
- `504` with `{"success":false,"error":"social_api_timeout"}` when the backend
  does not answer in time,
- `502` with `{"success":false,"error":"social_api_unavailable"}` when the
  backend cannot be reached.

The upstream of the two routes is the address of the social network of efbX:
`social/presence.php` and `social/presenceTrack.php?userId=<identifier>`.

## The port

The Rust connector keeps the presence in
`crates/openefb-server/src/presence.rs`:

- the file of the presence, its backup, the snapshot of the presence and the
  streak of the logbook,
- the client of the presence, which opens the WebSocket and publishes the
  snapshot every minute.

The tracker of the flight of the pilot keeps the flight that the presence
publishes in `crates/openefb-server/src/flight_tracker.rs`. The server writes
the file of the presence when the change of the flight arrives, in
`AppState::apply_presence_change`, and it reads the file when it starts, in
`ServerHandle::set_app_data_root`.

The routes of the social network live in
`crates/openefb-server/src/social_api.rs`.

Both the address of the service of the presence and the address of the social
network of efbX are configurable, so that the replacement of the origin may
own them:

- `OPENEFB_ORIGIN_PRESENCE` names the address of the service of the presence.
  The port accepts `wss://` and `ws://` for a loopback address.
- `OPENEFB_ORIGIN_SOCIAL` names the address of the social network of efbX.
