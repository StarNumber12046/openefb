# OpenEFB backend specification

This document specifies the server-side backend of the OpenEFB port. It
defines the compatibility contract, runtime architecture, module interfaces,
state ownership, security and persistence rules, reliability requirements,
test strategy, and implementation order.

It is a living specification. The implementation roadmap remains the source
of truth for progress; the reverse-engineering documents remain the source of
truth for observed efbX behavior.

## Status

- Status: active
- Last verified against the repository: 2026-12-13
- Compatibility target: the installed efbX connector and the unchanged efbX
  frontend
- Primary implementation: `crates/openefb-server`
- Simulator adapter: `crates/openefb-simconnect`

The current implementation already covers the frontend delivery, session
bootstrap, shared persistence, account restore and OAuth, airport and
navigation data, simulator telemetry, installed-aircraft discovery,
aircraft-profile loading, fuel, payload, door, and ground-equipment routes.
GSX orchestration is implemented as well. The update lifecycle, vPilot
bridge, and remaining feature-parity routes are specified below but are not
complete.

| Capability | State | Notes |
|---|---|---|
| Frontend delivery and archives | implemented | disk, encrypted archive, MIME, cache, range, and bootstrap behavior |
| Access policy | implemented | 251-route inventory, caller rules, tokens, cookie, and audit mode |
| Shared persistence | implemented | settings repair/history, simulator data, and private store |
| Account and OAuth | implemented | restore, refresh, device identity, catalogue, and PKCE flow |
| Airports and navigation | implemented | airport lookup, AIRAC cache, nearest lookup, and nav pack |
| Simulator session | implemented | native adapter, telemetry, recovery, health, and reconnect |
| Installed aircraft and profiles | implemented | package scan and schema-v2 profile catalogue |
| Fuel, payload, doors, and equipment | implemented with adapter gaps | generic and several aircraft adapters exist; PMDG CDU and iFly EFB work remain |
| GSX orchestration | implemented | Remote API v2 session, command gate, state, refueling worker, timeout, restart, and departure progress |
| Update and launcher lifecycle | not started | version reporting exists; installer coordination does not |
| vPilot bridge | not started | inbound compatibility and event-stream routes remain |
| Feature parity | not started | logbook, charts, manuals, weather, performance, screenshots, and briefing remain |

## Normative language and source precedence

The words **must**, **must not**, **should**, and **may** in this document are
normative.

When two sources disagree, use this precedence:

1. The reverse-engineering documents and their cited installed-connector
   behavior define the compatibility contract.
2. The route inventory defines the registered HTTP surface.
3. The Rust implementation defines the current port behavior.
4. The implementation roadmap defines delivery order and completion.

A deliberate compatibility difference must be recorded in this document and
covered by a test. A difference that is not recorded is a defect, even when
it appears safer or cleaner.

## 1. Purpose and scope

### 1.1 Goals

The backend must:

- serve the unchanged efbX frontend and its connector API from one local
  origin;
- preserve the HTTP, header, status-code, and payload behavior expected by
  the installed frontend and by existing local clients;
- restore, refresh, and expose the efbX account session without leaking
  credentials;
- read simulator state through SimConnect and expose the original telemetry
  contract;
- perform fuel, payload, door, ground-equipment, and GSX operations only when
  the current aircraft and simulator state make those operations safe;
- keep user settings and account data compatible with the installed efbX
  application while allowing external edits;
- continue serving other devices on the local network with the same access
  policy as the original connector;
- degrade predictably when the simulator, GSX, the network, the cloud backend,
  or a local data file is unavailable.

### 1.2 Non-goals

The backend does not:

- replace the proprietary frontend with native GPUI controls;
- own or redistribute proprietary efbX frontend and application payloads;
- redesign the `/efbx/...` interface for a new client;
- become a cloud service or introduce a database;
- silently change the default bind address, route names, response semantics,
  or persistence locations;
- implement the Windows installer, elevation flow, or update coordinator in
  the same module as the request handlers.

## 2. Compatibility contract

### 2.1 Transport and origin

The connector must listen on TCP port `35810`. The compatibility default is
all interfaces, equivalent to `http://*:35810/`, because other devices use
the connector as a local-network server.

The desktop WebView must use `http://localhost:35810`. This keeps the
frontend and API same-origin. A future configuration may narrow the bind
address for a hardened deployment, but it must not silently change the
default behavior of the port.

The connector must also recognize:

- `http://localhost:35810` as the local origin;
- `http://127.0.0.1:35810` as the loopback origin.

### 2.2 Route inventory

The backend must retain the 251 method/path entries documented in
`docs/reverse-engineering/route-inventory.md`:

- 135 `GET` entries;
- 115 `POST` entries;
- one `DELETE` entry.

A trailing `*` is a policy wildcard, not a literal path component. Legacy
aliases remain valid when they are present in the original inventory.

Every route must have an explicit disposition:

- implemented natively;
- delegated to a local integration;
- retained as a compatibility alias;
- intentionally deferred, with the frontend consequence recorded.

A route registered in the policy but lacking a handler must not fall through
to an unrelated static file or operation. During development it may return a
stable not-implemented response; a production-compatible route must reproduce
the original behavior.

