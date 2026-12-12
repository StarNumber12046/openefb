(() => {
    'use strict';
    if (window.__efbxApiBootstrapInstalled) return;
    Object.defineProperty(window, '__efbxApiBootstrapInstalled', { value: true });
    const token = __EFBX_TOKEN_JSON__;
    const header = 'X-EFBX-Access';
    const api = /^(?:\/(?:efbx|oauth|aircraft|scenery|simdata|gsx|ini|tfdi)(?:\/|$)|\/auth$)/i;
    function isConnectorApi(value) {
        try {
            const url = new URL(value, document.baseURI);
            // This route intentionally redirects to the hosted Windy iframe.
            // Its cookie-only resource permission avoids forwarding an app header.
            return url.origin === location.origin && api.test(url.pathname) && url.pathname.toLowerCase() !== '/efbx/windy/embed';
        } catch (_) { return false; }
    }
    let reconnecting = false;
    function reconnect(response) {
        if (response.status !== 403 || response.headers.get('X-EFBX-Access-Error') !== 'expired_or_invalid_token') return;
        if (reconnecting) return;
        reconnecting = true;
        // Reload after a connector restart. Never replay an uncertain mutation.
        try {
            const key = 'efbx-api-reloaded-at';
            const previous = Number(sessionStorage.getItem(key) || 0);
            if (Date.now() - previous < 10000) { reconnecting = false; return; }
            sessionStorage.setItem(key, String(Date.now()));
        } catch (_) {}
        setTimeout(() => {
            try { window.top.location.reload(); }
            catch (_) { location.reload(); }
        }, 200);
    }
    if (window.fetch) {
        const original = window.fetch.bind(window);
        window.fetch = function(input, options) {
            const address = input && typeof input === 'object' && 'url' in input ? input.url : input;
            if (!isConnectorApi(address)) return original(input, options);
            const request = new Request(input, options);
            const headers = new Headers(request.headers);
            headers.set(header, token);
            return original(new Request(request, { headers, mode: 'same-origin', redirect: 'error' })).then(response => {
                reconnect(response);
                return response;
            });
        };
    }
    if (window.XMLHttpRequest) {
        const prototype = XMLHttpRequest.prototype;
        const open = prototype.open;
        const send = prototype.send;
        const state = new WeakMap();
        prototype.open = function(method, url) {
            const result = open.apply(this, arguments);
            state.set(this, isConnectorApi(url));
            return result;
        };
        prototype.send = function() {
            if (state.get(this)) {
                this.setRequestHeader(header, token);
                this.addEventListener('loadend', () => {
                    reconnect({ status: this.status, headers: { get: name => this.getResponseHeader(name) } });
                }, { once: true });
            }
            return send.apply(this, arguments);
        };
    }
    // Headerless resource requests use the cookie issued with this HTML.
    // Tokens never appear in resource URLs or persist in browser storage.
})();
