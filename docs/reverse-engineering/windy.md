# WindyPLUS and Windy's Map Forecast API

WindyPLUS now loads its local `main.html` page inside the Connector. That page
uses Windy's official Map Forecast JavaScript API from
`https://api.windy.com/assets/map-forecast/libBoot.js`; it does not open
`windy.efbx.io` or ask efbX for a ticket.

Windy's API requires an API key in the `key` property passed to `windyInit`.
Configure `windy_api_key` in the OpenEFB backend's `openefb-backend.json`
(the path selected by `OPENEFB_BACKEND_CONFIG`), or set
`OPENEFB_BACKEND_WINDY_API_KEY` to override it. The backend's
`POST /windy/bootstrap` route checks the signed-in account token and returns
the key. The Connector's same-origin `POST /bootstrap.php` route calls that
backend endpoint and passes its response to the WindyPLUS page. It reports
`windy_api_key_not_configured` when the backend has no key configured.

## `GET /efbx/windy/embed`

The route checks that the request comes from a same-origin iframe and that a
pilot is signed in, then redirects to `/windyPRO/main.html`. A valid `v` query
parameter is preserved for compatibility with the WindyPLUS launcher.

## `POST /bootstrap.php`

The route only accepts same-origin requests from a signed-in session. Its
successful response has this shape:

```json
{ "success": true, "key": "<configured Windy API key>" }
```

The response is not cached. The key is necessarily passed to Windy's browser
API, which requires it to initialize the map.