### 2.3 Dispatch rules

Route dispatch must follow these rules:

1. API paths are recognized case-insensitively, as in the original connector.
2. `OPTIONS` requests are allowed and answered with the original cross-origin
   headers and an empty body.
3. A `POST` to an unknown path reports an unknown endpoint. It must not be
   served from the frontend tree.
4. Other unmatched `GET` and `HEAD` requests may be resolved against the
   frontend tree.
5. Access evaluation happens before feature dispatch.
6. The order of the access-policy exceptions is significant and must remain
   the order documented in
   `docs/reverse-engineering/frontend-session-bootstrap.md`.

### 2.4 Response compatibility

For an implemented compatibility route, the backend must preserve:

- the HTTP status;
- the response body and JSON property names;
- relevant `Content-Type` and `Cache-Control` behavior;
- accepted request aliases;
- synchronous versus accepted-and-background behavior.

The backend must not impose one global JSON envelope on compatibility
routes. Existing routes use several response shapes, including the access
denial body:

```json
{"success":false,"error":"access_denied"}
```

A route-specific error body is part of the interface. New diagnostic routes
under `/openefb/...` may use a consistent internal shape because the unchanged
frontend does not consume them.

### 2.5 Frontend session bootstrap

The backend must reproduce the original bootstrap contract:

- inject the bootstrap script into shell and authenticated application HTML;
- use caller `shell` for the startup document;
- use the lower-case application folder as the caller for an installed
  application;
- leave internal callers `connector`, `resources`, and `unknown` unchanged;
- insert the script immediately after `<head>`, with the documented fallback
  positions;
- issue the `EFBX-Resources` cookie with `HttpOnly` and `SameSite=Strict`;
- use in-memory HMAC tokens with the original format;
- bind at most one account for the lifetime of the process;
- reload or deny access in the same situations as the original after the
  process restarts.

The boot secret, derived tokens, and archive key must remain in memory. They
must not be written to the repository, logs, or diagnostics output.

### 2.6 Extension surface

`/openefb/health` and `/openefb/status` are OpenEFB extensions. Extensions
must:

- live outside the `/efbx/...` compatibility namespace;
- be read-only unless explicitly documented;
- expose no credentials, raw tokens, local file contents, or unrestricted
  simulator state;
- preserve additive changes to existing extension payloads.

## 3. Runtime architecture

### 3.1 Process topology

```text
                         Windows user machine
┌──────────────────────────────────────────────────────────────────────┐
│                                                                      │
│  openefb-shell                                                       │
│  ├─ GPUI window                                                     │
│  ├─ WebView2 ───────────────┐                                      │
│  └─ openefb-server           │                                      │
│       ├─ HTTP/WS/SSE :35810  │                                      │
│       ├─ account/session     │                                      │
│       ├─ persistence          │                                      │
│       ├─ simulator state      │                                      │
│       └─ aircraft/GSX state   │                                      │
│                              ▼                                      │
│                 unchanged efbX frontend                             │
│                                                                      │
│  openefb-simconnect ───────► Microsoft Flight Simulator              │
│  GSX adapter ──────────────► Couatl Remote API v2 (WebSocket)       │
│  Fenix adapter ────────────► Fenix GraphQL on localhost:8083         │
│  account adapter ──────────► api2.efbx.io / efbx.io                 │
│                                                                      │
│  other LAN clients ─────────────────────────────────────────────┐    │
│                                                                  ▼    │
│                                                       openefb-server  │
└──────────────────────────────────────────────────────────────────────┘
```

The backend is embedded in the OpenEFB shell process today. Its interface must
remain independent of GPUI so that the HTTP backend can be hosted or tested
without a window.

### 3.2 Crate responsibilities

| Crate | Responsibility | Must not own |
|---|---|---|
| `openefb-core` | application identity, version, single-instance guard | HTTP or simulator behavior |
| `openefb-server` | HTTP surface, policy, persistence, account, aircraft, GSX, lifecycle orchestration | native GPUI behavior |
| `openefb-simconnect` | native SimConnect transport, data definitions, telemetry decoding, connection lifecycle | frontend or route policy |
| `openefb-shell` | window, WebView2, startup composition, shutdown | simulator protocol details |

`openefb-appbin` is a build and inspection tool for the proprietary archive
format. It is not a runtime dependency of the backend.

### 3.3 Request lifecycle

Every request must pass through these stages:

1. **Transport**: Axum receives the request and exposes the peer address.
2. **CORS**: the original cross-origin headers are applied.
3. **Access policy**: the request is classified and, when required, its
   `X-EFBX-Access` token, resource cookie, origin, caller, and method/path
   permission are validated.
4. **Dispatch**: the normalized path selects a route or static delivery.
5. **Capability module**: the route invokes one backend module.
6. **Response**: the module returns the compatibility response; the server
   applies only generic transport behavior.

A route handler must not reimplement token parsing, path normalization, or
caller authorization. Those belong to the access-policy module.

### 3.4 Composition interface

The shell composes the backend through a small interface:

