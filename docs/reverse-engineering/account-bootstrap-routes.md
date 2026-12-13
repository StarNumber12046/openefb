# The account bootstrap routes

The frontend of efbX cannot start until the connector answers a handful of
routes. This document records the contracts of those routes as the original
connector implements them, and the decisions that the Rust port follows.

The sources are the decompiled `WebServer.cs` and `Program.cs` of
`efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

## The boot chain of the frontend

The startup page (`efbFiles/index.html`) runs this chain:

1. `initData()` asks `getConnectorAirportList()` for `/efbx/airports/`. A
   missing endpoint or a body that is not an array rejects the whole boot
   with "There was a problem fetching airport data from the connector".
2. `getPermData("root", 0, cb)` loads the persisted root settings and
   sets the loading stage to "Checking Authentication".
3. `initVatsimStartup()` starts the VATSIM linkage and sets the stage to
   "Loading User Session".
4. `fetch("/efbx/auth/session", {cache: "no-store"})` asks the connector
   whether the account is signed in.
   - `401` shows the sign-in page.
   - `403` with `X-EFBX-Access-Error: expired_or_invalid_token` reloads the
     page for a fresh token.
   - Any other failing answer sets the startup failure
     "Unable to Check Sign-in – Click to Retry".
5. `initAppsOnline()` posts the user id to `/efbx/settings/user`, then
   `initAppsOffline()` reads `/efbx/settings/apps` and renders the rack.
6. `removeLoader()` fades the splash after one second.

Every request of the frontend carries the `X-EFBX-Access` token that the
connector injects into the page right after the opening `<head>` tag.

## `GET /efbx/auth/session`

`HandleVerifiedSessionRequestAsync` (WebServer.cs 12339) answers:

| Situation | Status | Body |
| --- | --- | --- |
| `Program.AuthenticationFailure == "authentication_unavailable"` | `503` | `{"status":"invalid","error":"authentication_unavailable"}` |
| No verified session | `401` | `{"status":"invalid","error":"sign_in_required"}` |
| Verified session | `200` | the session dictionary |

The response always carries `Cache-Control: no-store`.

The session dictionary (`Program.cs` 11971) holds these keys in this order:

| Key | Value |
| --- | --- |
| `status` | `valid` |
| `userId` | the validated user id |
| `username` | the validated user name |
| `useremail` | the validated e-mail address |
| `userFirst` | the first name |
| `userLast` | the last name |

`GetValidatedUserValue` (Program.cs 11805) returns the first value that is
not blank and not the text `null` or `undefined`, trimmed. When no value
qualifies the field is the empty string.

## `GET /efbx/airports` and `GET /efbx/airports/`

Both paths reach `HandleAirportListRequestAsync` (WebServer.cs 35223).

- The lookup table is not ready: `503 {"success":false,"error":"airport_data_not_ready"}`.
- Otherwise: `200` with `Cache-Control: private, max-age=3600` and a JSON
  array of the airports.

Every item has these fields:

```json
{
  "ident": "KJFK",
  "iata_code": "JFK",
  "name": "John F Kennedy International Airport",
  "municipality": "New York",
  "iso_country": "US",
  "iso_region": "US-NY",
  "type": "large_airport",
  "latitude_deg": 40.639751,
  "longitude_deg": -73.778925
}
```

`BuildAirportLookupFromCsv` (WebServer.cs 35930) reads the header of the
dataset and finds the columns `ident`, `iata_code`, `name`, `municipality`,
`iso_country`, `iso_region`, `latitude_deg`, `longitude_deg`, `type` and
`closed` without regard to case. A row is kept when it names an `ident`, a
latitude, a longitude and a type, when the ident looks like an ICAO code
(four alphanumeric characters), when the type is `small_airport`,
`medium_airport` or `large_airport`, and when the row is not closed
(`yes`, `1` or `true`). The numbers are read with the invariant culture.

The identifiers, the IATA codes, the country and the region are uppercased.
Blank optional values become `null`.

`ApplyAirportIdentOverrides` (WebServer.cs 35123) replaces two airports:

| Ident | Name | IATA |
| --- | --- | --- |
| `SPIM` → `SPJC` | Jorge Chávez International Airport | `LIM` |
| `KPBI` → `KDJT` | President Donald J. Trump International Airport | `DJT` |

The port adds `GET /efbx/airports/nearest` as a convenience for the
frontend: it answers `400 {"error":"invalid_coordinates"}` for coordinates
that are not numbers, `503 {"error":"airport_data_not_ready"}` while the
table is missing, and otherwise
`{"success":true,"found":true,"ident":"...","maxDistanceNm":...}`.

The dataset itself is downloaded from
`https://davidmegginson.github.io/ourairports-data/airports.csv` into
`%APPDATA%\efbX\cache\airports_cache.csv`. The cycle of the dataset is
stored in `%APPDATA%\efbX\cache\airac_cycle.json`; the cycle of the day is
`GetCurrentAiracCycle()` (WebServer.cs 34971), which counts 28 day cycles
from the 23rd of January 2025.

