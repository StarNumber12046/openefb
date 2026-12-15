# The flow of the updates

The connector of efbX and the launcher of efbX ask the backend of efbX for
the version of the account before they start. The launcher downloads the
installer of the update when the backend publishes a newer version, and it
verifies the installer against the manifest of the release before it runs it.

The port performs the same check with the session of the account, downloads
the installer of the update and verifies it. The port does not run the
installer: the installer of efbX replaces the installed application of the
vendor and the packaging of the launcher is still open.

The source is the decompiled `Program.cs` of the launcher under
`tools/work/decompiled/launcher/efbXLauncher/` and the decompiled
`WebServer.cs` and `Program.cs` of `efbPro_Connector` under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## The check of the version

The connector publishes the version of the account with `GET /efbx/version`.
The launcher asks the backend of efbX for the version with
`https://api2.efbx.io/version/checkVersion.php?macEnt=<entropy>` and the body
`{"currentVersion": ..., "macEnt": ...}`.

The answer names the update:

```json
{
  "success": true,
  "deviceKnown": true,
  "userGroup": 1,
  "latestVersion": "1.2.0",
  "downloadUrl": "https://api2.efbx.io/update/efbX_Updater_1.2.0.exe",
  "autoDownload": "https://api2.efbx.io/update/efbX_Updater_1.2.0.exe",
  "streamResolution": "authenticated",
  "updaterSha256": "…64 hexadecimal characters…",
  "updaterSizeBytes": 1234
}
```

The launcher decides that the update is needed when the device does not need
a new sign-in and when the versions differ (`Program.cs:597-648`).

The port publishes the result of the check to the shell as the report
`UpdateReport`. The report carries the installed version, the latest version,
the address of the installer, the digest of the installer and the size of the
installer.

## The download of the installer

`DownloadInstaller` (`Program.cs:1339`) of the launcher does the work:

1. The installer is downloaded into
   `%TEMP%\efbX\updates\<guid>\efbX_Updater_<version>.exe`. The port uses the
   same folder and the same name of the file. The version in the name of the
   file is the version with every character that Windows does not accept in
   the name of a file replaced by an underline.
2. The size that the manifest of the release publishes must be the size of
   the answer, otherwise the original throws
   `InvalidDataException("Update download size does not match the release
   manifest.")`.
3. The first two bytes of the file must be `MZ`, otherwise the original
   throws `InvalidDataException("Downloaded updater is not a Windows
   executable.")`.
4. The size of the downloaded file must be the size of the manifest again,
   otherwise the original throws `InvalidDataException("Downloaded updater
   size does not match the release manifest.")`.
5. The digest of the file must be the digest of the manifest, otherwise the
   original throws `InvalidDataException("Downloaded updater hash does not
   match the release manifest.")`.

The launcher runs the installer with `RunInstallerAndExit` (`Program.cs:1426`)
after it copies the helper of the coordination into
`%TEMP%\efbX\updates\coordinator-<guid>`. The name of the mutex of the
installer is in `InstallerMutexName` (`Program.cs:523`).

The port answers the path of the verified installer to the shell and leaves
the running of the installer to the packaging of the launcher.

## The stream of the installation

The stream of the installation tells the repository of efbX which packages
the account may download.

`GET /efbx/admin/installstream` reads the stream of the account. The original
reads the identifier of the account from the query of the request and refuses
the request without it with the status `401` and the body
`{"success":false,"error":"missing_userID"}`.

The original asks the backend of efbX for the stream with
`https://api2.efbx.io/stream/update.php?userID=<id>&macEnt=<entropy>` and
forwards the answer. The answer is never cached: the original sends the
headers `Cache-Control: no-store, no-cache, must-revalidate, max-age=0` and
`Pragma: no-cache`.

A failure of the route answers the status `500` with the body
`{"success":false,"error":"install_stream_get_failed","detail":{message}}`.

`POST /efbx/admin/installstream` writes the stream of the account. The body
must carry the identifier of the account and the name of the stream:

```json
{"userID": "12345", "stream": "beta"}
```

The original refuses the body without the two fields with the status `400`
and the text `Missing or invalid userID or stream`, and it refuses a name of
the stream that does not match `^[a-z0-9_-]{1,32}$` with the status `400` and
the text `Invalid stream`.

The original posts the fields `userID`, `stream` and `macEnt` to
`https://api2.efbx.io/stream/update.php`. The answer of the original is `200`
with the body `{"updated":true,"stream":"beta"}`. A failure answers the
status `500` with the text `Install stream update failed: {message}`.

## The addresses of the services

| Address | The service of the vendor | The setter of the port |
| --- | --- | --- |
| The records of the installations | `https://api2.efbx.io/stream/` | `ServerHandle::set_app_records_origin` |
| The repository of the packages | `https://repo.efbx.io/download.php` | `ServerHandle::set_app_repository_origin` |

The port has no address of its own: a missing address disables the part that
needs it, until the replacement of the origin of efbX is merged. The stream
of the repository is the same that the route `GET /efbx/apps/stream` publishes,
and the port publishes the stream of the session of the account, the way the
original names it with the group of the account.