- start with a bind address, application identity, and optional frontend root;
- apply a restored account session and application catalogue;
- select local persistence roots;
- start deferred discovery work such as airport and aircraft scans;
- start the simulator adapter when available;
- request graceful shutdown.

Configuration must be injected. The backend must not discover the frontend,
settings root, account service, or simulator library in more than one module.
Test seams are valid when they replace an external dependency or isolate
native code; they are not justified merely to avoid passing a value.

## 4. Backend module map

The backend is organized as deep modules. A module exposes the smallest
interface that callers need, while keeping protocol details, validation,
state transitions, and compatibility behavior inside its implementation.

### 4.1 Frontend delivery

**Interface**

- resolve and serve a frontend document or resource;
- install or clear the archive decryption key;
- install, replace, or clear the authenticated application catalogue;
- discover local applications that are not in the account catalogue.

**Responsibilities**

- contain every request path to the configured frontend root;
- select encrypted `app.bin` content before disk content for an authenticated
  application;
- decode AES-CBC/PKCS7 archives and resolve ZIP entries case-insensitively;
- apply the original MIME, cache, byte-range, and `HEAD` behavior;
- inject HTML only for the shell and catalogue-backed applications;
- cache decoded archives in memory and expire idle entries.

**Invariants**

- an archive key change invalidates every decoded archive;
- a path that escapes the frontend root is never served;
- archive lookup is case-insensitive but output bytes are unchanged;
- the shell can start with a development frontend when no proprietary tree is
  installed.

**Failure modes**

- missing frontend root: serve the development placeholder;
- unreadable or malformed archive: report the archive failure without
  replacing it with an arbitrary disk file;
- invalid key: reject the key update and retain the previous valid state.

### 4.2 Access policy

**Interface**

- evaluate a request and return allow or deny with a stable reason;
- create and validate caller tokens;
- expose the bound account and current resource cookie;
- support the diagnostic audit mode.

**Responsibilities**

- retain the 251-entry route and caller policy;
- implement the original evaluation order;
- distinguish shell, application, resource, connector, native-client, and
  development callers;
- answer denied requests with the original status, headers, and body.

**Invariants**

- the internal `connector` token is accepted only from loopback;
- a resource token cannot authorize a mutating API request;
- account binding cannot change during the process lifetime;
- the audit mode never permits the Raven routes.

### 4.3 Settings and private persistence

**Interface**

- read and write the shared settings document;
- read and write simulator data cache;
- read and write an account-owned private application store;
- publish settings changes through `GET /efbx/settings/events`;
- read optional consent and account-owned integration files.

**Responsibilities**

- preserve the original `Settings.json` shape and key order;
- remove credentials from the client-safe settings response;
- preserve the original account, device, VATSIM, and application data;
- recover safely from malformed or externally edited files;
- maintain backups, hourly history, and corrupt-file evidence.

**Invariants**

- credentials remain server-side;
- a client write cannot inject or overwrite refresh credentials;
- unknown existing settings survive a read/write cycle;
- every replacement of `Settings.json` is atomic.

### 4.4 Account and application session

**Interface**

- restore and validate a stored efbX session;
- refresh an invalid session once per startup;
- resolve the account stream and catalogue;
- bind a verified session to the running backend;
- expose the verified session or a stable failure reason.

**Responsibilities**

- validate the device identity;
- perform the efbX cloud validation and refresh requests;
- install the archive key and account catalogue atomically from the caller's
  perspective;
- separate the efbX account from the VATSIM connection.

**Invariants**

- a different account cannot replace the bound account without a process
  restart;
- a device mismatch fails validation;
- a temporary refresh token is consumed once and never promoted accidentally;
- a failed cloud request is not treated as a rejected credentials response.

### 4.5 VATSIM OAuth

**Interface**

- create a PKCE login request;
- validate and complete the callback;
- close the OAuth flow;
- read and write the account-owned VATSIM connection.

**Responsibilities**

- compare OAuth state case-sensitively;
- bind the stored VATSIM connection to the efbX account that owns it;
- avoid logging authorization codes, access tokens, or refresh tokens.

### 4.6 Simulator session

**Interface**

- start and stop the simulator adapter;
- publish the latest telemetry snapshot;
- report connection and recovery health;
- request a manual reconnect;
- submit aircraft writes to the thread that owns the SimConnect session.

**Responsibilities**

- bind `SimConnect.dll` at run time;
- preserve the native data-definition order;
- implement the original connection, retry, staleness, and recovery rules;
- map raw samples onto the published telemetry;
- ignore callbacks from an obsolete session.

**Invariants**

- telemetry snapshots are immutable to readers;
- the simulator process may be absent without failing backend startup;
- one SimConnect session owns all simulator writes at a time;
- the published snapshot and the operation-ready session refer to the same
  simulator session.

### 4.7 Aircraft context

**Interface**

- discover installed simulator packages and aircraft;
- load `AircraftProfiles.json`;
- resolve the loaded aircraft's folder, title, and profile routes;
- report the current aircraft identity.

**Responsibilities**

- scan simulator package folders asynchronously;
- match the first compatible profile, case-insensitively;
- validate schema version 2 and every referenced route;
- retain generic fuel and payload fallbacks.

