# The game of the bird that flies

The connector of efbX publishes the table of the scores of the game of the bird
that flies and stores the score of the pilot in the backend of efbX. The port
asks the same services, so that the scores of the pilot are the same as the
scores of the original.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`: the table of the scores at the
line 27091 and the storage of the score at the line 30990.

## `GET /efbx/flappybird/leaderboard`

The route publishes the table of the scores of the game.

The query may hold the field `userID`, which names the account whose row the
frontend highlights:

```text
/efbx/flappybird/leaderboard?userID=12345
```

A `userID` that is not a number, or that is not a positive number, is refused
with `400` and

```json
{ "success": false, "error": "invalid_user_id" }
```

The original asks the backend of efbX for the table of the scores and publishes
the answer of the backend unchanged, with the status of the backend. A
successful answer holds the table of the scores:

```json
{
  "success": true,
  "scores": [
    { "userID": 12345, "name": "Pilot", "score": 42 }
  ]
}
```

The answer of the original is never kept in a cache:

```text
Cache-Control: no-store, no-cache, must-revalidate, max-age=0
Pragma: no-cache
```

## `POST /efbx/flappybird/storescore`

The route stores the score of the pilot in the backend of efbX.

The body is a document of JSON with the fields `userID` and `score`:

```json
{ "userID": 12345, "score": 42 }
```

The original reads both values as objects and writes them as texts, so that a
number and a text of a number are the same. A body that the original cannot
read, or that holds no account or no score, is refused with `400` and the text

```
Missing or invalid userID or score
```

The original sends the score to the backend of efbX in a form with the fields
`userID`, `score` and `macEnt`, where `macEnt` is the identity of the computer
of the pilot. A backend that refuses the score is answered with `500` and the
text

```
Flappy Bird score store failed: Cloud Flappy Bird score update failed: …
```

A service of the game that the port cannot reach is answered with `500` and
the text

```
Flappy Bird score store failed: the service of the game could not be reached
```

A successful request is answered with `200` and

```json
{ "stored": true }
```

### The seams of the port

- The route uses `flappybird::FlappybirdService`, whose two addresses are
  configurable with `ServerHandle::set_flappybird_origins`, so that the tests
  may point the routes at a mock service.
- The address of the table of the scores is `https://api2.efbx.io/get/`, and
  the address of the storage of the score is `https://efbx.io/php/`. The
  variable of the environment of the first is `OPENEFB_ORIGIN_FLAPPYBIRD` and
  of the second is `OPENEFB_ORIGIN_FLAPPYBIRD_SCORE`.
