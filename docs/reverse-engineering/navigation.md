# The navigation of the flight

The connector of efbX answers four clusters of the navigation of the flight: the
trial navigation data of Lido, which was removed, the grid of the minimum
usable altitudes, the magnetic track of the legs and the forecast of the wind
of the legs.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`: the routes of Lido at the lines
47340-47363, the grid of the minimum usable altitudes at the line 40727, the
magnetic track and the forecast of the wind at the lines 45764 and 45678, and
the levels of pressure at the line 3398.

## The trial navigation data of Lido

The original removed the trial navigation data of Lido, so every route of Lido
answers with the status `410`:

| The route | The answer |
| --- | --- |
| `GET /efbx/lido/waypoints` | `410` |
| `GET /efbx/lido/waypoints/status` | `410` |
| `GET /efbx/lido/navaids` | `410` |
| `GET /efbx/lido/navaids/status` | `410` |

The body of every answer is the document of JSON

```json
{ "error": "Trial navigation data has been removed." }
```

with the kind `application/json; charset=utf-8`.

## `GET /efbx/routemanual/grid-mora`

The route publishes the grid of the minimum usable altitudes, as polygons and as
labels, for the part of the map that the frontend shows.

The query must hold the four fields `west`, `south`, `east` and `north`, which
name the bounds of the view of the map. A query that does not hold them is
refused with `400` and

```json
{ "error": "west, south, east and north are required" }
```

The answer holds two collections of features and the number of the cells:

```json
{
  "cells": {
    "type": "FeatureCollection",
    "features": [
      {
        "type": "Feature",
        "properties": {
          "id": "51-1-alt1",
          "moraFeet": 2500,
          "moraMain": "2",
          "moraSup": "5"
        },
        "geometry": {
          "type": "Polygon",
          "coordinates": [[[50, 50], [51, 50], [51, 51], [50, 51], [50, 50]]]
        }
      }
    ]
  },
  "labels": {
    "type": "FeatureCollection",
    "features": [
      {
        "type": "Feature",
        "properties": {
          "id": "51-1-alt1",
          "moraFeet": 2500,
          "moraMain": "2",
          "moraSup": "5"
        },
        "geometry": { "type": "Point", "coordinates": [50.5, 50.5] }
      }
    ]
  },
  "count": 1
}
```

The answer is kept in the cache of the browser for five minutes:

```text
Cache-Control: private, max-age=300
```

### The table of the grid

The original reads the table `gridmora` of the file `json/gridmora.json`. It
reads the table from the archive of the route manual when the archive is
already in memory, and it falls back to the file of the tree of the frontend:

```text
efbFiles/routemanual/json/gridmora.json
```

Every row of the table holds the bounds of the cell and the thirty columns
`alt1` through `alt30`, which hold the minimum usable altitude of the thirty
levels of the cell. The port expands every column into a cell of one degree.

The label of the minimum usable altitude is the number of the hundreds of feet,
rounded to the nearest even number, like the original. The port splits the
label into the main part and the part above it, like the original:

| The feet | The label | The main part | The part above |
| --- | --- | --- | --- |
| 2500 | 25 | 2 | 5 |
| 1800 | 18 | 1 | 8 |
| 500 | 5 | 5 | |

A table that is not there is refused with `404` and

```json
{ "error": "Grid MORA data is unavailable" }
```

A table that cannot be read is refused with `500` and

```json
{ "error": "Grid MORA viewport failed" }
```

## `POST /efbx/navigation/magnetictrack`

The route answers the magnetic track of every leg of the flight with the model
of the magnetic field of the world of 2025.

The body is a document of JSON that holds either one leg or a list of legs:

```json
{
  "legs": [
    {
      "latitude": 51.4706,
      "longitude": -0.4619,
      "altitudeFeet": 35000,
      "trueTrack": 90,
      "date": "2026-06-01"
    }
  ]
}
```

Every field of a leg may also stand at the root of the document, so that one leg
may be written without the list.

The port accepts between one and five hundred legs. A body that the port cannot
read is refused with `400` and

```json
{ "ok": false, "error": "The request body is not valid JSON." }
```

A leg whose numbers are impossible is refused with `400` and

```json
{
  "ok": false,
  "error": "Invalid values for leg 1. Latitude must be -90..90, longitude -180..180, and altitude -2,000..100,000 ft."
}
```

A date that the model of 2025 does not know is refused with `400` and

```json
{
  "ok": false,
  "error": "Invalid date for leg 1. WMM2025 accepts ISO dates from 2025-01-01 through 2029-12-31."
}
```

A successful request is answered with `200` and

```json
{
  "ok": true,
  "model": "WMM2025",
  "convention": "East declination is positive; magneticTrack = trueTrack - declination.",
  "results": [
    {
      "index": 0,
      "latitude": 51.4778,
      "longitude": -0.0015,
      "altitudeFeet": 35000,
      "date": "2026-06-01",
      "trueTrack": 90.0,
      "declination": 1.1701,
      "variation": "1.2°E",
      "magneticTrack": 88.8299,
      "magneticTrackRounded": 89
    }
  ]
}
```

The example asks for the leg of Heathrow, the airport of London, and it
carries the declination that the model of 2025 answers for that point.

### The model of the magnetic field

The port follows the assembly of the original, `efbX.dll`, and not the source
that the decompiler wrote. The decompiler misrenders the recurrence of the
derivative of the associated Legendre polynomials: it writes the value of the
polynomial of the previous order where the assembly reads the derivative of the
polynomial of the previous order, in three places of the method
`BuildLegendreFunctions`.

The assembly is the truth, and the port reproduces it. The port answers the
declination of `0.9157868693108995` degrees to the east for London on the first
of January of 2025, and the declination of `1.17013596372275` degrees for
Heathrow at the level of 35 000 feet on the first of June of 2026, which are the
numbers that the assembly of the original answers when it is called by
reflection.

## `POST /efbx/navigation/winds`

The route asks the service of Open-Meteo for the wind of every leg of the
flight, and it publishes the wind of every leg in the answer.

The body is a document of JSON with a list of legs:

```json
{
  "legs": [
    { "latitude": 51.4706, "longitude": -0.4619, "altitudeFeet": 35000 }
  ]
}
```

The port accepts between one and five hundred legs. A body that the port cannot
read is refused with `400` and

```json
{ "ok": false, "error": "The request body is not valid JSON." }
```

A leg whose numbers are impossible is refused with `400` and

```json
{
  "ok": false,
  "error": "Invalid values for leg 1. Latitude must be -90..90, longitude -180..180, and altitude -2,000..100,000 ft."
}
```

A successful request is answered with `200` and

```json
{
  "ok": true,
  "source": "Open-Meteo",
  "windDirectionReference": "true",
  "units": "knots",
  "results": [
    {
      "ok": true,
      "index": 0,
      "latitude": 51.4706,
      "longitude": -0.4619,
      "altitudeFeet": 35000,
      "windDirection": 267.4,
      "windSpeed": 42.1,
      "time": "2026-12-17T10:00"
    }
  ]
}
```

The port asks the service of Open-Meteo with the wind in knots, with the zone
of time in coordinated universal time and with one day of forecast. It asks
the two levels of pressure that surround the altitude of the leg and it
interpolates the wind between them, exactly like the original.

A service that the port cannot reach does not fail the whole answer: the leg
whose wind is unknown holds

```json
{ "ok": false, "index": 0, "error": "The wind forecast is unavailable." }
```

### The seams of the port

- The route of the forecast of the wind uses `winds::WindForecastService`, whose
  address is configurable with `ServerHandle::set_open_meteo_origin`, so that
  the tests may point the route at a mock service. The address of the original
  is `https://api.open-meteo.com/v1/forecast` and the variable of the
  environment is `OPENEFB_ORIGIN_OPEN_METEO`.
- The route of the grid of the minimum usable altitudes uses
  `grid_mora::GridMoraStore`, which reads the table from the archive of the
  route manual or from the tree of the frontend.