**Invariants**

- an invalid profile file never replaces the last valid catalogue;
- the identity used by a write includes both the exact aircraft title and the
  case-insensitive aircraft folder;
- discovery failures do not block unrelated routes.

### 4.8 Aircraft operations

**Interface**

- inspect fuel tanks and payload stations;
- set fuel levels;
- set payload station weights;
- set a door state;
- release supported external equipment;
- set the ground-power state.

**Responsibilities**

- validate the request and the current aircraft;
- calculate fuel distribution and payload distribution according to the
  original rules;
- enforce the safety gates for aircraft reset and other writes;
- select the adapter named by the aircraft profile;
- report partial failures explicitly.

**Invariants**

- writes require a fresh, matching aircraft that is on the ground;
- a reset refuses to run with an unknown or running engine;
- the same door cannot have two operations in flight;
- payload writes use kilograms and fuel writes use the profile's delivery
  method;
- commands that are accepted asynchronously are not reported as completed
  before their background operation finishes.

### 4.9 GSX orchestration

**Interface**

- maintain the Remote API v2 session with Couatl;
- submit commands and correlate their answers;
- expose state, menu, stands, operator logos, and departure state;
- manage a refueling job, timeout health, and Couatl restart requests;
- cancel a GSX order or refueling job.

**Responsibilities**

- connect to the configured Couatl WebSocket port;
- apply JSON-pointer snapshot patches;
- accept the original result-frame variants;
- expose the original PascalCase command result shape;
- serialize incompatible GSX operations;
- prevent concurrent Couatl restarts;
- recover from a stalled GSX operation according to the timeout policy.

**Invariants**

- one GSX session owns its command correlation table;
- a command answer is delivered only to the matching command identifier;
- a failed or disconnected GSX session cannot report a command as sent;
- refueling state survives route requests but not a process restart;
- a Couatl restart is single-flight.

### 4.10 Navigation and airports

**Interface**

- publish the airport lookup;
- load and refresh the airport cache;
- answer nearest-airport lookup;
- serve navigation pack assets with range support.

**Responsibilities**

- load the cached airport dataset without blocking the listener;
- apply AIRAC cycle and identifier rules;
- decrypt and serve the navigation pack;
- report data-not-ready conditions explicitly.

### 4.11 Version, update, and launcher lifecycle

**Interface**

- report the installed application and entitled account versions;
- compare the installed version with the backend version response;
- select the public, beta, alpha, or development stream;
- coordinate an update without executing installer logic in a request handler.

**Responsibilities**

- keep the existing `/efbx/version` compatibility response;
- preserve the account's device identity during a version check;
- separate version discovery from installation;
- run elevation and installer handoff in a dedicated update coordinator;
- make a failed or interrupted update recoverable on the next launch.

The launcher and update coordinator should remain separate processes because
they own elevation, installer lifetime, and relaunch. The request-handling
backend should only expose version and coordination state.

### 4.12 vPilot bridge

**Interface**

- accept the loopback compatibility message at
  `POST /efbx/vpilot/message`;
- publish vPilot events through `GET /efbx/vpilot/events`;
- report bridge health.

**Responsibilities**

- accept radio, private-message, and SELCAL events;
- preserve the original fallback behavior for the bridge process;
- keep the inbound compatibility endpoint restricted to loopback callers;
- avoid retaining personal message content longer than required.

### 4.13 Feature-parity modules

Logbook, charts, manuals, weather, performance, screenshots, and electronic
briefing must follow the same module pattern:

- one module owns the state and persistence of the capability;
- one route family maps the original HTTP contract onto that module;
- external data access is behind an adapter;
- no route handler directly parses an external response or writes a user
  file.

Feature work must reuse the existing account, settings, aircraft, simulator,
and event-stream modules rather than creating a second state model.

## 5. State model

| State | Owner | Lifetime | Persistence |
|---|---|---|---|
| Backend configuration | composition root | process | none |
| Bound efbX account | access-policy module | process | account credentials in settings |
| Verified account session | account module | process until failure | mirrored profile in settings |
| Application catalogue | frontend-delivery module | process | account catalogue fetched from backend; local metadata in archives |
| Boot secret and derived tokens | access-policy module | process | memory only |
| Archive key | frontend-delivery module | process | memory only; returned by account validation |
| Settings document | persistence module | cross-process | `Settings.json` and backups |
| Simulator-data cache | persistence module | cross-process | efbX cache location |
| Private application data | persistence module | cross-process | account-owned directory |
| SimConnect session | simulator module | until simulator exit/recovery | none |
| Telemetry snapshot | simulator module | until replaced/cleared | none |
| Aircraft context | aircraft-context module | until aircraft/profile change | profile file is the source |
| Aircraft operation | aircraft-operations module | one operation | none |
| GSX session and snapshot | GSX module | until Couatl disconnects | none |
| GSX refueling job | GSX module | until completion/abort | none |
| Door/equipment busy state | aircraft-operations module | one operation | none |
| Airport lookup | navigation module | until refreshed | airport cache and AIRAC state |
| Navigation pack | navigation module | process | navigation pack file |
| Installed-aircraft snapshot | aircraft-context module | until rescan | simulator package folders |
| Update state | lifecycle module | launch/update transaction | launcher state files |
| vPilot event | vPilot module | short-lived/event stream | none |

