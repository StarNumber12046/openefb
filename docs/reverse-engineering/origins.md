# The addresses of the services of efbX

The original connector names the addresses of the services of efbX and of its
partners in its own code. The port keeps the same addresses, so that the port
works against the services of efbX, and it lets the environment replace every
address, so that the port may work against another backend later.

The addresses and the names of their environment variables are in
`crates/openefb-server/src/vendor.rs`. Every component of the connector that
talks to a service reads its address from that file when it is built.

## The rule of the environment

Every address has the name of an environment variable. The port uses these
rules:

- `OPENEFB_CLOUD_ORIGIN` is set: efbX-hosted services and the efbX presence
  service use that origin with their original paths. Other partner services
  keep their original origins. An explicitly set per-service variable still
  takes precedence.
- The environment does not name the address: the port uses the address of the
  original.
- The environment names an address: the port uses that address.
- The environment names an empty address: the port disables the service that
  the address serves, as if the service could not be reached. The routes that
  need the service answer the failure of the original.

No address of the environment holds a token or another secret. The access code
of the account and the token of the session travel in the requests, the way
the original sends them.

## The addresses

| The variable | The address of the original | The service |
| --- | --- | --- |
| `OPENEFB_ORIGIN_REPOSITORY` | `https://repo.efbx.io/` | the packages of the applications |
| `OPENEFB_ORIGIN_RECORDS` | `https://api2.efbx.io/` | the records of the installations |
| `OPENEFB_ORIGIN_ORDER` | `https://efbx.io/php/` | the order of the applications |
| `OPENEFB_ORIGIN_CHARTS` | `https://api2.efbx.io/charts/` | the charts of the account |
| `OPENEFB_ORIGIN_TILES` | `https://tiles.efbx.io/` | the archives of the tiles of the map |
| `OPENEFB_ORIGIN_SIGWX` | `https://www.simbrief.com/ofp/sigwx/tiling/tiles/` | the tiles of the significant weather |
| `OPENEFB_ORIGIN_WEATHER` | `https://weather.efbx.io/v1/` | the weather of the airports |
| `OPENEFB_ORIGIN_WEATHER_TILES` | `https://api2.efbx.io/weather/` | the tiles of the rain |
| `OPENEFB_ORIGIN_SOCIAL` | `https://api2.efbx.io/` | the social network of efbX |
| `OPENEFB_ORIGIN_PRESENCE` | `wss://efbx-presence.katiepilot.workers.dev/ws` | the service that receives the presence of the pilot |
| `OPENEFB_ORIGIN_DISCORD` | `https://api2.efbx.io/discord/` | the link of the account with Discord |
| `OPENEFB_ORIGIN_DISCORD_SCREENSHOTS` | `https://discord-screenshots.efbx.io/` | the service that receives the screenshots of Discord |
| `OPENEFB_ORIGIN_RAVEN` | `https://api2.efbx.io/raven/` | the link of the account with Raven |
| `OPENEFB_ORIGIN_NAVIGRAPH` | `https://efbx.io/php/` | the connection of Navigraph |
| `OPENEFB_ORIGIN_HISTORY` | `https://vatsim-history.efbx.io/history/v1/` | the history of VATSIM |
| `OPENEFB_ORIGIN_VALIDATE` | `https://api2.efbx.io/auth/validate.php` | the validation of the session |
| `OPENEFB_ORIGIN_REFRESH` | `https://api2.efbx.io/auth/refreshTokens.php` | the renewal of the session |
| `OPENEFB_ORIGIN_APP_STREAM` | `https://api2.efbx.io/version/checkVersion.php` | the stream of the installation |
| `OPENEFB_ORIGIN_APP_CATALOGUE` | `https://efbx.io/php/getUserApps.php` | the catalogue of the applications of the account |
| `OPENEFB_ORIGIN_APP_STORE` | `https://efbx.io/php/getAppStoreData.php` | the catalogue of the application store |
| `OPENEFB_ORIGIN_BILLING` | `https://api2.efbx.io/billing/summary-paddle.php` | the summary of the billing account |
| `OPENEFB_ORIGIN_BILLING_API` | `https://api2.efbx.io/billing/` | the service that drives the payments of the account |
| `OPENEFB_ORIGIN_DEVELOPER` | `https://api2.efbx.io/developer/` | the key of the developer and the approval of a developer |
| `OPENEFB_ORIGIN_DEV_DATA` | `https://efbx.io/data/` | the pages of the data of the developers |
| `OPENEFB_ORIGIN_ACCOUNT_PORTAL` | `https://account.efbx.io` | the portal of the account, which may read the identity of the device |
| `OPENEFB_ORIGIN_AIRLINE_LOGO` | `https://api2.efbx.io/get/airlineLogo.php` | the logos of the airlines |
| `OPENEFB_ORIGIN_FLAPPYBIRD` | `https://api2.efbx.io/get/` | the table of the scores of the game of the bird that flies |
| `OPENEFB_ORIGIN_FLAPPYBIRD_SCORE` | `https://efbx.io/php/` | the storage of the score of the game of the bird that flies |
| `OPENEFB_ORIGIN_AIRCRAFT_IMAGE` | `https://api2.efbx.io/get/planespottersImage.php` | the picture of the aircraft of the flight |
| `OPENEFB_ORIGIN_USER_PROFILE` | `https://api2.efbx.io/user/` | the name and the picture of the account |
| `OPENEFB_ORIGIN_WINDY_TICKET` | `https://api2.efbx.io/windy/embed-ticket.php` | the ticket of the map of the wind |
| `OPENEFB_ORIGIN_WINDY_APPLICATION` | `https://windy.efbx.io/` | the map of the wind of efbX |
| `OPENEFB_ORIGIN_FLIGHT_CONNECTIONS` | `https://api2.efbx.io/flight/connections.php` | the flights that connect with the flight of the pilot |
| `OPENEFB_ORIGIN_OPEN_METEO` | `https://api.open-meteo.com/v1/forecast` | the forecast of the wind of the legs of the flight |

