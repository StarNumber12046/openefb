# efbX HTTP route inventory

This inventory records the routes registered by the installed connector's `EndpointAccessPolicy` and cross-checked against the request switch in `WebServer.cs`. It is a compatibility contract for the Rust connector, not a claim that every endpoint is already implemented.

## Summary

- Total registered routes: **251**
- Methods: **135 GET**, **115 POST**, **1 DELETE**.
- Most routes use the `/efbx/<subsystem>/...` shape; the remaining OAuth, compatibility, aircraft, scenery, GSX, INI, TFDi, and simulator aliases are retained because existing clients use them.
- A trailing `*` is a policy wildcard, not a literal path component.

## Compatibility notes

- The connector listens on all interfaces at port `35810`, but the desktop WebView navigates to `http://localhost:35810`; API and frontend are therefore same-origin in the desktop shell.
- OAuth uses `/oauth/callback`; the vPilot bridge posts to `/efbx/vpilot/message`.
- `/efbx/auth/session`, `/efbx/auth/retry`, `/auth`, and the OAuth routes are part of startup/login compatibility rather than ordinary feature APIs.
- `/efbx/vpilot/events` is a long-lived event stream, and `/efbx/settings/events` is the settings-change event stream.
- Several legacy aliases coexist with newer `/efbx/...` routes (for example `/simdata/status`, `/aircraft/installed`, `/scenery/installed`, `/gsx/setpax`, `/ini/setfuel`, and `/tfdi/md11/setfuel`).
- The token, same-origin, resource-cookie, and per-caller rules that govern
  these routes are documented in
  `docs/reverse-engineering/frontend-session-bootstrap.md`.

## The routes that the live frontend calls

The installed frontend (`efbFiles/index.html`) only calls a part of the
inventory. Extracting the paths from it gives a much sharper priority order
than the raw inventory, because a route that nobody calls may stay unserved
for a long time without breaking the application.

The frontend of efbX 5.x calls these API routes:

- `/efbx/admin/ipv4`, `/efbx/admin/killgui`, `/efbx/admin/sessionid`
- `/efbx/airlines/logo`
- `/efbx/analytics/app-active`
- `/efbx/apps/catalogue`, `/efbx/apps/draft-order`, `/efbx/apps/install/status`,
  `/efbx/apps/onboarding/commit`, `/efbx/apps/onboarding/install`,
  `/efbx/apps/reorder`, `/efbx/apps/retire-routemanual-lite`, `/efbx/apps/uninstall`
- `/efbx/audio/last-transmission`, `/efbx/audio/vpilot-capture/status`
- `/efbx/auth/retry`, `/efbx/auth/session`
- `/efbx/backgrounds/state`
- `/efbx/billing/summary`
- `/efbx/discord/connect`, `/efbx/discord/status`
- `/efbx/disembarkation/start`, `/efbx/disembarkation/status`
- `/efbx/fenix/simbrief/apply`
- `/efbx/fir/lookup`
- `/efbx/flights/current`, `/efbx/flights/current/restart-from-simbrief`
- `/efbx/gsx/order/cancel`, `/efbx/gsx/restart-couatl`,
  `/efbx/gsx/stand-route-manual-offer`, `/efbx/gsx/timeout-health`,
  `/efbx/gsx/timeout-health/keep-waiting`
- `/efbx/image/get`
- `/efbx/launcher`
- `/efbx/mobile-app/qr`
- `/efbx/scratchpad`
- `/efbx/screenshots/render`, `/efbx/screenshots/take`
- `/efbx/settings/appids`, `/efbx/settings/createuser`, `/efbx/settings/events`
- `/efbx/simbrief`, `/efbx/simbrief/refresh`, `/efbx/simbrief/request-id`
- `/efbx/social/*` (13 routes)
- `/efbx/user/logout`
- `/efbx/version`
- `/efbx/vpilot/events`
- `/simdata/status`

The paths that look like routes but are not: `/aircraft`, `/apps`, `/appids`,
`/app-catalogue`, `/applications`, `/charts`, `/efbx`, `/efbx.io/` and
`/apple-touch-icon.png` are page paths of the frontend itself, and
`/gsx/output` is the output stream of GSX.

The routes of this list that the backend origin replacement blocks are the
social, Discord and billing routes, the OAuth routes and the cloud routes of
the applications.

## Full inventory

### `/efbx/admin` (14)

