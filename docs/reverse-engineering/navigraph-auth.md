# The connection of Navigraph

The original connector connects the account to Navigraph with a device flow:
the frontend starts the flow, polls it until the pilot approved it, and then
renews the token of the connection when it expires. The connector keeps the
tokens of the connection in the file `Navigraph.json` of the folder of the
account and never hands the token of the renewal to the frontend.

All findings below come from the decompiled `WebServer.cs` of
`efbPro_Connector` (see `tools/work/decompiled/`).

## The four routes

| Route | Method | Purpose |
|---|---|---|
| `/efbx/navigraph/auth` | `POST` | starts and polls the connection of the device |
| `/efbx/navigraph/refresh` | `POST` | renews the token of the connection |
| `/efbx/navigraph/session` | `GET` | publishes the state of the connection |
| `/efbx/navigraph/disconnect` | `POST` | removes the connection |

All four are registered in the endpoint policy of the original, so a request
with the wrong method is refused with `403` and
`x-efbx-access-error: page_not_allowed` before the route runs.

## `POST /efbx/navigraph/auth`

The body is a form (`application/x-www-form-urlencoded`) with the action of
the flow:

```text
action=start
action=poll
```

The original reads the pairs of the body itself (`ParseFormBody`), splits them
on `&`, splits every pair on the first `=`, decodes the escapes of the name
and of the value (and reads `+` as a space), and keeps the last value of a
repeated name. The name of the action is read without regard to its case.

The original then hands the whole form to the service of efbX:

```text
POST https://efbx.io/php/simbriefDeviceAuth.php
Content-Type: application/x-www-form-urlencoded
```

The answer of the service is a document of JSON. The original forwards it to
the frontend unchanged, except when the service approved the connection:

- **`status` is not `approved`** → the answer of the service is forwarded with
  its own status code.
- **`status` is `approved`** → the original keeps the tokens of the answer in
  `Navigraph.json` and forwards the answer with the tokens of the renewal
  removed, plus `refresh_token_available: true` and `connected: true`.

The failures of the route:

| Condition | Status | Body |
|---|---|---|
| the body names no action, or an action that is neither `start` nor `poll` | `400` | `{"error":"invalid_action"}` |
| the service does not answer with a document of JSON | `502` | `{"error":"invalid_auth_response"}` |
| the tokens of the answer cannot be kept | `502` | `{"error":"auth_tokens_not_saved"}` |
| the service did not answer in time | `504` | `{"error":"auth_timeout"}` |
| the service cannot be reached | `502` | `{"error":"auth_unavailable"}` |

The original keeps the tokens of the connection only when an account is signed
in, because the tokens belong to the folder of the account. A connection that
no account owns is refused with `auth_tokens_not_saved`.

## `POST /efbx/navigraph/refresh`

The original refuses the route when the account owns no connection:

```json
{ "error": "not_connected" }
```

with the status `401`. The body of the request is ignored.

The original hands the token of the renewal to the service of efbX:

```text
POST https://efbx.io/php/refreshAccessToken.php
Content-Type: application/x-www-form-urlencoded

refreshToken=<the token of the renewal>
```

The failures of the route:

| Condition | Status | Body |
|---|---|---|
| the account owns no connection | `401` | `{"error":"not_connected"}` |
| the service does not answer with a document of JSON | `502` | `{"error":"invalid_refresh_response"}` |
| the service refuses the renewal | the status of the service | the answer of the service, without the tokens of the renewal |
| the tokens of the answer cannot be kept | `502` | `{"error":"refreshed_tokens_not_saved"}` |
| the service did not answer in time | `504` | `{"error":"refresh_timeout"}` |
| the service cannot be reached | `502` | `{"error":"refresh_unavailable"}` |

When the service answers with a document that names an `error`, the original
forwards the answer of the service with its own status code and without the
tokens of the renewal. When the service renews the tokens, the original keeps
them and forwards the answer with `refresh_token_available: true` and
`connected: true`.

## The tokens of the connection

The original keeps the tokens in the file `Navigraph.json` of the folder of the
account:

```json
{
  "version": 1,
  "ownerUserId": "12345",
  "simbrief_access_token": "…",
  "simbrief_refresh_token": "…",
  "simbrief_token_type": "Bearer",
  "simbrief_expires_in": "3600"
}
```

The file is written atomically (a temporary file replaces the destination) and
the original refuses the file when the `ownerUserId` names another account.

The original hides the credentials of the renewal from the frontend. The keys
that it removes are `refreshToken`, `temp_refreshToken`, `vatsimRefreshToken`,
`simbrief_refresh_token` and `refresh_token`, in every object of the document.

`GET /efbx/navigraph/session` publishes the state of the connection:

```json
{
  "connected": true,
  "refresh_token_available": true,
  "access_token": "…",
  "expires_in": "3600",
  "token_type": "Bearer"
}
```

The account that is signed in also receives the tokens of the connection in
the settings of the frontend (`simbrief_access_token`, `simbrief_expires_in`,
`simbrief_token_type` and `simbrief_refresh_token_available`).

## The port

| Route | Port |
|---|---|
| `POST /efbx/navigraph/auth` | `crates/openefb-server/src/navigraph.rs` — `auth` |
| `POST /efbx/navigraph/refresh` | `crates/openefb-server/src/navigraph.rs` — `refresh` |
| `GET /efbx/navigraph/session` | `crates/openefb-server/src/navigraph.rs` — `session` |
| `POST /efbx/navigraph/disconnect` | `crates/openefb-server/src/navigraph.rs` — `disconnect` |

The port keeps the tokens of the connection in the same file and hides the
credentials of the renewal in the same way.

The service of efbX waits for the replacement of the origin, so the port reads
the address of the service from the configuration:

```rust
server.set_navigraph_origin(Some("https://example.test/php/".to_owned()));
```

The address is the folder that holds the two scripts of the original
(`simbriefDeviceAuth.php` and `refreshAccessToken.php`). The port has no
address of its own: when the configuration names none, the routes report that
the service is unavailable (`auth_unavailable` and `refresh_unavailable`),
exactly like a service that cannot be reached. The origin of the branch that
replaces the origin of the backend will feed this address.
