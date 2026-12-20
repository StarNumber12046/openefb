# The update check and the installer coordination

The launcher of efbX checks the version of the connector before it starts it
and hands the update over to a coordinator when the backend of efbX publishes a
newer version. The connector of efbX installs and removes the applications of
the application store and reads and writes the stream of the installation.

The sources are the decompiled `Program.cs` of the launcher under
`tools/work/decompiled/launcher/efbXLauncher/`, the decompiled `Program.cs` of
the coordinator under `tools/work/decompiled/update-coordinator/EfbX/UpdateCoordinator/`
and the decompiled `WebServer.cs` and `Program.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

The routes of this milestone belong to the callers `appstore` and
`settingsapp`:

- `POST /efbx/apps/install` belongs to `appstore`,
- `POST /efbx/apps/uninstall` belongs to `appstore`,
- `GET /efbx/admin/installstream` belongs to `settingsapp`,
- `POST /efbx/admin/installstream` belongs to `settingsapp`.

The original registers the routes of the installation in
`EndpointAccessPolicy.cs` in the group `appstore` and in the group
`settingsapp`. The port keeps the same groups in
`crates/openefb-server/src/endpoint_policy.rs`.

## The check of the version

The launcher of efbX reads the version of the installed `efbX.exe` and asks
the backend of efbX for the version of the account before it starts the
connector:

```text
GET https://api2.efbx.io/version/checkVersion.php?macEnt=<the identity of the device>
Authorization: Bearer <the access token of the account>
```

The launcher reads the answer as follows.

1. The status `401` or `403` answers `RequiresDeviceSignIn`. The launcher
   starts the connector without an update.
2. The field `success` must be `true`. Otherwise the launcher throws
   `The update server could not resolve the app stream.`
3. The field `deviceKnown` must be a boolean. Otherwise the launcher throws
   `Update checkVersion.php from the network/login fix before using this
   launcher.`
4. The field `deviceKnown` must not be `false`. Otherwise the launcher starts
   the connector without an update and asks the account to sign in.
5. The field `latestVersion` must be a text that is not empty. Otherwise the
   launcher throws `Could not read latestVersion from version check response.`
6. The field `autoDownload` must be a text that is not empty. Otherwise the
   launcher throws `Could not read autoDownload from version check response.`
7. The fields `updaterSha256` and `updaterSizeBytes` must both be there or
   both be absent. One of them alone throws `Update server returned
   incomplete updater integrity metadata.`
8. When they are there, the digest must be 64 characters of hexadecimal and
   the size must be at least 1. Otherwise the launcher throws `Update server
   returned invalid updater integrity metadata.`

The launcher compares the installed version with the published version. The
comparison drops the build metadata of the version and ignores the case:

```text
NormaliseVersion(" 1.2.0+build7 ") == "1.2.0"
NormaliseVersion("")                 == "0.0.0"
VersionsMatch("1.2.0", "1.2.0+build7") == true
```

The update is required when the device is known and the versions differ.

### The fields of the answer

| Field | Meaning |
| --- | --- |
| `success` | The backend resolved the stream of the account. |
| `deviceKnown` | The backend knows the device of the account. |
| `latestVersion` | The version that the backend publishes. |
| `downloadUrl` | The address of the installer of the update. |
| `autoDownload` | The address that the launcher downloads the installer from. |
| `streamResolution` | The way that the backend resolved the stream. |
| `updaterSha256` | The digest of the installer of the update. |
| `updaterSizeBytes` | The size of the installer of the update. |

The connector of efbX reads the same document with a `POST` that carries the
installed version and the identity of the device in its body. The port reuses
the check of the connector, so the port does not add a call to the backend.

## The coordinator of the update

The launcher of efbX does not install the update itself. It copies the
coordinator `efbX.UpdateCoordinator.*` to `%TEMP%\efbX\updates\coordinator-<guid>`
and starts it with the process id of the launcher, the start ticks of the
launcher, the path of the installer, the path of the launcher, the mode of the
startup and the name of the event `Local\efbX_UpdateReady_<guid>`. It waits at
most 30 seconds for the event and then leaves.

The coordinator takes the mutex `Local\efbX_UpdateCoordinator`, waits at most
60 seconds for the launcher to leave and runs the installer with the elevation
of the administrator:

```text
/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /NORESTARTAPPLICATIONS /LOG=<the log>
```

It waits at most two minutes for the mutex `Global\efbX_Installer_SingleInstance`
and starts the launcher again with `--efbx-after-update`.

The logs of the launcher, of the coordinator and of the installer live in
`%TEMP%\efbX\updates\`.

### The verification of the installer

The launcher verifies the installer that it downloads before it hands the
update over to the coordinator:

1. The size of the file must be the size that the backend publishes.
2. The file must begin with the bytes `MZ`.
3. The SHA-256 of the file must be the digest that the backend publishes.

The port downloads and verifies the installer in the same way and hands it
over to its own coordinator, which runs it.

## `POST /efbx/apps/install`

The route installs an application of the application store. The body holds the
folder of the application and the identifier of its package:

```json
{ "folderName": "eBrief", "repoId": "EBRIEF" }
```

The answer of the original follows this chain.

1. A body that does not name the folder and the package answers `400` with the
   text `Missing or invalid folderName or repoId`.
2. The RouteManual of Navigraph needs the entitlement of the account. When the
   folder is `routemanual` or the package is `WGE2Y4D`, the route refuses the
   install with `403` and the body
   `{"success":false,"error":"premium_apps_required"}` unless the pair is
   exactly `routemanual` and `WGE2Y4D` and the account may use the route
   manual.
3. The retired RouteManual Lite answers `410` with the body
   `{"success":false,"error":"routemanual_lite_retired"}` when the package is
   `RMLITE` or the folder is `routemanuallite`.
4. An installation that already runs answers `409` with the text
   `Another install is already in progress`.
5. Otherwise the route resets the state of the installation and answers `202`
   with the body `{"started":true}`.

The background task of the original then runs:

| Percent | Stage | Work |
| --- | --- | --- |
| 10 | `Downloading Package` | The package of the repository is downloaded and extracted. |
| 80 | `Refreshing cache` | The archive of the application is dropped. |
| 90 | `Updating cloud install record` | The record of the install is written to the backend. |
| 94 | `Validating installed apps` | The installed applications are validated. |
| 97 | `Preparing app cache` | The archive of the application is loaded. |
| 100 | `Complete` | The installation succeeded. |

A failure sets the stage to `Failed` and writes the message of the failure in
the field `Error` of the status.

The state of the installation is published by
`GET /efbx/apps/install/status` in the fields `Active`, `FolderName`,
`RepoId`, `Percent`, `Stage`, `Succeeded`, `Error`, `PremiumFallback` and
`BinReady`.

## `POST /efbx/apps/uninstall`

The route removes an installed application. It takes the same body as the
install.

1. A body that does not name the folder and the package answers `400` with the
   text `Missing or invalid folderName or repoId`.
2. An account without an access token answers `401` with the text
   `No authenticated efbX access token is available`.
3. The original removes the folder `efbFiles/<the name of the folder>` and
   drops the archive of the application.
4. The original writes the record of the removal to the backend of efbX with
   `POST https://api2.efbx.io/apps/removeUserApp.php?stream=<the stream>` and
   the form `appID=<the identifier of the package>`. The call fails when the
   backend does not answer with a status of success, when the answer is not a
   JSON document or when the answer does not carry the identifier of the
   account. The route then answers `500` with the text
   `Uninstall failed: <the message of the failure>`.