### 5.1 Global invariants

1. A route may read only the state it owns or a published immutable snapshot.
2. A write to the simulator, a user file, or an external integration must not
   hold an async runtime lock while waiting for I/O.
3. A failed operation must leave a well-defined state: no active job, no
   half-written file, and no command presented as successful.
4. Process counters used as command identifiers do not restart at zero.
5. Account-specific state must not be readable by another account.
6. A dependency failure must produce a typed error that a route can map to
   its compatibility response.

## 6. External interfaces

### 6.1 HTTP

The HTTP implementation uses Axum. The compatibility dispatch remains a
single normalized entry point rather than a collection of unrelated routers.
This preserves the original method/path behavior, including the distinction
between an unknown `POST` and static delivery.

The backend must support:

- `GET` and `HEAD` static delivery;
- `GET`, `POST`, and `DELETE` compatibility routes;
- `OPTIONS` preflight;
- byte-range responses for static and navigation assets;
- long-lived server-sent event streams for settings and vPilot events;
- graceful shutdown of active connections.

### 6.2 WebSocket

The backend is a WebSocket client to Couatl's Remote API v2. It is not a
general-purpose WebSocket server in the current target. Any future inbound
WebSocket interface requires its own authentication and route contract.

### 6.3 Outbound HTTP and GraphQL

Outbound integrations must use fixed, configured endpoints:

| Integration | Endpoint | Adapter |
|---|---|---|
| efbX account validation | `api2.efbx.io/auth/validate.php` | account module |
| efbX token refresh | `api2.efbx.io/auth/refreshTokens.php` | account module |
| efbX version and catalogue | `api2.efbx.io` and `efbx.io` | account/version module |
| VATSIM OAuth | `auth.vatsim.net` | OAuth module |
| Airport dataset | configured download URL | navigation module |
| Fenix aircraft | `http://localhost:8083/graphql` | Fenix adapter |

Requests to these endpoints must have finite timeouts. A timeout must not
hold a simulator, aircraft, or settings lock.

### 6.4 Native SimConnect

The native library is discovered in this order:

1. `OPENEFB_SIMCONNECT_DLL`;
2. the directory of the running executable;
3. `%ProgramFiles%\efbX\SimConnect.dll`.

The library is loaded at run time. Backend startup must succeed when it is
absent, and the backend must report the simulator as unavailable.

### 6.5 Local files

The backend reads installed application data but must not modify proprietary
payloads in place. In particular, it may read `AircraftProfiles.json`, the
frontend tree, `app.bin` archives, and navigation packs. User-owned state is
written only below the documented user-data roots.

## 7. Persistence specification

### 7.1 Roots

| Root | Contents |
|---|---|
| `%APPDATA%\efbX` | `Settings.json`, backups, consent, logs, diagnostics, caches, notifications, account-owned private app data |
| `%LOCALAPPDATA%\efbX` | device identity, WebView2 data, window placement, navigation data, notifications |
| installation directory | frontend tree, `AircraftProfiles.json`, navigation dataset, application archives |

Tests and embedders must be able to replace these roots. Production defaults
must retain the original locations.

### 7.2 `Settings.json`

The settings document is a single JSON object that can be edited by external
tools. The backend must:

- preserve unrelated and unknown members;
- preserve the key order of the existing document;
- remove or protect refresh credentials from client-supplied writes;
- replace the file through a unique temporary file and an atomic rename;
- refresh the last-known-good backup no more often than the original
  five-minute rule;
- keep hourly history and the newest 20 history files;
- preserve a malformed file as `Settings.corrupt.<timestamp>.json`;
- restore the last-known-good backup when possible;
- create a valid empty document when neither the current file nor a backup
  can be used.

The client-safe settings response must not contain access tokens, refresh
tokens, temporary refresh tokens, device secrets, or VATSIM credentials.

### 7.3 Account-owned data

Private application data and VATSIM credentials must be scoped to the owning
account. The path derivation must be deterministic and safe, and comparisons
must not allow one account to select another account's directory.

### 7.4 Caches

Caches are disposable and may be rebuilt. They must not become the only
copy of user-authored settings. A corrupt cache should be quarantined or
replaced according to the owning module's policy, not crash startup.

### 7.5 Schema evolution

Every persistent document must tolerate unknown members. New members should
be additive. A breaking change requires an explicit migration, a backup, and
a rollback path.

## 8. Security specification

### 8.1 Trust zones

The backend has three trust zones:

1. **Loopback callers**: the shell, the internal connector, the diagnostic
   routes, and the vPilot bridge.
2. **Authenticated frontend callers**: a shell or application document that
   received a valid caller token.
3. **Untrusted network callers**: any other client that can reach port
   `35810`.

The original cross-origin behavior is broad, but mutating and sensitive
operations still require the documented caller token and route permission.

### 8.2 Credentials and secrets

