# efbX frontend session bootstrap and API access

The installed connector does not expose its connector APIs directly to the web
frontend. It injects a small bootstrap script into the HTML that establishes a
same-origin session for API calls, then applies a second access policy to every
connector API request.

These notes describe the behavior recovered from the installed
`ConnectorApiAccess.cs`, `EndpointAccessPolicy.cs`, and the embedded
`efbX.ConnectorApiBootstrap.js` resource.

## HTML injection

The original connector injects HTML only when it knows the application that
owns the page:

- the shell `index.html` uses the caller `shell`,
- an installed application's HTML uses its lower-case folder name,
- the internal callers `connector`, `resources`, and `unknown` are not
  modified.

The script is inserted immediately after the opening `<head>` tag. If the
document has no `<head>` tag, it is inserted after whichever appears first,
the opening `<html>` tag or the doctype. A document with neither receives the
script at byte zero. The original uses .NET's replacement UTF-8 decoder, so
malformed byte sequences are replaced rather than rejecting the document.

The injected element is:

```html
<script data-efbx-api-bootstrap>...</script>
```

The embedded script is copied byte-for-byte in
`crates/openefb-server/src/connector_api_bootstrap.js`. It intercepts `fetch`
and `XMLHttpRequest` calls whose same-origin paths begin with `/efbx`,
`/oauth`, `/aircraft`, `/scenery`, `/simdata`, `/gsx`, `/ini`, or `/tfdi`, or
whose path is `/auth`. The exception is `/efbx/windy/embed`, which
intentionally uses the resource cookie without an application header.

## Token format

The connector creates a random 32-byte boot secret when its process starts.
The secret and all derived tokens exist only in memory.

A token for caller `C` is:

```text
C + "." + uppercase_hex(HMAC-SHA256(boot_secret, account + "\n" + lowercase(C)))
```

The account is initially the literal `signed-out`. A verified account can be
bound once; changing to a different account requires a process restart.
Caller names are limited to 1–200 ASCII characters matching
`[a-z0-9_-]`. The complete token is limited to 265 bytes and carries 64
uppercase hexadecimal characters after its final dot.

The resource cookie uses the same format with caller `resources`:

```text
Set-Cookie: EFBX-Resources=resources.<mac>; Path=/; HttpOnly; SameSite=Strict
```

## HTML response headers

Injected HTML receives these headers:

```text
Cache-Control: no-store, no-cache, must-revalidate, max-age=0
Pragma: no-cache
Expires: 0
Referrer-Policy: same-origin
Set-Cookie: EFBX-Resources=<resource-token>; Path=/; HttpOnly; SameSite=Strict
```

The shell HTML does not receive `X-efbX-Cache-Mode`. Archived application HTML
first receives the normal static cache classification and then has its cache,
pragma, and expiry values replaced by the list above, so its
`X-efbX-Cache-Mode` value remains present.

## API request evaluation

The original connector checks API paths before dispatching a route. Its
evaluation order is significant:

1. Non-API paths and `OPTIONS` requests are allowed.
2. Loopback `GET`/`HEAD /efbx/diagnostics/memory` is allowed as an internal
   connector request.
3. `/oauth/callback`, `/oauth/close`, and `/efbx/admin/macent` are allowed.
4. Public SimBrief `GET`/`HEAD` responses at `/efbx/simbrief/json` and
   `/efbx/simbrief/xml` are allowed.
5. A non-empty cross-origin `Origin` header is denied.
6. A private-network or loopback `GET`/`HEAD` with exactly one `dev=1` query
   parameter is allowed when the shell may use that route.
7. `POST /efbx/dev/flights/taxi-in` is a public development endpoint.
8. A bare loopback `POST /efbx/vpilot/message` is the vPilot bridge
   compatibility path.
9. The legacy iOS and Android native user agents receive their documented
   compatibility exceptions.
10. A request with `X-EFBX-Access` must present a valid, non-resource token.
    The internal `connector` token is accepted only from loopback.
11. A request without the application header must be a `GET` or `HEAD` to a
    resource route, must carry the current `EFBX-Resources` cookie, and must
    have a same-origin referring application page. Map-worker routes have a
    narrowly defined fallback.
12. API navigation is denied, and the caller must be permitted for the exact
    method and route by `EndpointAccessPolicy`.

A denied request returns HTTP 403 with:

```text
Cache-Control: no-store
X-EFBX-Access-Error: <reason>
Content-Type: application/json; charset=utf-8

{"success":false,"error":"access_denied"}
```

The bootstrap script watches for the `expired_or_invalid_token` reason and
reloads the page once after the connector has restarted.

Setting `EFBX_API_ACCESS_MODE=audit` preserves the original diagnostic mode:
normally denied requests are allowed, except requests under `/efbx/raven/`,
which are still denied.

## Route and caller policy

`EndpointAccessPolicy` contains 251 registered method/path entries: 135
`GET`, 115 `POST`, and one `DELETE`. A trailing `*` is a path-prefix
wildcard. The shell and internal connector callers may use any registered
route. Other callers are limited to a small shared-route list and their
application-specific rules.

The complete inventory is in `docs/reverse-engineering/route-inventory.md`.
The Rust implementation retains the original route table in
`crates/openefb-server/src/endpoint_routes.txt` and has a test that checks the
route and method counts.

## Installed-app catalogue

The original connector does not infer application identity from the presence
of a top-level directory. `AppPrograms.Items` is populated from the
authenticated application catalogue, keyed by application ID, and each item
contains a `FolderName`.

For disk-backed HTML, the original checks the first path segment against the
catalogue's folder names. Only a matching folder receives an application
bootstrap token; the shell `index.html` always uses the `shell` caller.
Archived application HTML is handled by its archive folder and receives that
folder's token directly.

The Rust server exposes this boundary through
`ServerHandle::set_app_catalogue`. Authentication can replace the catalogue
when the validated session changes, and `clear_app_catalogue` removes it.
Until that authenticated catalogue is loaded, arbitrary top-level folders do
not become applications.

## Rust implementation status

The Rust server now:

- injects the bootstrap into shell, catalogue-backed disk application, and
  archived application HTML,
- reproduces the cache, pragma, expiry, referrer-policy, and resource-cookie
  headers,
- creates and validates the original HMAC token format,
- evaluates the original API access order and denial response,
- retains all 251 registered routes and the per-application caller rules,
- distinguishes the shell, application, resource-cookie, map-worker, and
  internal connector callers.

The route handlers themselves are not yet implemented. Account restoration,
the refresh-token flow, the authenticated application catalogue and the
VATSIM OAuth callback are implemented; see
[Account session, device identity and VATSIM OAuth](account-session-and-oauth.md).
The remaining feature routes remain follow-up work, and the page of the
subscription of the premium apps is implemented; see
[The page of the subscription of the premium apps](premium-subscription.md).
