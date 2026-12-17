# The connections of the flights of efbX

The connector of efbX asks the backend of efbX for the flights that connect with
the flight of the pilot, and it publishes the answer of the backend unchanged.

The source is the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`, at the line 16469.

## `GET /efbx/flight/connections`

The route asks the backend of efbX for the flights that arrive at the airport of
the pilot around the moment of the arrival of the flight of the pilot.

The query holds four fields:

| The field | The meaning |
| --- | --- |
| `airport` | the code of the airport of the arrival, four letters in upper case |
| `arrivalUtc` | the moment of the arrival, in the round-trip format of .NET |
| `minimumMinutes` | the fewest minutes of the connection, between 30 and 180 |
| `windowMinutes` | the width of the window of the search, between 120 and 480 |

The port reads the airport in upper case and refuses a code that is not four
letters of the English alphabet in upper case. It refuses a moment that it
cannot read with `400` and without a body.

The port keeps the limits of the original: the width of the connection is
between 30 and 180 minutes and the width of the window of the search is between
120 and 480 minutes. A value that the original cannot read keeps the default:
60 minutes for the connection and 300 minutes for the window.

A pilot that is not signed in is refused with `401` and without a body. A
service that the port cannot reach is refused with `502` and without a body.

The port asks the backend of efbX with the access code of the account in the
header `Authorization` and publishes the answer of the backend unchanged, with
the status of the backend and the kind of the document of the backend.

The answer of a successful request is kept in the cache of the browser for five
minutes:

```text
Cache-Control: private, max-age=300
X-Content-Type-Options: nosniff
```

A refusal is never kept in the cache:

```text
Cache-Control: no-store
```

### The seams of the port

- The route uses `flight_connections::FlightConnectionsService`, whose address
  is configurable with `ServerHandle::set_flight_connections_origin`, so that
  the tests may point the route at a mock service.
- The address of the backend is `https://api2.efbx.io/flight/connections.php`
  and the variable of the environment is
  `OPENEFB_ORIGIN_FLIGHT_CONNECTIONS`.
