# The downloads of the applications

The connector of efbX downloads the applications of the store of efbX, keeps
the order that the pilot chose, installs the applications of the onboarding of
the account and removes the applications that the account does not use any
more.

Every route of this group talks to a service of the vendor. The port keeps the
same contracts, but the addresses of the services are configurable and the
port has no address of its own: a missing address disables the part that
needs it, until the replacement of the origin of efbX is merged.

The source is the decompiled `WebServer.cs` and `Program.cs` of
`efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

## The addresses of the services

| Address | The service of the vendor | The setter of the port |
| --- | --- | --- |
| The repository of the packages | `https://repo.efbx.io/download.php` | `ServerHandle::set_app_repository_origin` |
| The records of the installations | `https://api2.efbx.io/apps/` | `ServerHandle::set_app_records_origin` |
| The order of the applications | `https://efbx.io/php/updateUserApp.php` | `ServerHandle::set_app_order_origin` |

Every address ends with a slash. The port appends the path of the service to
the address, the way the original appends it to its own address.

## The download of a package

`POST /efbx/apps/install` starts the download of a package in the background.

The request carries the folder of the application and the identifier of its
package:

```json
{"folderName": "eBrief", "repoId": "EBRIEF"}
```

The answer of the original is `202` with the body `{"started":true}`. The
progress of the installation is published by
`GET /efbx/apps/install/status`.

The original refuses the request when the body does not name the application
with the status `400` and the text `Missing or invalid folderName or repoId`,
and when the body cannot be read with the status `500` and the text
`Install failed to start: {message}`.

The original refuses the RouteManual of Navigraph (`WGE2Y4D`) without the
entitlement of the account with the status `403` and the body
`{"success":false,"error":"premium_apps_required"}`, and it refuses the
retired RouteManual Lite (`RMLITE`) with the status `410` and the body
`{"success":false,"error":"routemanual_lite_retired"}`. It refuses a second
installation while the first one runs with the status `409` and the text
`Another install is already in progress`.

### The download itself

`Program.DownloadAndExtractEfbFilesAsync` (`Program.cs:9226`) does the work:

1. The identifier of the package and the folder of the application must match
   `\A[A-Za-z0-9_-]+\z`, otherwise the original throws
   `ArgumentException("Invalid app ID or folder.")`.
2. The package is downloaded from
   `https://repo.efbx.io/download.php?file=<repoId>.zip&stream=<stream>` with
   the headers `X-efbX-App: efbX` and `Authorization: Bearer <accessCode>`.
   The timeout of the download is ten minutes.
3. The answer must carry the header `X-efbX-App-Hash` with a digest of 64
   hexadecimal characters. The original refuses the package without the header
   with `InvalidDataException("Package server did not return a verification
   hash.")` and a header that is not a digest with
   `InvalidDataException("Invalid package verification hash.")`.
4. The progress of the download runs from `5` (`Downloading {itemName}`) to
   `80`. The original uses the length of the answer for the percentage and
   uses `50` when the length is unknown.
5. Every path of the archive must begin with the folder of the application and
   must not contain `..`, `.` or `:`, otherwise the original throws
   `InvalidDataException("Unexpected path inside app package.")`.
6. The progress of the verification is `85` (`Verifying {itemName}`). The
   original extracts the archive and compares the hash of the extracted folder
   with the published hash. A package that does not match throws
   `InvalidDataException("Downloaded app does not match its published hash.")`.
7. The progress of the installation is `95` (`Installing {itemName}`). The
   original moves the old folder of the application to a backup and moves the
   extracted folder in its place. It restores the old folder when the
   replacement fails.
8. The progress of the ready application is `100` (`{itemName} ready`).

The original retries the failures of the network and of the disk up to three
times with a pause of 1500 milliseconds between the attempts. It gives up
immediately when the package itself is wrong. The message of the last failure
is `IOException("Unable to download {itemName} after 3 attempts.")`.

### The folder of the work

The original does not extract the package into the temporary folder of the
operating system. It creates a folder beside the folder of the frontend:

```text
<parent of the frontend root>\.efbx-package-<32 hexadecimal characters>
```

The folder of the backup of the replaced application lives inside it, and every
attempt extracts into `<work>\extract-<attempt>`. The port keeps the same
layout, so the process needs the right to write next to the frontend root.

The original `efbX.exe` asks for the rights of an administrator in its
manifest, so the folder of the work and the folder of the application are
writable under `C:\Program Files`. A port that runs without those rights
fails the installation with the message of the operating system, for example
`Access is denied. (os error 5)`, and the route of the state of the
installation reports the failure in its `Error` field. The environment
variable `OPENEFB_FRONTEND_ROOT` chooses another folder of the frontend for a
run without the rights of an administrator.

### The hash of a folder

`Hash.CalculateFolderHash` (`Hash.cs:29`) hashes every file of the folder in
the order of their paths and feeds the digest of every file into the digest
of the folder. The result is the hexadecimal text of the digest, in lower
case.