The address of the repository, of the records and of the order is a folder, so
that the port may append the name of a file to it. The address of the
validation, of the renewal, of the stream, of the catalogue, of the store and
of the billing is the whole address of the service. The address of the logos of
the airlines, of the picture of the aircraft, of the name and of the picture of
the account, of the ticket of the map of the wind and of the connections of the
flights is the whole address of the service too. The address of the table of
the scores of the game of the bird that flies and of the storage of the score
is a folder, and the address of the map of the wind is a folder as well. The
address of the forecast of the wind of the legs of the flight is the whole
address of the service, without the parameters of the query. The address of the
presence is the whole address of the WebSocket of the service, and it accepts `wss://`
and `ws://` for a loopback address. The address of the social network, of the
link of Discord, of the screenshots of Discord, of the link of Raven, of the
service of the payments, of the service of the developers and of the service of
the data of the developers is a folder, so that the port may append the name of
a route to it.

## The addresses of the original

The sources are the decompiled `WebServer.cs`, `Program.cs`,
`VatsimHistoryCache.cs` and `AirlineBackgroundSelection.cs` of
`efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

| The service | The address in the original |
| --- | --- |
| the package of an application | `https://repo.efbx.io/download.php?file=<the application>.zip&stream=<the stream>` |
| the record of an installation | `https://api2.efbx.io/apps/addUserApp.php?stream=<the stream>` |
| the record of a removal | `https://api2.efbx.io/apps/removeUserApp.php?stream=<the stream>` |
| the stream of the installation | `https://api2.efbx.io/stream/update.php` |
| the order of the applications | `https://efbx.io/php/updateUserApp.php?stream=<the stream>` |
| the charts of the account | `https://api2.efbx.io/charts/getCharts.php` |
| the archives of the tiles | `https://tiles.efbx.io/<the folder>/<the archive>` |
| the tiles of the significant weather | `https://www.simbrief.com/ofp/sigwx/tiling/tiles/<the key>/<the zoom>/<the column>_<the row>.png` |
| the weather of the airports | `https://weather.efbx.io/v1/aviation?ids=<the airports>` |
| the tiles of the rain | `https://api2.efbx.io/weather/tile.php?z=<the zoom>&x=<the column>&y=<the row>` |
| the share of a screenshot | `https://api2.efbx.io/social/prepareScreenshotShare.php` and `https://api2.efbx.io/social/completeScreenshotShare.php` |
| the presence of the social network | `https://api2.efbx.io/social/presence.php` and `https://api2.efbx.io/social/presenceTrack.php?userId=<the pilot>` |
| the presence of the pilot | `wss://efbx-presence.katiepilot.workers.dev/ws` |
| the validation of the session | `https://api2.efbx.io/auth/validate.php` |
| the renewal of the session | `https://api2.efbx.io/auth/refreshTokens.php` |
| the version of the connector | `https://api2.efbx.io/version/checkVersion.php` |
| the catalogue of the applications of the account | `https://efbx.io/php/getUserApps.php` |
| the catalogue of the application store | `https://efbx.io/php/getAppStoreData.php` |
| the summary of the billing account | `https://api2.efbx.io/billing/summary-paddle.php` |
| the key of the developer | `https://api2.efbx.io/developer/keys.php` |
| the approval of a developer | `https://api2.efbx.io/developer/admin-approval.php` |
| the action of the billing | `https://api2.efbx.io/billing/admin-action-paddle.php` |
| the data of the developers | `https://efbx.io/data/index.php` and `https://efbx.io/data/users.php` |
| the history of VATSIM | `https://vatsim-history.efbx.io/history/v1/` |

