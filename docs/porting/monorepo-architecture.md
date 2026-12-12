# OpenEFB monorepo architecture

This is the Rust/GPUI port workspace. The crate seams mirror the original
efbX architecture rather than placing the connector, desktop shell, and
simulator integrations in one monolithic binary.

The frontend strategy is deliberately different from a conventional native
rewrite: **GPUI hosts the unchanged efbX web UI in WebView2**. Native GPUI
controls are limited to the desktop shell itself. This preserves the original
frontend's behavior and allows the connector to keep serving other devices on
the same local network.

## Crate layout

```text
crates/
  openefb-core/     shared identity, constants, persistence/process guards
  openefb-server/   local HTTP service, API, static delivery, event streams
  openefb-shell/    GPUI application shell and Windows WebView2 adapter
```

## Current seams

### `openefb-core`

Owns the application identity and process-level single-instance guard. The
Windows implementation uses the original `Local\efbX_SingleInstance` named
mutex so the installed connector and this port cannot concurrently mutate the
same `%APPDATA%\efbX` state.

This crate remains small so persistence, settings, and device-identity modules
can be added without forcing the server or UI layers to depend on one another.

### `openefb-server`

Owns the local service surface. It is the Rust replacement for the original
`HttpListener` connector and currently provides:

- `/openefb/health` — process health/version,
- `/openefb/status` — connector metadata,
- a disk-backed frontend tree with safe path containment, original MIME and
  cache policies, single byte ranges, `416` handling, and `HEAD` support,
- encrypted per-application `app.bin` archives with AES-CBC/PKCS7 decoding,
  case-insensitive ZIP lookup, archive-before-disk precedence, and idle cache
  expiry,
- the original same-origin HTML bootstrap, HMAC application tokens, resource
  cookie, 251-route caller policy, and API denial contract,
- a mutable installed-app catalogue that controls which disk-backed HTML
  documents receive an application-scoped token.

The frontend root is injected through `ServerConfig`, so the server does not
depend on a particular installation location. The desktop shell discovers the
installed `efbFiles` directory and passes it to the server.

The compatibility target is the 251-route `/efbx/...` contract documented in
the reverse-engineering route inventory. The server now enforces that route
and caller policy and injects the frontend bootstrap, but the feature route
handlers and event streams remain to be implemented while keeping the frontend
and API same-origin. The archive key and installed-app catalogue are accepted
through mutable server session boundaries so authentication can rotate them
without restarting the listener.

### `openefb-shell`

Owns the GPUI window and application loop. On Windows it creates a Wry
WebView2 child inside the GPUI-owned HWND. The adapter currently preserves:

- `%LOCALAPPDATA%\efbX\WebView2UserData` as the persistent profile,
- `--allow-running-insecure-content`,
- `--autoplay-policy=no-user-gesture-required`,
- the ` efbX-WebView` suffix on the actual WebView2 user agent,
- physical-pixel bounds synchronized with the GPUI viewport,
- splash visibility until the first page load finishes,
- explicit WebView disposal before GPUI destroys its parent HWND.

The WebView adapter is deliberately isolated from the connector and simulator
code. If GPUI later proves unsuitable on Windows, an egui, Slint, or native
Win32 host can replace this adapter without changing the HTTP/API contract.

## Deliberate non-goals for this first slice

- No replacement of the original web UI with native GPUI modules.
- No SimConnect integration yet.
- No aircraft profiles yet.
- No feature API route handlers yet.
- No authentication/update flow yet.

These are intentionally deferred until the shell/server seam is stable, so
simulator and aircraft behavior can be added behind clear seams rather than
being folded into the UI process early.
