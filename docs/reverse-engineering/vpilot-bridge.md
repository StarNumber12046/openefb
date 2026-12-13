# The vPilot bridge

The efbX connector talks to the vPilot plugin through four routes. The
plugin posts the radio messages of the pilot to the connector, the connector
keeps them and the frontend reads them back over a stream.

The sources are the decompiled `WebServer.cs`, `EndpointAccessPolicy.cs` and
`ConnectorApiAccess.cs` of `efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

- `POST /efbx/vpilot/message` is a registered route. `ConnectorApiAccess`
  allows it for a request from the loopback interface that carries no token,
  no cookie and none of the `Origin`, `Referer` and `Sec-Fetch-*` headers.
  The handler checks the loopback address again and answers `403` with
  `{"success":false,"ok":false,"error":"forbidden","detail":"vPilot bridge
  messages can only be posted from this PC."}` for every other address.
- `GET /efbx/vpilot/events` is a *resource route* of `ConnectorApiAccess`. It
  needs the `EFBX-Resources` cookie of the injected HTML or a valid
  `X-EFBX-Access` token.
- `GET /efbx/vpilot/messages` and `GET /efbx/vpilot/status` are ordinary
  routes of the shell and of the connector.

## `POST /efbx/vpilot/message`

The original reads the body of the request and parses it as a JSON object.

1. A blank body answers `400` with `{"success":false,"ok":false,
   "error":"empty_body"}`.
2. A body that is not a JSON object answers `400` with the error
   `invalid_json`.
3. The message is read from the fields of the object:
   - the kind from `kind`, or from `type` when the field `kind` is missing;
   - the sender from `from`;
   - the text from `message`;
   - the callsign from `callsign`;
   - the moment of the reception from `receivedUtc`.
   Every field is trimmed. A missing or blank field falls back to `message`
   for the kind, to `vPilot` for the sender and to an empty text for the
   others.
4. A blank text answers `400` with the error `missing_message`.
5. The message receives the next identifier, starting at one. A missing
   `receivedUtc` becomes the current UTC moment in the format of Newtonsoft
   (seven fractional digits and the `Z` suffix).
6. The connector remembers the last two hundred messages, the newest ones
   replace the oldest. It also remembers that the plugin was seen, the
   moment of the last message, the callsign and the kind of that message.
7. The message is published to the clients of the event stream.
8. The answer is `200` with `{"success":true,"ok":true,"id":<identifier>}`.

## `GET /efbx/vpilot/messages`

The route answers the messages that are newer than the identifier of the
query parameter `since` and returns at most the number of the query parameter
`limit`.

- `since` is a number. A value that is not a number counts as zero.
- `limit` is a number between one and two hundred. A value that is not a
  number counts as two hundred.

The messages are ordered by their identifier and the answer keeps the newest
ones when the limit is smaller than the number of the messages.

The answer is `200` with

```json
{
  "success": true,
  "ok": true,
  "bridgeSeen": true,
  "lastMessageUtc": "2024-05-04T12:00:00.0000000Z",
  "lastCallsign": "DLH400",
  "lastKind": "radio",
  "messages": [
    {
      "id": 1,
      "kind": "radio",
      "from": "vPilot",
      "message": "EDDF 12 o'clock",
      "callsign": "DLH400",
      "receivedUtc": "2024-05-04T12:00:00.0000000Z"
    }
  ]
}
```

## `GET /efbx/vpilot/status`

The route reports the state of the bridge.

```json
{
  "success": true,
  "ok": true,
  "mode": "vpilot-plugin-bridge",
  "postEndpoint": "/efbx/vpilot/message",
  "messagesEndpoint": "/efbx/vpilot/messages",
  "eventsEndpoint": "/efbx/vpilot/events",
  "bridgeSeen": true,
  "lastMessageUtc": "2024-05-04T12:00:00.0000000Z",
  "lastCallsign": "DLH400",
  "lastKind": "radio",
  "messageCount": 12
}
```

## `GET /efbx/vpilot/events`

The route is the event stream of the bridge.

1. The answer is `200` with the content type `text/event-stream`, the header
   `Cache-Control: no-cache` and the header `Connection: keep-alive`. The
   body is sent in chunks.
2. The stream starts with the event

   ```json
   {"type":"vpilot_bridge_stream_connected","connectedAt":"2024-05-04T12:00:00.0000000Z"}
   ```

3. Every message of the plugin is published as

   ```json
   {"type":"vpilot_bridge_message","message":{ ... }}
   ```

4. The stream writes the heartbeat `: vpilot heartbeat <timestamp>` every
   twenty-five seconds.

## The port

The Rust connector keeps the bridge in `crates/openefb-server/src/vpilot.rs`.
It counts the messages from one, keeps the last two hundred of them, answers
the two status routes with the same documents and publishes the messages
through a broadcast channel. The event stream writes the greeting, the
messages and the heartbeat of the original.
