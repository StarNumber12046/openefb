# The pictures of the pilot and of the aircraft

The connector of efbX lets the pilot choose a picture for the background of the
application, and it shows the picture of the aircraft of the flight of the
pilot.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`: the picture of the background
at the line 28824 and the picture of the aircraft at the line 8312.

## `POST /efbx/image/upload`

The route keeps the picture that the pilot chose for the background of the
application.

The body of the request is the picture itself. The route accepts two kinds of
request:

- a request whose body is the picture, with the kind of the picture in the
  header `Content-Type` and the name of the file in the header `X-File-Name`;
- a request whose body is a form of the kind `multipart/form-data`, which
  carries the file of the picture.

A request of another kind is refused with `400` and

```json
{ "success": false, "error": "unsupported_upload_content_type" }
```

A body that holds no picture is refused with `400` and

```json
{ "success": false, "error": "missing_image_data" }
```

Bytes that are not a picture are refused with `400` and

```json
{ "success": false, "error": "unsupported_image_type" }
```

A picture that is larger than 12 582 912 bytes is refused with `400` and

```json
{ "success": false, "error": "image_too_large" }
```

The original keeps the picture in the file `bg.json` of the folder `img` of the
data of the application. The file holds the name of the file, the kind of the
picture, the number of the bytes, the text of base64 of la picture, the address
of the picture and the moment of the writing:

```json
{
  "success": true,
  "backgroundImg": "custom",
  "fileName": "sky.png",
  "mimeType": "image/png",
  "sizeBytes": 1234,
  "base64": "iVBORw0KGgo…",
  "dataUrl": "data:image/png;base64,iVBORw0KGgo…",
  "savedAtUtc": "2026-12-17T10:11:12.1234567Z"
}
```

A successful request is answered with `200` and

```json
{
  "success": true,
  "backgroundImg": "custom",
  "savedPath": "C:\\Users\\Pilot\\AppData\\Roaming\\efbX\\img\\bg.json",
  "fileName": "sky.png",
  "mimeType": "image/png",
  "sizeBytes": 1234
}
```

The original reads the kind of the picture from the first bytes of the file,
and it accepts the pictures of PNG, of JPEG, of WEBP and of GIF.

## `GET /efbx/aircraft/image`

The route shows the picture of the aircraft of the flight of the pilot. The
registration of the aircraft is the field `registration` of the query.

The original writes the registration without its spaces, its dashes and its
underscores, and it writes it in upper case. A registration that holds more
than twelve characters, or that holds a character that is not a letter or a
digit, is refused with `400` and

```json
{
  "success": false,
  "source": "efbx",
  "error": "invalid_registration",
  "detail": "registration must contain between 1 and 12 letters or numbers"
}
```

The original asks the service of efbX for the picture of the aircraft and keeps
the answer of the service in a cache of its own: a picture that it found is
kept for twenty-four hours and the answer that a picture does not exist is kept
for fifteen minutes. The cache holds at most 256 pictures.

A successful request is answered with `200` and the answer of the service, with
the picture of the aircraft and the picture of its thumbnail:

```json
{
  "success": true,
  "source": "planespotters",
  "regNo": "GABCD",
  "image_src": "https://cdn.planespotters.net/photo.jpg",
  "thumbnail_large": { "src": "https://cdn.planespotters.net/photo.jpg" },
  "photographer": "A Photographer"
}
```

The original accepts only the pictures whose address names `planespotters.net`
or `plnspttrs.net` and uses the secure protocol. A picture of another address
is refused with `502` and

```json
{
  "success": false,
  "source": "efbx",
  "regNo": "GABCD",
  "error": "aircraft_image_service_unavailable"
}
```

A service that cannot be reached is answered with the bytes that the cache
holds, even when they expired. A service that cannot be reached and a cache
that holds nothing are refused with `502` and the same answer.

### The seams of the port

- The route of the background writes the file `img/bg.json` of the data of the
  application, with the same fields as the original.
- The route of the picture of the aircraft uses
  `images::AircraftImageService`, whose address is configurable with
  `ServerHandle::set_aircraft_image_origin`, so that the tests may point the
  route at a mock service.
- The port does not decode the pictures of WEBP and of GIF, because the library
  of pictures of the port knows no other format. The port reads the kind of the
  picture from the first bytes of the file, exactly like the original.
