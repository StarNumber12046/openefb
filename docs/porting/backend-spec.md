# OpenEFB origin replacement spec

Goal: keep the local connector and unchanged efbX frontend working while
removing all runtime calls to efbX-controlled origins.

The local API is unchanged. Its contract is
[route-inventory.md](../reverse-engineering/route-inventory.md). This file only
covers outbound calls.

Filename stays `backend-spec.md` so links do not break.

## Rules

- No executable code or default config may contain `api2.efbx.io`, `efbx.io`,
  `account.efbx.io`, `repo.efbx.io`, `init.efbx.io`, `tiles.efbx.io`,
  `stats.efbx.io`, `weather.efbx.io`, `windy.efbx.io`,
  `vatsim-history.efbx.io`, `discord-screenshots.efbx.io`, or the efbX
  presence WebSocket.
- Use one base URL per origin group. A missing base disables that feature; it
  does not fall back to an efbX origin.
- Keep the original HTTP methods, query names, form fields, header names,
  field aliases, status semantics, and artifact hash checks at the adapter
  edge.
- Tokens come from config/session, never from caller-controlled body fields.
- Validate any URL returned by an upstream before fetching or navigating to
  it: HTTPS plus an explicit host allowlist.
- Never log tokens, QR URLs, upload URLs, or full profile payloads.
- Preserve the local SimConnect, aircraft, GSX, Fenix, and vPilot boundaries.

## Approved removals

Delete these frontend references. Do not mirror or proxy them:

- `guide.efbx.io` and `qrh.efbx.io`: built-in manuals entries.
- `kb.efbx.io`: compatibility help links.
- `www.efbx.io`: Open Graph metadata and the legacy billing redirect alias.
  Only the replacement billing host is accepted.
- `releases.efbx.io`: mobile download links on the premium-required page.
  The desktop updater does not use it. The launcher uses `checkVersion.php`
  `downloadUrl`, `updaterSha256`, and `updaterSizeBytes`.

## Origins to replace

| Origin | Use | Notes |
| --- | --- | --- |
| `api2.efbx.io` | Auth, stream, startup log, apps, billing, social, Discord, Raven, charts, weather tiles, connections, media, stream update, usage, admin | Main replacement API |
| `efbx.io` | App catalogue, app store, install validation/hashes, app order, admin data, billing redirect validation | Boot-critical |
| `account.efbx.io` | Login handoff, mobile QR, billing links | Replacement portal |
| `repo.efbx.io` | App ZIPs, stream init files, backgrounds | Hash-verified artifacts |
| `init.efbx.io` | Public bootstrap HTML/assets | Static origin |
| `tiles.efbx.io` | Nav packs, airspace PMTiles, backgrounds | Static/data origin |
| `windy.efbx.io` | Embedded Windy destination | Configured external host |
| `stats.efbx.io` | Aggregate usage | Consent-gated |
| `weather.efbx.io` | METAR/TAF relay | Weather replacement |
| `vatsim-history.efbx.io` | History manifest/chunks | Checksum-verified cache |
| `discord-screenshots.efbx.io` | Screenshot reserve/upload | Ticket bearer |
| `wss://efbx-presence.katiepilot.workers.dev/ws` | Presence/live activities | Bearer socket |

## Endpoint contracts

`H` = exact method/body/consumer observed. `M` = URL/method observed, partial
schema. `L` = indirect/static reference. Opaque means the connector forwards
or type-checks the body.

### Account and session

