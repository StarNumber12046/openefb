# The weather routes

The weather routes of the connector relay the weather to the frontend. Three
of them read public services that do not belong to efbX, so the connector can
answer them without an account and without the backend of efbX. The other two
relay the services of efbX itself and wait for the replacement of the origin.

The source is the decompiled `WebServer.cs` of `efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

The three public routes belong to the caller `avwx`:

- `GET /efbx/weather/vatsim-atis`
- `GET /efbx/weather/daylight`
- `GET /efbx/weather/faa-atis`

The other two belong to the callers `ebrief`, `performance` and `windypro`:

- `POST /efbx/weather/metar`
- `GET /efbx/weather/precipitation/*`

## The relay of the public services

The three public routes share one relay:

1. The connector answers the cached body of the service when the cache still
   holds it.
2. Otherwise it waits for the gate of the key of the answer, so that only one
   request of a key reaches a service at a time.
3. It reads the service with a GET request that asks for JSON.
4. It reads the body of the answer. A body that is not JSON, or a JSON of
   another kind than the service answers, is a failure.
5. It keeps the body for the life of the cache and answers it unchanged.

The client of the relay waits 15 seconds for a service and keeps at most 8
MiB of its answer.

### The failures

| Failure | Status | Body |
| --- | --- | --- |
| The service did not answer in time | `504` | `{"error":"avwx_upstream_timeout"}` |
| The service answered with a failure, with a body that is not JSON, or with a JSON of another kind | `502` | `{"error":"avwx_upstream_unavailable"}` |

The answer of a failure carries the type `application/json`.

### The answer of a success

The answer of a success is the body of the service, unchanged. It carries:

- `Content-Type: application/json; charset=utf-8`,
- `Cache-Control: no-store`,
- `X-Content-Type-Options: nosniff`.

## `GET /efbx/weather/vatsim-atis`

The route reads the ATIS of every airport of VATSIM. The service is
`https://data.vatsim.net/v3/afv-atis-data.json` and it answers an array.

The answer stays in the cache for 30 seconds under the key `vatsim-atis`.

## `GET /efbx/weather/daylight`

The route reads the sunrise and the sunset of a place. The query holds the
place:

- `lat` — the latitude of the place, between -90 and 90,
- `lng` — the longitude of the place, between -180 and 180.

The service is `https://api.sunrisesunset.io/json` and it answers an object.
The connector asks for the place with at most six decimals.

A query without a place, with a place that is not a number, or with a place
outside its range answers `400` with
`{"error":"invalid_daylight_coordinates"}`.

The answer stays in the cache for six hours. The key of the answer holds the
date of the day in the UTC and the place, rounded to four decimals, so that
every request of a place of a day shares one answer.

## `GET /efbx/weather/faa-atis`

The route reads the ATIS of an airport of the FAA. The query holds the name
of the airport in `icao`.

The name must hold four letters or digits. The connector writes the name in
upper case. A name that does not hold four letters or digits answers `400`
with `{"error":"invalid_atis_station"}`.

The service is `https://atis.info/api/<the name>` and it answers an array.

The answer stays in the cache for 30 seconds under the key
`faa-atis:<the name>`.

## The routes of the origin

### `POST /efbx/weather/metar`

The route reads the weather of up to a hundred airports. The body of the
request holds the names of the airports in `dataICAO`, separated by commas.

1. A body that is larger than 8192 bytes answers `413` with
   `{"error":"weather_request_too_large"}`.
2. A body without an airport, with more than a hundred airports, or with an
   airport whose name does not hold four letters or digits answers `400` with
   `{"error":"invalid_weather_stations"}`.
3. A service that does not answer in time answers `504` with
   `{"error":"weather_upstream_error"}`.
4. A service that answers with a failure answers `502` with
   `{"error":"weather_upstream_error"}`.
5. A service that answers with a body that is not JSON, or with a JSON that is
   not an object, answers `502` with
   `{"error":"weather_upstream_invalid_response"}`.

The connector trims the names of the airports, writes them in upper case and
keeps every name once.

### The request of the service

The connector asks for the weather with the header `Accept: application/json`
and the user agent `efbX connector weather relay`.

The service is `https://weather.efbx.io/v1/aviation?ids=<the airports>`.

### The answer of the service

The connector forwards the body of the service unchanged. It adds the headers:

- `Content-Type: application/json; charset=utf-8`,
- `Cache-Control: no-store`,
- `X-Content-Type-Options: nosniff`,
- `X-EFBX-Weather-Cache` and `X-EFBX-Weather-Partial`, when the service names
  them.

### `GET /efbx/weather/precipitation/*`

The route answers the tiles of the rain of the map. The path holds the zoom,
the column and the row of the tile:

```
/efbx/weather/precipitation/<the zoom>/<the column>/<the row>.png
```

1. A method other than `GET` or `HEAD` answers `405` with the header
   `Allow: GET, HEAD`.
2. A path that does not hold a tile, or a zoom that is not between 0 and 9,
   answers `400` with `Cache-Control: no-store`.
3. A request without a signed-in account answers `401` with
   `Cache-Control: no-store`.
4. A service that does not answer in time answers `504`.
5. A service that cannot be reached answers `502`.

The answer carries the type, the caching and the entity tag of the service.
A service that answers `304` answers `304` itself. The connector copies the
header `If-None-Match` of the request.

The service is `https://api2.efbx.io/weather/tile.php?z=<the zoom>&x=<the
column>&y=<the row>` and it needs the access code of the account.

## The port

The Rust connector keeps the three public routes in
`crates/openefb-server/src/weather.rs`. The service keeps the answers of the
weather, the gate of every key and the endpoints of the services.

The endpoints of the services default to the public services of the weather.
The test suite points them at a mock service through
`ServerHandle::set_weather_endpoints`.

The two relays of the origin are in
`crates/openefb-server/src/origin_proxy.rs`. Their addresses are the addresses
of efbX, and the environment may replace every address.

The port keeps the rounding of the middle of a number to the even neighbour,
the way .NET rounds it, so that the key of the cache of the daylight stays
the same for every request of a place.
