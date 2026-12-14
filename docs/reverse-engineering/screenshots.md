# The screenshot routes

The screenshot routes of the connector keep the pictures that the pilot took
of the simulator, publish them to the frontend, save the pictures that the
pilot edited and remove the pictures that the pilot deleted. The sharing of a
picture asks the backend of efbX, so it waits for the replacement of the
origin.

The source is the decompiled `WebServer.cs` and `Program.cs` of
`efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

The routes of this milestone belong to the caller `screenshots`:

- `GET /efbx/screenshots/get`,
- `GET /efbx/screenshots/render`,
- `GET /efbx/screenshots/take`,
- `POST /efbx/screenshots/save`,
- `POST /efbx/screenshots/delete`,
- `POST /efbx/screenshots/share`.

The route of the picture is a resource of the connector, so the frontend may
read it without the access token of the shell.

## The storage of the pictures

The original keeps the pictures of the pilot below the folder `Screenshots` of
the account and writes the metadata of the pictures in the file
`metadata.json` of that folder. The thumbnails live in the folder
`.thumb-cache` of the same folder.

The port keeps the pictures below the folder `Screenshots` of the root of the
application, because the port stores the data of the account below one root.

### The names of the pictures

- A picture that the connector takes is named `MSFS_{yyyyMMdd_HHmmss_fff}.jpg`
  with the local time of the computer.
- A picture that the pilot edited is named `{id}_edit_{stamp}.jpg`, or
  `{id}_{stamp}.jpg` when the request carries `overwrite`.
- The identifier of a picture is its name without the extension.

The original refuses an identifier that is empty, that holds `.` or `..`, that
holds a character that Windows does not allow in a name or that holds a
separator. The port refuses the same names.

### The order of the pictures

The original enumerates the pictures of the folder with the extensions `.jpg`,
`.jpeg` and `.png`. It sorts the pictures so that the pictures of the type PNG
come last, and it sorts them by their name without regard to case. When two
pictures hold the same name, the first one of the order wins.

The original looks for the picture of a screenshot with the extensions `.jpg`,
`.jpeg` and `.png` in that order.

## `GET /efbx/screenshots/get`

The route publishes the catalogue of the pictures of the account.

- The answer is a JSON document with an indentation of two spaces. The
  content type is `application/json`.
- The keys of the document are the identifiers of the pictures and the values
  are the metadata of the pictures. A picture that the metadata does not
  describe holds empty fields.

The metadata of a picture holds the fields `Timestamp`, `Aircraft`,
`Latitude`, `Longitude`, `Altitude`, `SimDay`, `SimYear`, `SimZuluTime` and
the thumbnail of the picture in the field `Image`.

### The compact catalogue

The query `?compact=1` asks for the compact catalogue of the pictures.

- The answer holds the version of the catalogue in the field `version` and the
  entries of the catalogue in the field `items`.
- The answer carries the entity tag of the catalogue in the header `ETag` and
  the header `Cache-Control: private, no-cache`.
- The answer holds the version of the picture of every entry in the field
  `ThumbnailVersion`. The version names the moment of the last change of the
  picture and the length of the file.
- The compact catalogue does not carry the thumbnail of the picture in the
  field `Image`. The connector writes the thumbnail in the cache of the
  account instead.
- The route fails with the status 503 when the connector cannot read the
  folder of the pictures.

## `GET /efbx/screenshots/render`

The route publishes the picture of a screenshot.

- The query `?id={id}` names the picture.
- Without another query the answer holds the picture as a base64 document in
  the field `image` and the type of the picture in the field `mimeType`. The
  picture is a PNG document.
- The query `?raw=1` answers the picture itself. The content type is the type
  of the picture and the answer carries the entity tag of the picture and the
  header `Cache-Control: private, no-cache`.
- The query `?thumb=1` answers the thumbnail of the picture as a JPEG
  document.
- The route answers the status 400 when the identifier is missing or unsafe,
  the status 404 when the picture does not exist and the status 500 when the
  connector cannot read the picture.

## `GET /efbx/screenshots/take`

The route captures the window of the simulator and writes the picture in the
folder of the account.

- The answer holds `success`, `triggered`, the identifier of the picture in
  the field `id` and the name of the file in the field `fileName`.
- The route answers the status 500 with the error `Screenshot could not be
  captured. Check MSFS is open and visible.` when the connector does not find
  a window of the simulator. The route still reports `triggered: true`,
  because the operator asked for the picture.
- The route answers the status 500 with the message of the failure when the
  connector cannot write the picture.

The original finds the window of the simulator with a visible window whose
title holds `Microsoft Flight Simulator` and captures it with the Windows
Graphics Capture API. The port draws the window with the `PrintWindow`
function of Windows, which needs no additional runtime. A window that hides
itself stays black, exactly like the picture of the original when the
simulator refuses the capture.

## `POST /efbx/screenshots/save`

The route saves the picture that the pilot edited.

- The body holds the identifier of the picture in the field `id`, the picture
  in the field `dataUrl` and the flag `overwrite`.
- The `dataUrl` holds a PNG or a JPEG document in base64. The route refuses
  every other type.
- The picture may hold at most 26 214 400 bytes.
- The answer holds `saved`, the name of the file in the field `file`, the
  identifier of the picture in the field `id` and the path of the file in the
  field `path`.
- The route answers the status 400 with the field `saved: false` and the
  message of the failure in the field `error` when the picture cannot be
  saved. The original encodes the message of the failure as HTML.

## `POST /efbx/screenshots/delete`

The route removes the picture of a screenshot, its thumbnail and its metadata.

- The body holds the identifier of the picture in the field `id`.
- The answer holds `success`, the identifier of the picture in the field `id`,
  the flag `fileDeleted` and the flag `metadataRemoved`.
- The route answers the status 400 with the field `success: false` and the
  message of the failure in the field `error` when the identifier is missing
  or unsafe.

## `POST /efbx/screenshots/share`

The route shares a picture with the friends of the pilot.

- The account needs the Premium Apps entitlement and the sharing must be
  allowed in the settings of the account.
- The original asks the backend of efbX for the share of the picture. The
  port waits for the replacement of the origin.

## The mark of a free account

The original draws the mark of the application and the caption `TAKEN IN
EFBX FREE` on the picture of an account that does not hold the Premium Apps
entitlement. The port draws the same caption with a small font of its own,
because the original needs a font that the connector does not carry.
