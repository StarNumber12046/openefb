# The social network of efbX

The connector relays the routes of the social network of efbX to the backend.
It sends the access code of the account in the header of the request and it
forwards the state, the content type and the body of the answer of the
backend.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`:

- `WebServer.cs:43631` — `CreateSocialApiRequest`, the request and its headers.
- `WebServer.cs:43641` — `HandleSocialGetRequestAsync`, the routes of the
  social network.
- `WebServer.cs:43766` — `HandleSocialPostRequestAsync`, the routes that
  change the social network.
- `WebServer.cs:28653` — `ForwardCloudResponseAsync`, the answer of the
  backend.

The port holds these routes in `crates/openefb-server/src/social_api.rs`.

## The address of the service

The original names the address of the service in its own code:
`https://api2.efbx.io/social/`. The port keeps the same address, and the
environment variable `OPENEFB_ORIGIN_SOCIAL` may replace it. The setter of the
server is `ServerHandle::set_social_origin`.

## The request

The original sends the access code of the account in the header
`Authorization: Bearer <the access code>`, the address of the connector in the
header `Origin`, and `application/json` in the header `Accept`.

The routes of a reading send the request with the method `GET`, and the routes
that change the social network send it with the method `POST` and with a
document of JSON as the body.

## The routes of a reading

| The route of the connector | The service of the backend |
| --- | --- |
| `GET /efbx/social/friends` | `friends.php` |
| `GET /efbx/social/requests` | `requests.php` |
| `GET /efbx/social/blocked` | `blocked.php` |
| `GET /efbx/social/privacy` | `privacy.php` |
| `GET /efbx/social/summary` | `summary.php` |
| `GET /efbx/social/realtime-token` | `realtimeToken.php` |
| `GET /efbx/social/presence` | `presence.php` |
| `GET /efbx/social/shared-screenshots` | `sharedScreenshots.php` |
| `GET /efbx/social/own-screenshot-shares` | `sharedScreenshots.php?ownOnly=1` |
| `GET /efbx/social/shared-screenshot-url?id=<the share>` | `sharedScreenshotUrl.php?id=<the share>` |
| `GET /efbx/social/presence-track?userId=<the pilot>` | `presenceTrack.php?userId=<the pilot>` |
| `GET /efbx/social/search?q=<the text>` | `search.php?q=<the text>` |

The original adds the query `includeOwn=1` to the route of the shares of the
screenshots when the query of the request names the field `includeOwn` with the
value `1`. Any other value leaves the query out.

The original reads the field `id` of the query of the route of a share and the
field `userId` of the query of the route of a pilot as a positive number. It
refuses the route of a share with the state 400 and the body
`{"success":false,"error":"invalid_shared_screenshot"}`, and the route of a
pilot with the state 400 and the body
`{"success":false,"error":"invalid_user"}`.

The original reads the field `q` of the query of the search of a pilot, it
removes the spaces at both ends of the text and it refuses the request when the
text is shorter than two characters or longer than sixty-four characters. It
answers the state 400 with the body

```json
{"success":false,"error":"invalid_search","message":"Search text must be between 2 and 64 characters."}
```

The port reads the escapes of the value of the query, the way the framework of
the original reads them, so that a text of the form `%20dl%20` names the text
`dl`.

## The routes that change the social network

| The route of the connector | The service of the backend |
| --- | --- |
| `POST /efbx/social/request` | `sendRequest.php` |
| `POST /efbx/social/respond` | `respondRequest.php` |
| `POST /efbx/social/remove` | `removeFriend.php` |
| `POST /efbx/social/block` | `blockUser.php` |
| `POST /efbx/social/unblock` | `unblockUser.php` |
| `POST /efbx/social/privacy` | `privacy.php` |
| `POST /efbx/social/revoke-screenshot` | `revokeScreenshotShare.php` |

The original removes the fields `userID`, `userId`, `actingUserID` and
`actingUserId` from the body of the request before it sends it to the backend,
so that the backend trusts the access code of the account and not the body of
the request.

## The answers of the connector

Every route of the social network refuses the request without an access code
with the state 401 and the body `{"success":false,"error":"not_signed_in"}`.

The original forwards the state, the content type and the body of the answer of
the backend. The content type of the answer is `application/json; charset=utf-8`
when the backend does not name one.

When the backend cannot be reached, the original answers with the state 504 and
the body `{"success":false,"error":"social_api_timeout"}` when the request ran
out of time, and with the state 502 and the body
`{"success":false,"error":"social_api_unavailable"}` when the service could not
be reached at all.
