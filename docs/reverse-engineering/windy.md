# The map of the wind of efbX

The connector of efbX lends the frontend a ticket for the map of the wind and
answers a redirection to the map of the wind of efbX. The ticket is only given
to a frame of the frontend of efbX, so that another site may not use the
account of the pilot.

The source is the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`, at the line 28129.

## `GET /efbx/windy/embed`

The route lends the ticket of the map of the wind and answers a redirection.

The original only lends the ticket to a frame of its own frontend. The request
must therefore carry:

- the header `Referer`, whose address must name the same scheme, the same host
  and the same port as the address of the request;
- the header `Sec-Fetch-Site`, whose value must be `same-origin`;
- the header `Sec-Fetch-Dest`, whose value must be `iframe`.

A request that does not come from a frame of the frontend of efbX is refused
with `403` and

```json
{ "success": false, "error": "efbx_iframe_required" }
```

A pilot that is not signed in is refused with `401` and

```json
{ "success": false, "error": "Not signed in" }
```

A service of the ticket that the port cannot reach, or a ticket that the
service does not give, is refused with `503` and

```json
{ "success": false, "error": "windy_embed_unavailable" }
```

A service that refuses the ticket is answered with the status of the service
and with the body of the service.

The port asks the service of the ticket with the access code of the account in
the header `Authorization` and with the kind of the document in the header
`Content-Type`. The ticket is the field `ticket` of the answer of the service.

The query may hold the field `v`, which names the version of the map of the
wind. The version must hold eight digits of a date, a point and digits of the
build:

```text
/efbx/windy/embed?v=20261119.2
```

A version that does not have this shape is ignored, and the port uses the
version that the original uses by default, `20261119.2`.

A successful request is answered with `302` and with the address of the map of
the wind in the header `Location`:

```text
Location: https://windy.efbx.io/?ticket=…&v=20261119.2
Cache-Control: no-store, no-cache, must-revalidate, max-age=0
Pragma: no-cache
```

### The seams of the port

- The route uses `windy::WindyService`, whose two addresses are configurable
  with `ServerHandle::set_windy_origins`, so that the tests may point the route
  at a mock service.
- The address of the service of the ticket is
  `https://api2.efbx.io/windy/embed-ticket.php` and the variable of the
  environment is `OPENEFB_ORIGIN_WINDY_TICKET`.
- The address of the map of the wind is `https://windy.efbx.io/` and the
  variable of the environment is `OPENEFB_ORIGIN_WINDY_APPLICATION`.