| Call | Method/path | Request/auth | Response used | Failure | Conf. |
| --- | --- | --- | --- | --- | --- |
| Validate token | `GET api2/auth/validate.php` | Query `code`, `timeZone` | `status`, `macRet`, `aesCode`, user/profile fields, premium/founder/dev flags, expiry aliases | Non-2xx/bad JSON = unavailable; `macRet` mismatch = `device_mismatch`; other status = refresh once and revalidate | H |
| Refresh token | `POST api2/auth/refreshTokens.php` | Form `refresh_token`, optional `access_token` | `invalid` or `token` + optional `refresh_token` | `invalid`/error = sign-in; 5xx/408/429/timeout = unavailable; rotate tokens atomically | H |
| Connector stream | `POST api2/version/checkVersion.php` | Query `macEnt`, body `{}`, optional bearer | `success`, `deviceKnown`, `userGroup` 0/1/2/3 to public/beta/alpha/dev | 401/403 = sign-in; bad group = invalid; `deviceKnown:false` = device sign-in | H |
| Launcher update | `GET api2/version/checkVersion.php` | Query `macEnt`, optional bearer | `success`, `deviceKnown`, `latestVersion`, `downloadUrl`, `autoDownload`, `streamResolution`, `updaterSha256`, `updaterSizeBytes` | 401/403 or unknown device = start connector without updating; bad data = invalid | H |
| User apps | `GET efbx/php/getUserApps.php` | Query `dataUserID`, `stream`, `includeOrder=1`; bearer | `{apps,appOrder}` or direct map; each entry needs `folderName`; revision header | 401/403 = sign-in; empty/bad JSON = invalid | H |
| App store | `GET efbx/php/getAppStoreData.php` | Query `stream`; bearer | `access.verified`, `isPremium`, `hasCharts`, `apps` | Non-success denies Route Manual; transport = 503 | H |
| Startup log | `POST api2/auth/logStartup.php` | Bearer; JSON start/end actions | `sessionID` from start | Log only; end has 2 s budget | H |
| Profile | `POST api2/user/updateUsername.php`, `/updateProfileImage.php` | Bearer; form `username` or `userImg` | Opaque | Local username: 3–64 chars, `[A-Za-z0-9_.-]+`; image ≤14 336 800 chars | H |
| Stream update | `GET`/`POST api2/stream/update.php` | GET `userID`,`macEnt`; POST form `userID`,`stream`,`macEnt` | POST success returns local `{"updated":true,"stream":...}` | Failed POST = local 500 | H |
| Mobile QR | `POST account.efbx.io/?action=connector-mobile-qr` | Bearer; JSON `{platform}` | `url` | One refresh on 401; URL must stay HTTPS on account host, path `/`, short query | H |
| Admin/dev/usage | `efbx/data/*.php`, `api2/billing/admin-action-paddle.php`, `/developer/admin-approval.php`, `/developer/keys.php`, `stats/usage/v1` | Bearer; opaque | Opaque | Admin failure = 503; developer timeout = 504; usage consent-gated | M |

### Apps and update

| Call | Method/path | Request/auth | Response used | Failure | Conf. |
| --- | --- | --- | --- | --- | --- |
| Package | `GET repo/download.php` | Query `file`, `stream`; bearer; `X-efbX-App: efbX` | ZIP + `X-efbX-App-Hash` | Require 64-hex hash, path containment, extracted-folder hash match, staged install, rollback; retry 3 times on transport/IO | H |
| Init shell | `GET init/initFiles/index.html`, `repo/initFiles/<stream>/index.html`, `init/initFiles/index_inval.html` | None | HTML/assets | Empty HTML invalid; write atomically; invalid page must contain `/auth/login.php` | H |
| Install validation | `POST efbx/php/validateInstall.php` | Query `stream`; form `code` | Folder map with `appID`/`id`/`repoId` | Startup aborts on failure; missing folders downloaded; unknown folders removed | H |
| Hash reconciliation | `POST efbx/php/validateHashes.php` | Query `stream`; bearer; JSON folder→hash | Folder→replacement ZIP map | Startup aborts on failure; listed folders replaced | H |
| Cloud app records | `POST api2/apps/addUserApp.php`, `/removeUserApp.php` | Query `stream`; bearer; form `appID` | `userID` or `userId` | Non-success/invalid JSON aborts install record update | H |
| App order | `POST efbx/php/updateUserApp.php` | Query `stream`; bearer; form `appOrder`, optional `appOrderRevision` | Opaque; `409` matters | `409` preserves local draft | H |
| Backgrounds | `GET repo/bgs/...`, `tiles/bgs/...` | Static | Image | Fall back to local `img/bgs/` | M |

### Billing and Windy

