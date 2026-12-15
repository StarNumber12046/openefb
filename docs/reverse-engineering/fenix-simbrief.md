# The plan of SimBrief and its import into the Fenix aircraft

The connector of efbX downloads the plan of the pilot from SimBrief, keeps it
in its own cache and imports it into the electronic flight bag of the Fenix
aircraft. The frontend of efbX asks the connector for the plan, lets the pilot
refresh it and then asks the connector to import it into the aircraft.

The source is the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## The cache of the plan

### `POST /efbx/simbrief/refresh`

The route downloads the plan of the pilot from the service of SimBrief:

```
https://www.simbrief.com/api/xml.fetcher.php?userid|username=<account>[&static_id=<id>][&json=1]
```

The original names the account with `userid` when the account is a number and
with `username` otherwise. The route asks for the plan in both formats at the
same time, the JSON document with `&json=1` and the document of XML without
it, and it tries every request twice with a pause of 500 ms between the two
attempts.

The original refuses the plan when the two documents do not name the same
flight: the identifier of the plan of the JSON document
(`params.request_id`) has to be the identifier of the plan of the document of
XML (`params/request_id`), and both have to be there.

The answers of the route:

| Status | Error | Cause |
| --- | --- | --- |
| 400 | `invalid_json` | the body of the request is not a JSON document |
| 400 | `invalid_reset_loading_state` | the field `reset_loading_state` is not a boolean |
| 400 | `invalid_static_id` | the field `static_id` is not a text of letters, numbers, underscores and hyphens |
| 400 | `simbrief_user_not_configured` | the pilot did not configure an account of SimBrief |
| 502 | `simbrief_invalid_json` | the service of SimBrief did not answer a JSON document |
| 502 | `simbrief_invalid_xml` | the service of SimBrief did not answer a document of XML with a plan |
| 502 | `simbrief_format_plan_mismatch` | the two documents do not name the same flight |
| 502 | `simbrief_request_failed` | the service of SimBrief refused the request |
| 504 | `simbrief_request_timeout` | the service of SimBrief did not answer in time |

A refusal of the service of SimBrief carries the status of the service in the
field `upstreamStatus`. The answer of a successful refresh names the account
of the pilot, the kind of the lookup, the static plan, the identifier of the
plan and the moment of the download:

```json
{
  "success": true,
  "simBriefUser": "pilot",
  "lookupType": "username",
  "static_id": null,
  "requestId": "plan-42",
  "fetchedAtUtc": "2026-12-15T10:11:12Z"
}
```

### `GET /efbx/simbrief` and `GET /efbx/simbrief/json`

The route answers the plan of the cache as it was downloaded, with two headers
that name the moment of the download and the account of the pilot:
`X-efbX-SimBrief-Fetched-At` and `X-efbX-SimBrief-User`. Without a plan in
the cache the route answers 404 `simbrief_plan_not_cached`.

### `GET /efbx/simbrief/xml`

The route answers the document of XML of the cache with the same two headers.
Without a plan in the cache the route answers 404 with a document of XML that
names the failure:

```xml
<?xml version="1.0" encoding="utf-8"?><error><code>simbrief_plan_not_cached</code>...</error>
```

### `GET /efbx/simbrief/request-id`

The route answers the identifier of the plan of the cache, the moment of its
download and the notifications of the connector:

```json
{
  "success": true,
  "cached": true,
  "requestId": "plan-42",
  "fetchedAtUtc": "2026-12-15T10:11:12Z",
  "Notifications": {}
}
```

### The account of the pilot

The account of SimBrief comes from the settings of the pilot. The connector
reads `Settings.json` of the application, takes the field
`root.loggedInUserID` as the identifier of the account and then reads the
field `<id>.index.simbriefID` of the same document as the account of SimBrief.

## The import into the Fenix aircraft

### `POST /efbx/fenix/simbrief/apply` and `POST /efbx/fenix/simbrief/import`

Both routes answer the same contract. The original registers them for the
method `POST` only, so its access policy refuses every other method with 403
`access_denied` before the route sees it. The route itself answers 405
`post_required` when the policy only audits the request.

The route refuses a request of another origin with 403 `cross_origin_denied`.
The original compares the header `Origin` with the authority of the address of
the request, and the access layer of the connector refuses every request of
another origin with 403 `access_denied` and the header
`X-EFBX-Access-Error: cross_origin` before the route sees it.

The route refuses an aircraft that is not a Fenix aircraft with 409
`fenix_not_detected`. The original asks the route of the payload of the
aircraft, which the profile of the aircraft names, and compares it with
`fenix_graphql`.

The route refuses a request without a plan in the cache with 409
`no_cached_simbrief_plan`. The original runs one import at a time and refuses
a second one with 409 `fenix_import_in_progress`.

The route refuses a pilot without an account of SimBrief with 409
`simbrief_user_not_configured`, and it refuses a plan that belongs to another
account with 409 `simbrief_cache_account_mismatch`.

### The steps of the import

1. The original names the account of SimBrief in the settings of the electronic
   flight bag of the aircraft with the mutation `SetSetting` and the field
   `simbrief_id`. It refuses the import when the aircraft does not confirm the
   account with the field `success`.
2. The original waits 1500 ms for the account to settle in the aircraft.
3. The original reads the identifier of the plan and the number of its
   passengers from the plan, then reads the booking of the cabin of the
   aircraft with the query of the fields `fenix.efb.ui.appliedSimbriefPlanId`
   and `fenix.efb.passengers.booked.string`.
