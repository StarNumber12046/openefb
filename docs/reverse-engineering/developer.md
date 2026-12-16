# The tools of the developers of efbX

The original connector serves a small cluster of routes for the developers of
efbX: the key of the developer of the account, the page of the data of the
streams and of the users, the action of the billing of an account and the
action of the approval of a developer. It also answers a request that shuts
the whole application down.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`:

| The route | The handler |
| --- | --- |
| `GET`, `POST` and `DELETE /efbx/developer/key` | `HandleDeveloperKeyProxyAsync` (`WebServer.cs:13585`) |
| `GET /efbx/admin/data` | `HandleDevDataPageAsync` (`WebServer.cs:10915`) |
| `POST /efbx/admin/billing-action` | `HandleDevBillingActionAsync` (`WebServer.cs:10992`) |
| `POST /efbx/admin/developer-action` | `HandleDevDeveloperActionAsync` (`WebServer.cs:11062`) |
| `GET /efbx/admin/shutdown` | `RequestType.efbXShutdown` (`WebServer.cs:27720`) |

The port keeps these routes in `crates/openefb-server/src/developer.rs` and in
`crates/openefb-server/src/admin_api.rs`.

## The key of the developer

The original relays the route to the service of the keys of the developers:

```text
GET    https://api2.efbx.io/developer/keys.php
POST   https://api2.efbx.io/developer/keys.php
DELETE https://api2.efbx.io/developer/keys.php
```

The request carries the access code of the account in the header
`Authorization: Bearer <the access code>`, the origin of the connector in the
header `Origin`, and `Accept: application/json`. A `POST` sends the body `{}`
with the type `application/json`.

The original accepts the route only when the request comes from the frontend of
efbX itself. It reads the header `Origin`, or the header `Referer` when the
first one is missing, and it compares the scheme, the host and the port of that
address with the address of the request (`IsSameOriginDeveloperRequest`,
`WebServer.cs:13576`, and `PrivateStoreSameOrigin`, `WebServer.cs:12052`). A
change of the key — a `POST` or a `DELETE` — needs the header
`X-EFBX-Developer-Key: 1` as well.

The failures of the route answer the shape `{"success":false,"error":"…"}`:

| The status | The error | The reason |
| --- | --- | --- |
| 403 | `same_origin_request_required` | the request does not come from the frontend, or the change of the key is not marked |
| 401 | `not_signed_in` | the settings of the account hold no access code |
| 504 | `developer_service_timeout` | the service did not answer in fifteen seconds |
| 502 | `developer_service_unavailable` | the service could not be reached |

The answer of the service is forwarded as it is, with its status. The route
answers the type `application/json`, and the headers `Cache-Control: no-store`
and `Pragma: no-cache`.

The port reads the access code from the root of the settings document of the
account, like the original does, and it takes the address of the service from
`OPENEFB_ORIGIN_DEVELOPER` (the address of the original is
`https://api2.efbx.io/developer/`). The test suite replaces the address with
`ServerHandle::set_developer_origins`.

## The page of the data of the developers

`GET /efbx/admin/data` serves the page of the streams (`index.php`) or the page
of the users (`users.php`) of the service of the data:

```text
GET https://efbx.io/data/index.php
GET https://efbx.io/data/users.php
```

The query `page` chooses the page; the default is `streams`, and the only
other value is `users`.

The original serves the page only to the application of the data of the
developers on the machine of the pilot. The request must come from the
loopback, the host of the request must be the loopback as well, the referrer
must live under `/monitor/` of the same authority, and the request must carry
the header `X-efbX-Dev-Data: 1`. A header `Origin` that names another
authority refuses the request as well.

The failures of the route answer a plain text:

| The status | The answer |
| --- | --- |
| 403 | `Open Dev Data inside efbX on this PC.` |
| 400 | `Unknown page.` |
| 401 | `Sign in to efbX first.` |
| 503 | `Unable to contact the data server.` |

The page of the service answers the type `text/html; charset=utf-8`, and every
other answer answers the type `text/plain; charset=utf-8`. When the service
answers a failure, the route keeps its status and answers
`Your access code is invalid or expired. Sign in again.` for a 401,
`Dev privileges are required.` for a 403, and
`Unable to load the protected page.` for any other failure.

The port takes the address of the service from `OPENEFB_ORIGIN_DEV_DATA` (the
address of the original is `https://efbx.io/data/`).

## The actions of the developers

`POST /efbx/admin/billing-action` relays the body of the request to the
service of the payments, and `POST /efbx/admin/developer-action` relays it to
the service of the approval of a developer:

```text
POST https://api2.efbx.io/billing/admin-action-paddle.php
POST https://api2.efbx.io/developer/admin-approval.php
```

Both requests carry the access code of the account in the header
`Authorization: Bearer <the access code>` and the body of the request with the
type `application/json`.

The original accepts the actions only from the application of the data of the
developers on the machine of the pilot, with the same guard as the page of the
data. The body of the action must hold between one byte and 8192 bytes for the
billing, and between one byte and 4096 bytes for the approval.

The failures of the routes answer the shape `{"success":false,"error":"…"}`:

| The status | The error | The reason |
| --- | --- | --- |
| 403 | `local_dev_app_required` | the request does not come from the application of the data of the developers |
| 401 | `authentication_required` | the account is not signed in |
| 400 | `invalid_request_size` | the body is empty or too large |
| 503 | `billing_action_unavailable` | the service of the payments could not be reached |
| 503 | `developer_approval_unavailable` | the service of the approval could not be reached |

The answer of the service is forwarded as it is, with its status. The route
answers the type `application/json; charset=utf-8` and the header
`Cache-Control: no-store`.

The port takes the address of the service of the payments from
`OPENEFB_ORIGIN_BILLING_API` and the address of the service of the approval
from `OPENEFB_ORIGIN_DEVELOPER`.

## The shutdown of the application

`GET /efbx/admin/shutdown` answers the frontend and then shuts the whole
application of efbX down, the connector and the window together:

```json
{"success":true,"message":"efbX is shutting down."}
```

The original waits 150 milliseconds before it starts the shutdown, so that the
answer reaches the frontend.

The port splits the connector and the window, so the connector publishes the
command `GuiCommand::Shutdown` in the shared control of the window, and the
shell of the port carries it out: the application leaves and the connector
stops with it.