- `GET /efbx/admin/data`
- `GET /efbx/admin/installstream`
- `GET /efbx/admin/ipv4`
- `GET /efbx/admin/killgui`
- `GET /efbx/admin/localips`
- `GET /efbx/admin/macent`
- `GET /efbx/admin/msfslauncher`
- `GET /efbx/admin/sessionid`
- `GET /efbx/admin/shutdown`
- `POST /efbx/admin/billing-action`
- `POST /efbx/admin/developer-action`
- `POST /efbx/admin/folderpicker`
- `POST /efbx/admin/installstream`
- `POST /efbx/admin/path/exists`

### `/efbx/aircraft` (1)

- `GET /efbx/aircraft/image`

### `/efbx/airlines` (1)

- `GET /efbx/airlines/logo`

### `/efbx/airports` (3)

- `GET /efbx/airports`
- `GET /efbx/airports/`
- `GET /efbx/airports/nearest`

### `/efbx/airspaces` (5)

- `GET /efbx/airspaces`
- `GET /efbx/airspaces/*`
- `GET /efbx/airspaces/list`
- `GET /efbx/airspaces/status`
- `POST /efbx/airspaces/query`

### `/efbx/analytics` (1)

- `POST /efbx/analytics/app-active`

### `/efbx/apps` (11)

- `GET /efbx/apps/catalogue`
- `GET /efbx/apps/install/bin`
- `GET /efbx/apps/install/status`
- `GET /efbx/apps/stream`
- `POST /efbx/apps/install`
- `POST /efbx/apps/onboarding/install`
- `POST /efbx/apps/onboarding/commit`
- `POST /efbx/apps/reorder`
- `POST /efbx/apps/draft-order`
- `POST /efbx/apps/retire-routemanual-lite`
- `POST /efbx/apps/uninstall`

### `/efbx/audio` (3)

- `GET /efbx/audio/last-transmission`
- `GET /efbx/audio/vpilot-capture/restart`
- `GET /efbx/audio/vpilot-capture/status`

### `/efbx/auth` (2)

- `GET /efbx/auth/session`
- `POST /efbx/auth/retry`

### `/efbx/backgrounds` (1)

- `GET /efbx/backgrounds/state`

### `/efbx/billing` (6)

- `GET /efbx/billing/revision`
- `GET /efbx/billing/summary`
- `POST /efbx/billing/checkout`
- `POST /efbx/billing/payment-method-portal`
- `POST /efbx/billing/refresh-apps`
- `POST /efbx/billing/upgrade-preview`

### `/efbx/charts` (3)

- `GET /efbx/charts`
- `POST /efbx/charts/pdf-geometry`
- `POST /efbx/charts/theme`

### `/efbx/desktop` (1)

- `POST /efbx/desktop/upload-picker`

### `/efbx/dev` (1)

- `POST /efbx/dev/flights/taxi-in`

### `/efbx/developer` (3)

- `DELETE /efbx/developer/key`
- `GET /efbx/developer/key`
- `POST /efbx/developer/key`

### `/efbx/diagnostics` (1)

- `GET /efbx/diagnostics/memory`

### `/efbx/discord` (8)

- `GET /efbx/discord/screenshot-destinations`
- `GET /efbx/discord/status`
- `POST /efbx/discord/connect`
- `POST /efbx/discord/disconnect`
- `POST /efbx/discord/open`
- `POST /efbx/discord/post-screenshot`
- `POST /efbx/discord/post-to-destinations`
- `POST /efbx/discord/post-to-server`

### `/efbx/disembarkation` (4)

- `GET /efbx/disembarkation/status`
- `POST /efbx/disembarkation/complete`
- `POST /efbx/disembarkation/secure-aircraft`
- `POST /efbx/disembarkation/start`

### `/efbx/doors` (3)

- `GET /efbx/doors/fenix/state`
- `POST /efbx/doors/equipment/release`
- `POST /efbx/doors/set`

### `/efbx/fenix` (4)

- `GET /efbx/fenix/fuel/capacity`
- `POST /efbx/fenix/fuel/planned`
- `POST /efbx/fenix/simbrief/apply`
- `POST /efbx/fenix/simbrief/import`

### `/efbx/fir` (1)

- `GET /efbx/fir/lookup`

### `/efbx/flappybird` (2)

- `GET /efbx/flappybird/leaderboard`
- `POST /efbx/flappybird/storescore`

### `/efbx/flight` (1)

- `GET /efbx/flight/connections`

### `/efbx/flights` (13)

