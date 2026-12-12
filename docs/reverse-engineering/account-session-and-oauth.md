# efbX account session, device identity and VATSIM OAuth

These notes describe the account-session half of the installed connector: how
it restores a signed-in efbX account from the local settings, how it binds the
device to the backend, how it loads the authenticated application catalogue,
and how the separate VATSIM PKCE flow is wired.

The behavior was recovered from the installed `Program.cs`, `WebServer.cs`,
`UserDataStorage.cs` and `ConnectorApiAccess.cs`.

## Local state

| Location | Purpose |
| --- | --- |
| `%APPDATA%\efbX\Settings.json` | Access token, refresh tokens, signed-in user id and the per-user profile block. |
| `%LOCALAPPDATA%\efbX\DeviceIdentity.json` | The device identity bound to this Windows installation. |
| `%APPDATA%\efbX\Users\<user>\Vatsim.json` | The VATSIM connection owned by one efbX account. |

The settings file is a single JSON document. The session uses these `root`
members:

- `accessCode` — the current efbX access token.
- `refreshToken` — the long-lived refresh token.
- `temp_refreshToken` — a refresh token that is only valid for the current
  process and is removed from the file once it is loaded.
- `loggedInUserID` — the account that owns the session.

The validated profile is stored under `settings[userId].index` with the keys
`userID`, `username`, `email`, `userFirst`, `userLast`, `userImg` and
`isFounder`.

All writes go through a temporary file that is renamed over the destination,
and the JSON key order of the existing document is preserved.

## Device identity

The backend binds an account to a device identity. The original connector
derives it from the Windows installation:

```text
installation = SHA-256("efbX-device-v2|" + lower(trim(MachineGuid)))
```

The registry value is read from
`HKLM\SOFTWARE\Microsoft\Cryptography\MachineGuid` with the 64-bit view. The
result is a lowercase 64 character hexadecimal string.

`DeviceIdentity.json` stores two values:

```json
{"installation":"<installation key>","identity":"<device identity>"}
```

The saved identity is only reused when its `installation` value matches the
current installation. A saved file from another installation is ignored, which
means a reinstalled Windows image never inherits the old identity.

When no matching file exists, the installation key itself is used as the
device identity. The original still supports accounts that were registered
before the file existed: the `macent` claim of the stored access token is
accepted when it matches one of the legacy identities

```text
SHA-256("efbX-2025-Entropy-Salt|" + MachineName + ":" + UserName + ":" + MAC)
```

computed over every non-loopback, non-tunnel adapter. The first successful
validation writes the identity file, which commits the identity for the
installation.

If the backend reports a `macRet` identity that differs from the resolved
identity and that is not a legacy identity, validation fails with
`device_mismatch`.

## Access-token validation

```text
GET https://api2.efbx.io/auth/validate.php?code=<access token>&timeZone=<IANA time zone>
```

The response is a flat JSON object. The relevant members are:

| Member | Meaning |
| --- | --- |
| `status` | `valid` when the token is accepted. |
| `macRet` | The device identity registered for the account. |
| `aesCode` | The Base64 AES key for the encrypted application archives. |
| `userId` / `userID` | The signed-in account. |
| `username` / `userName`, `useremail` / `email`, `userFirst`, `userLast`, `userImg` | The profile that is mirrored into `Settings.json`. |
| `isPremium`, `premium`, `premiumActive`, `hasPremium`, `isPrem` | Premium state. |
| `isFounder`, `founder`, `founderUser` | Founder state. |
| `hasDevEnv`, `devEnvFolder` | Development-environment access. |

Premium expiry members (`premExp`, `premiumExpiry`, `premiumExpires`,
`premiumExpiresUtc`) are parsed as a Unix timestamp in seconds or
milliseconds, or as an ISO-8601 timestamp.

A response without `status`, an unparsable response and a non-success HTTP
status are all treated as an unavailable backend. A `status` other than
`valid` means the session has to be refreshed.

## Refresh-token flow

```text
POST https://api2.efbx.io/auth/refreshTokens.php
refresh_token=<refresh token>&access_token=<current access token>
```

