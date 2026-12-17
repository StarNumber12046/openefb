# Functional verification of the Rust efbX port

## Scope

This report records a functional check of the Rust port at commit
`a81f98c44d0128e876f23c58b1baafeb362a1c19` (`Document the addresses of the
services and the new findings`). The check ran on Windows on 17 December 2026.

The work was isolated in a detached worktree at that commit because the main
branch advanced while the verification was running. This verification changed
no Rust source and no porting-progress file.

The four findings of the report were reviewed afterwards, against the
decompiled original. The resolutions are written down in the section
[Resolution of the findings](#resolution-of-the-findings).

The following behavior was exercised:

- the workspace build and the desktop shell;
- the boot of the unchanged efbX frontend in WebView2;
- the App Store catalogue, installation, status, and repository behavior for
  repository ID `JTLLQGL`;
- the original service origins and process-local environment overrides;
- magnetic track, grid MORA, winds, Lido, scenery, profile image, picker,
  live activity, memory diagnostics, and flight connections.

The existing local efbX account session was restored by the shell. No
credentials were invented. Access codes, bootstrap tokens, resource cookies,
and signed download query strings were not printed, copied into this report, or
committed.

## Method and tooling

1. The workspace was built with:

   ```text
   cargo build --workspace --offline
   ```

   Result:

   ```text
   Finished dev profile [unoptimized + debuginfo] target(s) in 9.82s
   ```

2. `cargo run -p openefb-shell` was kept running while the local requests were
   made. The shell listened on `0.0.0.0:35810`; the WebView and the API
   checks used `http://localhost:35810`.
3. The in-app browser was not attached to the session (`browser.not_attached`).
   The WebView2 DevTools Protocol was therefore used to observe the real
   WebView page, its console, its exceptions, and its network activity.
4. Local API calls used the bootstrap token injected into the shell HTML.
   Requests made directly from a loopback client without that token are
   refused by the access policy and were not treated as route results.
5. Direct upstream probes used the account session already restored by the
   shell. Unauthenticated upstream probes were used only to establish
   reachability and method behavior, never as account-flow evidence.
6. The default frontend root is under `Program Files` and is not writable by
   the verification process. Installation was first attempted against that
   root, then repeated against a writable copy selected with
   `OPENEFB_FRONTEND_ROOT`. This exposed a real default-root limitation; see
   finding F-03.
7. Origin replacement was tested in a separate, process-local harness linked
   against the exact `a81f98c` server crate. It used a loopback mock and a
   synthetic account token. The mock did not receive or persist the real
   account token.

## Result summary

| Area | Result | Evidence |
| --- | --- | --- |
| Workspace build | Pass | `cargo build --workspace --offline` succeeded. |
| Shell and HTTP boot | Pass | The server listened on port `35810`; `GET /` returned `200`. |
| WebView frontend | Partial | The launcher loaded, but the picker bootstrap raised a syntax error and `/eBrief/bg.html` returned `404`. |
| Bootstrap/access contract | Pass | The shell token had the expected 70-character shape; the injected and picker scripts were present; protected routes denied direct access. |
| App Store catalogue | Pass | `GET /efbx/apps/catalogue` returned `200`, 34 apps, and `JTLLQGL`. |
| `/efbx/apps/store` | Not a route | It returned the policy denial `403 page_not_allowed`; no such route exists in the source, route inventory, tests, original frontend inventory, or reverse-engineering documents. |
| Package download and install | Pass with a writable root | The package was downloaded, verified, extracted, installed, and its bytes matched the vendor ZIP. |
| Default-root installation | Fail | The standard protected root failed with `Access is denied. (os error 5)`. |
| Original origins | Pass for the exercised flows | The original store, repository, user-app catalogue, and install-record flows succeeded. The order endpoint was checked only for reachability and its `POST` requirement. |
| Environment origin overrides | Pass | Loopback mock requests proved `OPENEFB_ORIGIN_APP_STORE`, `OPENEFB_ORIGIN_REPOSITORY`, `OPENEFB_ORIGIN_RECORDS`, and `OPENEFB_ORIGIN_ORDER` changed the outbound targets. |
| Navigation routes | Pass | The documented magnetic-track case, grid MORA bounds/cache, live wind request, invalid payloads, and all four Lido removals matched their contracts. |
| Local routes | Pass for the exercised paths | Picker guards, profile-image refusals, live-activity refusals, and memory diagnostics matched their documented shapes. |
| Scenery | Shape pass, empty environment | Both routes returned `200`, but no simulator package tree was present to scan. |
| Flight connections | Upstream unavailable | The upstream returned `503` with a JSON body; the port relayed it unchanged. An invalid airport was refused locally with `400`. |

## Frontend boot

### HTTP and bootstrap

`GET http://localhost:35810/` returned:

```text
HTTP/1.1 200 OK
content-type: text/html; charset=utf-8
content-length: 660305
cache-control: no-store, no-cache, must-revalidate, max-age=0
pragma: no-cache
expires: 0
referrer-policy: same-origin
```

The response also set the `EFBX-Resources` cookie. Its value is omitted here.

The injected shell bootstrap contained a token with the expected form
`shell.<64 uppercase hexadecimal characters>` and a total length of 70. The
token value is omitted. The document contained both injected elements:

```text
script[data-efbx-api-bootstrap]
script[data-efbx-upload-picker]
```

This agrees with `docs/reverse-engineering/frontend-session-bootstrap.md` and
`docs/reverse-engineering/http-and-static-delivery.md`.

### Rendered document and network

The WebView document reached:

```text
title: efbX
readyState: complete
scriptCount: 23
```

Its visible text included the restored account name, the trial state, the
`efbX App Store`, the installed application names, `SIM NOT CONNECTED`, and
the copyright footer. The shell log also recorded that the account session was
restored for user ID `5374`.

The first DevTools capture recorded 191 requests:

| Status | Count |
| --- | ---: |
| `200` | 188 |
| `206` | 2 |
| `404` | 1 |

The `206` responses exercised byte-range delivery. The only HTTP error was
`GET /eBrief/bg.html`, described in finding F-02.

### Console and exceptions, verbatim

The browser console contained one warning:

```text
[Startup] temp_data_empty_first_load
```

The DevTools runtime emitted the same uncaught exception twice:

```text
Uncaught
SyntaxError: Unexpected token ':'
URL: http://localhost:35810/
lineNumber: 74
```

The network console emitted the same error twice:

```text
Failed to load resource: the server responded with a status of 404 (Not Found)
URL: http://localhost:35810/eBrief/bg.html
```

Two requests were canceled. The `loadingFailed` records contained:

```text
errorText: net::ERR_ABORTED
canceled: true
type: Other
blockedReason: ""
```

The first capture did not retain the URL for those canceled records; it
contained only the DevTools request ID in the URL field. No more specific URL
can be claimed from that capture.

## App Store, catalogue, and installation

### The implemented route and the requested alias are different

The implemented route is:

```text
GET /efbx/apps/catalogue
```

At `a81f98c`, `crates/openefb-server/src/endpoint_routes.txt:27` lists that
route. The `/efbx/apps` inventory in
`docs/reverse-engineering/route-inventory.md:117-129` lists 11 routes and does
not list `/efbx/apps/store`. A repository-wide search at that commit found no
`/efbx/apps/store` in Rust source, tests, reverse-engineering documents, or the
tracked original-frontend route inventory.

The requested alias was therefore checked separately:

```text
GET /efbx/apps/store
HTTP/1.1 403 Forbidden
X-EFBX-Access-Error: page_not_allowed
Cache-Control: no-store

{"success":false,"error":"access_denied"}
```

This is the documented access-policy result for an unregistered API path, not
an App Store route. The original catalogue route is documented in
`docs/reverse-engineering/boot-adjacent-routes.md:27-55`.

### Catalogue and original upstream

The following requests were made:

| Request | Status | Truncated answer | Result |
| --- | ---: | --- | --- |
| `GET /efbx/apps/stream` | `200` | `{"success":true,"stream":"public"}` | Pass; matches `app-downloads.md:217-231`. |
| `GET /efbx/apps/catalogue` | `200` | `{"apps":[{"id":"3P43GH0",...` | 4,140,560 bytes; 34 apps. |
| Authenticated `GET https://efbx.io/php/getAppStoreData.php?stream=public` | `200` | leading `\n\n\n`, then a catalogue with the same 34 entries | 4,140,563 bytes; 34 apps. |
| Authenticated `GET https://efbx.io/php/getUserApps.php` | `200` | account application catalogue JSON | 2,446,532 bytes; contains `JTLLQGL`. |
| Unauthenticated `GET https://efbx.io/php/getAppStoreData.php?stream=public` | `401` | `{"error":"Invalid access token"}` | Reachability and authentication check only. |

The local catalogue and the authenticated upstream catalogue both contained:

```json
{
  "id": "JTLLQGL",
  "folderName": "threshold",
  "version": "0.0.14"
}
```

Neither observed catalogue contained the retired `RMLITE` entry. A recursive
comparison of the two documents found one semantic difference:
`apps[12].isInstalled` was `0` in the local capture and `1` in the later
direct capture. The local catalogue was captured before the successful
installation, while the direct catalogue was captured afterward, so the
upstream's account state had changed between the two requests. Apart from that
field, all values matched. The local route reserialized the upstream document
without whitespace; the three-byte size difference was the
three leading newlines in the upstream response. The route's compact
serialization and retired-app filtering are implemented at
`crates/openefb-server/src/cloud_api.rs:224-253` and
`crates/openefb-server/src/cloud_api.rs:302-317`.

The authenticated user-app catalogue contained this matching package metadata:

```json
{
  "folderName": "threshold",
  "appHash": "70156c6915e2b0a433443799feb561500bae222a34e80a300aa88d5b2387cd37",
  "autoOpen": 1
}
```

### Repository and package

The original repository endpoint was reached directly with the restored
account session:

```text
GET https://repo.efbx.io/download.php?file=JTLLQGL.zip&stream=public
HTTP/1.1 302 Found
x-efbx-app-hash: 70156c6915e2b0a433443799feb561500bae222a34e80a300aa88d5b2387cd37
```

The redirect led to the protected release host under
`/protected/releases/apps/JTLLQGL/<published-hash>/JTLLQGL.zip`; its signed
query string is intentionally omitted. Following the redirect returned:

```text
HTTP/1.1 200 OK
Content-Type: application/zip
Content-Length: 22190
X-efbX-App-Hash: 70156c6915e2b0a433443799feb561500bae222a34e80a300aa88d5b2387cd37
```

The ZIP contained exactly one entry:

```text
threshold/app.bin
```

The `app.bin` was 22,048 bytes and had SHA-256:

```text
9d9c5e1b04854e4d64962ac517de6813a6f52f023a1e91c5d2ba5496c409d75b
```

The unauthenticated repository probe returned:

```text
HTTP/1.1 401 Unauthorized
{"success":false,"error":"Unauthorised"}
```

That probe established reachability and authentication only; it was not used
as installation evidence.

### Installation

The install request was:

```http
POST /efbx/apps/install
Content-Type: application/json

{"folderName":"threshold","repoId":"JTLLQGL"}
```

Against the default protected frontend root, the request was accepted with
`202` and `{"started":true}`, but the status poll failed:

```json
{
  "Active": false,
  "FolderName": "threshold",
  "RepoId": "JTLLQGL",
  "Percent": 10,
  "Stage": "Failed",
  "Succeeded": false,
  "Error": "Access is denied. (os error 5)",
  "PremiumFallback": false,
  "BinReady": false
}
```

No `threshold` folder or `app.bin` was created. This is finding F-03.

With `OPENEFB_FRONTEND_ROOT` pointing to a writable temporary copy, the same
request and poll completed:

```json
{
  "Active": false,
  "FolderName": "threshold",
  "RepoId": "JTLLQGL",
  "Percent": 100,
  "Stage": "Complete",
  "Succeeded": true,
  "Error": "",
  "PremiumFallback": false,
  "BinReady": true
}
```

The installed tree contained one file:

| File | Bytes | SHA-256 |
| --- | ---: | --- |
| `threshold/app.bin` | 22,048 | `9d9c5e1b04854e4d64962ac517de6813a6f52f023a1e91c5d2ba5496c409d75b` |

The file was byte-for-byte identical to `threshold/app.bin` in the directly
downloaded vendor ZIP. The folder digest computed by the original algorithm
was:

```text
70156c6915e2b0a433443799feb561500bae222a34e80a300aa88d5b2387cd37
```

It exactly matched the published `X-efbX-App-Hash` and the hash in the account
catalogue. This verifies download, hash publication, extraction, installation,
and byte identity.

The unauthenticated method probes for the original record and order endpoints
returned:

| Request | Status | Body |
| --- | ---: | --- |
| `GET https://api2.efbx.io/apps/addUserApp.php?stream=public` | `405` | `{"error":"POST required"}` |
| `GET https://efbx.io/php/updateUserApp.php?stream=public` | `405` | `{"error":"POST required"}` |

They confirm that both endpoints were reachable and require `POST`. The
successful writable-root install also exercised the real `POST` install-record
path.

## Original and overridden origins

`docs/reverse-engineering/origins.md:12-26` requires an environment address
to replace the default and an empty address to disable the service. The source
mapping is in `crates/openefb-server/src/vendor.rs:124-188`.

The default original origins were exercised through the restored account
session. The results are the `200` store response, `302` repository response,
`200` followed ZIP, `200` user-app catalogue, and successful install record
described above. The original order endpoint was reached with an unauthenticated
`GET` only; its `405` response proved reachability and the `POST` requirement,
but did not change the order of the real account.

The replacement behavior was then exercised in a separate process with these
process-local values:

```text
OPENEFB_ORIGIN_APP_STORE=http://127.0.0.1:<port>/store.php
OPENEFB_ORIGIN_REPOSITORY=http://127.0.0.1:<port>/
OPENEFB_ORIGIN_RECORDS=http://127.0.0.1:<port>/records/
OPENEFB_ORIGIN_ORDER=http://127.0.0.1:<port>/order/
```

The local server then made exactly these outbound mock requests:

| Method | Mock target | Relevant headers/body | Local result |
| --- | --- | --- | --- |
| `GET` | `/store.php?stream=public` | `Authorization` present | Catalogue `200`; mock entry `MOCKSTORE` returned. |
| `GET` | `/download.php?file=JTLLQGL.zip&stream=public` | `Authorization` present; `X-efbX-App: efbX` | Install accepted with `202`. |
| `POST` | `/records/apps/addUserApp.php?stream=public` | `Authorization` present; body `appID=JTLLQGL` | Install completed at `100`. |
| `POST` | `/order/updateUserApp.php?stream=public` | `Authorization` present; body `appOrder=%5B%22JTLLQGL%22%5D` | Reorder answered `200` with `{"reordered":true}`. |

The mock returned a catalog entry, a ZIP with the expected published folder
hash, and a valid install-record response. The installed `app.bin` was again
22,048 bytes with SHA-256
`9d9c5e1b04854e4d64962ac517de6813a6f52f023a1e91c5d2ba5496c409d75b`.

This proves at runtime that the App Store, repository, install-record, and
application-order origins are selected from the environment rather than from
the original constants. The environment existed only in the harness process; it
was not written to a user or system setting. The original-origin checks above
remain the normal-behavior baseline.

## Sampled route results

Every local route exercised after boot is listed below. Bodies are truncated
only where the complete response was unnecessarily large.

| Request | Status | Truncated answer | Contract comparison |
| --- | ---: | --- | --- |
| `GET /efbx/apps/stream` | `200` | `{"success":true,"stream":"public"}` | Matches `app-downloads.md:217-231`. |
| `GET /efbx/apps/catalogue` | `200` | `{"apps":[...`; 4,140,560 bytes | Matches `boot-adjacent-routes.md:27-55`. |
| `GET /efbx/apps/store` | `403` | `{"success":false,"error":"access_denied"}` | Unregistered path; `page_not_allowed` is expected. |
| `GET /efbx/apps/install/status` after protected-root attempt | `200` | `{"Active":false,...,"Percent":10,"Stage":"Failed","Succeeded":false,"Error":"Access is denied. (os error 5)",...}` | Poll contract is correct; installation failed for the environmental reason in F-03. |
| `POST /efbx/navigation/magnetictrack` with `51.4706,-0.4619`, 35,000 ft, `2026-06-01`, true track 90 | `200` | `declination: 1.0207`, `magneticTrack: 88.9793`, rounded `89` | This is the result for the coordinate printed in the example JSON at `navigation.md:191-192`; the expected numbers printed beside that coordinate belong to a different coordinate. |
| `POST /efbx/navigation/magnetictrack` with `51.4778,-0.0015`, 35,000 ft, `2026-06-01`, true track 90 | `200` | `declination: 1.1701`, `magneticTrack: 88.8299`, rounded `89` | Matches the value pair stated at `navigation.md:213-217` and the exact-commit test at `crates/openefb-server/tests/http.rs:19147-19160`. |
| `POST /efbx/navigation/magnetictrack` with date `2024-12-31` | `400` | `{"ok":false,"error":"Invalid date for leg 1. WMM2025 accepts ISO dates from 2025-01-01 through 2029-12-31."}` | Matches `navigation.md:169-177`. |
| `GET /efbx/routemanual/grid-mora` without bounds | `400` | `{"error":"west, south, east and north are required"}` | Matches `navigation.md:34-45`. |
| `GET /efbx/routemanual/grid-mora?west=-2&south=50&east=2&north=52` | `200` | `{"cells":{"type":"FeatureCollection",...`; 8,553 bytes; `Cache-Control: private, max-age=300` | Matches the geometry, labels, count, and cache contract in `navigation.md:47-92`. |
| `POST /efbx/navigation/winds` with one valid leg | `200` | `{"ok":true,"source":"Open-Meteo","windDirectionReference":"true","units":"knots","results":[{"ok":true,...,"windDirectionDegreesTrue":216.55,"windSpeedKnots":91.68,...}]}` | Matches the successful shape in `navigation.md:219-276`; values are live and time-dependent. |
| `POST /efbx/navigation/winds` with invalid JSON | `400` | `{"ok":false,"error":"The request body is not valid JSON."}` | Matches `navigation.md:234-240`. |
| `GET /efbx/lido/waypoints` | `410` | `{"error":"Trial navigation data has been removed."}` | Matches `navigation.md:14-32`. |
| `GET /efbx/lido/waypoints/status` | `410` | `{"error":"Trial navigation data has been removed."}` | Matches `navigation.md:14-32`. |
| `GET /efbx/lido/navaids` | `410` | `{"error":"Trial navigation data has been removed."}` | Matches `navigation.md:14-32`. |
| `GET /efbx/lido/navaids/status` | `410` | `{"error":"Trial navigation data has been removed."}` | Matches `navigation.md:14-32`. |
| `GET /scenery/installed` | `200` | `{"Success":false,"ScanSkipped":true,"Reason":"unknown",...,"Count":0,"Items":[]}` | Shape matches `scenery.md:16-85`; no simulator tree was present. |
| `GET /scenery/installed/rescan` | `200` | `{"Success":false,"ScanSkipped":true,"Reason":"usercfg_not_found",...,"Count":0,...}` | Shape and rescan reason are consistent with `scenery.md`. |
| `POST /efbx/settings/profileimage` with `{}` | `400` | `{"success":false,"error":"missing_or_oversized_image"}` | Matches `identity.md:32-37`. |
| `POST /efbx/settings/profileimage` with invalid JSON | `400` | `{"success":false,"error":"invalid_json"}` | Invalid JSON is handled as documented. |
| `POST /efbx/desktop/upload-picker` without the picker key | `403` | empty body | Matches `local-routes.md:446-475`. |
| `POST /efbx/desktop/upload-picker` with an unknown picker kind | `400` | empty body | Matches `local-routes.md:462-475`. |
| `POST /efbx/liveactivity/register` with invalid JSON | `400` | `{"success":false,"error":"invalid_json"}` | Matches `local-routes.md:553-556`. |
| `POST /efbx/liveactivity/register` for a non-current flight | `409` | `{"success":false,"error":"flight_mismatch"}` | Matches `local-routes.md:565-570`. |
| `GET /efbx/diagnostics/memory` | `200` | `{"capturedUtc":"2026-12-17T02:16:13.4615393Z",...,"process":{"pid":10988,...},"managed":{...},"tracked":{"directlyTrackedBytes":93674583,...}}` | Matches the sections and no-cache headers in `local-routes.md:614-667`. |
| `GET /efbx/flight/connections?airport=EGLL&arrivalUtc=2026-12-17T10%3A00%3A00Z&minimumMinutes=60&windowMinutes=300` | `503` | `\n\n\n{"success":false,"error":"connections_unavailable"}` | Upstream response relayed unchanged. |
| `GET /efbx/flight/connections?airport=bad&arrivalUtc=2026-12-17T10%3A00%3A00Z` | `400` | empty body | Matches the local validation in `flight-connections.md:23-25`. |

### Flight-connections status clarification

The `503` was not the port's route-level connection failure. The route uses:

- `502` with an empty body when the configured origin is absent or cannot be
  reached (`crates/openefb-server/src/flight_connections.rs:118-144`);
- the upstream status, body, and content type when a response is received
  (`crates/openefb-server/src/flight_connections.rs:146-170`).

The observed answer had a nonempty upstream JSON body, `Cache-Control:
no-store`, and `X-Content-Type-Options: nosniff`. It therefore came from the
upstream and is consistent with the relay contract in
`docs/reverse-engineering/flight-connections.md:35-50`. A successful
connections payload could not be exercised while the upstream returned
`connections_unavailable`.

## Findings and defects

### F-01: the generated picker bootstrap is invalid JavaScript

**Severity:** medium; the frontend picker helper cannot initialize.

**Relevant request/page:** `GET http://localhost:35810/`, at the injected
`script[data-efbx-upload-picker]`.

**Source locations at `a81f98c`:**

- `crates/openefb-server/src/upload_picker.js:2`
- `crates/openefb-server/src/file_picker.rs:155-159`
- `crates/openefb-server/src/connector_api.rs:211-214`

The template contains an unquoted placeholder:

```javascript
if (location.origin !== __EFBX_LOCAL_ORIGIN__) return;
```

`picker_script` replaces the placeholder with a bare URL. The generated page
therefore contained:

```javascript
if (location.origin !== http://localhost:35810) return;
```

The browser reported, verbatim:

```text
Uncaught
SyntaxError: Unexpected token ':'
URL: http://localhost:35810/
lineNumber: 74
```

The failure occurs at the colon in the bare URL. The route-level picker guards
still behaved correctly, but the frontend function
`window.efbxPickUploadFile` is never defined because the whole injected
script fails to parse. No patch was made.

### F-02: the eBrief background iframe asset is absent

**Severity:** low; the launcher remains usable, but one automatic background
iframe is missing and the browser logs an error.

**Request:**

```text
GET http://localhost:35810/eBrief/bg.html
HTTP/1.1 404 Not Found
Content-Type: text/plain
```

**Browser evidence, verbatim:**

```text
Failed to load resource: the server responded with a status of 404 (Not Found)
URL: http://localhost:35810/eBrief/bg.html
```

**Relevant locations:**

- the unchanged installed frontend creates the iframe in
  `efbFiles/index.html:691` with
  `src="<FolderName>/bg.html"`;
- `crates/openefb-server/src/static_files.rs:88-112` first looks for
  `eBrief/bg.html` in the encrypted archive and then on disk, returning `404`
  when neither exists.

No `bg.html` file was present under the installed eBrief tree, and the
encrypted eBrief archive did not expose that entry. The port's documented
archive-then-disk fallback is therefore behaving as designed, but the resulting
frontend error remains. This capture does not establish whether the original
connector supplied a special fallback, so this is recorded as an observed
frontend asset gap rather than a proven port-only logic defect.

### F-03: installation cannot use the default protected frontend root

**Severity:** medium for a standard unelevated installation.

**Request:**

```http
POST /efbx/apps/install
Content-Type: application/json

{"folderName":"threshold","repoId":"JTLLQGL"}
```

**Observed poll:**

```json
{"Active":false,"FolderName":"threshold","RepoId":"JTLLQGL","Percent":10,"Stage":"Failed","Succeeded":false,"Error":"Access is denied. (os error 5)","PremiumFallback":false,"BinReady":false}
```

**Source location at `a81f98c`:**
`crates/openefb-server/src/app_repository.rs:208-218`.

The downloader creates its staging directory as a sibling of the frontend
root:

```rust
let work = match root.parent() {
    Some(parent) => parent.join(format!(".efbx-package-{}", unique_suffix())),
    ...
};
std::fs::create_dir_all(&work)
```

For the default root `C:\Program Files\efbX\efbFiles`, the sibling staging
directory is also under protected `Program Files`. The process cannot create
it. The same install succeeds unchanged when `OPENEFB_FRONTEND_ROOT` names a
writable directory, proving that the package, hash, extraction, and record
path are valid. No patch was made.

### F-04: the magnetic-track example mixes two coordinates

**Severity:** low; the implementation and its exact-commit test agree, but the
reverse-engineering example is internally inconsistent.

**Document location at `a81f98c`:**
`docs/reverse-engineering/navigation.md:179-200`, specifically lines 191-198.

The example prints this request coordinate and result:

```text
latitude: 51.4706
longitude: -0.4619
declination: 1.1701
magneticTrack: 88.8299
```

The two requests made during verification produced:

```text
POST /efbx/navigation/magnetictrack
{"legs":[{"latitude":51.4706,"longitude":-0.4619,"altitudeFeet":35000,"date":"2026-06-01","trueTrack":90}]}
=> 200; declination 1.0207; magneticTrack 88.9793

POST /efbx/navigation/magnetictrack
{"legs":[{"latitude":51.4778,"longitude":-0.0015,"altitudeFeet":35000,"date":"2026-06-01","trueTrack":90}]}
=> 200; declination 1.1701; magneticTrack 88.8299
```

The prose at `navigation.md:213-217` and the exact-commit test at
`crates/openefb-server/tests/http.rs:19147-19160` use the second coordinate
with the printed expected values. The example JSON therefore mixes a
coordinate with the value pair produced at the other coordinate. This capture
does not establish which half of the example should be changed. No
documentation patch was made as part of this verification.

## Resolution of the findings

The findings were reviewed against the decompiled original and the assembly.
One defect was fixed in the port, one document was corrected, and two findings
were closed as the behavior of the original itself.

### F-01 is fixed

The original writes the address of the connector into the script of the
frontend as a JSON text:

```csharp
internal static string UploadPickerScript => $"(() => {{\n    if (location.origin !== {JsonConvert.SerializeObject(Program.ConnectorLocalOrigin)}) return;\n ...";
```

`WebServer.cs:3651`. The port replaced the placeholder with the bare address,
which broke the parsing of the script. The port now writes the address as a
JSON text in `crates/openefb-server/src/file_picker.rs`, so the generated
script holds `if (location.origin !== "http://localhost:35810") return;`. The
unit tests of the module check the generated line and the escaping of an
address that carries a quote.

### F-02 is the behavior of the original

The original answers a request for a file of the frontend with the order of
`ServeFileIfExists` (`WebServer.cs:11898`): the environment of the
development, the fallback of the premium apps, the archive of the application
and then the disk. A file that neither the archive nor the disk holds answers
the status `404` with an empty body. The installed `efbFiles/eBrief` holds
only the encrypted `app.bin`, and the frame of the background is in neither
the archive nor the disk, so the original answers the status `404` for
`eBrief/bg.html` in the same way. The finding is a gap of the vendor assets
and not a defect of the port. The order of the lookup is now written down in
`docs/reverse-engineering/http-and-static-delivery.md`.

### F-03 is the behavior of the original

The original creates the folder of the work beside the folder of the frontend
and not in the temporary folder of the operating system:

```csharp
string work = Path.Combine(Path.GetDirectoryName(root), ".efbx-package-" + Guid.NewGuid().ToString("N"));
```

`Program.cs:9236`. The port keeps the same layout, so the process needs the
right to write next to the frontend root. The original `efbX.exe` asks for
those rights in its manifest:

```xml
<requestedExecutionLevel level="requireAdministrator" uiAccess="false" />
```

so the original writes into `C:\Program Files\efbX\efbFiles` without a
failure. A port that runs without the rights of an administrator fails the
installation with the message of the operating system, exactly as the
verification observed. The layout and the rights are now written down in
`docs/reverse-engineering/app-downloads.md`, and the environment variable
`OPENEFB_FRONTEND_ROOT` remains the way to choose a writable folder.

### F-04 is corrected

The prose of `navigation.md` and the test of the connector agree that the
declination of `1.1701` degrees belongs to the leg of Heathrow, so the
example now carries the coordinate of Heathrow, `51.4778,-0.0015`, with the
values that the model answers for it.

## Comparison with the reverse-engineering documents

| Document | Comparison |
| --- | --- |
| `frontend-session-bootstrap.md` | Token shape, script injection, HTML cache headers, and access denial behavior match. The generated picker script is invalid (F-01). |
| `http-and-static-delivery.md` | Root headers, archive delivery, and byte ranges work. The requested eBrief background asset is absent (F-02). |
| `boot-adjacent-routes.md` | `/efbx/apps/catalogue` matches the store proxy, stream, retirement filter, and no-store behavior. |
| `app-downloads.md` | `202`, status polling, repository URL, `X-efbX-App`, published folder hash, extraction, and install record match when the root is writable. The default protected root fails (F-03). |
| `navigation.md` | Grid MORA, wind, and all Lido routes match the documented success and failure contracts. The magnetic-track values match the prose and exact-commit test, but the example JSON at `navigation.md:191-198` prints `51.4706,-0.4619` with the values for `51.4778,-0.0015`. |
| `local-routes.md` | Picker, profile image, live activity, and memory diagnostics match the exercised paths. |
| `scenery.md` | The response shape and scan-skip behavior match; the environment contained no packages to scan. |
| `identity.md` | Profile-image refusals match. A successful upload was deliberately not sent because it would change the account. |
| `flight-connections.md` | Local validation and upstream relay match; the upstream itself was unavailable. |
| `origins.md` | Both original and environment-overridden origins work at runtime. |
| `route-inventory.md` | `/efbx/apps/catalogue` is present; `/efbx/apps/store` is absent and is denied as an unregistered page. |

## Behavior not exercised

The following paths remain unexercised or only partly exercised:

- a successful profile-image upload, because it would modify the account;
- a successful picker selection and native Windows dialog, because the
  injected frontend helper is currently invalid (F-01);
- a successful live-activity registration, because it would register an
  external push target;
- a successful order `POST` against the original order service, because it
  would change the order of the real account; the environment-selected order
  service was exercised successfully with the mock;
- a successful flight-connections response, because the upstream returned
  `503 connections_unavailable`;
- scenery containing real simulator packages, because no simulator package tree
  was present;
- a fresh installation into the default `Program Files` tree, because the
  unelevated process was refused write access (F-03);
- side-by-side runtime execution of the original .NET connector, so the
  `404` background asset cannot be classified as original-compatible or
  port-specific;
- routes outside the requested functional scope.

Unauthenticated direct upstream responses were reachability and method checks
only. They were not counted as valid account-flow success.

## Conclusion

At `a81f98c`, the port builds, starts the unchanged frontend, restores an
existing account session, serves the original frontend and APIs, proxies the
App Store, downloads and verifies `JTLLQGL`, installs it into a writable
frontend root, and exercises environment-selected origins. The magnetic-track,
grid MORA, winds, Lido, scenery, profile-image, picker, live-activity, memory,
and flight-connections behaviors match the reverse-engineering contracts for
the paths exercised.

Four issues remain: an invalid generated picker script (F-01), a missing
eBrief background asset (F-02), inability to stage an installation under the
default protected frontend root without a writable override or elevated
permission (F-03), and the mismatched magnetic-track coordinate in the
reverse-engineering example (F-04). No Rust fix, documentation fix, or
porting-progress update was made as part of this verification.
