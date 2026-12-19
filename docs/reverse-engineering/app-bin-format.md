# efbX application packages (`app.bin`)

This document describes both sides of the efbX application format:

1. the **source app** that developers edit in DevEnv, which is documented
   publicly in the [EFBX SDK](https://sdk.efbx.io/), and
2. the **installed `app.bin`** that the connector actually serves, which is not
   described publicly and was recovered from the installed connector.

The two are related but not interchangeable: DevEnv loads plain files from a
folder, while installed applications are served from an encrypted archive.

## Sources and confidence

- `WebServer.cs` in the installed connector (decompiled under `tools/work/`):
  `LoadAppBinIntoMemory`, `GetAppBinPath`, `GetCachedZipEntryBytes`,
  `ServeZipEntry`, `IsSafeVirtualAppPath`, and `SetStaticCacheHeaders`.
- `Program.cs`: the validation response is deserialized and `aesCode` is copied
  into `Program.AesCode`; `DownloadAndExtractEfbFilesAsync` installs packages
  from `https://repo.efbx.io/download.php`.
- PDB symbols confirm the `AppBinMemoryCache` members and the cache-sweep
  methods.
- [EFBX SDK](https://sdk.efbx.io/) for the public developer workflow and the
  official native-local and remote-companion templates.
- `crates/openefb-server/src/app_archive.rs` is the compatible Rust
  implementation; `crates/openefb-appbin` can produce and inspect archives.

## Two app representations

| | DevEnv source app | Installed application |
|---|---|---|
| Location | `efbFiles/<developer-folder>/` | `efbFiles/<app-folder>/app.bin` |
| Contents | Loose `index.html`, `main.html`, `css/`, `json/`, `img/` files | One encrypted file whose plaintext is a ZIP |
| Who creates it | Developer, from the public SDK template | efbX packaging pipeline, from a submitted app ZIP |
| Who can read it | Anyone with folder access | Connector process holding the session key |

The public SDK tells developers to extract a template into `efbFiles`, rename
`YOUR-DEVENV-FOLDER-KEY` to the generated **DevEnv folder** from
**Settings → Developers**, edit `main.html`, and open DevEnv. It does not
require developers to encrypt anything: DevEnv reads the loose files directly.
The connector also supports disk-backed folders for catalogue applications, but
published App Store apps arrive as `app.bin`.

## `app.bin` container specification

There is **no header, magic value, or length field**. The whole file is the
ciphertext of a ZIP archive.

```text
app.bin
└── AES-CBC ciphertext, PKCS7 padded
    └── plaintext: ordinary ZIP archive (PK\x03\x04 local file headers)
        ├── index.html            (used for `<app>/index.html` requests)
        ├── main.html
        ├── css/style.css
        ├── json/config.json
        └── img/logo.png ...
```

### Cryptographic parameters

| Parameter | Value | Evidence |
|---|---|---|
| Key | `Base64Decode(aesCode)` from the authenticated `validate.php` response | `Program.cs` copies `json["aesCode"]` to `AesCode`; `WebServer.cs` sets `aes.Key = Convert.FromBase64String(Program.AesCode)` |
| Key length | 16, 24, or 32 bytes (AES-128/192/256) | .NET `Aes` accepts all three; the Rust reader accepts all three and rejects others |
| Mode | CBC | .NET `Aes` default; `aes.IV` is set explicitly but `aes.Mode` is not |
| IV | 16 zero bytes | `aes.IV = new byte[16]` |
| Padding | PKCS7 | .NET `Aes` default; `CryptoStream` transparently removes it |
| Ciphertext layout | raw, no salt, no MAC, no authentication | `CryptoStream.CopyTo(zipMemory)` copies the decrypted bytes straight into `ZipArchive` |
| Length | always a positive multiple of 16 bytes | CBC + PKCS7 |

The `aesCode` is session/service material and is not committed to this
repository. The installed connector reads it only into memory and uses it for
several unrelated encrypted assets as well (`WebServer.cs` lines around 35925,
36413, 37010, 37398, and 37453). There is no key file on disk that a developer
can simply copy: for a local OpenEFB connector you supply your own key through
`ServerHandle::set_archive_key_base64` and package apps with that same key.

If you do not know the key, a real `app.bin` is indistinguishable from random
bytes. A useful sanity check is: `len(file) % 16 == 0`, and decrypting with the
right key yields a plaintext beginning with `50 4b 03 04` (or `50 4b 05 06`
for an empty archive, `50 4b 07 08` for a spanned archive).

### ZIP plaintext rules

The decrypted bytes are read with .NET `System.IO.Compression.ZipArchive` in
`Read` mode. Compatibility requirements for generated archives:

- Use standard stored or deflated entries. Both are supported by
  `System.IO.Compression` and by the Rust `zip` crate.
- Entry names are normalized with `FullName.Replace('\\', '/').TrimStart('/')`.
  Empty or whitespace-only names are skipped.
- The normalized names are stored in a `Dictionary<..., StringComparer.OrdinalIgnoreCase>`.
  **Two entries whose normalized names differ only by case collapse into one**,
  so avoid `A.js` and `a.js` in the same archive.
- Paths are case-insensitive when looked up. A request for `/js/Common.JS`
  finds an entry stored as `common.js`.
- Entry names should be relative, use `/`, and stay inside the application.
  The connector rejects requests with a leading `/`, `..`, or parent-directory
  segments before looking them up; `IsSafeVirtualAppPath` also rejects `..`.
- Keep `index.html` at the archive root: the request dispatcher defaults the
  virtual path to `index.html` when only the application folder is present.
  The archive branch itself only runs when the request has at least two path
  segments (`parts.Length >= 2`), so `/<app>/index.html` is the reliable way
  to open an archived application; a bare `/<app>` falls through to the disk
  check.

### Request-to-entry mapping

For `GET /<app>/<path...>` the first segment is the application folder and the
remainder is the virtual path in the archive (`WebServer.cs` `ServeZipEntry`
and `GetCachedZipEntryBytes`):

```text
/js/common.js      -> efbFiles/js/app.bin      -> entry "common.js"
/openefb-hello/main.html -> efbFiles/openefb-hello/app.bin -> entry "main.html"
/openefb-hello/index.html -> efbFiles/openefb-hello/app.bin -> entry "index.html"
```

Behavior details:

- Archive entries take precedence over same-named files on disk. If no key is
  configured, the archive cannot be decoded and the connector falls back to
  disk files.
- A missing archive or missing entry falls back to the corresponding disk path.
- HTML from an archive receives the connector API bootstrap, with the
  application folder as the caller, and HTML response headers
  (`Cache-Control: no-store, no-cache, must-revalidate, max-age=0`, `Pragma`,
  `Expires`, `Referrer-Policy`, and the `EFBX-Resources` cookie).
- Archived assets support single HTTP byte ranges; `Accept-Ranges: bytes` is
  set, valid ranges return `206`, invalid ranges return `416`.
- Premium-blocked applications can fall back to `notPrem/app.bin`, which adds
  `X-efbX-Premium-Fallback: notPrem` and `X-efbX-Blocked-App`.
- Each application's decoded archive is cached in memory after first use, with
  a 60-second idle eviction limit (`AppBinCacheIdleLimit`); changing the key or
  installing a new package invalidates the cache.

### Installation pipeline

`Program.DownloadAndExtractEfbFilesAsync` shows that installation does not
encrypt locally:

1. Download `<repoId>.zip` from `https://repo.efbx.io/download.php`, with the
   access token in `Authorization: Bearer`.
2. Verify the `X-efbX-App-Hash` response header (a 64-character hex SHA-256)
   against `Hash.CalculateFolderHash` of the extracted `<folderName>` folder.
3. Validate every ZIP entry begins with `<folderName>/` and contains no `..`
   or drive-qualified path.
4. Replace `efbFiles/<folderName>` with the extracted folder, invalidate the
   in-memory archive cache, and load the new `app.bin`.

So the published package already contains the encrypted `app.bin`; the
connector only decrypts it. The public SDK submission flow matches this: the
developer sends a plain app folder ZIP, and the efbX team adds the final name,
logo, and packaging.

## Public SDK app anatomy

The official native-local template (`efbX-Custom-Local-App-Template.zip`) has
this layout:

```text
YOUR-DEVENV-FOLDER-KEY/
├── index.html            app wrapper with loader and iframe
├── main.html             the app UI
├── css/style.css
├── json/config.json
└── img/logo.png
```

`json/config.json` from the current template:

```json
{
  "appfolder": "98hgw8eb87r8vv76vv",
  "appID": "TEMPLATE",
  "initSrc": "main.html"
}
```

- `appfolder` is the developer's generated DevEnv folder name; the Rust server
  uses the same key to select which archive to read. Installed apps use both
  `appfolder` and `appFolder` spellings, while the bundled `initialise.js`
  reads `appData.appFolder`; read both defensively in app code.
- `initSrc` names the page loaded into the wrapper's iframe.
- `appID` identifies the app in shared parent metadata.

The wrapper loads efbX-provided dependencies from the root of the frontend
(`/js/jquery.js`, `/js/common.js`, `/js/initialise.js`, `/js/tempStore.js`,
`/js/permStore.js`, `/js/privateStore.js`, `/css/common.css`,
`/css/fonts.css`, `/js/fontawesome.js`). Do not duplicate those files in an
app; include only your own assets.

Apps are frames inside the main efbX page. The public, read-only parent values
are `window.top.simData`, `simStatus`, `thisSimBrief`, `fullAppData`,
`allSettings`, and `EFBXUsername`. Useful parent functions include
`getConnectorAirportList()`, `showNotifMain()`, `hideNotifMain()`,
`showToast()`, `homeButton()`, and `openApp()`. `initialiseApp(callback)` (from
`/js/initialise.js`) supplies the app configuration. SimBrief must be consumed
from the centrally imported `window.top.thisSimBrief`, never imported by the
app itself. Persistent preferences use `permStore`, temporary state uses
`tempStore`, and app-specific secrets use `privateStore`.

The public SDK explicitly requires approval and a developer API key before
DevEnv is available, and it does not authorize simulator writes. `apps/hello-efbx`
in this repository is a minimal, original native-local app that follows this
structure.

### Locally installed catalogue entries

The account catalogue comes from `getUserApps.php`, so an application that is
not present in that response does not appear on the efbX home screen by
itself. OpenEFB supports an explicit local opt-in in the archived
`json/config.json`:

```json
{
  "appfolder": "CS2",
  "appID": "CS2",
  "appName": "CS2",
  "appImg": "img/cs2.svg",
  "initSrc": "main.html",
  "local": true
}
```

OpenEFB also accepts unencrypted local apps without requiring the session
archive key:

- A plain ZIP file stored at `<frontend-root>/<appfolder>/app.bin` is detected
  by its ZIP signature (`PK\x03\x04`, `PK\x05\x06`, or `PK\x07\x08`) and loaded
  directly without AES decryption, both with and without a session key.
- A loose folder at `<frontend-root>/<appfolder>/` with `"local": true` in
  `json/config.json` is discovered in `/efbx/settings/apps` and served directly
  from disk (including `/<appfolder>` resolving to `index.html`).

Encrypted `app.bin` archives still require the session archive key to read
their opt-in metadata. Local entries are stored separately from the account
catalogue, so refreshing the account catalogue does not remove them. The
`appImg` value is resolved relative to the application folder unless it is an
HTTPS or image data URL.

## Building a package

`crates/openefb-appbin` implements the container format independently of the
connector and is also usable as a library by integration tests.

```powershell
# AES key must match the connector's configured key.
$env:EFBX_AES_KEY = '<base64 aesCode>'

# Pack a source app folder into a deployable archive.
cargo run -p openefb-appbin -- pack apps/hello-efbx efbFiles/openefb-hello/app.bin

# Inspect and unpack to verify what will be served.
cargo run -p openefb-appbin -- inspect efbFiles/openefb-hello/app.bin
cargo run -p openefb-appbin -- unpack efbFiles/openefb-hello/app.bin tools/work/unpacked
```

For a plain folder, the packer writes relative paths with `/` separators,
sorted for reproducibility, and refuses duplicate case-insensitive names or
unsafe paths. For an OpenEFB connector, set the same key with
`ServerHandle::set_archive_key_base64` and place the file at
`<frontend-root>/<appfolder>/app.bin`; `cargo test -p openefb-server --test
app_bin` packs the sample app and asserts it is served with the right content
and headers.

Equivalent Python for the same format:

```python
import base64, io, os, zipfile
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms, modes
from cryptography.hazmat.primitives.padding import PKCS7

key = base64.b64decode(os.environ["EFBX_AES_KEY"])
buf = io.BytesIO()
with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
    for root, _, files in os.walk("apps/hello-efbx"):
        for name in sorted(files):
            path = os.path.join(root, name)
            relative = os.path.relpath(path, "apps/hello-efbx").replace(os.sep, "/")
            z.write(path, relative)
plain = buf.getvalue()
padder = PKCS7(128).padder()
padded = padder.update(plain) + padder.finalize()
cipher = Cipher(algorithms.AES(key), modes.CBC(bytes(16))).encryptor()
ciphertext = cipher.update(padded) + cipher.finalize()
open("efbFiles/openefb-hello/app.bin", "wb").write(ciphertext)
```

Never commit the key, the decrypted archives, or proprietary app payloads.
This repository contains only the sample app source and the format tooling.

## Compatibility checklist

Before shipping or serving a generated `app.bin`:

- ciphertext length is a non-zero multiple of 16;
- decryption with the correct key yields a valid ZIP;
- entry names use `/`, have no leading `/`, and no `.`/`..` segments;
- no two normalized names collide case-insensitively;
- `index.html` is present at the archive root and served via
  `/<app>/index.html`;
- `json/config.json` matches the app folder used in the URL;
- the app only uses public SDK parent data and approved APIs.
