# The launcher, the Launchpad and the local installer routes

The connector starts Microsoft Flight Simulator, starts the companion
applications of the pilot with the simulator and reports the state of the
installation of the applications of the store.

The sources are the decompiled `WebServer.cs`, `Program.cs`,
`EndpointAccessPolicy.cs` and `UserDataStorage.cs` of `efbPro_Connector`
under `tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

The routes of this document belong to different callers:

| Route | Caller |
| --- | --- |
| `POST /efbx/launcher` | the shell and the connector |
| `GET /efbx/admin/msfslauncher` | the shell and the connector |
| `GET /efbx/launchpad/scan` | the caller `settingsapp` |
| `GET /efbx/launchpad/config` | the caller `settingsapp` |
| `POST /efbx/launchpad/config` | the caller `settingsapp` |
| `GET /efbx/apps/install/status` | the caller `appstore` |
| `GET /efbx/apps/install/bin` | the caller `appstore` |

The original registers `POST /efbx/launcher` and
`GET /efbx/admin/msfslauncher`, but no rule of an application allows them.
Only the shell and the connector reach them.

## The launch information of the simulators

The connector reads the launch information of the simulators from
`Settings.json` of the folder of the account
(`%APPDATA%\efbX\Settings.json`). The port keeps the same file in the folder
of its application data.

The connector looks the information up in this order:

1. the object `root` and its field `loggedInUserID`,
2. the object of the document whose name is the identifier of the account,
3. its object `index` and its object `msfsDirectories`,
4. the object `sims` of `msfsDirectories`, when it exists, otherwise
   `msfsDirectories` itself.

Every simulator has an object with the key `MSFS` (2020) or `MSFS2024`
(2024). The object `launch` of the simulator carries the information:

| Field | Type | Note |
| --- | --- | --- |
| `sim` | string | the year of the simulator |
| `exeName` | string | the name of the executable |
| `exePath` | string or object | the path of the executable |
| `workingDirectory` | string or object | the folder that starts the simulator |
| `detected` | boolean | whether the connector found the simulator |

The path of the executable and the folder of work are either a text or an
object with the field `path`, `value` or `fullPath`. The connector uses the
first of these fields that carries a text.

The connector answers nothing when the file does not exist, when it carries
no `root`, no `loggedInUserID`, no account, no `index` or no
`msfsDirectories`.

## `POST /efbx/launcher`

The route starts the simulator that the request names.

The connector reads the name of the simulator in this order:

1. the JSON object of the body and its field `sim`, otherwise its field
   `version`,
2. the pairs of the body when the body holds an `=`, where the key is `sim`
   or `version`,
3. the body itself, without its spaces and its quotes.

The connector lowers the name and removes `msfs`, `flight simulator` and the
spaces. A name that is neither `2020` nor `2024` answers `400` with:

```json
{
  "success": false,
  "error": "invalid_sim",
  "message": "POST parameter must be either 2020 or 2024."
}
```

The connector prefers the path that the settings of the account carry. It
searches the disk only when the settings carry no path. The name of the
executable is the name of the settings, or `FlightSimulator.exe` for 2020 and
`FlightSimulator2024.exe` for 2024. The folder of work is the folder of the
executable, or the folder of the settings when the connector knows no
executable.

A path that is empty or that does not exist answers `404` with:

```json
{
  "success": false,
  "error": "sim_exe_not_detected",
  "sim": "2024",
  "simKey": "MSFS2024",
  "exeName": "FlightSimulator2024.exe",
  "exePath": null,
  "source": "auto",
  "settingsPathFound": false
}
```

The field `settingsPathFound` tells whether the settings of the account carry
the path. The field `source` is `settings` when the settings carry the path
and `auto` when the connector searched the disk.

A simulator that starts answers `200` with:

```json
{
  "success": true,
  "launched": true,
  "sim": "2024",
  "simKey": "MSFS2024",
  "exeName": "FlightSimulator2024.exe",
  "exePath": "D:\\Games\\FlightSimulator2024.exe",
  "workingDirectory": "D:\\Games",
  "source": "settings"
}
```

A failure of the connector answers `500` with the error
`process_start_returned_null` or `launcher_exception`.

## `GET /efbx/admin/msfslauncher`

The route reports the simulator of the settings and the simulator of the
detection. The answer carries the header
`Cache-Control: no-store, no-cache, must-revalidate, max-age=0` and the
header `Pragma: no-cache`.

The field `source` of the answer is `settings_json` when the settings of the
account carry the directories of the simulators and `auto_detection_fallback`
otherwise. Every simulator carries these fields:

| Field | Type | Note |
| --- | --- | --- |
| `exeName` | string | the name of the executable |
| `exePath` | string or null | the path of the executable |
| `workingDirectory` | string or null | the folder that starts the simulator |
| `detected` | boolean | whether the connector knows a path |
| `source` | string | `settings`, `auto` or `none` |
| `sim` | string | the year of the simulator |

The path of the settings wins over the path of the detection. The field
`detected` tells that the connector knows a path; the connector does not
check whether the file exists.

## The detection of the simulators

The connector searches the disk in this order:

1. the known folders of the games of the Xbox of every fixed drive:
   `XboxGames\MicrosoftFlightSimulator\Content`,
   `XboxGames\Microsoft Flight Simulator\Content`,
   `XboxGames\MicrosoftFlightSimulator2024\Content`,
   `XboxGames\Microsoft Flight Simulator 2024\Content` and
   `XboxGames\Limitless\Content`,
2. the whole folder of the games of the Xbox,
3. the manifest of the application of Steam (`1250410` for 2020 and `2537590`
   for 2024),
4. the known folders of Steam: `MicrosoftFlightSimulator`,
   `Microsoft Flight Simulator`, `MSFS`, `MSFS2024`,
   `MicrosoftFlightSimulator2024`, `Microsoft Flight Simulator 2024` and
   `Limitless`,
5. the whole common folder of Steam.

The connector collects the common folders of Steam from
`%ProgramFiles(x86)%\Steam`, `%ProgramFiles%\Steam`, `<drive>\Steam`,
`<drive>\SteamLibrary`, `<drive>\Games\Steam`, `<drive>\Games\SteamLibrary`,
`<drive>\Program Files (x86)\Steam` and `<drive>\Program Files\Steam`, and
from the file `steamapps\libraryfolders.vdf` of every root of Steam.

## The Launchpad

The Launchpad starts the companion applications of the pilot with the
simulator. The original keeps its configuration in the file `Launchpad.json`
of the folder of the account. The port keeps the file next to the settings of
the account, in the folder of its application data.

Every route of the Launchpad answers `403` with
`{"success":false,"error":"desktop_webview_only"}` when the request does not
come from the desktop WebView. The connector accepts the request only when it
comes from the loopback interface and its user agent holds `efbX-WebView`,
without regard to case. The check of the desktop WebView comes before the
check of the entitlement.

A request of an account without Premium Apps answers `403` with:

```json
{
  "success": false,
  "error": "premium_apps_required",
  "detail": "Launchpad requires an active Premium Apps subscription."
}
```

### `GET /efbx/launchpad/scan`

The route searches the machine for the companion applications and answers
`200` with:

```json
{
  "success": true,
  "count": 2,
  "executables": [
    {
      "name": "vPilot",
      "path": "C:\\Users\\pilot\\AppData\\Local\\vPilot\\vPilot.exe",
      "source": "auto"
    }
  ]
}
```

Every entry of the array carries these fields:

| Field | Type | Note |
| --- | --- | --- |
| `arguments` | string | the arguments of the application |
| `trigger` | string | `simStart` or `aircraftLoad` |
| `aircraftPackagePath` | string | the first package of the aircraft |
| `aircraftPackagePaths` | array | the packages of the aircraft |
| `aircraftFolder` | string | the first folder of the aircraft |
| `aircraftFolders` | array | the folders of the aircraft |
| `sim` | string | `MSFS2020`, `MSFS2024`, `both` or empty |
| `enabled` | boolean | whether the application starts |
| `name` | string | the name of the application |
| `path` | string | the path of the executable |
| `source` | string | `auto` for a found application |

The connector searches the known folders of the applications and the
executables that the machine runs. An executable belongs to the Launchpad
when its name holds one of these keywords:

```
fsuipc, vPilot, simlink, navigraph, volanta, yourcontrols, pilot2atc,
beyondatc, sayintentions, fsltl, aig traffic, elevatex, elevate x,
spad.next, axis and ohs, mobiflight, rex, bbs_nest, bluebird nest,
bluebird simulations
```

The connector adds the application of vAMSYS Pegasus
(`%LOCALAPPDATA%\vAMSYS-Pegasus\current\Pegasus.exe`, or the folder of the
installation of the registry `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\vAMSYS-Pegasus`)
to the answer. This entry carries only the fields `name`, `path` and `source`.

### `GET /efbx/launchpad/config`

The route answers the configuration of the Launchpad with the same shape as
the scan. The entries come in the order of their name and their path, without
regard to case.

### `POST /efbx/launchpad/config`

The body of the request is a JSON object with the field `executables`, which
holds the array of the entries. An entry is either the path of an executable
or an object with the fields of the scan.

The connector refuses the configuration with `400` and the field `error` that
holds the reason:

| Reason | Condition |
| --- | --- |
| `The executable list is missing.` | the body holds no array of entries |
| `Launchpad supports a maximum of 50 executables.` | the array holds more than 50 entries |
| `Every Launchpad entry must be a full .exe path and cannot point to efbX or the simulator.` | the path is not a full path of an executable, or it names efbX or the simulator |
| `Choose simStart or aircraftLoad as the Launchpad trigger.` | the trigger is another one |
| `Select an installed aircraft for the aircraft-load trigger.` | a package of the aircraft is not a full path |
| `Select a valid installed aircraft for the aircraft-load trigger.` | a folder of the aircraft is longer than 256 characters, is `.` or `..`, or holds a separator |
| `Select MSFS 2020, MSFS 2024, both sims, or leave the simulator unselected.` | the simulator is another one |

A body that is not JSON answers `400` with the error `invalid_json`.

The connector writes the configuration in the file `Launchpad.json`:

```json
{
  "executables": [],
  "updatedUtc": "2026-12-13T10:11:12.1314156Z"
}
```

The connector writes the file through a temporary file that it moves over the
old file. The field `updatedUtc` holds the moment of the change in the `o`
format of .NET.

### The start of the companion applications

The connector starts the applications of the trigger `simStart` when the
session of the simulator opens, and the applications of the trigger
`aircraftLoad` when an aircraft loads. An application of the trigger
`simStart` runs only when its simulator matches the simulator of the session
(`MSFS2020`, `MSFS2024` or `both`). An application of the trigger
`aircraftLoad` runs only when the folder of the aircraft matches one of its
folders, and it runs once for every aircraft that loads.

The connector does not start an application that already runs.

## The local routes of the installer

The routes of the installer that need the backend of efbX are not ported yet.
The port answers the two routes that only need the files of the frontend.

### `GET /efbx/apps/install/status`

The route reports the state of the installation that the connector runs. The
connector names the fields in PascalCase:

```json
{
  "Active": false,
  "FolderName": "",
  "RepoId": "",
  "Percent": 0,
  "Stage": "",
  "Succeeded": false,
  "Error": "",
  "PremiumFallback": false,
  "BinReady": false
}
```

The port keeps the state of the installation in memory. It stays at its
defaults until the coordinator of the installation arrives.

### `GET /efbx/apps/install/bin`

The route serves the archive `app.bin` of an installed application. The
parameter `folderName` holds the name of the folder of the application in the
frontend tree.

1. A request without the parameter answers `400` with the text
   `Missing folderName`.
2. A name that is not the name of a file answers `400` with the text
   `Invalid folderName`.
3. A path that leaves the folder of the frontend answers `400` with the text
   `Invalid app.bin path`.
4. An application that does not exist answers `404` with the text
   `app.bin not found for <the name>`.

An archive answers `200` with the type `application/octet-stream`.

## The routes that wait for the backend

The original answers the routes of the installation with the backend of efbX:

- `POST /efbx/apps/install` and `POST /efbx/apps/onboarding/install` download
  the package of the repository, install it and write the record of the
  installation,
- `POST /efbx/apps/uninstall` removes the folder of the application and
  writes the record of the removal,
- `GET /efbx/admin/installstream` reports the stream of the installation.

The connector downloads the packages from `repo.efbx.io` and writes the
records to the backend of efbX. The port does not call these services until
the backend of the origin replacement is in place.

The port answers the validation of these routes, the state of the installation,
the local removal of an application and the validation of the stream. The
document [The update check and the installer coordination](updater.md) holds
the contracts of these routes and the part that the port keeps.

## The port

The Rust connector keeps the launcher, the Launchpad and the local routes of
the installer in `crates/openefb-server/src/launcher.rs` and
`crates/openefb-server/src/installer.rs`.

The port searches the disk for the executables of the simulators in a
blocking task and keeps the result for 60 seconds. The port searches the
disk only when the settings of the account carry no path, so the route
answers at once when the settings know the simulators.
