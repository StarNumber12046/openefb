# The page of the subscription of the premium apps

The original connector does not let a device that is not the computer of the
pilot read the connector while the account of efbX carries no premium
subscription. It answers the page of the subscription instead, and it answers
it before it checks the access of the API.

## The order of the request

The dispatcher of the original writes the cross-origin headers of every
answer, then it asks whether the request belongs to a device without a
subscription, and only then it checks the access of the API and dispatches
the route (`WebServer.cs`, the loop of the listener):

```text
the cross-origin headers
the page of the subscription, when the device has no subscription
the check of the access of the API
the route
```

The page therefore reaches a device that carries no token of the connector,
and it keeps the permissive origin of every answer, because the check of the
access never runs.

## When the page is served

`ConnectorApiAccess.ShouldServePremiumSubscriptionRequired` answers `true`
when every one of the following holds:

1. The account has no premium subscription (`Program.IsPremiumUser`).
2. The user agent does not carry the mark `efbX-Remote-App`, which names the
   native application of a phone. The mark is looked for without regard to
   the case, and a user agent that is longer than a thousand characters never
   carries it.
3. The address of the other end of the connection is not the loopback, so the
   request comes from another device. An address of the form `::ffff:a.b.c.d`
   is read as the address of IPv4 that it holds.
4. The route is not `GET /simdata/status`.
5. The route is not `GET` or `HEAD` of `/efbx/simbrief/json` or of
   `/efbx/simbrief/xml`, which carry the public flight plans.
6. The route is not `/efbx/admin/macent`, which carries the identity of the
   device.

Every other request of another device receives the page of the subscription,
including the request of the frontend of the shell.

## The page of the original

The original keeps the page and its two pictures inside its assembly:

```text
efbPro_Connector.premiumrequired.main.html
efbPro_Connector.premiumrequired.clouds.gif
efbPro_Connector.premiumrequired.logo.png
```

The page is answered with the status `200` and with these headers:

```text
Content-Type: text/html; charset=utf-8
Cache-Control: no-store, no-cache, must-revalidate, max-age=0
Pragma: no-cache
X-EFBX-Premium-Required: premium_apps
Content-Security-Policy: default-src 'none'; style-src 'unsafe-inline'; img-src 'self' data:; frame-ancestors 'none'; base-uri 'none'; form-action 'none'
```

The page names the reason of the refusal, it names the portal of the account,
and it links the applications of the phone:

```text
Premium Subscription Required
A Premium Apps subscription is required to use EFBX on an external device.
```

When the assembly does not hold the page, the original answers the status
`500` with the text `Premium subscription required.`.

## The pictures of the page

A request of `GET` for one of the two pictures of the page is answered with
the picture itself:

| Route | Kind | Cache |
| --- | --- | --- |
| `/efbx/premium-required/clouds.gif` | `image/gif` | `public, max-age=86400, immutable` |
| `/efbx/premium-required/logo.png` | `image/png` | `public, max-age=86400, immutable` |

When the assembly does not hold the picture, the original answers the status
`404` with an empty body.

## The port

The port keeps the rule in `crates/openefb-server/src/premium_required.rs`:

- the middleware `premium_required::guard` runs before the check of the
  access of the API, because the original serves the page before it checks
  the access,
- the page of the port lives in `crates/openefb-server/src/premium_required.html`
  and it carries the same texts, the same headers and the same policy of the
  content,
- the answer of the port keeps the permissive origin, because the cross-origin
  headers of the connector keep the origin when the answer carries the header
  `X-EFBX-Premium-Required`,
- the routes of the pictures answer the status `404` with an empty body.

The port does not keep the pictures of the original: the animation of the
background weighs forty megabytes and the logo belongs to the frontend that
the port already serves from the installation of efbX. The page of the port
draws the wordmark and the background itself, so the page needs no other
request of the connector.