## The origin of the account portal

The original writes the address of the portal of the account in the header
`Access-Control-Allow-Origin` of the answer of the identity of the device, so
that only the portal may read it. The port keeps the address of the original
and the environment may replace it.

## The legacy locations of the background

The original keeps three locations of the background of the home screen, and it
moves a value of the first two to the folder of the frontend:

```text
https://repo.efbx.io/bgs/
https://tiles.efbx.io/bgs/
img/bgs/
```

The port keeps the same three locations, because they name the values that the
backend of efbX already keeps for the account. They are the names of the data
of the original and not the addresses of the requests of the port, so they do
not follow the rule of the environment.

## The setters of the server

The port also lets a program replace the address of a service while it runs.
The test suite uses these setters to point a route at a mock service:

- `ServerHandle::set_app_repository_origin`,
- `ServerHandle::set_app_records_origin`,
- `ServerHandle::set_app_order_origin`,
- `ServerHandle::set_charts_origin`,
- `ServerHandle::set_tiles_origin`,
- `ServerHandle::set_sigwx_origin`,
- `ServerHandle::set_weather_origin`,
- `ServerHandle::set_weather_tiles_origin`,
- `ServerHandle::set_social_origin`,
- `ServerHandle::set_navigraph_origin`,
- `ServerHandle::set_vatsim_history_origin`,
- `ServerHandle::set_app_store_url`,
- `ServerHandle::set_billing_summary_url`,
- `ServerHandle::set_billing_api_origin`,
- `ServerHandle::set_presence_url`,
- `ServerHandle::set_discord_origins`,
- `ServerHandle::set_raven_origin`,
- `ServerHandle::set_developer_origins`,
- `ServerHandle::set_airline_logo_url`,
- `ServerHandle::set_flappybird_origins`,
- `ServerHandle::set_aircraft_image_origin`,
- `ServerHandle::set_user_profile_origin`,
- `ServerHandle::set_windy_origins`,
- `ServerHandle::set_flight_connections_origin`,
- `ServerHandle::set_open_meteo_origin`,
- `ServerHandle::set_vatsim_endpoints`.
