# The sign-in of the account and the connection of VATSIM

The connector of efbX answers four routes of the sign-in. Two of them belong to
the account of efbX and two of them belong to the connection of VATSIM.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`: the sign-in at the line 12453,
the validation at the line 29157, the renewal at the line 29220 and the
disconnection at the line 44827.

## `POST /auth`

The route keeps the access code of the account and starts the application
again, so that the session of the account uses the new access code.

The body is a document of JSON whose values are all texts:

| The field | The meaning |
| --- | --- |
| `token` | the access code of the account, which is required |
| `refresh_token` | the token of the renewal of the session |
| `remember` | `true` when the pilot asks the connector to remember the token of the renewal |

A body that the original cannot read, or that holds a value that is not a text,
is refused with `400` and the text

```
Invalid JSON format.
```

A body without a token is refused with `400` and the text

```
Missing 'token' in JSON.
```

The original writes the access code in the field `accessCode` of the root of the
file `Settings.json` of the data of the application:

```json
{
  "root": {
    "accessCode": "…",
    "refreshToken": "…",
    "temp_refreshToken": ""
  }
}
```

The token of the renewal goes into the field `refreshToken` when the pilot asks
the connector to remember it, and into the field `temp_refreshToken` otherwise.
The other field is emptied, so that the connector never keeps two tokens of the
renewal.

A settings file that cannot be read or cannot be written is refused with `500`
and the text

```
The settings of efbX could not be read.
```

or

```
The settings of efbX could not be written.
```

A successful request is answered with `200` and the text

```
Access token saved. Restarting app...
```

The original restarts the application after the answer, because the session of
the account reads the access code when it starts.

### The seams of the port

- The route reads and writes the settings file with `settings_file::SettingsFile`,
  which repairs the file when the connector starts.
- The restart of the application is asked with `state.gui.request_restart()`, so
  that the shell restarts the window of efbX.

## `POST /oauth/vatsim/validate`

The route asks the service of VATSIM for the profile of the pilot and keeps the
profile with the connection of the account.

The body is a document of JSON with the field `accessToken`:

```json
{ "accessToken": "…" }
```

A body that the original cannot read is refused with `500` and the answer

```json
{ "valid": false, "error": "unexpected_error", "detail": "…" }
```

A body without a token is refused with `400` and the answer

```json
{ "valid": false, "error": "missing_access_token" }
```

A token that the service of VATSIM refuses is answered with `200` and

```json
{ "valid": false }
```

A token that the service of VATSIM accepts is answered with `200` and the
profile of the pilot, as the service of VATSIM gives it:

```json
{
  "valid": true,
  "user": { "id": 4321, "name": "Test Pilot" }
}
```

The original keeps the profile of the pilot with the connection of the account,
so that the presence of the pilot in the social network of efbX may carry it.

## `POST /oauth/vatsim/refresh`

The route renews the access token of VATSIM with the token of the renewal of
the pilot.

The body is a document of JSON with the field `refreshToken`:

```json
{ "refreshToken": "…" }
```

A body without a token is refused with `400` and the answer

```json
{ "success": false, "error": "missing_refresh_token" }
```

A renewal that the service of VATSIM refuses makes the original forget the
connection of VATSIM. The answer is `200` and

```json
{ "success": false, "error": "refresh_failed", "cleared": true }
```

A successful renewal is answered with `200` and

```json
{
  "success": true,
  "accessToken": "…",
  "refreshToken": "…",
  "user": { "id": 4321, "name": "Test Pilot" }
}
```

The original asks the service of VATSIM for the profile of the pilot again, so
that the profile follows the new token. The field `user` holds `null` when the
service of VATSIM does not answer the request of the profile.

## `POST /efbx/vatsim/disconnect`

The route forgets the connection of VATSIM of the account. It is answered with
`200` and

```json
{ "success": true, "connected": false }
```

### The credentials of VATSIM

The original keeps the credentials of VATSIM in the file `Vatsim.json` of the
folder of the account, below the data of the application:

```json
{
  "version": 1,
  "ownerUserId": 12345,
  "vatsimAccessToken": "…",
  "vatsimRefreshToken": "…",
  "vatsimUser": { "id": 4321, "name": "Test Pilot" }
}
```

The port keeps the same credentials in the same file and uses the same field
names, so that the data of the original and the data of the port may be read by
both.

### The seams of the port

- The routes of VATSIM use `oauth::OAuthService`, whose addresses of the token
  and of the profile are configurable with
  `ServerHandle::set_vatsim_endpoints`, so that the tests may point the routes
  at a mock service.
- The connection of VATSIM asks the presence of the pilot to be published
  again, with `state.presence_signal.request()`.