5. Otherwise the route answers `200` with the body `{"uninstalled":true}`.

## `GET /efbx/admin/installstream`

The route reads the stream of the installation of an account.

1. A query without an integer `userID` answers `401` with the body
   `{"success":false,"error":"missing_userID"}`.
2. Otherwise the original forwards the answer of
   `GET https://api2.efbx.io/stream/update.php?userID=<the account>&macEnt=<the device>`
   and sets the headers `Cache-Control: no-store, no-cache, must-revalidate,
   max-age=0` and `Pragma: no-cache`.
3. A failure of the call answers `500` with the body
   `{"success":false,"error":"install_stream_get_failed","detail":<the message>}`.

## `POST /efbx/admin/installstream`

The route writes the stream of the installation of an account.

1. A body without an integer `userID` and a stream answers `400` with the
   text `Missing or invalid userID or stream`.
2. A stream that does not match `^[a-z0-9_-]{1,32}$` answers `400` with the
   text `Invalid stream`.
3. Otherwise the original writes the form `userID`, `stream` and `macEnt` to
   `POST https://api2.efbx.io/stream/update.php` and answers `200` with the
   body `{"updated":true,"stream":<the stream>}`.
4. A failure of the call answers `500` with the text
   `Install stream update failed: <the message of the failure>`.

