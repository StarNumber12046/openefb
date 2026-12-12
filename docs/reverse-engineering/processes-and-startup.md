# efbX process and startup notes

These notes describe the observed launcher and connector startup sequences.

## Launcher

`efbX Launcher.dll` is a .NET process with its own UI and mutex. It:

1. acquires `Local\efbX_Launcher_SingleInstance`,
2. checks whether port `8086` is occupied before continuing,
3. refreshes authentication using efbX cloud endpoints, notably
   `https://api2.efbx.io/auth/refreshTokens.php`,
4. checks the installed version against
   `https://api2.efbx.io/version/checkVersion.php`,
5. downloads and validates an installer when an update is available,
6. hands installation to `efbX.UpdateCoordinator.dll`,
7. relaunches/elevates the connector when appropriate.

The launcher also treats `8086` as important enough that another listener on
that port can block startup.

## Connector startup

The connector process starts with detailed diagnostics and then performs
several ordering-sensitive steps. The important observable sequence is:

1. acquire `Local\efbX_SingleInstance`,
2. log startup context including PID, parent PID, user, elevation, redirect
   guard and app-data roots,
3. ensure `%APPDATA%\efbX` exists,
4. validate/recover `Settings.json`,
5. load persisted refresh tokens,
6. start the token refresh loop,
7. retry onboarding app downloads,
8. start the redirect server thread,
9. create the main HTTP listener on `http://*:35810/`,
10. wait for local airport/navdata readiness,
11. create the WinForms/WebView2 shell and run the message loop,
12. on exit, flush session/usage analytics and clean up.

Important source anchors in the decompiled connector:

- startup context and mutex: `Program.cs` lines 10240–10360,
- server/token startup: `Program.cs` lines 10355–10440,
- shell creation: `Program.cs` lines 11177–11178,
- frontend reconciliation: `Program.cs` lines 12490–12520,
- shutdown/flush path: `Program.cs` lines 10750–10790.

## WebView2 shell

`BrowserWindow.cs` owns:

- window placement restoration from
  `%LOCALAPPDATA%\efbX\WindowPlacement.json`,
- WebView2 user-data placement under `%LOCALAPPDATA%\efbX`,
- global hotkeys and keybinds read from `Settings.json`,
- threshold-consent prompts,
- on-screen keyboard support,
- navigation to the connector local origin.

The shell navigates to `Program.ConnectorLocalOrigin`, so the browser content
and the API are same-origin despite the listener binding to all interfaces.

## Update coordinator

`efbX.UpdateCoordinator.dll` is a short-lived process that owns
`Local\efbX_UpdateCoordinator`, runs the installer handoff and relaunches the
connector after an update completes.

## vPilot bridge

`efbX.VPilotBridge.dll` is a vPilot plugin. It sends radio, private-message
and SELCAL events to the connector, primarily to:

```text
POST http://127.0.0.1:35810/efbx/vpilot/message
```

and falls back to port `8086` when needed.
