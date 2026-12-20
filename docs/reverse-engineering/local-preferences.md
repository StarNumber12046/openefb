# The local preferences of the connector

The connector of efbX keeps a few preferences of the machine of the pilot next
to its settings file: the preference of the start of Windows, the folder of the
backups, the scratchpad of the frontend and the consent of the privacy. None of
these routes asks the backend of efbX, so the port serves them without an
origin.

The source is the decompiled `WebServer.cs`, `Program.cs`, `BackupStorage.cs`
and `UserDataStorage.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## The files of the preferences

| File | The original | The port |
| --- | --- | --- |
| `Settings.json` | `%APPDATA%\efbX\Settings.json` | `%APPDATA%\efbX\Settings.json` |
| `PrivacyConsent.json` | `%APPDATA%\efbX\PrivacyConsent.json` | `%APPDATA%\efbX\PrivacyConsent.json` |
| `BackupPreferences.json` | `%APPDATA%\efbX\BackupPreferences.json` | `%APPDATA%\efbX\BackupPreferences.json` |
| `scratchpad.json` | `<bound root>\scratchpad.json` | `%APPDATA%\efbX\scratchpad.json` |

The bound root of the original is `%APPDATA%\efbX\Users\<folder of the
account>`, which only exists after the sign-in. The port does not split the
data of the installation by account yet, so it keeps the scratchpad next to
the settings file. The original moves the legacy scratchpad of the
installation into the folder of the account when the account claims it, so
the file of the port is the file that the original used before the sign-in.

## `GET` and `POST /efbx/settings/windows-startup`

The original serves the preference only to a request of the loopback
interface, because the preference writes to the registry of the current user.
A request from another address is refused with `403`:

```json
{ "success": false, "error": "local_only" }
```

`GET` answers the preference of the settings file:

```json
{ "success": true, "preference": "none" }
```

The preference is the value of `root.windowsStartupPreference` of
`Settings.json`, trimmed and lowercased. A missing file, a malformed file and
a value that is not `none`, `windowed` or `host` answer `none`.

`POST` reads the preference of the body of the request. A malformed body is
refused with `400` and `{"success":false,"error":"invalid_json"}`. A value
that is not `none`, `windowed` or `host` is refused with `400` and

```json
{
  "success": false,
  "error": "The Windows startup preference must be none, windowed, or host."
}
```

A successful request answers `{"success":true,"preference":"<value>"}` and
changes two things:

1. The value `efbX` of the key
   `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` holds the command that
   starts efbX, or the value is removed when the preference is `none`.
2. `root.windowsStartupPreference` of `Settings.json` holds the preference.

The command of the original is `"<base>\efbX Launcher.exe" <argument>`, where
the argument is `--efbx-windows-startup-host` or
`--efbx-windows-startup-windowed`. The port registers its own executable
until the launcher of the port is packaged; `ServerHandle::set_startup_executable`
selects another one.

The original reads the preference again before it answers, so the answer is
the preference that the settings file holds. The port answers the normalised
value of the request, which is the same value.

The shell of the port understands both arguments. `--efbx-windows-startup-host`
keeps the connector running without opening a window, which is the host mode
of the original.

## `GET` and `POST /efbx/settings/backups`

`GET` publishes the folders of the backups:

```json
{
  "success": true,
  "custom": false,
  "location": "",
  "settingsBackupFolder": "%APPDATA%\\efbX",
  "logbookBackupFolder": "Available after sign-in",
  "settingsMirrorFolder": "Not enabled",
  "logbookMirrorFolder": "Not enabled"
}
```

- `custom` tells whether the pilot chose a folder of his own.
- `location` holds that folder.
- `settingsBackupFolder` holds the folder of `Settings.json`.
- `logbookBackupFolder` holds `<root>\Flights\Backups` once an account is
  bound, and `Available after sign-in` before that.
- `settingsMirrorFolder` holds `<chosen>\Settings`, or `Not enabled`.
- `logbookMirrorFolder` holds `<chosen>\Users\<folder of the account>\Logbook`,
  or `Not enabled`.

`POST` reads the action of the body. A malformed body is refused with `400`
and `{"success":false,"error":"invalid_json"}`.

| Action | The answer |
| --- | --- |
| `reset` | `{"success":true,"custom":false,"location":""}` and the preference file is removed |
| `select` | the dialog of the file system opens |
| anything else | `400` and `{"success":false,"error":"invalid_action"}` |

An empty body selects, because the original defaults the action to `select`.

When the connector has no window, the dialog is not available and the request
is refused with `503` and `{"success":false,"error":"gui_not_available"}`. A
cancelled dialog answers `{"success":true,"cancelled":true,"custom":…,"location":…}`
without changing the preference.

The original remembers the choice in `BackupPreferences.json`:

```json
{
  "version": 1,
  "root": "C:\\Backups",
  "updatedUtc": "2026-12-15T10:00:00.1234567Z"
}
```

Before it remembers the choice, the original creates the folder, checks that
it may be written, creates `<root>\Settings\History` and creates
`<root>\Users\<folder of the account>\Logbook` once an account is bound. The
port creates the same folders and checks the folder in the same order.

## `GET` and `POST /efbx/scratchpad`

The scratchpad is the drawing board of the frontend. The original keeps only
the pad of the main panel, `main`.

The state lives in `scratchpad.json`:

```json
{
  "Version": 1,
  "Revision": 4,
  "UpdatedUtc": "2026-12-15T10:00:00.1234567Z",
  "ExpiresUtc": null,
  "Pads": {
    "main": {
      "ImageDataUrl": "data:image/png;base64,...",
      "Width": 800,
      "Height": 600,
      "Revision": 4,
      "UpdatedUtc": "2026-12-15T10:00:00.1234567Z"
    }
  }
}
```

The names of the properties are the names of the properties of the classes of
the original, because the original serialises the classes without renaming
them. A missing file, a malformed file and a file of another version are an
empty state.

`GET` reads the parameter `since` of the query and answers

```json
{
  "success": true,
  "changed": true,
  "version": 1,
  "revision": 4,
  "updatedUtc": "2026-12-15T10:00:00.1234567Z",
  "pads": {
    "main": {
      "imageDataUrl": "data:image/png;base64,...",
      "width": 800,
      "height": 600,
      "revision": 4,
      "updatedUtc": "2026-12-15T10:00:00.1234567Z"
    }
  }
}
```

The pad is only in the answer when its revision is greater than `since`, so
that the frontend may poll the route. The response carries
`Cache-Control: no-store, no-cache, must-revalidate, max-age=0`.

`POST` reads the body of the request:

```json
{
  "padId": "main",
  "imageDataUrl": "data:image/png;base64,...",
  "width": 800,
  "height": 600,
  "knownRevision": 3
}
```

The validation of the original is a ladder:

| Condition | The answer |
| --- | --- |
| the body is larger than 16 MiB | `413` and `{"success":false,"error":"scratchpad_image_too_large"}` |
| the body is malformed | `400` and `{"success":false,"error":"invalid_json"}` |
| the pad is not `main`, or the width or the height is not between 1 and 16384 | `400` and `{"success":false,"error":"invalid_scratchpad_pad"}` |
| the image is not a `data:image/png;base64,` URL | `400` and `{"success":false,"error":"invalid_scratchpad_image"}` |
| the decoded image is larger than 12 MiB | `413` and `{"success":false,"error":"scratchpad_image_too_large"}` |
| the state cannot be written | `500` and `{"success":false,"error":"scratchpad_save_failed"}` |

A successful request raises the revision of the state, writes the pad and
answers the payload of the state with the pad of the request left out, plus
the two fields `padId` and `padRevision`. The response carries
`Cache-Control: no-store`.

The original marks the session of the scratchpad as closed thirty minutes
after the frontend closes it. The port keeps the field `ExpiresUtc` of the
state but does not yet close the session.

## `GET` and `POST /efbx/privacy`

The original only serves the privacy to a request that comes from the
connector itself. It compares the origin of the request, or its referrer when
the request has no origin, with the address of the request. A request of
another origin is refused with `403`:

```json
{ "success": false, "error": "same_origin_request_required" }
```

`POST` also needs the header `X-EFBX-Privacy: 1`. A request without the
header is refused with the same answer.

Both answers carry `Cache-Control: no-store` and `Pragma: no-cache`, and the
original removes the `Access-Control-Allow-Origin` header of the connector.

`GET` answers the consent of the file `PrivacyConsent.json`:

```json
{
  "success": true,
  "privacy": { "aggregateUsage": false, "crashDiagnostics": false },
  "required": {
    "essentialStorage": true,
    "licenceChecks": true,
    "updateChecks": false,
    "localConnectorCommunication": true
  }
}
```

`essentialStorage`, `licenceChecks` and `localConnectorCommunication` of
`required` are always true, while `updateChecks` defaults to false so that
auto updates are skipped unless the pilot enables them. The two fields of
`privacy` are false when the file is missing or when the file does not hold
them.

`POST` reads the body of the request:

- a body that is larger than 4096 bytes is refused with `413` and
  `{"success":false,"error":"request_too_large"}`;
- a malformed body is refused with `400` and
  `{"success":false,"error":"invalid_json"}`;
- a field `aggregateUsage`, `crashDiagnostics` or `updateChecks` that is not a
  boolean is refused with `400` and `{"success":false,"error":"boolean_required","field":"…"}`.

A successful request stores the consent, adds `privacyConsentVersion` of
`"1.0"` and `acceptedAtUtc` when they are missing, keeps `updateChecks` as the
pilot left it (false by default), forces the other fields of `required` to true and writes `updatedAtUtc`. The file is written with an
indentation, like the original.

## `POST /efbx/admin/path/exists` and `POST /efbx/admin/folderpicker`

The settings application asks the connector whether a path of the machine of
the pilot exists.

`POST /efbx/admin/path/exists` reads the path of the body, from `path`,
`currentPath` or `value`, and the key of the setting, from `pathKey`,
`settingKey` or `field`. A body that is malformed is refused with `400` and
`{"success":false,"exists":false,"error":"invalid_json"}`. A path that is
empty is refused with `400` and
`{"success":false,"exists":false,"error":"missing_path"}`.

The key of the setting decides what the original expects. A key that is
`launch.exePath` or that contains `exe` expects an executable with the
extension `.exe`. A key that contains `usercfg` or `opt` expects a file with
the extension `.opt`. Every other key expects a folder. The answer is

```json
{
  "success": true,
  "exists": true,
  "kind": "file",
  "expectedExtension": ".exe",
  "path": "C:\\Temp\\efbX",
  "message": "Path found."
}
```

The variables of the environment of the path, such as `%TEMP%`, are expanded
before the path is checked.

`POST /efbx/admin/folderpicker` opens the dialog of the file system of the
window of the connector. It reads the identifier of the request from
`requestID` or `requestId` and the options of the dialog from `options`, or
from the body itself. A connector without a window answers `503` and
`{"success":false,"requestID":"…","requestId":"…","error":"gui_not_available"}`.
A chosen folder answers

```json
{
  "success": true,
  "requestID": "…",
  "requestId": "…",
  "cancelled": false,
  "path": "C:\\Simulators",
  "filePath": "C:\\Simulators",
  "folderPath": "C:\\Simulators"
}
```

## The seams of the port

The server cannot open a window of the file system and it should not write to
the registry of the pilot while it is tested, so the port keeps two seams:

- `WindowsStartup` writes the registration of Windows. `RegistryStartup` is
  the implementation that writes the registry of the current user, and
  `ServerHandle::set_windows_startup` replaces it.
- `PathPicker` opens the dialog of the file system.
  `UnavailablePathPicker` answers that the dialog is not available, and
  `ServerHandle::set_path_picker` replaces it.

The shell of the port provides the dialog of the file system once its window
exists.