- `GET /efbx/flights/current`
- `GET /efbx/flights/current/track`
- `GET /efbx/flights/logbook`
- `GET /efbx/flights/logbook/countries`
- `GET /efbx/flights/logbook/countries/map`
- `GET /efbx/flights/logbook/import/status`
- `GET /efbx/flights/logbook/revision`
- `POST /efbx/flights/current/restart-from-simbrief`
- `POST /efbx/flights/logbook/delete`
- `POST /efbx/flights/logbook/import/volanta`
- `POST /efbx/flights/logbook/import/volanta/analyze`
- `POST /efbx/flights/logbook/repair`
- `POST /efbx/flights/updatelogbook`

### `/efbx/fuel` (3)

- `POST /efbx/fuel/check-order`
- `POST /efbx/fuel/reset-aircraft`
- `POST /efbx/fuel/set`

### `/efbx/ground-equipment` (1)

- `POST /efbx/ground-equipment/gpu`

### `/efbx/gsx` (20)

- `GET /efbx/gsx/fuel/operator-logo`
- `GET /efbx/gsx/fuel/status`
- `GET /efbx/gsx/timeout-health`
- `GET /efbx/gsx/setmessageverbosity`
- `GET /efbx/gsx/stand-route-manual-offer`
- `GET /efbx/gsx/stands`
- `GET /efbx/gsx/v2/departure-equipment`
- `GET /efbx/gsx/v2/state`
- `POST /efbx/gsx/fuel/abort`
- `POST /efbx/gsx/fuel/order`
- `POST /efbx/gsx/order/cancel`
- `POST /efbx/gsx/timeout-health/keep-waiting`
- `POST /efbx/gsx/restart-couatl`
- `POST /efbx/gsx/restart-couatl/`
- `POST /efbx/gsx/v2/command`
- `POST /efbx/gsx/v2/menu`
- `POST /efbx/gsx/v2/menu/pick`
- `POST /efbx/gsx/v2/msfs-departure-handover`
- `POST /efbx/gsx/v2/refuel`
- `POST /efbx/gsx/v2/self-manoeuvring-departure`

### `/efbx/image` (2)

- `GET /efbx/image/get`
- `POST /efbx/image/upload`

### `/efbx/launcher` (1)

- `POST /efbx/launcher`

### `/efbx/launchpad` (3)

- `GET /efbx/launchpad/config`
- `GET /efbx/launchpad/scan`
- `POST /efbx/launchpad/config`

### `/efbx/lido` (4)

- `GET /efbx/lido/navaids`
- `GET /efbx/lido/navaids/status`
- `GET /efbx/lido/waypoints`
- `GET /efbx/lido/waypoints/status`

### `/efbx/liveactivity` (1)

- `POST /efbx/liveactivity/register`

### `/efbx/manuals` (7)

- `GET /efbx/manuals/get`
- `GET /efbx/manuals/render`
- `POST /efbx/manuals/createfolder`
- `POST /efbx/manuals/delete`
- `POST /efbx/manuals/move`
- `POST /efbx/manuals/rename`
- `POST /efbx/manuals/upload`

### `/efbx/mobile-app` (1)

- `POST /efbx/mobile-app/qr`

### `/efbx/msfs` (2)

- `GET /efbx/msfs/jetway`
- `POST /efbx/msfs/jetway`

### `/efbx/navdata` (3)

- `GET /efbx/navdata/airways.pmtiles`
- `GET /efbx/navdata/waypoints.pmtiles`
- `GET /efbx/navdata/navaids.pmtiles`

### `/efbx/navigation` (3)

- `GET /efbx/navigation/search`
- `POST /efbx/navigation/magnetictrack`
- `POST /efbx/navigation/winds`

### `/efbx/navigraph` (4)

- `GET /efbx/navigraph/session`
- `POST /efbx/navigraph/auth`
- `POST /efbx/navigraph/disconnect`
- `POST /efbx/navigraph/refresh`

### `/efbx/privacy` (2)

- `GET /efbx/privacy`
- `POST /efbx/privacy`

### `/efbx/private-store` (1)

- `POST /efbx/private-store`

### `/efbx/raven` (2)

- `POST /efbx/raven/settings`
- `POST /efbx/raven/embed`

### `/efbx/routemanual` (1)

- `GET /efbx/routemanual/grid-mora`

### `/efbx/runways` (3)

- `GET /efbx/runways`
- `GET /efbx/runways/`
- `GET /efbx/runways/intersections`

### `/efbx/scratchpad` (2)

- `GET /efbx/scratchpad`
- `POST /efbx/scratchpad`

### `/efbx/screenshots` (6)

- `GET /efbx/screenshots/get`
- `GET /efbx/screenshots/render`
- `GET /efbx/screenshots/take`
- `POST /efbx/screenshots/delete`
- `POST /efbx/screenshots/save`
- `POST /efbx/screenshots/share`

