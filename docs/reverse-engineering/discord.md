# The link of Discord

The connector links the account of efbX with the servers of Discord. It relays
the routes of the link to the backend of efbX, and it shares the screenshots of
the pilot with the service that holds them.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`:

- `WebServer.cs:43303` — `HandleDiscordLinkProxyAsync`, the routes of the link.
- `WebServer.cs:43381` — `HandleDiscordScreenshotPostAsync`, the share of a
  screenshot in Discord.
- `WebServer.cs:3380` — the clients of the services of Discord and their
  timeouts.

The port holds these routes in `crates/openefb-server/src/discord.rs`.

## The addresses of the services

| The variable | The address of the original | The service |
| --- | --- | --- |
| `OPENEFB_ORIGIN_DISCORD` | `https://api2.efbx.io/discord/` | the link of the account |
| `OPENEFB_ORIGIN_DISCORD_SCREENSHOTS` | `https://discord-screenshots.efbx.io/` | the screenshots of the pilot |

The setter of the server is `ServerHandle::set_discord_origins`, which takes
the address of the link and the address of the screenshots.

The original gives the link of Discord a timeout of twenty-five seconds and the
share of a screenshot a timeout of sixty-five seconds, and it does not follow
the redirects of the share of a screenshot.

## The routes of the link

| The route of the connector | The method | The service of the backend |
| --- | --- | --- |
| `GET /efbx/discord/status` | read | `status.php` |
| `GET /efbx/discord/screenshot-destinations` | read | `screenshotDestinations.php` |
| `POST /efbx/discord/connect` | write | `connect.php` |
| `POST /efbx/discord/disconnect` | write | `disconnect.php` |
| `POST /efbx/discord/open` | write | `openDiscordLaunch.php` |

The original accepts these routes only when the header `X-EFBX-Discord-UI`
holds the value `1`. A request without that header earns the state 403 and the
body `{"success":false,"error":"Invalid Discord request"}`.

A request without an access code earns the state 401 and the body
`{"success":false,"error":"Not signed in"}`.

A reading of a route that changes the link, or a write of a route that reads
the link, earns the state 405 and the body
`{"success":false,"error":"Method not allowed"}`.

The route of the destinations of the screenshots accepts the query `guild`,
which names a server of Discord. The original accepts only a number of fifteen
to twenty-five digits, and it refuses any other value with the state 400 and
the body `{"success":false,"error":"Invalid Discord server"}`.

The original sends the access code of the account in the header
`Authorization: Bearer`, and it sends the body `{}` with the content type
`application/json` in the routes that change the link.

It copies the state and the body of the answer of the backend, it names the
content type `application/json; charset=utf-8` and it sets the header
`Cache-Control: no-store`. When the service cannot be reached, the original
answers with the state 502 and the body
`{"success":false,"error":"Discord cloud API unavailable"}`.

## The share of a screenshot

| The route of the connector | The destinations |
| --- | --- |
| `POST /efbx/discord/post-screenshot` | the default destination |
| `POST /efbx/discord/post-to-server` | the channel that the body names |
| `POST /efbx/discord/post-to-destinations` | the list of the destinations that the body names |

The original accepts these routes only with the method `POST` and with the
header `X-EFBX-Discord-UI` that holds the value `1`. Any other request earns
the state 403 and the body `{"success":false,"error":"Invalid request"}`.

A body that is longer than sixteen kilobytes earns the state 413 and the body
`{"success":false,"error":"Request too large"}`.

The original refuses a request that names another origin in the header
`Origin` with the state 403 and the body
`{"success":false,"error":"Cross-origin sharing denied"}`. A request that names
no origin is accepted.

The original shares one screenshot at a time. A request that arrives while
another share is in progress earns the state 429 and the body
`{"success":false,"error":"Another share is in progress"}`.

The body of the request is a document of JSON with the fields `id`,
`caption`, and, for the route of a channel, `channelId`, and, for the route of
the list of the destinations, `destinations`. A body that is not a document of
JSON earns the state 400 and the body
`{"success":false,"error":"Invalid request JSON"}`.

The list of the destinations holds between one and three names, and every name
is either `community` or a number of fifteen to twenty-five digits that names a
server of Discord. The names must not repeat themselves. A list that breaks
this rule earns the state 400 and the body
`{"success":false,"error":"Choose between one and three valid Discord destinations"}`.

The route of a channel accepts only a number of fifteen to twenty-five digits.
Any other value earns the state 400 and the body
`{"success":false,"error":"Choose a Discord channel"}`.

The original refuses a screenshot whose name is not safe, whose name is longer
than one hundred and sixty characters, or whose caption is longer than four
hundred characters, with the state 400 and the body
`{"success":false,"error":"Invalid screenshot or caption"}`.

A screenshot that does not exist earns the state 404 and the body
`{"success":false,"error":"Screenshot not found"}`. A screenshot that is empty
or that is larger than eight megabytes earns the state 413 and the body
`{"success":false,"error":"Screenshot must be under 8 MB"}`.

## The share of a screenshot with the backend

The original asks the backend for a ticket of the share with the body

```json
{"caption":"<the caption>","size":<the size of the picture>,"mime":"<the media type>"}
```

The route of a channel adds the field `channelId`, and the route of the list
of the destinations adds the field `destinations`.

When the backend refuses the ticket, the original answers with the state of the
backend, or with the state 502 when the backend answered with a state of
success, and with the body `{"success":false,"error":"<the error>"}`.

When the backend returns a ticket, the original reserves the room of the
screenshot with the route `reserve` of the service of the screenshots, and it
sends the picture to the route `upload` of that service. It sends the ticket
in the header `Authorization: Bearer`.

The route of the list of the destinations answers with the state 200 and the
body `{"success":true,"results":[...]}` with every answer of the share. The
other routes answer with the first answer of the share, with the state 200 when
that answer holds `"success":true` and with the state 502 otherwise.

When the service of the screenshots cannot be reached, the original answers
with the state 502 and the body
`{"success":false,"error":"Screenshot sharing is currently unavailable"}`.