## The checks of the startup

The connector of efbX checks the tree of the frontend when it starts:

1. `DownloadAndSaveIndexHtmlAsync` downloads the page of the startup from
   `init.efbx.io` or `repo.efbx.io` and writes it to `efbFiles/index.html`.
2. `EnsureRequiredEfbFoldersExistAsync` asks
   `POST https://efbx.io/php/validateInstall.php?stream=<the stream>` for the
   folders of the installation, creates the folders `css`, `js`, `json`,
   `audio`, `img`, `pdfviewer`, `fonts` and `notPrem` and removes the folders
   that the backend does not name.
3. `PostEfbFolderHashesAsync` asks
   `POST https://efbx.io/php/validateHashes.php?stream=<the stream>` for the
   digests of the folders and downloads the folders that are out of date.
4. The connector starts the update of the navigation data in the background.

These checks live in the backend of efbX and wait for the replacement of the
origin.

## The coordinator of the update in the port

The port has no separate launcher: the shell of the port is the launcher and
the connector at the same time. The coordinator therefore runs in the same
executable, in a process of its own, so that the installer of efbX can replace
the files of the application while the coordinator waits.

The shell of the port keeps the steps of the original:

1. The check of the version asks the backend of efbX for the version of the
   account. The check lives in `crates/openefb-server/src/updater.rs`.
2. The shell downloads the installer of the update into the temporary folder
   of efbX and verifies it against the manifest of the release. The file must
   begin with the bytes `MZ`, its size must be the published size and its
   digest must be the published digest.
3. The shell starts the coordinator with the argument
   `--efbx-update-coordinator`, the path of the installer, the process that
   hands the update over and the file of the handshake. It waits at most 30
   seconds for the handshake and then leaves.
4. The coordinator takes the mutex `Local\efbX_UpdateCoordinator`, refuses to
   run when another update is coordinated, waits at most 60 seconds for the
   application to leave and refuses to run when another installer holds the
   mutex `Global\efbX_Installer_SingleInstance`.
5. The coordinator runs the installer with the elevation of the administrator
   and with the arguments of the original:

   ```text
   /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /CLOSEAPPLICATIONS /NORESTARTAPPLICATIONS /LOG=<the log>
   ```

6. The coordinator waits for the exit of the installer, refuses a code that is
   not zero, waits at most two minutes for the installer to release its lock
   and starts the application again with the argument `--efbx-after-update`.
7. The application waits for the installer to release its lock before it
   starts, so that it never reads the files while the installer writes them.

The logs of the coordinator and of the installer live in
`%TEMP%\efbX\updates\`, like the logs of the original.

The port starts the application again with its own executable, because the
original restarts its launcher and the port has no launcher of its own. The
packaging of the launcher of efbX is therefore not needed for the update of
the port.

## The port

The Rust connector keeps the routes of the installation in
`crates/openefb-server/src/installer.rs` and the check of the version in
`crates/openefb-server/src/updater.rs`. The shell of the port calls the check
of the version when it restores the account session, downloads the installer
of the update, verifies it and hands it over to the coordinator of the update.
The check is skipped when update checks are disabled in the consent of the
privacy (`updateChecks` is false), so the pilot is not nagged about an update
they did not ask for. The coordinator of the update lives in
`crates/openefb-shell/src/update.rs`.

The port keeps the validation chain of the install, the state of the
installation, the local removal of an application and the validation of the
stream of the installation. The download of the package of the repository, the
record of the installation, the record of the removal, the stream of the
installation and the checks of the startup live in the backend of efbX. They
wait for the replacement of the origin.

The port reports the parts that wait for the backend with the status `503` and
an `error` that names the part, as the route of the catalogue of the
application store does. The removal of an application names the folder that
was removed in the field `uninstalled`, because the removal of the files
happened before the record of the removal failed.
