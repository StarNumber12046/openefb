# The import of the logbook of another application

The connector imports the logbook of Volanta. It analyses the archive of the
export first and offers the fields of the flights to the pilot, who then
confirms the mapping of the fields. The connector imports the flights of the
archive into the logbook of the account and reports the progress of the import.

The sources are the decompiled `WebServer.cs` and `FlightTracker.cs` of
`efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`:

- `WebServer.cs:33957` — `HandleVolantaLogbookAnalysisAsync`, the route of the
  analysis.
- `WebServer.cs:33997` — `HandleVolantaLogbookImportAsync`, the route of the
  import.
- `WebServer.cs:15927` — `ReadUploadedFileAsync`, the reader of the body.
- `WebServer.cs:15961` — `LooksLikeZip`, the test of the archive.
- `WebServer.cs:15974` — `ExtractImageFromMultipart`, the reader of the file of
  a multipart form.
- `WebServer.cs:46844` — the dispatch of the routes in the switch of the
  `POST` requests.
- `FlightTracker.cs:1437` — `BeginLogbookImport`, the start of the job.
- `FlightTracker.cs:1472` — `UpdateLogbookImportProgress`, the progress of the
  job.
- `FlightTracker.cs:1526` — `AnalyzeVolantaZip`, the analysis of the archive.
- `FlightTracker.cs:1633` — `FindVolantaExampleFlight`, the example flight.
- `FlightTracker.cs:1873` — `CollectVolantaAnalysisFields`, the statistics of
  the fields.
- `FlightTracker.cs:1952` — `SuggestVolantaField` and `ScoreVolantaName`, the
  suggestion of the fields.
- `FlightTracker.cs:2056` — `ImportVolantaZip`, the import of the archive.
- `FlightTracker.cs:3407` — `ConvertVolantaFlight`, the conversion of a flight.
- `FlightTracker.cs:3977` — `PrepareImportedRoute`, the route of a flight.
- `FlightTracker.cs:4019` — `GetVolantaLandingEvents`, the landings.
- `FlightTracker.cs:4060` — `GetMappedVolantaToken`, the reader of the paths
  of the mapping.
- `FlightTracker.cs:4225` — `GetVolantaToken`, the reader of the names of the
  fields.
- `FlightTracker.cs:4273` — `IsPotentialVolantaFlightEntry`, the test of the
  entries of the archive.
- `FlightTracker.cs:5020` — `EncodePolyline`, the writer of the route.

## Access

The routes belong to the caller `logbook`, which may call
`POST /efbx/flights/logbook/*`. Neither route requires Premium Apps, unlike
the repair of the logbook.

## The body of the request

Both routes read the body with `ReadUploadedFileAsync` and accept at most
`262144000` bytes. A body that is larger answers `400` with
`{"success":false,"error":"upload_too_large"}`.

The body is either the archive itself or a multipart form. The connector takes
the first part of a multipart form that carries a file name. A multipart form
without a boundary answers `400` with
`{"success":false,"error":"missing_multipart_boundary"}` and a multipart form
without a file answers `400` with
`{"success":false,"error":"missing_image_file"}`.

The connector accepts an archive whose first four bytes are `PK` followed by
`03`, `05` or `07` and then `04`, `06` or `08`. Any other body answers `400`
with `{"success":false,"error":"volanta_upload_must_be_zip"}`.

## `POST /efbx/flights/logbook/import/volanta/analyze`

The route analyses the archive and answers `200` with the analysis:

```json
{
  "success": true,
  "totalFlights": 42,
  "sampledFlights": 42,
  "fields": [
    {
      "path": "pushbackTime",
      "type": "string",
      "present": 42,
      "sampled": 42,
      "confidence": 100,
      "examples": ["2024-05-04T08:15:00Z"],
      "minValue": null,
      "maxValue": null
    }
  ],
  "arrays": [
    {
      "path": "trackPoints",
      "present": 42,
      "sampled": 42,
      "confidence": 100,
      "fields": []
    }
  ],
  "suggested": {
    "sourceId": "id",
    "status": "state",
    "departure": "from/icao",
    "arrival": "target/icao",
    "outTime": "pushbackTime",
    "inTime": "gateArrivalTime",
    "blockDuration": "effectiveBlockTime",
    "flightNo": "aircraft/call",
    "aircraftType": "aircraft/icao",
    "registration": "aircraft/registration",
    "remarks": "note",
    "diverted": "",
    "alternate": "",
    "routeArray": "trackPoints",
    "latitude": "latitude",
    "longitude": "longitude",
    "sampleTime": "time",
    "altitude": "altitude",
    "groundSpeed": "groundSpeed",
    "onGround": ""
  },
  "suggestedUnits": {
    "blockDurationUnit": "seconds",
    "altitudeUnit": "feet",
    "groundSpeedUnit": "knots"
  },
  "exampleFlight": {
    "flightId": "volanta-flight-0001",
    "fields": {},
    "arrays": {},
    "arrayItems": {},
    "routeArrayPath": "trackPoints",
    "latitudePath": "latitude",
    "longitudePath": "longitude",
    "routePoints": [[50.0333, 8.5706]]
  }
}
```

