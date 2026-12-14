# The visited countries of the logbook

The connector answers two routes with the countries that the flights of the
logbook visited. The first route answers a summary of the countries, the
second route answers the same summary with the boundaries of the countries,
the boundaries of the states of the United States and the airports of the
flights, so that the frontend can draw the map of the flights.

The sources are the decompiled `WebServer.cs` and `FlightTracker.cs` of
`efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`:

- `WebServer.cs:47043` — the dispatch of the two routes in the switch of the
  `GET` requests.
- `WebServer.cs:33437` — `GetVisitedCountriesSnapshot`, the summary.
- `WebServer.cs:33754` — `GetVisitedCountriesMapSnapshot`, the map.
- `WebServer.cs:33775` — `HandleVisitedCountriesAsync`, the route of both
  answers.
- `WebServer.cs:33617` — `RefreshCountryBoundaries`, the reader of the
  boundaries of the countries.
- `WebServer.cs:33696` — `ResolveCountryAtCoordinate`, the country of a
  position.
- `WebServer.cs:33584` — `ReadVisitedCountryRing`, the reader of a ring.
- `WebServer.cs:1734` — `VisitedCountryRing.Locate`, the test of a position
  against a ring.
- `WebServer.cs:1776` — `VisitedCountryPolygon.Contains`, the test of a
  position against a country.
- `WebServer.cs:35442` — `NormalizeLongitudeNear`, the unwrapping of a
  longitude.
- `WebServer.cs:33732` — `GetUsStateBoundaries`, the reader of the boundaries
  of the states.
- `FlightTracker.cs:1135` — `MakeLogbookLocation`, the position of a flight.
- `FlightTracker.cs:1145` — `GetLogbookLocationSnapshot`, the positions of the
  logbook.

## Access

Both routes belong to the caller `logbook`, which may call
`GET /efbx/flights/logbook/*`.

## `GET /efbx/flights/logbook/countries`

The route answers `200` with the summary of the countries. The summary is
written as indented JSON.

```json
{
  "revision": "<the revision of the logbook>:<the revision of the airports>:<the revision of the boundaries>",
  "logbookRevision": "<the revision of the logbook>",
  "source": "saved_logbook_departures_and_arrivals",
  "countryCount": 1,
  "airportCount": 2,
  "countries": [
    {
      "isoCountry": "DE",
      "name": "Germany",
      "flagCode": "DE",
      "flagPath": "/img/flags/DE.svg",
      "airportCount": 2,
      "locationCount": 2,
      "airports": ["EDDF", "EDDM"]
    }
  ],
  "unresolvedAirports": [],
  "unresolvedLocations": [],
  "complete": true,
  "airportLookupMatches": 2,
  "coordinateMatches": 0,
  "boundaryStatus": "ready"
}
```

| Field | Note |
| --- | --- |
| `revision` | the revision of the logbook, the revision of the airport lookup and the revision of the boundaries, joined with `:` |
| `logbookRevision` | the revision of the logbook |
| `source` | always `saved_logbook_departures_and_arrivals` |
| `countryCount` | the number of the countries |
| `airportCount` | the number of the airports of all countries |
| `countries` | the countries, ordered by their English name without regard to the case |
| `unresolvedAirports` | the airports whose country could not be named, without duplicates and ordered |
| `unresolvedLocations` | every location whose country could not be named |
| `complete` | whether every location could be named |
| `airportLookupMatches` | the number of the locations whose country came from the airport lookup |
| `coordinateMatches` | the number of the locations whose country came from the boundaries |
| `boundaryStatus` | `ready`, `missing` or `invalid` |

The country of a location carries the name of the country in the English
language, the code of the flag and the path of the flag. The island of
Jersey (`JE`) borrows the flag of the United Kingdom (`GB`); every other
country borrows its own flag. The airports of a country are ordered without
regard to the case.

### The locations of the logbook

The connector reads the departure and the arrival of every flight of the
logbook with the position that the flight recorded:

- the departure of the flight with `outLatLon`,
- the arrival of the flight with `inLatLon`.

The code of the airport is trimmed and written in upper case. The position is
forgotten when it is missing, when it holds fewer than two numbers, when a
number of it is not finite, when the latitude lies outside of `[-90, 90]`,
when the longitude lies outside of `[-180, 180]` or when the position is
exactly `0, 0` — the position that the simulator reports when it does not
know where the aircraft is.

The locations are distinct and are grouped by their airport. A location
without an airport is grouped by its position. The connector answers the
grouping of the locations of the summary with the same key, but the key is
not part of the answer.

### The country of a location

The connector names the country of a group of locations in two steps:

1. The airport lookup of OurAirports names the country, when the lookup
   knows the airport and the country of the airport is a code of two upper
   case letters. The connector counts the location in `airportLookupMatches`.
2. Otherwise the connector asks the boundaries of the countries. Every
   position of the group is resolved, and the country is named when the
   positions agree on one country. The connector counts the location in
   `coordinateMatches`.

A group that cannot be named is reported in `unresolvedLocations` with the
reason:

| Reason | Note |
| --- | --- |
| `missing_coordinates` | the group holds no usable position |
| `ambiguous_boundary` | a position lies within the boundaries of several countries |
| `unmapped_territory` | a position lies within the boundaries of a territory without a country code |
| `conflicting_coordinates` | the positions of the group name different countries |
| `outside_boundaries` | a position lies outside of every country |
| `boundaries_missing` | the boundaries could not be found |
| `boundaries_invalid` | the boundaries could not be read |

