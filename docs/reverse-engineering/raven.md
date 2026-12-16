# The link of Raven

The connector pairs the account of efbX with the account of Raven, so that the
pilot may see the state of the flight in the front of Raven. It asks the
backend of efbX about the link, and it answers the frontend of efbX.

The sources are the decompiled `WebServer.cs` and `ConnectorApiAccess.cs` of
the connector under `tools/work/decompiled/efbX/efbPro_Connector/`:

- `WebServer.cs:40452` — `RavenChallenge`, the challenge of the pairing.
- `WebServer.cs:40461` — `IsRavenUrl`, the address of the approval.
- `WebServer.cs:40474` — `AskRavenBroker`, the question to the backend.
- `WebServer.cs:40510` — `RavenEmbedError`, the failure of the link.
- `WebServer.cs:40524` — `RavenSettings`, the state of the link.
- `WebServer.cs:40556` — `HandleRavenAction`, the action of the pilot.
- `WebServer.cs:40650` — `HandleRavenAsync`, the routes of the link.
- `ConnectorApiAccess.cs:383` — `IsRavenLocalNetwork`, the network of the
  machine of the pilot.

The port holds these routes in `crates/openefb-server/src/raven.rs`.

## The address of the service

The original names the address of the service in its own code:
`https://api2.efbx.io/raven/`. The port keeps the same address, and the
environment variable `OPENEFB_ORIGIN_RAVEN` may replace it. The setter of the
server is `ServerHandle::set_raven_origin`.

The original gives the service a timeout of twenty seconds and it does not
follow the redirects of the service.

## The routes

| The route of the connector | The actions |
| --- | --- |
| `POST /efbx/raven/settings` | `status`, `connect`, `disconnect` |
| `POST /efbx/raven/embed` | `mode`, `address`, `credential` |

The action `mode` is accepted by both routes. An action that the route does not
know earns the state 200 and the body `{"error":"invalid_request"}`.

## The guard of the routes

The original accepts these routes only from the account that is signed in, only
from the network of the machine of the pilot, and only from the frontend of the
connector itself.

A request that breaks one of these rules earns the state 403 and the body
`{"error":"access_denied"}`:

- the account is not signed in, or the account of the request is not the
  account that the connector knows,
- the address of the request is not the address of the machine of the pilot,
- the request names the address of a proxy in the header `Forwarded`, in the
  header `X-Forwarded-For`, in the header `X-Forwarded-Host` or in the header
  `X-Real-IP`,
- the header `Origin` does not name the address of the request,
- the header `Sec-Fetch-Site` names another place than `same-origin`.

The original reads the network of the machine of the pilot the way
`ConnectorApiAccess.IsRavenLocalNetwork` does: the address of the request and
the address of the listener must be private addresses, and the host of the
request must be a private address, a name that ends with `.local`, or a name
without a point.

The original removes the header `Access-Control-Allow-Origin` of the answer
and it sets the header `Cache-Control: no-store`, so that the answer of the
link is not shared with another origin and is not kept by the frontend.

A body that is empty or that is longer than four kilobytes earns the state
400 and the body `{"error":"invalid_request"}`.

## The question to the backend

The original sends the body `{"action":"<the action>"}` to the route `link.php`
of the service, with the access code of the account in the header
`Authorization: Bearer`.

The action `connect` adds the field `device_name`, which holds the name of the
machine of the pilot with the prefix `efbX - `. The action `credential` adds
the field `challenge`.

The original reads the answer of the backend in these ways:

- a state 404 means that the service is not configured, and the answer of the
  connector holds `{"configured":false}`,
- a state 401 means that the session of the connector is not valid, and the
  answer of the connector holds `{"error":"invalid_connector_session"}`,
- any other state of failure without a field `error` earns the field
  `error` with the value `temporarily_unavailable`.

## The state of the link

The route of the settings asks the backend about the action of the pilot and
answers in these ways:

- when the service is not configured, the answer holds `{"configured":false}`,
- when the answer of the backend does not say that the service is configured,
  the answer holds `{"error":"<the error>"}` with the value
  `temporarily_unavailable` when the backend names no error,
- when the service is configured, the answer holds the fields `configured`,
  `desktop`, `canPair`, `linked`, `needsReconnect`, `code`, `url` and `error`.

The fields `code` and `url` hold a value only when the address of the backend
is the address of the approval of Raven, that is an address of the form
`https://raven.sayintentions.ai/connect`.

The field `desktop` tells the frontend whether the request came from the
frontend of the machine of the pilot, that is from the loopback.

## The state of the front of Raven

The route of the front of Raven asks the backend about the action of the pilot.

The action `mode` answers the fields `configured`, `desktop`, `canPair` and
`error`, where `canPair` holds the same value as `configured`.

The action `address` answers the field `url` when the address of the backend is
an address of the front of Raven, that is an address of the form
`https://raven.sayintentions.ai/f/...`.

The action `credential` answers the field `frame_token` when the backend names
a token, and it refuses the request with the body
`{"error":"invalid_request"}` when the challenge of the body is not a string of
forty-three letters, of digits, of hyphens and of underlines.

Every other answer holds the field `error` with the value `not_connected`, with
the value `no_access` or with the value `temporarily_unavailable`, and the
field `retryAfter`.
