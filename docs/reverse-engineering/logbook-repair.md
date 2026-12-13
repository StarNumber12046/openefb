# The repair of the logbook

The repair merges several flights of the logbook into one flight. The
connector answers a preview of the merge first, so that the frontend can show
the joined route to the pilot, and writes the merged flight only when the
frontend confirms that preview.

The sources are the decompiled `WebServer.cs` and `FlightTracker.cs` of
`efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`:

- `WebServer.cs:33370` — `HandleLogbookRepairAsync`, the route of the repair.
- `WebServer.cs:46853` — the dispatch of the route in the switch of the
  `POST` requests.
- `FlightTracker.cs:3074` — `RepairLogbookFlights`, the merge of the flights.
- `FlightTracker.cs:3291` — `DecodeRepairRoute`, the reader of the route.
- `FlightTracker.cs:3339` — `RepairBearing`, the course between two points.
- `FlightTracker.cs:2860` — `InferArrivalFromLanding`, the airport of a
  landing.
- `FlightTracker.cs:5020` — `EncodePolyline`, the writer of the route.

## Access

The route belongs to the caller `logbook`, which may call
`POST /efbx/flights/logbook/*`.

## `POST /efbx/flights/logbook/repair`

The route answers the following failures before it reads the body:

1. A request with another method answers `405` with
   `{"error":"POST required"}`.
2. An account without Premium Apps answers `403` with
   `{"success":false,"error":"premium_apps_required"}`.
3. A request without the header `X-EFBX-Logbook-Repair: 1` answers `403`
   with `{"error":"Invalid repair request"}`. The header marks the request as
   a request of the frontend.

The body is a JSON object:

| Field | Type | Note |
| --- | --- | --- |
| `ids` | string[] | the identifiers of the flights to merge |
| `commit` | boolean | whether the repair is written |
| `revision` | string | the revision of the preview |
| `repairAnyway` | boolean | whether the pilot confirms an ambiguous merge |

The body is read as a JSON object. A body that the connector cannot read
answers `500` with
`{"success":false,"error":"Repair failed without modifying the logbook."}`.

### The validation of the request

1. Fewer than two or more than twelve identifiers, an empty identifier or the
   same identifier twice answers `400` with
   `{"success":false,"error":"Choose between 2 and 12 distinct flights."}`.
   The identifiers are compared without regard to case.
2. A flight that the logbook does not hold answers `400` with
   `{"success":false,"error":"Flight not found: <id>"}`. The identifiers are
   compared without regard to case.

### The preview

A request without `commit` answers `200` with the preview of the repair:

```json
{
  "success": true,
  "revision": "9C0E...",
  "flightIds": ["1", "2"],
  "route": [[51.47, -0.4543, 0.0]],
  "original": [[[51.47, -0.4543, 0.0]], [[51.49, -0.4563, 1000.0]]],
  "joins": [
    {
      "from": [51.48, -0.4553],
      "to": [51.49, -0.4563],
      "distanceNm": 0.0,
      "joinAtIndex": 2,
      "droppedRecoveryPoints": 0,
      "confidence": "high"
    }
  ],
  "gapIndices": [],
  "excludedPoints": 0,
  "uncertain": false,
  "flightNo": "DLH400",
  "registration": "D-AIZA",
  "aircraftType": "A320",
  "inferredArrival": "",
  "inferredArrivalTime": ""
}
```

The revision is the SHA-256 digest of the routes and the times of the
selected flights, written in the uppercase hexadecimal notation. The
connector hashes the identifier, the polyline, the altitudes, the departure
time, the arrival time, the arrival airport and the landings of every flight
and joins the parts of every flight with a `|`.

The preview does not change the logbook.

### The merge

The connector sorts the selected flights by their date, their departure time
and their identifier, and it reads the route of every flight from its
polyline. A flight with fewer than two points of the route answers `400` with
`{"success":false,"error":"Each flight needs at least two recorded route points."}`.

The connector joins the routes one after another. It searches the points of
the next route for the point that fits the end of the merged route the best
and scores every candidate with

```
distance + altitude penalty + heading penalty + ground penalty + forward penalty
```

- The distance is the great-circle distance in nautical miles.
- The altitude penalty is `min(35, |altitude difference| / 1000 * 2)`.
- The heading penalty is the difference of the courses of the two routes,
  divided by `180` and multiplied by `12`.
- The ground penalty is `28` when the candidate lies below `2000` feet and
  the end of the merged route lies above `5000` feet.
- The forward penalty is `index / points of the route * 4`.

The connector keeps the point with the smallest score and joins the rest of
the route to the merged route. It reports the join with the distance of the
two points, the index of the join, the number of the points that it dropped
and the confidence of the join:

- `review` when the distance of the join is larger than `35` nautical miles
  or the altitudes of the join differ by more than `12000` feet,
- `high` when the distance of the join is smaller than `5` nautical miles,
- `moderate` otherwise.

A join whose distance is larger than `35` nautical miles is a gap. The
connector reports the index of every gap in `gapIndices` and counts the
dropped points of every join in `excludedPoints`.

The merge is uncertain when the flights carry more than one registration,
when the flights disagree about the flight number or the type of the
aircraft, or when a join is a gap.

### The arrival of the merged flight

The connector takes the arrival airport and the arrival position of the last
flight of the merge. When the last flight has no arrival airport but has
landings, it names the airport of the last landing when

- the position of the landing lies within `2` nautical miles of the last
  point of the route,
- the altitude of the last point of the route differs by at most `300` feet
  from the altitude of the point before it, and
- the airport that lies nearest to the last point of the route is the airport
  that lies nearest to the landing.

The arrival time of the merged flight is the hour and the minute of the last
landing when the last flight has no arrival time and the connector could
name the airport of the landing.

### The repair

A request with `commit` answers `200` with

```json
{
  "success": true,
  "repairedId": "00000000003",
  "backup": "logbook-before-repair-20240504_120000_123-1a2b3c.json"
}
```

1. A revision that does not match the flights of the logbook answers `409`
   with
   `{"success":false,"error":"The flights changed since preview. Analyse again."}`.
2. An uncertain merge answers `409` with
   `{"success":false,"error":"Large or ambiguous gaps require explicit Repair Anyway confirmation."}`
   unless the request carries `repairAnyway`.

The connector writes a copy of the logbook into `Flights/Backups` under the
name `logbook-before-repair-<moment>-<six characters>.json`, replaces the
selected flights with the merged flight and writes the logbook atomically.
The merged flight keeps the date, the flight number, the type of the
aircraft, the departure, the departure position, the departure time, the
role, the engines, the captain and the other crew of the first flight. It
carries the remarks `Repair<sup>X</sup>`, the notes
`repairSourceIds:<the identifiers of the flights>` and the sum of the
duration and of the night time of the flights. The identifier of the merged
flight is the number that follows the greatest identifier of the logbook,
written with eleven digits.

## The port

The Rust connector keeps the repair in
`crates/openefb-server/src/logbook_repair.rs`. It merges the flights with the
same rules, hashes the revision with SHA-256, writes the backup of the
repair and replaces the logbook atomically.

The port deviates from the original in one place: the original derives the
hour and the minute of the arrival time of the merged flight with the parser
of .NET, which understands every format of a moment. The port reads the
hour and the minute of the moment of the landing directly, because the
connector writes the landings itself in the format of ISO 8601.