### The boundaries of the countries

The connector reads the boundaries from the resource `efbX.CountryBoundaries`
of its assembly. The resource holds a compressed GeoJSON document of the
public dataset of Natural Earth, `ne_10m_admin_0_countries`, with a feature
for every country and a property `ISO3166-1-Alpha-2` that names the country.
The dataset holds the features `France` and `Norway` with the code `-99`; the
connector replaces the code of these two features with `FR` and `NO`. Every
other feature without a code of two upper case letters names a territory that
the connector does not resolve.

The connector accepts the geometries `Polygon` and `MultiPolygon`. A ring
holds fewer than four points, a point that holds fewer than two numbers, a
number that is not finite or a number outside of the world answers
`Invalid country ring.`, `Invalid country coordinate.` or
`Out-of-range country coordinate.` and the boundaries are `invalid`.

A ring is tested with the even-odd rule of the ray casting. The connector
unwraps the longitude of every point of a ring with respect to the point
before it, so that a ring that crosses the meridian stays continuous. The
test answers `0` for a position outside of the ring, `1` for a position
inside of it and `2` for a position on its edge. A country holds a position
when the outline of the country holds it and no hole of the country holds it.

### The revisions

The revision of the logbook is the revision of the file of the logbook. The
revision of the airport lookup and the revision of the boundaries are new
identifiers in the original: the connector names them with
`Guid.NewGuid().ToString("N")` whenever it builds the airport lookup or
reads the boundaries.

## `GET /efbx/flights/logbook/countries/map`

The route answers `200` with the summary of the countries and four more
fields:

| Field | Note |
| --- | --- |
| `countryGeoJson` | the boundaries of the visited countries |
| `stateGeoJson` | the boundaries of the states of the United States |
| `airportGeoJson` | the markers of the airports of the flights |
| `airportsWithoutCoordinates` | the airports whose position could not be named |
| `countriesWithoutPolygons` | the countries whose boundaries could not be found |

The document is written without whitespace.

### The boundaries of the countries

`countryGeoJson` holds a `FeatureCollection` with a feature for every part of
the boundaries of the visited countries. The properties of a feature hold the
code of the country in `isoCountry`, the geometry holds the rings of the part
as an array of arrays of `[longitude, latitude]`.

### The boundaries of the states

`stateGeoJson` holds the document of the resource `efbX.UsStateBoundaries` of
the assembly, a GeoJSON document of the states of the United States. The
connector answers the document without a change.

### The airports

`airportGeoJson` holds a `FeatureCollection` with a marker for every group of
locations of the logbook that holds a position. The position of the airport
of the lookup wins over the position of the logbook. A group without a usable
position is reported in `airportsWithoutCoordinates`.

The properties of a marker hold:

| Property | Note |
| --- | --- |
| `code` | the code of the airport |
| `ident` | the code of the airport |
| `name` | the name of the airport of the lookup, the code of the airport or `Recorded location` |
| `municipality` | the municipality of the airport of the lookup, otherwise an empty text |
| `isoCountry` | the country of the visited countries, otherwise the country of the boundaries, otherwise an empty text |
| `isoRegion` | the region of the airport of the lookup, otherwise an empty text |
| `rank` | `1` for a large airport, `2` for a medium airport, `3` for every other airport |

The geometry of a marker is a `Point` with the coordinates
`[longitude, latitude]`.

### The change of the logbook

The connector reads the summary, reads the positions of the logbook again and
compares their revision with the revision of the summary. When the logbook
changed, the connector reads the summary again. It gives up after three
attempts and answers the failure `Logbook changed while preparing the Been
map; retry shortly.`

## The headers of both routes

Both routes answer:

- `Content-Type: application/json; charset=utf-8`,
- `ETag: "<the revision of the answer>"`,
- `Cache-Control: private, no-cache`.

The route of the map answers `Vary: Accept-Encoding` and compresses its
answer with gzip when the request accepts gzip.

Both routes answer `304` with an empty body when the request holds the
revision of the answer already:

- the header `If-None-Match` holds the revision, with or without the prefix
  `W/`, or the text `*`,
- or the query holds `revision=<the revision of the answer>`.

Both routes answer `503` with the header `Cache-Control: no-store`, the
header `Retry-After: 5` and the body
`{"error":"Visited countries temporarily unavailable"}` when the countries
cannot be built.

## The port

The Rust connector keeps the routes in
`crates/openefb-server/src/visited_countries.rs`. It reads the logbook of the
account and the airport lookup of the server, resolves the countries with the
same rules and writes the same answer.

The port keeps the boundaries of the countries and the boundaries of the
states in the resources of the crate:

- `crates/openefb-server/resources/country_boundaries.json.gz` holds the
  compressed boundaries of the countries,
- `crates/openefb-server/resources/us_state_boundaries.json` holds the
  boundaries of the states of the United States,
- `crates/openefb-server/resources/country_names.tsv` holds the English names
  of the countries that the region information of the .NET runtime answers.

The port deviates from the original in three places:

1. The original names the revision of the airport lookup and the revision of
   the boundaries with new identifiers. The port derives them from the
   content of the lookup and of the boundaries, so that the answer of the
   routes stays the same as long as the content stays the same.
2. The original reads the English name of a country from the region
   information of the runtime. The port keeps the names that the region
   information of the .NET runtime answers in a table of the crate, because
   the names of the regions change with the version of the runtime.
3. The original reads the boundaries of the countries from the resources of
   its assembly. The port keeps them in the resources of the crate, since the
   port does not ship the assembly of the original.