- Access and refresh tokens must be redacted from logs and error details.
- The archive key and boot secret must remain memory-only.
- VATSIM tokens must never be returned by a general settings route.
- Diagnostics must identify a session by a non-secret identifier.
- Secrets must not be placed in URLs except where the original contract
  requires it.

### 8.3 Filesystem safety

- Every frontend and navigation path must be contained beneath its configured
  root after canonicalization.
- Absolute paths, parent traversal, and invalid archive entry names must be
  rejected.
- Writes must use paths derived from sanitized identifiers and a
  user-controlled root.
- Temporary files must be unique and replaced atomically.

### 8.4 Request safety

- JSON bodies must have a finite maximum size.
- Numeric inputs must be finite and within the domain limits of the route.
- Unknown fields must not be interpreted as privileged options unless the
  original route defines them.
- Parser failures must not be reported as successful no-ops.
- The backend must not execute a shell command with values taken directly
  from a request.

### 8.5 Update safety

The update path must:

- obtain the download from the configured efbX backend over TLS;
- verify the expected version and an installer digest or signature before
  execution;
- reject a mismatched or unverifiable installer;
- pass arguments as an argument vector, never as an interpolated shell
  command;
- keep elevation in the dedicated update coordinator;
- leave the current installation recoverable when validation or launch
  fails.

The exact installer trust format must be confirmed against the installed
launcher before the update coordinator is implemented.

### 8.6 Diagnostic access mode

`EFBX_API_ACCESS_MODE=audit` is a diagnostic compatibility mode. It may relax
normally denied routes, but it must never relax the Raven routes. Production
deployments should not enable it.

## 9. Reliability and concurrency

### 9.1 Startup

The application composition root must use this startup order:

1. acquire the `Local\efbX_SingleInstance` single-instance guard;
2. initialize structured logging;
3. discover the frontend root and installed version;
4. bind the HTTP listener so health and status can be observed;
5. repair and load the settings document;
6. restore and validate the account session with a bounded wait;
7. apply the account, archive key, and application catalogue;
8. start the airport and installed-aircraft discovery work;
9. load aircraft profiles;
10. start the simulator adapter when its native library is available;
11. mark the frontend ready after its boot dependencies are ready.

The frontend boot gate is explicit. The shell must not navigate to the
frontend until the account restore attempt has completed and the airport
lookup required by the frontend is ready. A bounded timeout may leave the
backend in a degraded state, but the listener and diagnostics remain
available.

The listener and the frontend must not depend on the simulator, GSX, or the
efbX cloud remaining available after startup. Account-dependent routes must
report an explicit unavailable or sign-in-required state until session
restoration completes; they must not act as if an unverified account exists.

### 9.2 Shutdown

Shutdown must:

- stop accepting new connections;
- stop event producers;
- cancel or allow bounded completion of active aircraft and GSX commands;
- close the SimConnect session;
- flush durable settings and diagnostics;
- join the server thread without panicking.

A command that cannot finish within its shutdown grace period must be marked
as incomplete rather than silently reported as successful.

### 9.3 Simulator recovery

The adapter must preserve the observed rules:

- poll every two seconds while no simulator process is running;
- retry after 5, 10, 20, then 30 seconds while a connection attempt fails;
- poll the connection every 500 milliseconds while connected;
- treat telemetry older than 10 seconds as stale;
- request recovery at most once every 30 seconds;
- keep the first recovery reason while recovery is pending;
- ignore callbacks from a session older than the current session.

### 9.4 Operation safety

Aircraft writes require a coherent snapshot. The default operation-readiness
window is five seconds. A write must be rejected when:

- the simulator is disconnected;
- the aircraft title or folder differs from the request;
- telemetry is stale;
- the aircraft is not on the ground;
- the profile does not support the requested operation;
- another command owns the same door or equipment item;
- a required capacity or engine state is unknown.

### 9.5 Long-running commands

Long-running commands must:

- return the original accepted response at the original point in time;
- retain a command or job identifier;
- have an explicit timeout;
- have a defined cancellation behavior;
- publish their final state through the relevant status route or event stream;
- never leave a busy flag set after completion, cancellation, or failure.

### 9.6 Blocking work

Filesystem scans, archive decoding, large dataset parsing, and installer work
must not block Axum worker threads. Long-running synchronous work belongs on a
bounded blocking pool or a dedicated worker with an explicit shutdown.

## 10. Observability

### 10.1 Structured logs

Logs must use `tracing` and include stable fields where available:

- event name;
- route or operation;
- outcome;
- duration;
- caller class, never a raw token;
- account identifier in a redacted or hashed form;
- simulator session number;
- GSX connection and command identifiers;
- file or cache identity without user content.

Levels:

- `error`: the operation failed and the failure needs attention;
- `warn`: the operation degraded or was refused by a safety rule;
- `info`: lifecycle and state transitions;
- `debug`: request and adapter details;
- `trace`: packet- or frame-level diagnostics only.

### 10.2 Health and status

`/openefb/health` reports process liveness and version. It must not perform
blocking dependency checks.

`/openefb/status` may report readiness for:

