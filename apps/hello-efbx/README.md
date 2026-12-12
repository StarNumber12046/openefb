# Hello EFBX — sample native local app

A minimal, original app that follows the public
[EFBX SDK](https://sdk.efbx.io/) native-local template structure: `index.html`
is the app wrapper, `main.html` is the UI, `json/config.json` supplies
`appfolder`, `appID`, and `initSrc`, and the shared efbX scripts are loaded
from the frontend root (they are not duplicated here).

The UI reads `window.top.thisSimBrief`, `simStatus`, and `simData` as read-only
values, refreshes while visible, and can send a toast through
`window.top.showToast()`. It does not import SimBrief or write to parent state.

## Run inside efbX

Developer access requires approval and a developer API key. After creating a
key in **Settings → Developers**:

1. Copy this folder into `C:\Program Files\efbX\efbFiles\`.
2. Rename it to the generated **DevEnv folder** name and set the same value as
   `appfolder` in `json/config.json`.
3. Open DevEnv, then close and reopen it to pick up edits.

The public SDK does not require encryption for DevEnv.

## Package as `app.bin`

For an OpenEFB connector (or any loader using the same format), pack the folder
with the format tool. See
[docs/reverse-engineering/app-bin-format.md](../../docs/reverse-engineering/app-bin-format.md)
for the container specification.

```powershell
$env:EFBX_AES_KEY = '<base64 key configured in the connector>'
cargo run -p openefb-appbin -- pack apps/hello-efbx efbFiles/openefb-hello/app.bin
cargo run -p openefb-appbin -- inspect efbFiles/openefb-hello/app.bin
```

The key is session/deployment material: do not commit it, and do not bake it
into the app files.