The failures of the analysis answer `400` with
`{"success":false,"error":"<the message>"}`:

| Message | Cause |
| --- | --- |
| `empty_zip` | the archive is empty |
| `no_volanta_flights_found` | the archive holds no flight |
| `no_readable_volanta_flights_found` | the connector could not read a flight |

Any other failure answers `500` with
`{"success":false,"error":"volanta_analysis_failed","detail":"<the message>"}`.

### The flights of the archive

The connector reads every entry of the archive that

- carries a name,
- is not empty and is not larger than `67108864` bytes, and
- lives in a folder of the archive whose name is `flights`, without regard to
  case.

### The statistics of the fields

The connector walks the document of every flight two levels deep and collects
the scalar fields and the arrays of objects.

- The scalars keep their path, the number of the flights that hold them, the
  kinds of their values, three examples of at most eighty characters and their
  smallest and greatest value.
- The arrays keep their path, the number of the flights that hold them and the
  statistics of the fields of their items. The fields of an array are named
  after the property of the item, without the path of the array.

The connector samples at most 120 flights of the archive. The samples spread
over the whole archive: the index of the sample is the rounded position of the
sample in the list of the flights.

### The suggestion of the fields

The connector scores every field of every suggestion and keeps the field with
the greatest score. The score of a field is

```
the score of the name of the field
+ the bonus of the alias
+ the confidence of the field / 5
+ 10 when every example of the field passes the test of the suggestion
```

The score of the name of a field is `100` when the name of the field without
its path is the alias, `85` when the path ends with the alias, `55` when the
path or the alias holds the name of the field, and the result loses `12` for
every `/` of the path. The bonus of the alias is the number of the aliases
that follow it multiplied by three. A field with examples that none of them
passes the test of the suggestion is skipped, and a score below `45` yields an
empty suggestion.

The suggestions of the fields of a flight are:

| Field | Aliases | Test of the examples |
| --- | --- | --- |
| `sourceId` | `id`, `identifier`, `reference`, `index`, `flightid`, `sourceflightid`, `importreference` | a GUID or at least eight characters |
| `status` | `status`, `state`, `flightstatus`, `flightstate` | `Completed` or `Complete` |
| `departure` | `departureicao`, `sourceicao`, `originicao`, `fromicao`, `originicaocode`, `sourceicaocode`, `fromicaocode` | three or four letters or digits |
| `arrival` | `arrivalicao`, `destinationicao`, `targeticao`, `toicao`, `destinationicaocode`, `targeticaocode`, `toicaocode` | three or four letters or digits |
| `outTime` | `pushbacktime`, `offblockstime`, `blockofftime`, `departuretime`, `outtime`, `creationtime`, `creationdate` | a moment |
| `inTime` | `gatearrivaltime`, `onblockstime`, `arrivaltime`, `intime`, `completedtime`, `endtime` | a moment |
| `blockDuration` | `effectiveblocktime`, `actualblocktime`, `adjustedblocktime`, `correctedblocktime`, `realblocktime`, `totalblocktime`, `blockduration` | a number |
| `flightNo` | `flightcode`, `servicenumber`, `flightnumber`, `aircraftcall`, `flightcall`, `callsign`, `radiocall`, `callsign` | at most sixteen characters |
| `aircraftType` | `aircrafticao`, `aircrafttype`, `aircraftcode`, `planetype`, `planename`, `planetitle`, `aircraftname` | at most one hundred characters |
| `registration` | `registration`, `aircraftregistration`, `planereg`, `tailnumber` | at most twenty characters |
| `remarks` | `remarks`, `note`, `comment`, `comments`, `description` | every value |
| `diverted` | `isdiverted`, `hasdiverted`, `divertstatus`, `diverted` | `true`, `false`, `0` or `1` |
| `alternate` | `diverticao`, `alternateicao`, `secondaryicao`, `backupicao`, `alternateicaocode`, `diverticaocode` | three or four letters or digits |

The route of the flight is the array that carries a latitude, a longitude and
a moment. The connector scores the arrays by the name of their path and keeps
the array with the greatest score. It then suggests the fields of the points
of the route:

