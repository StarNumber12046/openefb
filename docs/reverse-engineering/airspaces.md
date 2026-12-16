# The airspaces of the map of efbX

The original connector serves the airspaces of five countries as packs of
GeoJSON. It downloads every pack in the background, removes the features that
only the profile of the map needs, encrypts the pack and keeps it in a cache of
its own. It publishes the list of the packs, the pack itself and an analytical
query that reports the airspaces of a point, of a route or of the flight of the
pilot.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`:

| The route | The handler |
| --- | --- |
| `GET /efbx/airspaces`, `GET /efbx/airspaces/list` and `GET /efbx/airspaces/status` | `WriteAirspacePackList` (`WebServer.cs:36266`) |
| `GET /efbx/airspaces/{the pack}` | `HandleAirspacePackRequestAsync` (`WebServer.cs:36326`) |
| `POST /efbx/airspaces/query` | `HandleAirspaceQueryAsync` (`WebServer.cs:36557`) |

The port keeps these routes in `crates/openefb-server/src/airspaces.rs`.

## The packs of the airspaces

The original defines five packs (`AirspacePacks`, `WebServer.cs:3118`):

| The identifier | The file | The country |
| --- | --- | --- |
| `gb_asp` | `gb_asp.geojson` | United Kingdom |
| `fr_asp` | `fr_asp.geojson` | France |
| `de_asp` | `de_asp.geojson` | Germany |
| `au_asp` | `au_asp.geojson` | Australia |
| `us_asp` | `us_asp.geojson` | United States |

The three routes of the list answer the same document, with the type
`application/json; charset=utf-8` and the header
`Cache-Control: no-store, no-cache, must-revalidate, max-age=0`:

```json
{
  "ready": false,
  "refreshing": false,
  "airacCycle": "2612",
  "packs": [
    {
      "id": "gb_asp",
      "name": "United Kingdom",
      "fileName": "gb_asp.geojson",
      "url": "/efbx/airspaces/gb_asp",
      "ready": false,
      "airacCycle": "",
      "filterVersion": 0,
      "cacheBytes": 0,
      "error": null
    }
  ]
}
```

The cycle of the AIRAC of every pack and the version of its filter live in the
state of the AIRAC of the account, below
`%APPDATA%\efbX\cache\airac_cycle.json`, under the keys `airspacePacks` and
`airspacePackFilterVersions`. The cycle of the whole service lives under the key
`airspaces`.

The original computes the cycle of the AIRAC from the 23rd of January 2025; the
cycles last 28 days and the year has thirteen of them (`GetCurrentAiracCycle`,
`WebServer.cs:34971`).

## The download of the packs

The original downloads every pack from the service of the tiles of efbX:

```text
GET https://tiles.efbx.io/airspaces/{the file}?airac={the cycle}&ts={the seconds}
```

The request carries the headers `Cache-Control: no-cache, no-store,
must-revalidate`, `Pragma: no-cache` and `Accept-Encoding: identity`. The
original keeps the pack in five stages (`DownloadAndBuildAirspacePackCacheAsync`,
`WebServer.cs:36125`): it downloads the GeoJSON, it checks the envelope of the
document, it removes the clutter of the map, it encrypts the pack and it moves
the pack to the cache.

The clutter of the map is the flight information region, the flight information
sector and the airspace of the class E of the United States
(`ShouldSuppressAirspaceFeature`, `WebServer.cs:37275`). The kind of the
feature is read from the properties `type`, `TYPE`, `airspaceType`,
`airspace_type` and `category`; the kind `10` and the text `FIR` name a region,
the kind `33` and the text `FIS` name a sector. The country is read from the
properties `country`, `countryCode`, `country_code`, `isoCountry` and
`iso_country`, and the class from the properties `icaoClass`, `ICAOClass`,
`icao_class`, `class` and `Class`; the class `E` and the kind `4` name a class E.

The cache of a pack lives below `%APPDATA%\efbX\cache\airspaces` in the file
`<the identifier>.dat`. The file starts with the magic `EFBX`, the version of
the format `1` and the vector of the cipher, and it holds the text of the
GeoJSON with AES in the mode of the blocks and the padding of PKCS7
(`EncryptAirspaceFileAsync`, `WebServer.cs:37400`). The key is the `aesCode`
that the validation of the session of the account returns.

## The pack of the airspaces

`GET /efbx/airspaces/{the identifier}` serves the pack as a document of GeoJSON
with the type `application/geo+json; charset=utf-8`.

The original refuses a pack that it does not know with the status 404 and the
body `{"error":"airspace_pack_not_found"}`. A pack whose cache is not ready
answers the status 503 and the body:

```json
{"error":"airspace_pack_not_ready","pack":"gb_asp","details":null}
```

The query `bbox` limits the answer to the features of a box of the map. The box
holds four numbers that are separated by commas, the west and the north edge
first, and then the east and the south edge:

```text
GET /efbx/airspaces/gb_asp?bbox=-1.0,50.0,2.0,53.0
```

A box that the original cannot read answers the status 400 and the body
`{"error":"invalid_airspace_bbox"}`. The numbers must be finite, the longitude
must lie between -180 and 180, the latitude between -90 and 90, and the west
edge must not lie east of the east edge, nor the north edge south of the south
edge (`TryParseAirspaceQueryBounds`, `WebServer.cs:36387`).

## The query of the airspaces

`POST /efbx/airspaces/query` reads the airspaces of a point, of a route or of
the flight of the pilot out of the cache of the packs. The body is a document
of JSON, and the mode of the question is the property `mode`:

| The mode | The body | The answer |
| --- | --- | --- |
| `point` | `point` — the place as `[the longitude, the latitude]` | the features that hold the place |
| `route` | `points` — two to five hundred places, and `sampleStepNm` | the features that hold a part of the route |
| `live` | `start`, `heading`, `distanceNm` and `sampleStepNm` | the features that hold the way ahead |
| `alert` | `start`, `heading`, `groundSpeedKts`, `maxSeconds` and `sampleSeconds` | the airspace that the flight of the pilot enters first |

The answer of a point, of a route and of the way ahead holds the features that
match and their number:

```json
{
  "success": true,
  "geoJson": {"type": "FeatureCollection", "features": []},
  "matchedFeatureCount": 0
}
```

The answer of the alert holds the airspace that the flight enters first, or
`null` when the flight enters none:

```json
{
  "success": true,
  "alert": {
    "feature": {},
    "distanceNm": 12.4,
    "secondsToEntry": 44.6,
    "lowerFeet": 0.0,
    "upperFeet": 18000.0
  }
}
```

The original reads the samples of the question in `TryBuildAirspaceQuerySamples`
(`WebServer.cs:36715`):

- The step of the route is `sampleStepNm`, 0.5 nautical miles by default, and
  it is held between 0.1 and 10 nautical miles.
- The route holds between two and five hundred places, and the question refuses
  more than 20 000 samples with the error
  `airspace_query_has_too_many_samples`.
- The way ahead is `distanceNm`, 50 nautical miles by default, and it is held
  between 1 and 500 nautical miles; its step is `sampleStepNm`, 0.25 nautical
  miles by default, and it is held between 0.05 and 5 nautical miles.
- The alert uses the speed of the ground `groundSpeedKts`, the time
  `maxSeconds`, 60 seconds by default and held between 5 and 120 seconds, and
  the step of the time `sampleSeconds`, 2 seconds by default and held between 1
  and 10 seconds.

The failures of the question answer the shape `{"success":false,"error":"…"}`:

| The status | The error | The reason |
| --- | --- | --- |
| 413 | `airspace_query_too_large` | the body holds more than 262 144 bytes |
| 400 | `invalid_airspace_query` | the body is not a document of JSON, or the mode does not hold what it needs |
| 400 | `unsupported_airspace_query_mode` | the mode is not one of the four |
| 408 | `airspace_query_cancelled` | the question was cancelled |
| 500 | `airspace_query_failed` | the question failed |

The original lets only one question run at a time, because every question reads
the whole cache of the packs (`_airspaceQueryGate`, `WebServer.cs:36599`).

## The limits of an airspace

The original reads the lower and the upper limit of an airspace from the
properties `lowerLimit`, `lower_limit`, `lower`, `lower_alt`, `lowerAlt`,
`lowerAltitude`, `base`, `floor` and `bottom`, and from the properties
`upperLimit`, `upper_limit`, `upper`, `upper_alt`, `upperAlt`, `upperAltitude`,
`top` and `ceiling` (`GetAirspaceFeatureLimits`, `WebServer.cs:37104`).

A limit that is a number is a number of feet. A limit that is a text may be
`SFC`, `SURFACE`, `GND`, `GROUND` or `AGL` for the surface, `UNL` or
`UNLIMITED` for 60 000 feet, a flight level like `FL180` for 18 000 feet, a
number of metres like `1200M` for 3937 feet, or a plain number of feet. A limit
that is an object holds the value in the properties `value`, `altitude`, `alt`,
`flightLevel`, `fl`, `height`, `feet` or `ft`, the unit in the properties
`unit`, `units` or `uom`, and the datum in the properties `referenceDatum`,
`reference`, `datum` or `referenceDatumType`.

The lower limit is never below the surface, and the upper limit is never less
than a hundred feet above the lower limit.

## The port

The port reads the address of the service of the tiles from
`OPENEFB_ORIGIN_TILES` (the address of the original is `https://tiles.efbx.io/`)
and it uses it for the packs of the airspaces as well. The key of the cipher
comes from the session of the account, like in the original, and the port
downloads the packs in the background when it knows it.

The test suite replaces the address of the service with
`ServerHandle::set_tiles_origin`, and it writes the packs of the airspaces
below the cache of the account, like the original does.