### `/efbx/setpayload` (1)

- `POST /efbx/setpayload`

### `/efbx/settings` (13)

- `GET /efbx/settings/appids`
- `GET /efbx/settings/apps`
- `GET /efbx/settings/backups`
- `GET /efbx/settings/events`
- `GET /efbx/settings/get`
- `GET /efbx/settings/windows-startup`
- `POST /efbx/settings/createuser`
- `POST /efbx/settings/backups`
- `POST /efbx/settings/profileimage`
- `POST /efbx/settings/store`
- `POST /efbx/settings/user`
- `POST /efbx/settings/username`
- `POST /efbx/settings/windows-startup`

### `/efbx/sigwx` (1)

- `GET /efbx/sigwx/*`

### `/efbx/simbrief` (6)

- `GET /efbx/simbrief`
- `GET /efbx/simbrief/json`
- `GET /efbx/simbrief/refresh`
- `GET /efbx/simbrief/request-id`
- `GET /efbx/simbrief/xml`
- `POST /efbx/simbrief/refresh`

### `/efbx/simconnect` (2)

- `GET /efbx/simconnect/health`
- `POST /efbx/simconnect/reconnect`

### `/efbx/simdata` (10)

- `GET /efbx/simdata`
- `GET /efbx/simdata/cancelfueling`
- `GET /efbx/simdata/finalloadsheet`
- `GET /efbx/simdata/fuelingstatus`
- `GET /efbx/simdata/getdata`
- `GET /efbx/simdata/getfuel`
- `GET /efbx/simdata/resetuplift`
- `POST /efbx/simdata/fuelingplan`
- `POST /efbx/simdata/setfuel`
- `POST /efbx/simdata/storedata`

### `/efbx/social` (19)

- `GET /efbx/social/blocked`
- `GET /efbx/social/friends`
- `GET /efbx/social/presence`
- `GET /efbx/social/presence-track`
- `GET /efbx/social/privacy`
- `GET /efbx/social/realtime-token`
- `GET /efbx/social/requests`
- `GET /efbx/social/search`
- `GET /efbx/social/summary`
- `GET /efbx/social/shared-screenshot-url`
- `GET /efbx/social/shared-screenshots`
- `GET /efbx/social/own-screenshot-shares`
- `POST /efbx/social/block`
- `POST /efbx/social/privacy`
- `POST /efbx/social/remove`
- `POST /efbx/social/request`
- `POST /efbx/social/respond`
- `POST /efbx/social/revoke-screenshot`
- `POST /efbx/social/unblock`

### `/efbx/tiles` (1)

- `GET /efbx/tiles/*`

### `/efbx/turnaround` (2)

- `GET /efbx/turnaround/status`
- `POST /efbx/turnaround/action`

### `/efbx/user` (1)

- `GET /efbx/user/logout`

### `/efbx/vatsim` (1)

- `POST /efbx/vatsim/disconnect`

### `/efbx/version` (1)

- `GET /efbx/version`

### `/efbx/vpilot` (4)

- `GET /efbx/vpilot/events`
- `GET /efbx/vpilot/messages`
- `GET /efbx/vpilot/status`
- `POST /efbx/vpilot/message`

### `/efbx/weather` (5)

- `GET /efbx/weather/daylight`
- `GET /efbx/weather/faa-atis`
- `GET /efbx/weather/precipitation/*`
- `GET /efbx/weather/vatsim-atis`
- `POST /efbx/weather/metar`

### `/efbx/wf2024` (4)

- `GET /efbx/wf2024/aircraft`
- `GET /efbx/wf2024/data/*`
- `GET /efbx/wf2024/vatsim-history/manifest.json`
- `GET /efbx/wf2024/vatsim-history/chunks/*`

### `/efbx/windy` (1)

- `GET /efbx/windy/embed`

### `aircraft` (2)

- `GET /aircraft/installed`
- `GET /aircraft/installed/rescan`

### `auth` (1)

- `POST /auth`

### `gsx` (1)

- `POST /gsx/setpax`

### `ini` (1)

- `POST /ini/setfuel`

### `oauth` (5)

- `GET /oauth/callback`
- `GET /oauth/close`
- `GET /oauth/login`
- `POST /oauth/vatsim/refresh`
- `POST /oauth/vatsim/validate`

### `scenery` (2)

- `GET /scenery/installed`
- `GET /scenery/installed/rescan`

### `simdata` (1)

- `GET /simdata/status`

### `tfdi` (1)

- `POST /tfdi/md11/setfuel`