| Call | Method/path | Request/auth | Response used | Failure | Conf. |
| --- | --- | --- | --- | --- | --- |
| Summary/revision | `GET api2/billing/summary-paddle.php`, `/revision-paddle.php` | Bearer | Opaque JSON; summary cached locally | 401 `Not signed in`; revision 503 on failure | H |
| Portal/checkout/preview | `POST api2/billing/create-paddle-portal.php`, `create-paddle-transaction.php`, `preview-paddle-upgrade.php` | Bearer; JSON `app`/`flow` or `plan` | Opaque | Portal flow: manage/cancel/resume; preview plan: premium_monthly/annual | H |
| Pricing script | `GET api2/billing/localized-pricing.js` | None | JS | No fallback | M |
| Windy embed | `POST api2/windy/embed-ticket.php` | Bearer; empty JSON | `ticket`; local route redirects to Windy | Missing ticket = 503 | H |
| Windy bootstrap | `POST api2/windy/bootstrap.php` | Frontend request; local route checks iframe and `Origin` | Opaque | Replace both origin and handshake | M |
| Billing redirect | `efbx/paddle-checkout.php` | Frontend validates HTTPS + exact path | Redirect target | Replacement billing host only; drop `www` alias | M |

### Social, presence, Discord

All social HTTP calls use bearer token, `Origin: http://localhost:35810`,
`Accept: application/json`. POST strips `userID`, `userId`, `actingUserID`,
`actingUserId`.

| Call | Method/path | Request/auth | Response used | Failure | Conf. |
| --- | --- | --- | --- | --- | --- |
| Social GET | `api2/social/friends.php`, `requests.php`, `blocked.php`, `privacy.php`, `summary.php`, `realtimeToken.php`, `presence.php`, `sharedScreenshots.php`, `sharedScreenshotUrl.php`, `presenceTrack.php`, `search.php` | Bearer; query `includeOwn`, `ownOnly`, `id`, `userId`, `q` 2–64 chars | Opaque JSON forwarded | 401 no token; 400 bad query; 504 timeout; 502 transport | H |
| Social POST | `api2/social/sendRequest.php`, `respondRequest.php`, `removeFriend.php`, `blockUser.php`, `unblockUser.php`, `privacy.php`, `revokeScreenshotShare.php` | Bearer; sanitized JSON | Opaque JSON forwarded | Same as social GET | H |
| Friend screenshot share | `api2/social/prepareScreenshotShare.php`, `completeScreenshotShare.php`, `revokeScreenshotShare.php`; `PUT *.r2.cloudflarestorage.com` | Bearer; prepare returns upload URLs + `shareToken` | JPEG ≤1.5 MiB, thumbnail ≤256 KiB | URLs must be HTTPS on R2 host; revoke failure does not block local delete | H |
| Presence | `wss://efbx-presence.katiepilot.workers.dev/ws` | Bearer + `X-efbX-Presence-Version: 1`; 30 s keepalive | Opaque state frames | Reconnect with backoff | H |
| Discord link | `api2/discord/status.php`, `screenshotDestinations.php`, `connect.php`, `disconnect.php`, `open.php` | Bearer; JSON `{}` | Opaque | 502 on transport failure | H |
| Discord screenshot | `api2/discord/prepareScreenshotPost.php`; `discord-screenshots/reserve`, `/upload` | Bearer for prepare, ticket for reserve/upload | `success`, `ticket`, `results`; `204` from reserve | ≤8 MiB PNG/JPEG; 1–3 destinations; 502 on failure | H |

### Content and data