- frontend delivery;
- account session;
- settings persistence;
- simulator transport and session;
- aircraft profile;
- GSX session;
- navigation data.

Readiness fields must distinguish `ready`, `degraded`, `unavailable`, and
`disabled`. A degraded backend must still answer the compatibility routes it
can serve.

### 10.3 Diagnostics

Diagnostics should include enough information to distinguish:

- the simulator process being absent from the native library being absent;
- a stale session from a disconnected session;
- a refused aircraft command from a failed write;
- a timed-out GSX operation from a disconnected GSX;
- a corrupt settings file from an unavailable settings root.

## 11. Testing strategy

The interface of a module is its test surface. Tests must cross the same
interface used by production callers.

### 11.1 Test layers

| Layer | Purpose | Required technique |
|---|---|---|
| Pure unit tests | parsing, calculation, state transitions, rounding | table-driven and boundary cases |
| Adapter tests | native, HTTP, GraphQL, and WebSocket behavior | fake transport or local mock server |
| HTTP contract tests | status, body, headers, method, and access behavior | real server on an ephemeral port |
| Persistence tests | repair, backup, atomic replacement, account isolation | temporary user-data roots |
| Integration tests | startup, simulator lifecycle, GSX session, aircraft writes | fake native transport and mock integrations |
| Windows smoke tests | installed frontend and native libraries | explicit, opt-in test job |

### 11.2 Compatibility coverage

For every route family, tests must cover:

- a successful response;
- the original validation failure;
- the original unavailable or not-ready failure;
- access denial where applicable;
- method handling;
- cache and content headers where applicable;
- case-insensitive dispatch where applicable.

The 251-entry policy table must retain its method and route counts in an
automated test.

### 11.3 Required regression areas

- token generation, validation, rotation, and process restart;
- settings recovery and credential redaction;
- path containment and archive lookup;
- SimConnect definition order and rounding rules;
- stale-session recovery;
- aircraft identity matching and safety gates;
- fuel distribution and payload distribution;
- door and ground-equipment command serialization;
- GSX frame correlation, snapshot patches, timeouts, and restart gating.

### 11.4 Test data

Tests must use synthetic fixtures. They must not depend on:

- a real efbX account;
- proprietary frontend payloads in the repository;
- a live simulator in the default test suite;
- live efbX, VATSIM, airport, or GSX servers.

Tests against an installed account or simulator must be explicitly ignored
and must use copies of user data.

### 11.5 Baseline commands

```powershell
cargo fmt --all -- --check
cargo check --workspace
cargo test --workspace
```

A route implementation is complete only when its contract tests pass and the
route disposition is recorded.

## 12. Implementation order

The work is ordered by dependency and operational risk.

### Work package BE-01 — Contract coverage

**Status:** partial.

- Keep the route inventory and policy table as the registered surface.
- Add a route disposition manifest for all 251 entries.
- Add a frontend-readiness gate for session restoration and the airport
  lookup.
- Add conformance tests per route family.
- Replace development not-implemented responses as each family lands.

**Exit criteria:** every registered route has a disposition and a test owner.

### Work package BE-02 — GSX orchestration

**Status:** implemented.

- Complete the Couatl session and command correlation.
- Complete state and menu projection.
- Complete the refueling job, timeout health, stands, operator logos, and
  turnaround state.
- Complete restart and cancellation behavior.
- Add WebSocket fake-server integration tests.

**Exit criteria:** the 20 `/efbx/gsx/...` routes and legacy aliases reproduce
the original response and state behavior.

### Work package BE-03 — Aircraft adapters

**Status:** planned.

- Complete PMDG, Fenix, FlyByWire, IniBuilds, iFly, TFDi, BlueBird, and FS
  Labs adapters named by the profile schema.
- Complete PMDG CDU and iFly electronic-flight-bag operations.
- Complete the remaining profile fuel, payload, door, and equipment routes.
- Add one conformance suite per adapter.

**Exit criteria:** every valid route and profile combination either works or
returns the documented unsupported-adapter response.

### Work package BE-04 — Update and launcher lifecycle

**Status:** planned.

- Confirm the installed launcher's update and elevation contract.
- Implement version and stream discovery behind the existing route.
- Implement the launcher handoff.
- Implement a separate update coordinator with verified installer input.
- Add interrupted-update recovery tests.

**Exit criteria:** a version check, authenticated download, coordinator
handoff, installation, and relaunch can be tested without executing an
unsigned installer in the test suite.

### Work package BE-05 — vPilot bridge

**Status:** planned.

- Implement the loopback message route.
- Implement the frontend event stream.
- Package the bridge as a separate process or plugin-compatible adapter.
- Add replay and malformed-message tests.

**Exit criteria:** supported vPilot events reach the frontend without exposing
the bridge to non-loopback callers.

### Work package BE-06 — Feature parity

**Status:** planned.

Order the remaining route families by frontend dependency and pilot value:
logbook, charts, manuals, weather, performance, screenshots, and electronic
briefing.

For each family:

1. document the original route and data contract;
2. define the owning module and persistence;
3. implement the module and its adapter;
4. add compatibility and failure tests;
5. update the route disposition and roadmap.