The access token is only added when one is stored. The response is either the
literal text `invalid`, or a JSON object with a `token` member and an optional
`refresh_token` member.

- `invalid`, or an object with an `error` member and no `token`, means the
  session has to be signed in again.
- A missing or malformed token, or a server error, timeout or rate-limit
  response, means the backend is unavailable.
- On success the new access token is written to `root.accessCode`. When the
  response rotates the refresh token, a persistent `root.refreshToken` is
  replaced and `root.temp_refreshToken` is cleared. A refresh token that was
  loaded from `root.temp_refreshToken` stays in memory only and the temporary
  member is cleared.

The refreshed access token is validated again. The refresh is only attempted
once per startup.

## Application stream and catalogue

```text
POST https://api2.efbx.io/version/checkVersion.php?macEnt=<device identity>
```

The request carries the access token as a bearer token. The response contains
`success`, `deviceKnown` and `userGroup`. The user group selects the
repository stream:

| `userGroup` | Stream |
| --- | --- |
| 0 | `public` |
| 1 | `beta` |
| 2 | `alpha` |
| 3 | `dev` |

The authenticated catalogue is then loaded with:

```text
GET https://efbx.io/php/getUserApps.php?dataUserID=<user id>&stream=<stream>&includeOrder=1
```

The response is a JSON object. When it contains an `apps` object and an
`appOrder` array, the `apps` object is the catalogue; otherwise the response
itself is the catalogue. Every catalogue entry must be an object with a
non-empty `folderName`. The catalogue keys are the application IDs and the
folder names decide which application documents receive an application-scoped
API token.

## Startup order

The original connector restores the session before it starts the standard
server:

1. `root.accessCode` is read from the settings file.
2. The persisted refresh token is loaded into memory; a temporary refresh token
   is removed from the file.
3. The access token is validated. A rejected token triggers one refresh
   attempt followed by a second validation.
4. On success the account is bound for the lifetime of the process, the AES
   key is installed, the validated profile is written to the settings file and
   the device identity file is committed.
5. The application stream and the authenticated catalogue are loaded.

Binding a different account to a running process is refused; the process has
to be restarted.

## VATSIM OAuth

The VATSIM flow is separate from the efbX account. The original connector uses
the authorization-code flow with PKCE:

- client id `1796`,
- scope `full_name email vatsim_details`,
- redirect URI `http://localhost:35810/oauth/callback`,
- a random 32-byte verifier whose SHA-256 digest is the S256 challenge,
- a random state value that is compared case-sensitively.

`GET /oauth/login` returns JSON with `success` and `authUrl`.
`GET /oauth/callback` exchanges the code at
`https://auth.vatsim.net/oauth/token`, reads the profile from
`https://auth.vatsim.net/api/user` and stores the connection in
`%APPDATA%\efbX\Users\<user>\Vatsim.json`:

```json
{
  "version": 1,
  "ownerUserId": "<efbX user id>",
  "vatsimAccessToken": "<token>",
  "vatsimRefreshToken": "<token>",
  "vatsimUser": {}
}
```

The owner check prevents one account from reading another account's
credentials. `GET /oauth/close` returns `{"success":true}`.

## Rust implementation status

- `crates/openefb-server/src/account_session.rs` implements the settings
  reader and writer, the validation and refresh contracts, the premium,
  founder and developer flags, the stream resolution and the catalogue parser.
- `crates/openefb-server/src/device_identity.rs` implements the installation
  key, the identity file and the legacy MAC identities.
- `crates/openefb-server/src/oauth.rs` implements the PKCE login, the token
  exchange, the user lookup, the callback document and the account-owned
  `Vatsim.json`.
- `ServerHandle::apply_session` binds the account, installs the AES key and
  replaces the authenticated catalogue.
- `crates/openefb-server/tests/session.rs` covers the restore, refresh,
  device-mismatch and catalogue paths against a local mock of the efbX
  backend. One ignored test performs the same flow against the installed
  efbX account; it works on a copy of the settings file and never prints
  credentials.
