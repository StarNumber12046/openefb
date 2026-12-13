# The manual routes

The manuals of the account are the documents of the pilot. The connector
keeps them in a folder on the disk, answers them as a tree of folders and
documents, serves the documents itself and lets the frontend upload, rename,
move and remove them.

The sources are the decompiled `WebServer.cs` and `UserDataStorage.cs` of
`efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

The routes of the manuals belong to the caller `manuals`:

- `GET /efbx/manuals/*`
- `POST /efbx/manuals/*`

The route manual and the viewer of PDF may call `GET /efbx/manuals/render` and
`POST /efbx/manuals/upload`. The shell and the connector may call every
registered route.

## The folder of the manuals

The original keeps the manuals in `Manuals` of the folder of the account
(`%APPDATA%\efbX\Users\<account>\Manuals`). The port keeps them in `Manuals`
of the folder of the application data.

The connector creates the folder when it does not exist. Only the documents
of PDF (`.pdf`) and of HTML (`.html` and `.htm`) belong to the tree; every
other file is ignored.

## `GET /efbx/manuals/get`

The route answers the tree of the manuals. The answer is the JSON array of
the children of the root of the tree, indented with two spaces.

A folder of the tree has these fields:

| Field | Type | Note |
| --- | --- | --- |
| `id` | string | `folder-` and the relative path without its separators |
| `type` | string | always `folder` |
| `title` | string | the name of the folder |
| `relativePath` | string | the path of the folder relative to the root, with `/` |
| `children` | array | the folders and the documents of the folder |

A document of the tree has these fields:

| Field | Type | Note |
| --- | --- | --- |
| `id` | string | `manual-` and the relative path without its separators |
| `type` | string | `pdf` or `html` |
| `title` | string | the name of the document without its extension |
| `subtitle` | string | the day of the change, `dd MMMM yyyy` in the local time |
| `url` | string | `/efbx/manuals/render?path=<the escaped relative path>` |
| `relativePath` | string | the path of the document relative to the root, with `/` |
| `fileName` | string | the name of the document |
| `lastModifiedUtc` | string | the moment of the change, `o` format |
| `sizeBytes` | number | the size of the document |

The folders come before the documents and both of them are sorted without
regard to case.

The identifier of an item is built from the letters, the digits and the
separators of the relative path: the name is lowered, every space, dash,
underscore and dot becomes a dash and the dashes at the ends are removed. A
name without a letter or a digit becomes `item`.

## `GET /efbx/manuals/render`

The route serves a document of the manuals. The parameter `path` holds the
path of the document relative to the root of the manuals.

1. A request without the parameter answers `400` with the text
   `Missing 'path' parameter.`
2. A path that leaves the folder of the manuals answers `403` with the text
   `Forbidden path.`
3. A document that does not exist and a file that is neither a document of
   PDF nor a document of HTML answer `404` with the text `Manual not found.`

The answer carries the type of the document (`application/pdf` or
`text/html; charset=utf-8`) and the header `X-Content-Type-Options: nosniff`.
A document of HTML carries the header `Content-Security-Policy`:

```
sandbox allow-scripts; default-src 'self' data: blob: https: http:; style-src 'self' 'unsafe-inline' https: http:; script-src 'self' 'unsafe-inline' 'unsafe-eval' https: http:; img-src 'self' data: blob: https: http:; font-src 'self' data: https: http:;
```

## `POST /efbx/manuals/upload`

The body of the request is a JSON object with the fields `folderPath`,
`fileName` and `fileBase64`.

1. A body that the connector cannot read answers `400` with the text
   `Invalid upload payload.`
2. A folder that leaves the folder of the manuals answers `403` with the text
   `Forbidden destination folder.`
3. A body without a name answers `400` with the text `Missing file name.`
4. A file that is neither a document of PDF nor a document of HTML answers
   `400` with the text `Only PDF and HTML files are allowed.`
5. A body without data answers `400` with the text `Missing file data.`
6. Data that is not base64 answers `400` with the text `Invalid file data.`
7. Empty data answers `400` with the text `The uploaded document is empty.`
8. A document of PDF that does not begin with `%PDF` answers `400` with the
   text `Uploaded file is not a valid PDF.`

A stored document answers `200` with:

```json
{
  "ok": true,
  "message": "Manual uploaded successfully.",
  "savedPath": "Aircraft/A320.pdf"
}
```

The connector keeps the document that carries the same name and gives the
new document the name `A320 (2).pdf`.

## `POST /efbx/manuals/createfolder`

The body of the request is a JSON object with the fields `parentFolderPath`
and `folderName`.

1. A body that the connector cannot read answers `400` with the text
   `Invalid folder payload.`
2. A folder that leaves the folder of the manuals answers `403` with the text
   `Forbidden destination folder.`
3. A parent that does not exist answers `404` with the text
   `Parent folder does not exist.`
4. A body without a name answers `400` with the text `Folder name is
   required.`
5. A name that holds a character that Windows does not allow answers `400`
   with the text `Folder name contains invalid characters.`
6. The name `.` or `..` answers `400` with the text `Invalid folder name.`
7. A folder that leaves the folder of the manuals answers `403` with the
   text `Forbidden folder path.`
8. A folder that exists answers `409` with the text `A folder with that name
   already exists.`

A created folder answers `200` with:

```json
{
  "ok": true,
  "message": "Folder created successfully.",
  "createdPath": "Aircraft"
}
```

## `POST /efbx/manuals/rename`

The body of the request is a JSON object with the fields `itemType`,
`relativePath` and `newName`. The type of the item is `folder`, `pdf` or
`html`.

1. A body that the connector cannot read answers `400` with the text
   `Invalid rename payload.`
2. A body without a path or without a name answers `400` with the text
   `Missing path or new name.`
3. A name that holds a character that Windows does not allow, and the name
   `.` or `..`, answer `400` with the text `Invalid new name.`
4. A path that leaves the folder of the manuals answers `403` with the text
   `Forbidden path.`
5. A folder that does not exist answers `404` with the text
   `Folder not found.`
6. A document that does not exist answers `404` with the text
   `File not found.`
7. A document whose extension does not match its type answers `400` with the
   text `The file extension must match the document type.`
8. A name that another item already carries answers `409` with the text
   `An item with that name already exists.`
9. A type that the connector does not know answers `400` with the text
   `Invalid item type.`

A renamed item answers `200` with `{"ok":true}`.

A document whose new name carries no extension keeps the extension of the
document.

## `POST /efbx/manuals/delete`

The body of the request is a JSON object with the fields `itemType` and
`relativePath`.

1. A body that the connector cannot read answers `400` with the text
   `Invalid delete payload.`
2. A body without a path answers `400` with the text `Missing item path.`
3. A path that leaves the folder of the manuals answers `403` with the text
   `Forbidden path.`
4. The root of the manuals answers `400` with the text `Cannot delete the
   manuals root.`
5. A folder that does not exist answers `404` with the text
   `Folder not found.`
6. A document that does not exist answers `404` with the text
   `File not found.`
7. A type that the connector does not know answers `400` with the text
   `Invalid item type.`

A removed item answers `200` with `{"ok":true}`. A folder is removed with
everything it holds.

## `POST /efbx/manuals/move`

The body of the request is a JSON object with the fields `itemType`,
`relativePath` and `targetFolderPath`. Only the documents of PDF and of HTML
may be moved.

1. A body that the connector cannot read answers `400` with the text
   `Invalid move payload.`
2. A body without a path and a type that is neither `pdf` nor `html` answer
   `400` with the text `Missing source path or invalid document type.`
3. A path that leaves the folder of the manuals answers `403` with the text
   `Forbidden path.`
4. A document that does not exist answers `404` with the text
   `File not found.`
5. A document whose type does not match the type of the request answers
   `400` with the text `The source file does not match the document type.`
6. A target that does not exist answers `404` with the text
   `Target folder not found.`
7. A target that already carries the document answers `409` with the text
   `File already exists in target.`

A moved document answers `200` with `{"ok":true}`.

## The port

The Rust connector keeps the manuals in
`crates/openefb-server/src/manuals.rs`. It builds the tree of the manuals,
serves the documents and changes them the way the original changes them.

The port refuses every path that leaves the folder of the manuals. The
original compares the paths as text, so a folder whose name begins with the
name of the folder of the manuals passes that comparison. The port compares
the parts of the path, which keeps the documents of the account inside the
folder of the manuals.