| Call | Method/path | Request/auth | Response used | Failure | Conf. |
| --- | --- | --- | --- | --- | --- |
| Charts | `GET api2/charts/getCharts.php` | Bearer; `endpoint` = listCharts/airportCharts/chartFile/file/manualChapters/manualPages/manualFile | Opaque JSON/file | 401/400/502 | H |
| Airline logo | `GET api2/get/airlineLogo.php` | Query 3-char `icao` | `success`, `found`, logo data | Stale cache or 502 | H |
| Aircraft image | `POST api2/get/planespottersImage.php` | Form `dataReg` | `success`, `image_src`/`thumbnail_large.src`, `photographer` | Validate returned HTTPS Planespotters URL | H |
| NAT/flappy | `GET api2/get/nat.php`, `/get/flappybirdLeaderboard.php` | Frontend query / no auth | Opaque | Frontend failure or 500 | M |
| Weather | `GET weather/v1/aviation` | Query `ids`; JSON | Opaque METAR/TAF | 502 on failure | H |
| Weather tile | `GET api2/weather/tile.php` | Bearer; `z`,`x`,`y` | Image | 401/502 | H |
| Airspace tiles | `GET tiles/airspaces/*` | Static | PMTiles | Unavailable | M |
| Navigation | `GET tiles/nav/<cycle>/data.dat` | Static | `EFBNAV01`, AES-GCM chunks: airways/waypoints/navaids, PMTiles v3 | 404/410 or invalid package keeps installed data | H |
| VATSIM history | `GET vatsim-history/history/v1/manifest.json`, `/chunks/<timestamp>-<sha256>.json` | Static | Manifest v1; gzip chunk SHA-256 | 8 s/45 s timeouts; stale cache; 30 s retry | H |

### Third-party calls

Keep these direct unless a replacement requires otherwise.

| Service | Endpoint/use | Contract notes |
| --- | --- | --- |
| VATSIM OAuth | `auth.vatsim.net` authorize/token/user | PKCE client `1796`, redirect `http://localhost:35810/oauth/callback` |
| VATSIM ATIS | `data.vatsim.net/v3/afv-atis-data.json` | Array, cached 30 s |
| SimBrief | `www.simbrief.com/api/xml.fetcher.php` | `userid` or `username` + `json=1` |
| SimBrief alias | `api.simbrief.com/v2/user/alias` | Account mismatch check |
| SimBrief SIGWX | `www.simbrief.com/ofp/sigwx/tiling/tiles/` | PNG tiles |
| SimBrief device auth | `efbx/php/simbriefDeviceAuth.php`, `/refreshAccessToken.php` | Replacement must own brokerage |
| Open-Meteo | `api.open-meteo.com/v1/forecast` | Batched lat/lon, kn, UTC, one day |
| ATIS/sunrise | `atis.info/api/<icao>`, `api.sunrisesunset.io/json` | Arrays/object; cached 30 s/6 h |
| JetLog | `jetlogapp.com/api.php` | Registration lookup; secure the API key |
| Raven | `api2/raven/link.php`, `raven.sayintentions.ai` | Validate HTTPS + exact frame host |
| Maps/data | `tiles.openfreemap.org/planet`, OurAirports CSVs, aviationweather.gov WAFS | Constrain host/path |
| Planespotters/R2 | URLs returned by efbX/appropriate replacement | HTTPS + host allowlist before use |

### Local-only boundaries

Do not move these behind the replacement API.

| Boundary | Endpoint/transport |
| --- | --- |
| SimConnect | Native API; telemetry, recovery, facility data, LVARs, events |
| GSX Remote v2 | `ws://127.0.0.1:<port>`, default `8744`; 30 s command timeout |
| Aircraft adapters | PMDG, Fenix, FlyByWire, IniBuilds, iFly, TFDi, BlueBird, FS Labs |
| Fenix | `127.0.0.1:8083/graphql`, `8083/#/efb/fenix`, `8084/`, `localhost:8080/Sim/SetFuel` |
| vPilot | Inbound `POST http://127.0.0.1:35810/efbx/vpilot/message` |
| Connector | `http://localhost:35810`, `http://127.0.0.1:35810` |

## Direct frontend references

A server base URL does not rewrite these. Handle them in the WebView/host or
delete them.

| Reference | Action |
| --- | --- |
| `api2/billing/localized-pricing.js` | Intercept or inject replacement |
| `api2/windy/bootstrap.php`, `windy.efbx.io` | Replace handshake and host |
| `api2/get/planespottersImage.php` | Replacement media endpoint |
| `efbx/php/getMetar.php` | Local relay must make fallback unnecessary |
| `api2/charts_temp/tempchart.pdf`, `api2/get/nat.php` | Replacement asset/endpoint |
| `tiles.efbx.io/pmtiles/`, `tiles.efbx.io/airspaces/*` | Replacement static origin |
| `account.efbx.io/sub.php`, `/#billing`, mobile QR | Replacement account portal |
| `efbx/css/fonts.css`, `efbx/img/*`, branding assets | Replacement static assets |