## `POST /efbx/settings/user`

`RequestType.User` (WebServer.cs 29306) refreshes the catalogue of the
installed applications.

- No verified session: `503 {"error":"authentication_unavailable"}` when the
  authentication is unavailable, otherwise `401 {"error":"sign_in_required"}`.
- The body names another account: `401 {"error":"session_user_mismatch"}`.
- The catalogue could not be read: `502 {"error":"<message>"}` with one of
  `invalid_app_catalogue_json`, `empty_app_catalogue`,
  `invalid_app_catalogue_entry` or `invalid_app_catalogue_folder`.
- Any other failure: `503 {"error":"apps_unavailable"}`.
- Otherwise: `200 {"success":true}`.

The body is the raw user id, read with `int.TryParse`.

## `GET /efbx/settings/apps` and `GET /efbx/settings/appids`

`HandleGetAppsRequest` (WebServer.cs 12290) publishes the catalogue of the
installed applications as a JSON object that is keyed by the app id. Every
value holds the properties of the catalogue entry in PascalCase:

```json
{
  "42": {
    "FolderName": "eBrief",
    "AppName": "eBrief",
    "AppImg": "img/logo/logo1_SML.png",
    "AppHash": "abc123",
    "AppDescription": "The briefing",
    "AutoOpen": "0"
  }
}
```

The order of the keys is the order of the catalogue of the backend; the
frontend ignores the `appOrder` list of the backend.

`GET /efbx/settings/appids` publishes the same keys as a JSON array.

## `GET /efbx/version`

`RequestType.efbXVersion` (WebServer.cs 27615) asks the backend for the
version of the account.

The request posts `{"currentVersion":"<installed>","macEnt":"<identity>"}`
to `https://api2.efbx.io/version/checkVersion.php?macEnt=<identity>` with
the access token of the account as a bearer token. The installed version is
the file version of the executable of the connector.

- The backend refused the request: the connector mirrors its status and
  answers `{"success":false,"currentVersion":"...","error":"version_check_failed","details":"<body>"}`.
- The backend answered with a document: the connector adds the fields
  `installedVersion`, `loadedShellStream`, `selectedStream`,
  `maxEntitledStream`, `streamSelectionVerified`, `streamMatchesSelection`
  and `streamMismatch`, publishes the group of the account in the simulator
  status and answers `200`.
- The backend answered with something that is not a document: the connector
  publishes the answer unchanged with the status `200`.
- The request could not run: `500 {"success":false,"currentVersion":"...","error":"exception","details":"..."}`.

The stream of a group follows `StreamNameForGroup`: the groups `1`, `2` and
`3` are the streams `beta`, `alpha` and `dev`, every other group is
`public`. The connector only names the selected stream when the backend
answered with `"streamResolution":"authenticated"`.

## The version resource of the installed application

The port serves the frontend of the installed efbX application, so it reads
the file version of `efbX.exe` next to the frontend folder. The port reads
the version resource with `GetFileVersionInfoW` and parses the document of
the resource itself.

The document is a tree of blocks. Every block starts with its length, the
length of its value, its kind and its name:

```text
wLength      the length of the block, without the padding of the next block
wValueLength the length of the value in characters for a text block
wType        1 for a text value, 0 for a binary value
szKey        the name of the block, terminated by a null character
Padding1     aligns the value of the block to a four byte boundary
Value        the value of the block
Padding2     aligns the next block to a four byte boundary
```

The length of a block does not count the padding that aligns the next
block, so the next sibling starts at the next four byte boundary. The
string table of the document holds the `FileVersion` of the application; the
fixed version information of the document is the fallback, written as
`major.minor.build.revision`.

The port reads the file version of the installed application at startup and
publishes it in `/efbx/version`.