**Exit criteria:** the family works with the unchanged frontend and has no
unowned route.

## 13. Definition of done for the backend

The backend is feature-complete when:

- all 251 registered routes have an implemented or explicitly documented
  compatibility disposition;
- the unchanged frontend completes its boot chain;
- account restore, refresh, sign-out behavior, device validation, and OAuth
  work;
- the settings, simulator-data, private-store, airport, and navigation
  lifecycles are implemented;
- simulator telemetry, recovery, fuel, payload, doors, equipment, and GSX
  operations are implemented;
- every aircraft profile route named in the schema has an adapter;
- the update and launcher lifecycle is implemented and recoverable;
- the vPilot compatibility route and event stream are implemented;
- the remaining feature-parity route families are implemented;
- the default test suite is deterministic and uses no live account or
  simulator;
- security, persistence, and compatibility invariants are covered by tests;
- the implementation roadmap and this specification agree.

## 14. Traceability

| Area | Reverse-engineering source | Current implementation |
|---|---|---|
| Architecture and startup | [architecture.md](../reverse-engineering/architecture.md), [processes-and-startup.md](../reverse-engineering/processes-and-startup.md) | [openefb-shell/src/main.rs](../../crates/openefb-shell/src/main.rs) |
| Persistence | [persistence-and-data.md](../reverse-engineering/persistence-and-data.md) | [settings_file.rs](../../crates/openefb-server/src/settings_file.rs), [frontend_api.rs](../../crates/openefb-server/src/frontend_api.rs) |
| HTTP surface | [route-inventory.md](../reverse-engineering/route-inventory.md) | [endpoint_routes.txt](../../crates/openefb-server/src/endpoint_routes.txt), [endpoint_policy.rs](../../crates/openefb-server/src/endpoint_policy.rs) |
| Session and access | [frontend-session-bootstrap.md](../reverse-engineering/frontend-session-bootstrap.md) | [connector_api.rs](../../crates/openefb-server/src/connector_api.rs), [connector_http.rs](../../crates/openefb-server/src/connector_http.rs) |
| Static and archives | [http-and-static-delivery.md](../reverse-engineering/http-and-static-delivery.md), [app-bin-format.md](../reverse-engineering/app-bin-format.md) | [static_files.rs](../../crates/openefb-server/src/static_files.rs), [app_archive.rs](../../crates/openefb-server/src/app_archive.rs) |
| Account and OAuth | [account-session-and-oauth.md](../reverse-engineering/account-session-and-oauth.md) | [account_session.rs](../../crates/openefb-server/src/account_session.rs), [device_identity.rs](../../crates/openefb-server/src/device_identity.rs), [oauth.rs](../../crates/openefb-server/src/oauth.rs) |
| Boot routes | [account-bootstrap-routes.md](../reverse-engineering/account-bootstrap-routes.md) | [session_api.rs](../../crates/openefb-server/src/session_api.rs), [airports_api.rs](../../crates/openefb-server/src/airports_api.rs), [frontend_api.rs](../../crates/openefb-server/src/frontend_api.rs), [version_api.rs](../../crates/openefb-server/src/version_api.rs) |
| Simulator | [simconnect.md](../reverse-engineering/simconnect.md) | [openefb-simconnect](../../crates/openefb-simconnect), [sim_bridge.rs](../../crates/openefb-server/src/sim_bridge.rs), [sim_state.rs](../../crates/openefb-server/src/sim_state.rs) |
| Fuel and payload | [fuel-and-payload-routes.md](../reverse-engineering/fuel-and-payload-routes.md) | [fuel_core.rs](../../crates/openefb-server/src/fuel_core.rs), [fuel_api.rs](../../crates/openefb-server/src/fuel_api.rs), [payload_api.rs](../../crates/openefb-server/src/payload_api.rs) |
| Doors and equipment | [door-and-ground-equipment-routes.md](../reverse-engineering/door-and-ground-equipment-routes.md) | [door_core.rs](../../crates/openefb-server/src/door_core.rs), [door_api.rs](../../crates/openefb-server/src/door_api.rs), [fenix.rs](../../crates/openefb-server/src/fenix.rs) |
| GSX | [route-inventory.md](../reverse-engineering/route-inventory.md) and installed connector behavior | [openefb-server/src/gsx/](../../crates/openefb-server/src/gsx/) |

The reverse-engineering documents use paths relative to
`docs/reverse-engineering/`.

## 15. Decisions still required

These decisions must be resolved before their implementation packages start:

1. **Installer trust:** which digest or signature format does the installed
   efbX launcher verify?
2. **Launcher packaging:** does OpenEFB ship a separate launcher executable,
   a background coordinator, or both?
3. **LAN hardening:** should an explicit bind-address option be added while
   retaining the all-interface default?
4. **vPilot packaging:** should the bridge remain a separate process or be
   embedded in the shell with an external plugin adapter?
5. **Feature order:** confirm the pilot-value order of the remaining feature
   families against the unchanged frontend's boot dependencies.
6. **GSX scope:** confirm whether Couatl restart automation belongs in the
   connector process or in a separate supervisor.