## Implementation seam

- Add config groups: account API, account web, account portal, artifacts,
  static data, weather, social, presence, Discord, billing, maps, history,
  third-party.
- Add typed clients. Keep legacy field aliases only inside adapters.
- Declare auth per request: bearer, refresh token, form `code`, ticket,
  third-party, or none.
- Reject config pointing at an efbX origin unless an explicit migration test
  profile requests it.
- Map upstream errors to the local route contract. Do not invent new JSON
  envelopes for the unchanged frontend.
- Validate returned URLs before use. Do not send bearer tokens to third-party
  hosts.
- Log origin, path, status, duration, and failure class. No secrets.

## Data ownership

- Account backend: tokens, profile, entitlements. Local `Settings.json` is a
  session copy.
- Installation: device identity in `DeviceIdentity.json`.
- App backend: catalogue and order. Local folders and `app.bin` are installed
  copies; preserve `409` draft behavior.
- Artifact service: packages. Local install is verified state.
- Static data service: nav/history/tiles. Local files are caches.
- Billing service: subscription state. Local billing cache updates only on a
  successful summary.
- Local user: settings, screenshots, simulator profiles, GSX state.

## Failure rules

| Class | Behavior |
| --- | --- |
| 401/403/invalid token | Refresh once where original does, then require sign-in |
| Device mismatch | Refuse session binding |
| Timeout/408/429/5xx | Use route-specific timeout/body; no unbounded retries |
| Bad JSON/hash/checksum | Reject; keep last valid local state |
| 409/duplicate share | Preserve local draft or report resource busy |
| Consent denied | Do not send telemetry |
| Sim/GSX/Fenix unavailable | Return existing local error; do not call upstream |

## Tests

- Fixture every endpoint in this file with a local mock. No live efbX calls.
- Cover refresh once, device mismatch, package hash rejection, `409` order
  preservation, invalid nav/history data, and consent-gated telemetry.
- Inject 401/403/408/429/5xx/timeout/bad JSON/oversized input/bad URL host.
- Verify old `Settings.json` and `DeviceIdentity.json` fixtures still work.
- Crawl frontend URLs and exercise a desktop startup/app walkthrough with an
  egress rule that denies all efbX-controlled origins.
- Static-check source for hard-coded efbX origins; allow only this doc and an
  explicit migration test profile.
- Test SimConnect, GSX, Fenix, and vPilot without upstream mocks.
- Check logs do not contain tokens, QR URLs, upload URLs, or profile data.

## Implementation order

1. **Freeze contracts.** Add fixtures and egress reporting. No checklist edits.
2. **Origin config.** Base URLs, typed clients, auth declarations, URL
   validators. No efbX defaults.
3. **Identity.** Validate, refresh, stream, catalogue, profile, portal, QR.
   Done when a signed-in fixture boots with no efbX traffic.
4. **Apps/update.** Packages, init, validation, hashes, app records, order,
   launcher check. Done when install/update/uninstall work with no efbX
   traffic and bad packages roll back.
5. **Billing/social.** Billing, entitlements, social, presence, screenshots,
   Discord. Done when all flows work from fixtures and sharing limits hold.
6. **Data.** Charts, media, weather, nav, tiles, history, Windy. Done when
   bad data never replaces valid local data.
7. **Frontend/host.** Map remaining direct references; delete approved
   removals; make egress denial a blocking test. Confirm local-only
   integrations still work.

## Still undecided

- Replacement service owners for accounts, tokens, entitlements, billing,
  social graph, and artifacts.
- Whether old tokens can be validated or users must sign in again.
- Exact opaque response schemas: admin, NAT, Flappy Bird, pricing, Windy.
- How proprietary app/frontend assets are supplied.
- Non-WebView clients need a proxy or patched frontend for direct URLs.
