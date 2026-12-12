# efbX architecture notes

Observed from installed `C:\Program Files\efbX` and the decompilation in
`tools/work/decompiled/`. These notes are descriptive, not a license to copy
assets or proprietary payload text.

## High-level shape

efbX is not a single native desktop app. It is a Windows-hosted hybrid:

- a WinForms + WebView2 shell that renders the EFB UI,
- a local HTTP/SSE server that serves both the web UI and a JSON API,
- a large simulator connector implemented against SimConnect,
- companion processes for updating and vPilot integration,
- separate updatable frontend modules under `efbFiles`.

The primary connector assembly is `efbX.dll`, version `1.1.5`, compiled as
.NET 8. Its public-facing behavior is mostly inside two large classes:

- `Program` — lifecycle, process context, SimConnect, aircraft operations
  and helpers (`Program.cs`, about 20k decompiled lines),
- `WebServer` — HTTP routes, static/web payloads, GSX orchestration, caches
  and server state (`WebServer.cs`, about 46k decompiled lines).

## Process inventory

| Process | Assembly | Purpose |
|---|---|---|
| launcher | `efbX Launcher.dll` | update check, auth refresh, installer download, elevation, relaunch |
| connector | `efbX.dll` | UI shell, local API, SimConnect and aircraft operations |
| update coordinator | `UpdateCoordinator\efbX.UpdateCoordinator.dll` | installer handoff and post-update relaunch |
| vPilot bridge | `efbX.VPilotBridge.dll` | vPilot plugin posting radio/private/SELCAL events |

Single-instance mutexes:

- `Local\efbX_SingleInstance`
- `Local\efbX_Launcher_SingleInstance`
- `Global\efbX_Installer_SingleInstance`
- `Local\efbX_UpdateCoordinator`

## Ports and origins

The connector's local API uses port **35810**:

- `Program.ConnectorPort = 35810`
- `Program.ConnectorLocalOrigin = http://localhost:35810`
- `Program.ConnectorLoopbackOrigin = http://127.0.0.1:35810`
- listener prefix is `http://*:35810/`, i.e. not loopback-only
- OAuth callback is `/oauth/callback`

Other relevant ports:

- `8086` is watched by the launcher for conflict, and is also the fallback
  bridge target used by the vPilot bridge.
- The vPilot bridge normally posts to
  `http://127.0.0.1:35810/efbx/vpilot/message`.

Source references are in `tools/work/decompiled/efbX/efbPro_Connector/Program.cs`
around lines 3006, 3864–3870, and in `WebServer.cs` around line 12371.

## Frontend delivery

The installed UI is not a native GUI. The connector serves a browser payload
from `efbFiles` and loads it in WebView2. Frontend modules are packaged as
opaque `app.bin` archives, one per app, for example:

- `efbFiles\js\app.bin`
- `efbFiles\json\app.bin`
- `efbFiles\logbook\app.bin`
- `efbFiles\eBrief\app.bin`
- `efbFiles\appstore\app.bin`

At runtime the server maps virtual app paths to these archives, keeps decoded
entries in an in-memory cache, and serves individual files from the archive.
Startup also reconciles expected frontend folders and removes unknown “rogue”
folders before starting the shell.

## Simulator-facing behavior

The connector talks to Microsoft Flight Simulator through SimConnect and has
aircraft-specific code paths for several third-party aircraft, including
PMDG 737/777, Fenix, FlyByWire A32nx/A380X, IniBuilds A350/A380, iFly 737 MAX,
BlueBird 757, TFDi MD-11 and FS Labs aircraft. It also drives GSX through
LVARs, CDU automation and WebSocket/menu recovery paths.

Aircraft-specific behavior is largely driven by `AircraftProfiles.json`, which
maps installed aircraft folders to fuel, payload, door and ground-equipment
routes.
