# The performance routes

The performance routes of the connector give the frontend the runways of the
world, the taxiways that meet them, the state of the connection of Navigraph
and the weather of the airports. Four of them read services that do not belong
to efbX, so the connector answers them without the backend of efbX. The
others wait for the replacement of the origin.

The source is the decompiled `WebServer.cs`, `OnDemandRunwayIntersections.cs`,
`GetRunwayData.cs`, `RunwayOverrides.cs` and `Runway.cs` of
`efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

The routes of this milestone belong to the callers `performance` and
`simbrief`:

- `GET /efbx/runways`,
- `GET /efbx/runways/intersections`,
- `GET /efbx/navigraph/session`,
- `POST /efbx/navigraph/auth`,
- `POST /efbx/navigraph/disconnect`,
- `POST /efbx/navigraph/refresh`,
- `POST /efbx/weather/metar`.

The caller `performance` may also read `GET /efbx/runways/*`.

## The dataset of the runways

The connector downloads the list of the runways of OurAirports, keeps it below
the cache of the account and publishes it in `GET /efbx/runways`.

### The download

- The service is `https://davidmegginson.github.io/ourairports-data/runways.csv`.
- The connector reads the service with a client that waits 120 seconds.
- The connector reads the columns of the service with the same names as the
  record of the original: `id`, `airport_ref`, `airport_ident`, `length_ft`,
  `width_ft`, `surface`, `lighted`, `closed`, `le_ident`, `le_latitude_deg`,
  `le_longitude_deg`, `le_elevation_ft`, `le_heading_degT`,
  `le_displaced_threshold_ft` and the same fields for the other end of the
  runway.
- The connector writes the dataset with an indentation of two spaces and keeps
  it in `%APPDATA%\efbX\cache\runway_cache.dat`.
- The connector keeps the cycle of the dataset in
  `%APPDATA%\efbX\cache\airac_cycle.json` under the key `runways`. It reads
  the cached dataset when the cycle of the cache is the current cycle and
  downloads it otherwise.

### The overrides of the assembly

The original corrects the dataset with the overrides of the embedded resource
`efbX.RunwayOverrides.json` of `efbX.dll`:

- The identifier of an airport may change. The resource corrects `SPIM` to
  `SPJC` and `KPBI` to `KDJT`.
- The prefix `le_` and `he_` of the fields of the ends of the runway changes
  when the runway is reversed.
- A field keeps the value of the dataset when the dataset holds a value for
  it. The flag `_replace_existing` replaces the value of the dataset.
- The values are checked before they are applied: `lighted` and `closed` are
  `0` or `1`, `length_ft` and `width_ft` are between `0` and `100000`, a
  latitude is between `-90` and `90`, a longitude is between `-180` and `180`,
  a heading is between `0` and `360`, a displaced threshold is between `0`
  and `100000` and a surface holds at most 32 characters.
- The connector writes the dataset again without an indentation when an
  override changed something.

### The route

`GET /efbx/runways` answers the runways of one airport when the query names
it and the whole dataset otherwise.

- A query without `icao` answers the whole dataset with the type
  `application/json` and without a caching header.
- The name of the airport is trimmed and written in upper case. It must hold
  between one and sixteen characters of `A` to `Z`, of `0` to `9` or of `-`.
  A name that does not answers `400` with
  `{"error":"invalid airport identifier"}`.
- A dataset that is not ready answers `503` with
  `{"error":"runway data is not ready"}`.
- The answer of an airport is an array of the runways of the airport with the
  type `application/json; charset=utf-8` and the header
  `Cache-Control: no-store`.

## The intersections of the runways

`GET /efbx/runways/intersections` names the taxiways that meet the runways of
an airport. The connector reads the geometry of the taxiways from the tiles of
OpenFreeMap.

### The source of the tiles

- The service of the metadata is `https://tiles.openfreemap.org/planet`. The
  connector reads the template of the tiles of the first entry of `tiles`.
- The connector reads the tiles with the zoom 14 and with the agent
  `efbX-Connector/1.0`. A client waits 20 seconds for a tile and a tile holds
  at most 12 MiB.
- The connector reads at most four tiles at a time and builds at most two
  airports at a time. The build of an airport waits 90 seconds.
- The answers of the airports stay in the memory for 30 minutes and below
  `%APPDATA%\efbX\cache\intersections\<the airport>.json`. A failure stays in
  the memory for one minute.

### The geometry

The connector reads the layer `aeroway` of a tile and keeps the lines of the
classes `taxiway` and `runway`. The frame of an airport holds 111195.08 metres
per degree and the heading of a point of the frame is the angle of the vector
that joins it with the origin of the frame.

The connector drops the runways that are closed, that have no name, whose ends
are outside the range of the latitudes or whose length does not match the
length of the dataset. The tolerance of the length is the greater of 100
metres and 15 % of the length of the dataset. A runway with a displaced
threshold keeps the threshold when the length of the dataset needs it.

The answer of an airport holds the taxiways that meet the runway, the distance
from the end of the runway and the distance from the centre line of the
taxiway.

### The route

- A query without an airport answers `400` with
  `{"success":false,"error":"missing_icao"}`.
- The name of the airport is trimmed and written in upper case. It must hold
  between one and ten characters of `A` to `Z` or of `0` to `9`. A name that
  does not answers `400` with `{"success":false,"error":"invalid_icao",...}`.
- The name of a runway must hold two digits of `01` to `36` and may end with
  `L`, `R` or `C`. A name that does not answers `400` with
  `{"success":false,"error":"invalid_runway",...}`.
- A dataset that is not ready answers `503` with
  `{"success":false,"error":"runway_data_not_ready",...}`.
- An airport that the dataset does not hold answers `404` with
  `{"success":false,"error":"airport_not_found",...}`.
- An airport whose runways have no usable geometry answers `404` with
  `{"success":false,"error":"runway_geometry_unavailable",...}`.
- A runway that the airport does not hold answers `404` with
  `{"success":false,"error":"runway_not_found",...}` and with the list of the
  runways of the airport under `availableRunways`.
- A failure of the build answers `503` with
  `{"success":false,"error":"intersection_geometry_unavailable",...}`.
- The answer of a success carries the type `application/json; charset=utf-8`
  and the header `Cache-Control: no-store`.

The answer of an airport holds `success`, `icao`, `airportName`, the runways
of the airport under `runways`, the source `OpenFreeMap / OpenStreetMap`, the
flag `estimated`, the moment of the build under `generatedUtc`, the revision
of the geometry under `geometryRevision`, the flag `stale` and the reference
of the distance `physical_runway_end`.

## The connection of Navigraph

The connector keeps the credentials of the connection of Navigraph in the file
`Navigraph.json` below the folder of the account. The file holds the version,
the account that owns the credentials under `ownerUserId`, the token of the
connection under `simbrief_access_token`, the token that renews the
connection under `simbrief_refresh_token`, the kind of the token under
`simbrief_token_type` and the time that the token remains valid under
`simbrief_expires_in`.

The connector refuses the credentials that another account owns and reports no
connection when the account owns no refresh token.

### `GET /efbx/navigraph/session`

The route publishes the state of the connection:

```json
{
  "connected": true,
  "refresh_token_available": true,
  "access_token": "the token",
  "expires_in": "3600",
  "token_type": "Bearer"
}
```

An account without a connection answers the same document with
`connected` and `refresh_token_available` set to `false` and with empty
strings for the three other values. The answer carries the type
`application/json`.

The connector publishes the connection of the account in the settings
document of the frontend as well. The section `root` holds the token under
`simbrief_access_token`, the time under `simbrief_expires_in`, the kind under
`simbrief_token_type` and the flag `simbrief_refresh_token_available`.

### `POST /efbx/navigraph/disconnect`

The route removes the file of the credentials of the account.

- The removal of the credentials answers `200` with
  `{"success":true,"connected":false}`.
- A removal that fails, which includes a removal without a signed-in account,
  answers `500` with `{"success":false,"error":"disconnect_failed"}`.

### The routes that wait for the origin

`POST /efbx/navigraph/auth` and `POST /efbx/navigraph/refresh` ask the
backend of efbX for the connection and for its renewal:

- `https://efbx.io/php/simbriefDeviceAuth.php` for the connection,
- `https://efbx.io/php/refreshAccessToken.php` for the renewal.

Both routes wait for the replacement of the origin. The port keeps the
credentials of the account and removes them, but it does not ask the backend
of efbX for a connection yet.

## The weather of the airports

`POST /efbx/weather/metar` reads the weather of up to a hundred airports from
`https://weather.efbx.io/v1/aviation?ids=`. The route belongs to the caller
`ebrief` and waits for the replacement of the origin. The contract of the
route is described in [the weather routes](weather.md).

## The port

The Rust connector keeps the dataset of the runways in
`crates/openefb-server/src/runways.rs`, the routes of the runways in
`crates/openefb-server/src/runways_api.rs`, the intersections in
`crates/openefb-server/src/runway_intersections.rs` and the connection of
Navigraph in `crates/openefb-server/src/navigraph.rs`.

The shell points the cache of the runways at the folder of the application
data with `RunwayCache::in_app_data` and starts the download of the dataset
with `ServerHandle::start_runway_load`. The test suite publishes a dataset
with `ServerHandle::set_runway_dataset` and points the metadata of the tiles
of the map at a mock service with
`ServerHandle::set_intersection_metadata_url`.

The port keeps the rounding of the middle of a number to the even neighbour,
the way .NET rounds it, so that the length of a runway and the distance of a
taxiway stay the same for every build of an airport.
