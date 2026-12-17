# efbX HTTP and frontend delivery behavior

These notes describe the connector's static-file and frontend-module behavior observed in the installed `WebServer.cs`. They are intended to keep the Rust connector compatible with the unchanged web UI.

## Content roots

The connector serves the installed `efbFiles` tree relative to the connector executable:

```text
efbFiles/
  index.html
  index_login.html
  css/app.bin
  js/app.bin
  json/app.bin
  ... other module folders/app.bin
```

`index.html` and `index_login.html` are ordinary files on disk. Most frontend modules are packaged as one encrypted archive per application folder.

## `app.bin` format

The original loader does **not** treat `app.bin` as a ZIP file directly. It performs this sequence:

1. Read `<base>/efbFiles/<app>/app.bin`.
2. Decrypt the file with an AES cipher whose key is the Base64-decoded `aesCode` returned by the authenticated validation response (`https://api2.efbx.io/auth/validate.php`).
3. Use the all-zero 16-byte IV. The decompiled code leaves .NET's default `Aes` mode and padding in place, which is CBC with PKCS7 padding.
4. Interpret the decrypted bytes as a ZIP archive.
5. Normalize entry names by replacing `\` with `/`, removing a leading slash, and comparing them case-insensitively.
6. Keep the decrypted archive and decoded entry bytes in a per-application in-memory cache.

The AES key is account/session material supplied by the service. It is not committed to this repository. The complete container specification, public-SDK app anatomy, and a builder/inspector tool are documented in [Application package (`app.bin`) format](app-bin-format.md).

## Request-to-asset mapping

For a request such as `/js/common.js`, the first path segment (`js`) is the application name and the remaining path (`common.js`) is the virtual entry path inside that application's archive.

The original behavior is:

- `/index.html` is served directly from disk when present.
- A request with an application folder and a virtual file is looked up in that application's decrypted `app.bin` first.
- If the archive or entry is absent, the connector falls back to the corresponding path on disk.
- A request for an application root uses `index.html` as the virtual entry name.
- Virtual paths that are absolute, contain a parent-directory segment, or otherwise escape the module are rejected.
- Premium-blocked application requests can fall back to `notPrem/app.bin` and return `X-efbX-Premium-Fallback: notPrem` plus `X-efbX-Blocked-App`.
- The encrypted navigation PMTiles files under `/efbx/navdata/` use a separate encryption/streaming path and are not `app.bin` members.

A request that names no file at all answers the status `404` with an empty
body. The original answers the same status when neither the archive nor the
disk holds the file, so a page of the frontend that asks for a file that the
vendor did not ship fails in the original in the same way. The frame of the
background of eBrief, `eBrief/bg.html`, is such a file: the installed
`efbFiles/eBrief` holds only the encrypted `app.bin`, and the archive of the
application does not hold the frame either, so both the original and the port
answer the status `404` for it.

## Cache and response headers

Static responses reproduce the original cache policy:

| Asset | Cache-Control | `X-efbX-Cache-Mode` |
|---|---|---|
| `.js`, `.css`, `.json` | `no-store, no-cache, must-revalidate, max-age=0` | `dynamic-asset-no-cache` |
| `index.html` classified as a disk asset | `no-cache, must-revalidate` | `index-revalidate` |
| archived application asset or `img/...` | `public, max-age=86400` | `app-asset-24h` or `static-image-24h` |
| other static file | `public, max-age=3600` | `static-1h` |

Development mode uses `no-store` and `dev-no-cache` for all assets.

There is one important precedence detail: shell HTML that reaches
`ConnectorApiAccess.InjectHtml` is handled by `PrepareHtmlResponse` instead of
`SetStaticCacheHeaders`. That prepared response uses
`no-store, no-cache, must-revalidate, max-age=0`, `Pragma: no-cache`,
`Expires: 0`, `Referrer-Policy: same-origin`, and the `EFBX-Resources` cookie;
it does not add `X-efbX-Cache-Mode`. Archived HTML first receives the normal
static cache classification and then has its cache-control, pragma, and
expiry headers replaced by `PrepareHtmlResponse`, so its
`X-efbX-Cache-Mode` value remains present. The Rust implementation now
reproduces this precedence for shell and archived application HTML.

Disk files and archived entries support a single HTTP byte range. A valid range returns `206` with `Content-Range`; an invalid range returns `416` with `Content-Range: bytes */<length>`.

## HTML processing

HTML responses are not always byte-for-byte disk/archive output.
`ConnectorApiAccess.InjectHtml` processes the shell and application HTML before
returning it, and `PrepareHtmlResponse` applies the associated response policy.
The Rust implementation now reproduces this behavior for shell and archived
application HTML. The exact token and API-access contract is documented in
`docs/reverse-engineering/frontend-session-bootstrap.md`.

## Startup and fallback behavior

The connector's redirect listener starts before the main API is ready. During that phase:

- authentication/session retry and machine-identity endpoints are handled specially,
- a small allowlist of disk assets is served directly,
- other requests are redirected to the local login page.

The desktop WebView waits for server readiness before navigation. The port must preserve that ordering so the frontend never observes a partially initialized connector.

## Rust implementation status

The disk-backed delivery layer is implemented in
`crates/openefb-server/src/static_files.rs`. It:

- accepts the frontend root through `ServerConfig`,
- percent-decodes and rejects `.`, `..`, drive-qualified, and NUL path
  components,
- canonicalizes both the root and requested file and verifies containment,
- reproduces the MIME table, cache modes, `Accept-Ranges`, single-range and
  suffix-range parsing, `206`, `416`, and `HEAD`,
- maps `/` and `/index.html` to the shell `index.html`, while
  `/index_login.html` remains an independently served disk file.
- resolves a request for an application folder without a file, such as
  `/notPrem`, to the `index.html` entry of the encrypted archive of that
  folder, exactly like the original.

The encrypted archive layer is implemented in
`crates/openefb-server/src/app_archive.rs`. It:

- accepts a 16-, 24-, or 32-byte key after Base64 decoding and rejects other
  key sizes,
- decrypts with AES-CBC, an all-zero IV, and PKCS7 padding,
- parses the plaintext as a ZIP archive and normalizes entry names to
  case-insensitive, forward-slash paths,
- caches the decrypted archive and decoded entry bytes per application,
- discards decoded archives when the session key changes,
- evicts application archives after 60 seconds without access,
- gives archive entries precedence over same-named disk files, and
- leaves the disk file as the fallback when an archive or entry is absent.

The shell discovers the frontend in this order:

1. `OPENEFB_FRONTEND_ROOT`,
2. an `efbFiles` directory beside the executable,
3. `%ProgramFiles%\efbX\efbFiles` (and the `ProgramW6432` variant).

The authenticated validation response currently supplies a 32-byte AES key.
The Rust implementation was also verified against the installed encrypted
`js/app.bin`: it decoded and served the installed `common.js` entry without
placing the key or proprietary archive contents in this repository.

## Porting consequences

1. The desktop shell should keep rendering the original web UI in WebView2 rather than reimplementing frontend modules as native GPUI views.
2. The Rust server needs a safe static-file layer, an encrypted `app.bin` cache, and the original header/range behavior.
3. The authenticated validation flow must expose the session AES key to the asset loader without logging or persisting it insecurely.
4. Installed frontend assets and account-derived keys remain external to the repository.
