# Installed frontend application payloads

This note summarizes what is inside the encrypted `efbFiles/<app>/app.bin`
archives installed with efbX. The archives were decrypted for analysis into the
gitignored `tools/work/staging/` directory; no proprietary payload or session
key is committed here. See
[Application package (`app.bin`) format](app-bin-format.md) for the container
format and the tooling used to unpack it.

## Inventory

Nineteen application folders contain an `app.bin`: `appstore`, `audio`, `avwx`,
`css`, `eBrief`, `fonts`, `js`, `json`, `logbook`, `manuals`, `notPrem`,
`pdfviewer`, `performance`, `routemanual`, `screenshots`, `settingsapp`,
`simbrief`, `WF2024`, and `windyPRO`. Together they expand to roughly 3,100
files and 97 MB.

| Store | Observation |
|---|---|
| `js` | 32 shared scripts: jQuery, Bootstrap, PDF.js, MapLibre/Leaflet, Three.js, `common.js`, `initialise.js`, `permStore.js`, `tempStore.js`, `privateStore.js`. |
| `json` | 2,821 data files: 6,180 airlines, 17,585 VATSIM airports, country data, many map styles, and airport `holds/`, `stands/`, `taxiways/` geometry. |
| `routemanual` | A 42 MB `data/lido-lat.pdf` dominates the whole installation. |
| `css` / `fonts` | Shared stylesheets and font files; no app UI of their own. |
| `audio` | Only `NewMessage.wav` and `notif.mp3`. |
| `notPrem` | A five-file, template-derived page shown for premium-blocked apps. |
| `windyPRO` | Includes `.htaccess` and `bootstrap.php` — server-side web artifacts inside a browser-served archive. |

## Frame hierarchy and bootstrap

The main shell is a 653 KB `efbFiles/index.html` with inline CSS and a large
application lifecycle manager. An installed application is reached in three
steps:

1. The shell creates a frame for the app folder (`/<app>/index.html`).
2. That wrapper contains an `iframe#embedFrameIFrame` plus a loader and loads
   the shared scripts from the frontend root.
3. `/js/initialise.js` fetches `<app>/json/config.json`, calls
   `initialiseApp(config)`, and sets the iframe `src` to `config.initSrc`
   (or a pending URL supplied by the parent).

`common.js` defines `initialiseApp(config)`, `handleLoaderCover(url)`,
`getUserID()`, `getSimStatus()`, `getFullAppData(id)`, and the store helpers.
The parsed config is passed through unchanged, so `initialise.js` reads
`appData.appFolder` even though most installed apps write `appfolder` (a few,
such as `performance`, use `appFolder`). Apps must tolerate both spellings.

`fullAppData` is a map keyed by application ID with at least `FolderName` and
`AppImg`; the shell patches the special ID `2147483000` to use the apple-touch
icon. The connector's authenticated `AppCatalogueEntry` currently keeps only
the folder name, which is sufficient for HTML token injection but not for
reproducing the launcher grid.

## Application lifecycle state

The shell implements suspend/resume of app frames, not just open/close:

- `sessionStorage` keys are prefixed `efbx:lifecycle-state:`; serialized app
  state is capped at 262,144 bytes.
- Lifecycle hooks run with a 1,000 ms timeout
  (`EFBX_LIFECYCLE_HOOK_TIMEOUT_MS`).
- Suspended runtimes are kept in `efbxSuspendedAppRuntimes`, with
  `data-efbx-suspended` / `data-efbx-auto-sync-pending` frame attributes.
- A memory-diagnostics panel records heap samples, image/canvas pixel counts,
  and app lifecycle events, and exports JSON. It is only shown when the
  installed version stream is `dev`.

These behaviors are entirely client-side; the connector only supplies the
static files and the API endpoints they call.

## Data asset conventions

The `json` app's `holds/` and `stands/` files use content-addressed names:
`<ICAO>.<first 16 hex of SHA-256 of file bytes>.json`. This holds for 2,716 of
2,718 such files; `holds/EGBB.05bece9f0d86afc5.json` and
`holds/EGLL.aa820b11af515ceb.json` no longer match their embedded hash, so
they appear to have been edited after packaging. `taxiways/index.json` uses a
`schema`/`kind`/`airports` structure with per-airport supplements.

Map styling is stored as multiple complete Carto/MapLibre style documents
(`carto-efbx-style*.json`, `efbx_dark*`, `efbx_carto_slate_dark*`), including an
`_OLD` variant, which suggests the frontend selects styles by version or
preference rather than patching a single base style.

## The WindyPRO oddity

`windyPRO/bootstrap.php` is a PHP reverse proxy that accepts a POST with a
`ticket`, checks the `Origin` header against `https://windy.efbx.io`, and
forwards the body to `https://api2.efbx.io/windy/bootstrap.php`. Its companion
`.htaccess` strips `X-Frame-Options` and `Content-Security-Policy`. Neither can
execute when served by the .NET connector or the Rust port: they are inert
artifacts of a web-origin integration, kept in the same ZIP as the browser
files. This matches the documented `/efbx/windy/embed` exception in the
frontend API bootstrap, where that one path is allowed to use the resource
cookie without an application header.

## Porting consequences

- The Rust connector does not need to reimplement the shell UI, frame
  lifecycle, or suspend/resume logic; it needs reliable static delivery,
  byte-range support for large assets such as the 42 MB PDF, and the API
  routes the scripts call.
- The published `json/config.json` spelling must be handled defensively.
- Authenticated app metadata should eventually carry `FolderName`, `AppImg`,
  and app ID, not just a folder name, if the port renders its own launcher.
- Server-side files such as `bootstrap.php` are payload artifacts, not
  connector endpoints; the equivalent functionality lives in the connector's
  own route table.