4. The original reads the capacity of the cabin of the aircraft with the query
   `EfbxPassengerCapacity`, which adds the capacities of the four zones of the
   cabin. It refuses an aircraft that does not report a capacity between one
   and three hundred passengers.
5. The original clears the marker of the plan when the aircraft already names
   the plan of SimBrief but its booking does not match the plan. The marker is
   the field `fenix.efb.ui.appliedSimbriefPlanId`, and it is written with the
   mutation `writeString`.
6. The original imports the plan into the electronic flight bag of the
   aircraft when the cabin does not already hold the booking of the plan. It
   opens the electronic flight bag in a hidden window of WebView2 and clicks
   the control of the import. When the cabin already holds the booking, the
   original applies the planning of the plan without the hidden window.
7. The original waits until the cabin of the aircraft holds the booking of the
   plan and then answers the result.

### The hidden electronic flight bag

The original runs the hidden window on its own thread with the apartment of
COM of a single thread, because the window of WebView2 belongs to the thread
that created it. The window has no border and keeps the profile of the
browser in `%LOCALAPPDATA%\efbX\FenixNativeImportWebView`.

The window opens `http://127.0.0.1:8083/#/efb/fenix` and refuses every
navigation to another address, every new window and every permission of the
page. The original also disables the dialogs of the scripts of the page.

The original reads the type of the aircraft with the field
`fenix.efb.aircraft.type` and refuses the import when the aircraft is not an
A319, an A320 or an A321.

The script of the import runs every 250 ms until the control of the import was
clicked or until the deadline of 90 seconds expired:

- it dismisses the announcement of the aircraft when the page shows one,
- it waits until the page of the electronic flight bag names the aircraft and
  until that page stayed the same for one second,
- it clicks the control that reads `tap to import from simbrief` or
  `reimport from simbrief`,
- it refuses to run when the page changed its origin.

The original clicks the control of the import again at 10 s, 25 s and 45 s
when the aircraft did not apply the plan of SimBrief in the meantime. It reads
the marker of the plan before every attempt.

### The booking of the cabin

The original reads the booking of the cabin every 250 ms with the query of the
fields `fenix.efb.ui.appliedSimbriefPlanId`,
`fenix.efb.ui.plannedPassengerCount` and
`fenix.efb.passengers.booked.string`.

The booking is ready when

- the number of the seats of the cabin is the capacity of the aircraft,
- every seat is either `true` or `false`,
- the number of the booked seats is the number of the passengers of the plan,
- the marker of the plan names the plan of SimBrief, and
- the number of the planned passengers of the aircraft is the number of the
  passengers of the plan.

The booking has to stay unchanged for one second. The original refuses the
import when the aircraft changed or when the plan of SimBrief changed while it
waited for the booking.

### The values of the plan

The original reads the values of the plan from the document of SimBrief:

| Value | Field |
| --- | --- |
| the identifier of the plan | `params.request_id` |
| the number of the passengers | `weights.pax_count_actual`, `weights.pax_count` or `general.passengers` |
| the amount of the cargo | `weights.cargo` |
| the amount of the fuel of the ramp | `fuel.plan_ramp` |
| the unit of the weights | `params.units` |

The original refuses a plan without an identifier, without a number of
passengers or without an amount of cargo or fuel, a plan that asks for more
passengers than the cabin of the aircraft holds and a plan that asks for a
number of passengers that is not a whole number. The number of the passengers
has to be between 0 and 500.

The original scales the weights of the plan with the factor `0.45359237` when
the unit of the plan is `lbs`, `lb` or `pounds`, and it rounds the amount of
the cargo and the amount of the fuel with the rule of .NET, which resolves a
midpoint towards the even neighbour.

### The answers of the route

The answer of a successful import:

```json
{
  "success": true,
  "accepted": true,
  "completed": true,
  "mode": "fenix_v3_native_verified",
  "requestId": "plan-42",
  "pax": 4,
  "cargoKg": 1200,
  "fuelKg": 9500,
  "verified": true
}
```

The failures of the route:

| Status | Error | Cause |
| --- | --- | --- |
| 405 | `post_required` | the request did not use the method `POST` |
| 403 | `cross_origin_denied` | the request came from another origin |
| 409 | `fenix_not_detected` | the aircraft is not a Fenix aircraft |
| 409 | `no_cached_simbrief_plan` | the cache of the connector holds no plan |
| 409 | `fenix_import_in_progress` | another import is running |
| 409 | `simbrief_user_not_configured` | the pilot did not configure an account of SimBrief |
| 409 | `simbrief_cache_account_mismatch` | the plan of the cache belongs to another account |
| 502 | `fenix_planning_apply_failed` | the aircraft refused the planning of the plan |
| 504 | `fenix_import_timeout` | the hidden electronic flight bag did not become ready |

The answer of a failure names the field `nativeAccepted`, which tells the
frontend whether the hidden electronic flight bag of the aircraft already
accepted the import.

## The port

The port keeps the cache of the plan in `crates/openefb-server/src/simbrief.rs`
and the route of the import in
`crates/openefb-server/src/fenix_simbrief.rs`. The hidden electronic flight bag
of the aircraft lives behind the seam of `crates/openefb-server/src/fenix_efb.rs`,
which the tests replace with a double. The driver of the window on Windows
lives in `crates/openefb-server/src/fenix_efb/windows_driver.rs` and uses the
same `wry` and `webview2-com` crates as the shell of the port.

The account of SimBrief and the plan of SimBrief do not need the backend of
efbX, so both routes work without it. The import of the plan into the
electronic flight bag of the Fenix aircraft needs the GraphQL service of the
aircraft, which the simulator of the Fenix aircraft runs on the loopback
interface.