| Field | Aliases | Test of the examples |
| --- | --- | --- |
| `latitude` | `latitude`, `lat`, `northsouth`, `ycoordinate` | a latitude |
| `longitude` | `longitude`, `lon`, `lng`, `eastwest`, `xcoordinate` | a longitude |
| `sampleTime` | `time`, `timestamp`, `utc`, `recordedat` | a moment |
| `altitude` | `altitude`, `altitudeft`, `height`, `elevation` | a number |
| `groundSpeed` | `groundspeed`, `groundspeedkt`, `speed`, `velocity` | a number |
| `onGround` | `onground`, `isonground`, `groundstatus`, `surfacecontact` | `true`, `false`, `0` or `1` |

The landings of the flight live in another array that carries a rate of
descent. The connector suggests the array and the fields of its items:

| Field | Aliases | Test of the examples |
| --- | --- | --- |
| `landingArray` | `flightevents`, `eventlist`, `events`, `activitylog`, `markers` | — |
| `landingRate` | `landingrate`, `ratefpm`, `rate` | a number |
| `landingTime` | `time`, `timestamp`, `utc` | a moment |
| `landingLatitude` | `latitude`, `lat`, `northsouth`, `ycoordinate` | a latitude |
| `landingLongitude` | `longitude`, `lon`, `lng`, `eastwest`, `xcoordinate` | a longitude |

The connector names the units of the values of the archive: the duration of
the flight is in seconds, the altitude in feet and the speed over the ground
in knots.

### The example flight

The connector searches up to 300 flights of the archive for the flight that
shows the fields best. It scores the flights by the number of the fields that
they hold and by the quality of the flight: a flight that ran, that carries
the airports, the times, the aircraft and the registration, whose duration
lies between fifteen minutes and one day, whose route covers at least twelve
points and eight nautical miles and that carries a plausible landing scores
highest.

The example holds the identifier of the flight, the values of its fields, the
values of the first item of its arrays, a preview of at most 600 items of every
array, the path of the array of the route, the paths of the latitude and of
the longitude and the points of the route.

## `POST /efbx/flights/logbook/import/volanta`

The route imports the flights of the archive into the logbook of the account.

The route reads two headers:

| Header | Note |
| --- | --- |
| `X-Import-Job-Id` | the identifier of the job of the import |
| `X-Volanta-Mapping` | the mapping of the fields in base64 |

The connector removes every character that is not a letter, a digit, an
underscore or a dash from the identifier of the job. An empty identifier
becomes a new GUID without dashes.

The mapping is the JSON of a `VolantaImportMapping` in base64. A mapping that
the connector cannot read answers `400` with
`{"success":false,"error":"invalid_volanta_mapping"}`. The mapping names the
fields of the archive:

| Field | Note |
| --- | --- |
| `sourceId` | the identifier of the flight |
| `status` | the state of the flight |
| `departure` | the airport of the departure |
| `arrival` | the airport of the arrival |
| `outTime` | the moment of the departure |
| `inTime` | the moment of the arrival |
| `blockDuration` | the duration of the flight |
| `blockDurationUnit` | `seconds`, `minutes`, `hours` or `milliseconds` |
| `flightNo` | the flight number |
| `aircraftType` | the type of the aircraft |
| `registration` | the registration of the aircraft |
| `remarks` | the remarks of the pilot |
| `diverted` | whether the flight was diverted |
| `alternate` | the airport of the diversion |
| `routeArray` | the array of the points of the route |
| `latitude` | the field of the latitude of a point |
| `longitude` | the field of the longitude of a point |
| `sampleTime` | the field of the moment of a point |
| `altitude` | the field of the altitude of a point |
| `altitudeUnit` | `feet` or `metres` |
| `groundSpeed` | the field of the speed of a point |
| `groundSpeedUnit` | `knots`, `kilometres_per_hour`, `miles_per_hour` or `metres_per_second` |
| `onGround` | the field that tells whether the aircraft stands on the ground |
| `verticalSpeed` | the field of the rate of climb of a point |
| `landingArray` | the array of the landings |
| `landingRate` | the field of the rate of descent of a landing |
| `landingRateUnit` | `feet_per_minute`, `metres_per_second` or `metres_per_minute` |
| `landingRateMultiplier` | the factor of the rate of descent, `1` by default |
| `landingTime` | the field of the moment of a landing |
| `landingLatitude` | the field of the latitude of a landing |
| `landingLongitude` | the field of the longitude of a landing |
| `overwriteExistingVolantaImports` | whether the earlier imports are replaced |

The paths of the mapping are separated by `/` and the connector reads the
segments without regard to case.

The route answers `200` with the result of the import:

```json
{
  "success": true,
  "source": "Volanta",
  "totalFlights": 42,
  "imported": 41,
  "skipped": 1,
  "duplicates": 0,
  "removedExistingVolanta": 0,
  "errors": ["flight-0007.json: missing_volanta_times"]
}
```