The original leaves the navigation data of the RouteManual of Navigraph out of
the hash, because the account owns that data. The files that are left out are
`navigation.dat` and the files whose name is `nav` followed by four digits
and the extension `.dat`, when they lie directly in the folder of the
RouteManual.

The port computes the same hash. The sort of the files uses the separator of
Windows, because the separator takes part in the comparison of the original.

## The record of an installation

`POST /efbx/apps/install` writes the record of the installation to the
backend of efbX after the download, with the progress `90`
(`Updating cloud install record`).

`PostCloudInstallRecordAndRefreshAppsAsync` (`WebServer.cs:11762`) posts the
field `appID=<repoId>` to
`https://api2.efbx.io/apps/addUserApp.php?stream=<stream>` with the token of
the account. The answer must carry the identifier of the account in the field
`userID` (or `userId`), and the identifier must be a number that is larger
than zero.

`POST /efbx/apps/uninstall` removes the folder of the application and posts
the record of the removal to
`https://api2.efbx.io/apps/removeUserApp.php?stream=<stream>` with the same
field `appID`. The answer of the original is `200` with the body
`{"uninstalled":true}`. A failure answers the status `500` with the text
`Uninstall failed: {message}`.

The original needs a token of the account for the removal and answers the
status `401` with the text `No authenticated efbX access token is available`
without one.

## The order of the applications

`POST /efbx/apps/reorder` and `POST /efbx/apps/draft-order` answer with the
same handler.

The request carries the order in the field `appOrder`, which must be an array
of texts that are not empty. The original refuses the request without the
field with the status `400` and the text `Missing or invalid appOrder`, and
it refuses a request without a token of the account with the status `401` and
the text `No authenticated efbX access token is available`.

`SaveLocalAppOrderAsync` (`WebServer.cs:10636`) keeps the order of the
applications of the backend, adds the applications that the pilot moved to
the front and keeps the applications that the backend published. The order is
written in the draft of the account, in the file
`<UserRoot>/app-order-<stream>.pending.json`, and it is applied to the
programs of the frontend.

The draft is the record `AppOrderDraft` (`WebServer.cs:648`):

```json
{"BaseRevision": null, "BaseOrder": ["EBRIEF"], "Order": ["WGE2Y4D", "EBRIEF"]}
```

The original writes the draft atomically, through a temporary file that it
moves over the draft.

The original sends the draft to the backend of efbX the next time the session
of the account is loaded and when the connector stops. It posts the field
`appOrder` and, when it knows it, the field `appOrderRevision` to
`https://efbx.io/php/updateUserApp.php?stream=<stream>`. The answer of the
port is `200` with the body `{"reordered":true}`.

The revision of the order of the backend comes from the header
`X-Efbx-App-Order-Revision` of the answer of the catalogue of the account.
The original keeps it only when the header names a digest of 64 hexadecimal
characters, and it keeps it in the field `BaseRevision` of the draft.

The port sends the order right away when it knows the address of the backend,
and keeps the draft on the disk of the account when the backend refuses it or
when the address is unknown.

## The onboarding of the applications

`POST /efbx/apps/onboarding/install` installs an application of the onboarding
of the account. The original answers `202` with the body `{"started":true}`
and keeps the identifier of the application in the journal of the onboarding,
in the file `<UserRoot>/onboarding-apps-<stream>.pending.json`.

The journal is a list of the record `PendingOnboardingApp`
(`WebServer.cs:1996`):

```json
[{"Id": "EBRIEF", "Folder": "eBrief"}]
```

`POST /efbx/apps/onboarding/commit` tells the backend of efbX about every
application of the journal. The original keeps only the applications whose
`app.bin` exists in the tree of the frontend, posts the field `appIDs` with
the JSON of the identifiers to
`https://api2.efbx.io/apps/addUserApp.php?stream=<stream>` and removes the
journal when the backend has remembered them.

The answer of the original is `200` with the body `{"committed":true}` or
`{"committed":false}`. A failure answers the status `503` with the body
`{"error":"onboarding_apps_save_pending"}` and keeps the journal.

## The retirement of the RouteManual Lite

`POST /efbx/apps/retire-routemanual-lite` removes the retired route manual
of the installation and tells the backend of efbX that the account does not
use it any more.

The original needs a token of the account and answers the status `401` with
the body `{"success":false,"error":"login_required"}` without one.

The answer of the original is `200` with the body:

```json
{"success": true, "removed": true, "migrated": false, "dataBackup": ""}
```

A failure answers the status `503` with the body
`{"success":false,"error":"migration_retry_required"}`.

## The stream of the repository

`GET /efbx/apps/stream` publishes the stream of the repository that the
account may use. The original resolves the stream with the group of the
account and answers `200` with the body `{"success":true,"stream":"public"}`.
The answer is never cached.

`Program.GetAppStreamAsync` (`Program.cs:10898`) maps the group of the
account to the stream: `0` is `public`, `1` is `beta`, `2` is `alpha` and `3`
is `dev`. It asks the backend of efbX for the group with a machine identity,
and it throws `Cannot resolve app stream without machine identity.` without
one.

A failure of the route answers the status `503` with the body
`{"success":false,"error":"app_stream_unavailable"}`.
