# efbX persistence and data notes

Observed paths and files. Payload contents are not committed to this repo.

## User-data roots

The connector uses two Windows user roots:

- `%APPDATA%\efbX` — settings, consent, caches, logs, diagnostics, per-user
  private app data,
- `%LOCALAPPDATA%\efbX` — device identity, WebView2 data, window placement,
  navdata and notifications.

## Files observed in decompilation

### `%APPDATA%\efbX`

- `Settings.json`
  - primary settings and per-user account/session data,
  - watched for external edits,
  - has a backup/recovery path on invalid or unreadable JSON.
- `Settings.backup.json`
  - the last-known-good copy of `Settings.json`, refreshed at most every
    five minutes before a write.
- `SettingsBackups\Settings_<yyyyMMdd_HHmmss>.json`
  - hourly history of the settings file, newest 20 files kept.
- `Settings.corrupt.<yyyyMMdd_HHmmssfff>.json`
  - preserved copy of a settings file that could not be parsed.
- `PrivacyConsent.json`
  - privacy/aggregate-usage consent.
- `ThresholdConsent.json`
  - consent used by shell safety prompts.
- `BackupPreferences.json`
  - backup-related user preferences.
- `WindowsStartupPreference.install`
  - staged Windows startup preference.
- `config.json`
  - additional config referenced by the connector.
- `Diagnostics\diagnostics.ini`
- `Diagnostics\isolation-mode.txt`
- `cache\runway_cache.dat`
- `cache\airports_cache.csv`
- `cache\airac_cycle.json`
- `cache\airspaces\`
- `cache\vatsim-history\v1\`
- `cache\audio\`
- `cache\intersections\`
- `PrivateAppData\<user-hash>\`
- `Notifications\`

### `%LOCALAPPDATA%\efbX`

- `DeviceIdentity.json`
  - hashed device identity used for account/device validation.
- `WindowPlacement.json`
  - restored main-window geometry.
- `navdata\`
- `FenixNativeImportWebView\`
- WebView2 user-data folder.

## Application-owned payloads

Installed under the app directory:

- `AircraftProfiles.json`
  - schema version 2, top-level `aircraft` array.
  - maps aircraft folder identities to GSX, payload, fuel, doors and ground
    equipment behavior.
- `data\wf.dat`
  - local navigation/airport/world dataset used by the connector.
- `efbFiles\<app>\app.bin`
  - packaged frontend module archives served through the local API.

`WebServer.cs` enforces `AircraftProfiles.json` schema version 2 and reloads
it when its timestamp changes. `data\wf.dat` is treated as a large local
navigation dataset and is loaded independently of the cloud API.

## Persistence characteristics to preserve in the port

1. Settings are user-scoped and can be edited externally.
2. Settings recovery must not silently discard an invalid file.
3. Device identity is hashed, not stored as a raw machine identifier.
4. Window placement and WebView2 data are separate from settings.
5. Caches are disposable, but navdata/airport readiness affects startup.
6. The settings file is repaired at startup, backed up before every write and
   replaced atomically, so an interrupted write cannot truncate it.