Any other failure answers `500` with
`{"success":false,"error":"volanta_import_failed","detail":"<the message>"}`.
An archive without flights answers `400` with
`{"success":false,"error":"no_volanta_flights_found"}`.

### The import

The connector refuses a second import while the first one runs. It answers
`400` with `{"success":false,"error":"logbook_import_already_running"}`.

The import runs in these steps:

1. The connector writes a copy of the logbook into `Flights/Backups` under the
   name `logbook-before-volanta-import-<moment>.json`.
2. The connector reads the flights of the logbook. When the mapping asks for
   it, it removes the flights that carry the note `volantaFlightId:<the
   identifier>` and counts them in `removedExistingVolanta`.
3. The connector collects the identifiers of the earlier imports and the
   signatures of the flights of the logbook.
4. The connector converts every flight of the archive and writes it into the
   logbook. A flight that the connector cannot read is skipped and reported in
   `errors`; at most ten errors are reported.
5. The connector writes the logbook atomically when it imported a flight or
   when it removed an earlier import.

The identifier of a flight is the number that follows the greatest identifier
of the logbook, written with eleven digits.

### The conversion of a flight

Without a mapping the connector searches the names that it knows. It reads the
state of the flight under `state`, `status` or `flight.state` and skips the
flight when the state is neither `Completed` nor `Complete`. It reads the
airports under `from.icao` and `target.icao`, the times under `pushback.time`
and `gate.arrival.time`, the duration under `effective.block.time`, the
aircraft under `aircraft.icao` and `aircraft.registration`, the flight number
under `aircraft.call` and the remarks under `note`.

With a mapping the connector reads the fields of the mapping. A flight whose
fields of the mapping are absent answers
`mapped_fields_not_present_in_record`, and a flight without any moment answers
`missing_volanta_times`.

The route of the flight keeps at most 800 points. The connector takes every
`ceil(count / 800)`-th point, rounds the latitude and the longitude to five
decimals and the altitude to a whole number, drops the points that repeat the
point before them and appends the last point of the route. The route is
written with the usual polyline of Google at the precision of `1e-5`.

The imported flight carries

- the date of the departure,
- the hour and the minute of the departure and of the arrival,
- the duration of the flight in hours, rounded away from zero to two
  decimals,
- the remarks `Volanta Import` or `Volanta Import; <the remarks of the
  archive>` and, for a diverted flight, `; Diversion`,
- the note `volantaFlightId:<the identifier of the flight>`,
- the role `PIC`, the engines `ME` and the captain `Self`.

### The duplicates

The connector knows a flight of the archive that it already imported when the
logbook holds a flight with the same note `volantaFlightId:<the identifier>`
or when the logbook holds a flight with the same signature. The signature is

```
<the date>|<the airport of the departure>|<the airport of the arrival>|<the
moment of the departure>|<the moment of the arrival>|<the registration>
```

The connector compares the identifiers and the signatures without regard to
case.

## The progress of the import

`GET /efbx/flights/logbook/import/status` reports the progress of the import:

```json
{
  "jobId": "job-volanta-1",
  "source": "Volanta",
  "active": false,
  "completed": true,
  "stage": "Import complete",
  "percent": 100,
  "processed": 42,
  "totalFlights": 42,
  "imported": 41,
  "skipped": 1,
  "duplicates": 0,
  "error": "",
  "startedUtc": "2024-05-04T08:15:00.0000000Z",
  "updatedUtc": "2024-05-04T08:16:00.0000000Z"
}
```

The stages of the import are `Opening export`, `Backing up existing logbook`,
`Reading existing logbook`, `Preparing <n> flights`, `Processing flight <n> of
<n>`, `Saving logbook`, `Import complete` and `Import failed`.

## The port

The Rust connector keeps the import in
`crates/openefb-server/src/volanta_import.rs`. It analyses the archive, offers
the same suggestions, imports the flights with the same rules, writes the
backup of the logbook and reports the progress of the import.

The port deviates from the original in three places:

- The original reads the fields of the archive of Newtonsoft, whose names it
  compares without regard to case and without regard to the punctuation. The
  port reads the same names, but it keeps the fields of an array of the
  analysis under the name of their property without regard to case, while the
  original keeps every spelling of a property apart.
- The original reads the moments of the archive with the parser of .NET, which
  understands every format of a moment. The port reads the moments of the
  format of ISO 8601 and the numbers of seconds or of milliseconds since the
  epoch.
- The original writes the flights of the archive into the logbook with the
  writer of Newtonsoft. The port writes them with the writer of the logbook of
  the account, which names the fields in camel case.
