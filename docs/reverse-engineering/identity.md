# The name and the picture of the account

The connector of efbX lets the pilot change the name of the account and the
picture of the account. Both changes are asked of the backend of efbX, because
the account of the pilot lives in the cloud.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`: the picture of the account at
the line 29360 and the name of the account at the line 30783.

## `POST /efbx/settings/profileimage`

The route reads the picture of the account as a text of a picture, cuts the
middle of it to a square and asks the backend of efbX to keep it.

The body is a document of JSON with the field `dataUrl`:

```json
{ "dataUrl": "data:image/png;base64,…" }
```

The text of the picture must name one of the kinds of picture that the
original knows, and it must carry the data of the picture as a text of base64:

| The kind | The original |
| --- | --- |
| `image/png` | yes |
| `image/jpeg` | yes |
| `image/webp` | yes |
| `image/gif` | yes |

A text that holds more than 14 680 064 characters, or that is empty, is refused
with `400` and

```json
{ "success": false, "error": "missing_or_oversized_image" }
```

A pilot that is not signed in is refused with `401` and

```json
{ "success": false, "error": "signed_in_user_unavailable" }
```

The original cuts the picture to a square of a hundred pixels and writes it
again as a picture of PNG. The answer of a successful request is `200` and

```json
{
  "success": true,
  "width": 100,
  "height": 100,
  "mimeType": "image/png",
  "userImg": "iVBORw0KGgo…"
}
```

The field `userImg` holds the text of base64 of the picture, without the
`data:` address that the frontend may build around it. The original sends the
same text to the backend of efbX, in the field `userImg` of the form of the
request.

A backend that refuses the change is answered with the status of the backend
and

```json
{
  "success": false,
  "error": "profile_image_update_rejected",
  "detail": "…"
}
```

A backend that answers with `success` set to `false` is answered with `400` and
the error of the backend.

## `POST /efbx/settings/username`

The route asks the backend of efbX to keep the new name of the account.

The body is a document of JSON with the field `username`:

```json
{ "username": "new_name" }
```

The name must hold between three and sixty-four characters, and every character
must be a letter of the English alphabet, a digit, a point, a dash or an
underline. A name that the original refuses is answered with `400` and

```json
{
  "success": false,
  "error": "invalid_username",
  "message": "Username must be between 3 and 64 characters and can only contain letters, numbers, dots, hyphens and underscores."
}
```

A pilot that is not signed in is refused with `401` and

```json
{ "success": false, "error": "signed_in_user_unavailable" }
```

The original sends the new name to the backend of efbX in the field `username`
of the form of the request, with the access code of the account in the header
`Authorization`. A successful request is answered with `200` and

```json
{ "success": true, "username": "new_name" }
```

A backend that cannot be reached is answered with `503` and

```json
{ "success": false, "error": "username_service_unavailable" }
```

### The seams of the port

- The routes of the account use `identity::UserProfileService`, whose address
  is configurable with `ServerHandle::set_user_profile_origin`, so that the
  tests may point the routes at a mock service.
- The port reads the pictures of PNG and of JPEG, because the library of
  pictures of the port knows no other format. The original rasterizes the
  pictures of WEBP and of GIF before it cuts them.
- The port cuts the picture with the filter `Triangle`, while the original
  draws it with the interpolation of the highest quality of .NET. The size of
  the picture of the answer is the same.
