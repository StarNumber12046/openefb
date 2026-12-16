# The billing of the account

The connector drives the payments of the account through the backend of efbX,
which holds the subscription of Paddle. It relays the routes of the billing to
that backend, it sends the access code of the account in the header of the
request and it forwards the state and the body of the answer.

The sources are the decompiled `WebServer.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`:

- `WebServer.cs:28090` — `BillingRevision`, the revision of the billing.
- `WebServer.cs:29842` — `BillingPaymentMethodPortal`, the portal of the
  payment method.
- `WebServer.cs:29900` — `BillingRefreshApps`, the refresh of the applications
  after the rights of the account changed.
- `WebServer.cs:29930` — `BillingCheckout`, the transaction of the payment.
- `WebServer.cs:29992` — `BillingUpgradePreview`, the preview of the upgrade.
- `WebServer.cs:12316` — `RefreshAppsAfterBillingEntitlementChangeAsync`.

The port holds these routes in `crates/openefb-server/src/billing.rs`.

## The routes

| The route | The method | The service of the backend |
| --- | --- | --- |
| `GET /efbx/billing/revision` | read | `revision-paddle.php` |
| `POST /efbx/billing/payment-method-portal` | write | `create-paddle-portal.php` |
| `POST /efbx/billing/checkout` | write | `create-paddle-transaction.php` |
| `POST /efbx/billing/upgrade-preview` | write | `preview-paddle-upgrade.php` |
| `POST /efbx/billing/refresh-apps` | local | none |

The address of the folder of the service is `OPENEFB_ORIGIN_BILLING_API`, and
its default is `https://api2.efbx.io/billing/`. The setter of the server is
`ServerHandle::set_billing_api_origin`.

## The revision of the billing

The original asks the backend for the revision of the billing of the account,
so that the frontend knows whether it has to show the payment. It refuses the
route without an access code with the state 401 and the body
`{"success":false,"error":"Not signed in"}`.

It copies the state and the body of the answer of the backend, it names the
content type `application/json` and it sets the header `Cache-Control:
no-store`, so that the frontend does not keep a revision of an old account.

When the service cannot be reached, the original answers with the state 503 and
the body `{"success":false,"error":"billing_revision_unavailable"}`.

## The portal of the payment method

The original reads the field `flow` of the body of the request. When the body
does not name a flow, or names an empty one, the original uses the flow
`manage`. It refuses the request with the state 400 and the body
`{"success":false,"error":"invalid_portal_flow"}` when the flow is not one of
`manage`, `cancel` and `resume`.

It sends the body `{"app":"efbX","flow":"<the flow>"}` to the backend, with the
access code of the account in the header `Authorization: Bearer`.

## The payment of a plan

The original reads the field `plan` of the body of the request and it refuses
the request with the state 400 and the body
`{"success":false,"error":"invalid_plan"}` when the body does not name a plan.
A body that is not a document of JSON earns the state 400 and the body
`{"success":false,"error":"invalid_json"}`.

It sends the body `{"plan":"<the plan>"}` to the backend of the transaction of
the payment.

## The preview of the upgrade

The preview of the upgrade reads the plan of the body of the request the same
way, but it accepts only the plans `premium_monthly` and `premium_annual`. Any
other plan earns the state 400 and the body
`{"success":false,"error":"invalid_plan"}`.

It sends the body `{"plan":"<the plan>"}` to the backend of the preview.

## The refresh of the applications

The refresh of the applications is the only route of the billing that does not
talk to the backend of the payments. The original refreshes the catalogue of
the applications of the account, so that the applications that the pilot bought
appear at once after a change of the rights of the account.

It answers the state 200 and the body `{"success":true}` when the catalogue
was refreshed. It answers the state 401 and the body
`{"success":false,"error":"sign_in_required"}` when the account is not signed
in, and the state 503 with the body
`{"success":false,"error":"app_refresh_failed"}` when the catalogue cannot be
refreshed.

## The answer of the backend

Every route of the billing copies the state and the body of the answer of the
backend into the answer of the route, and it names the content type
`application/json`. The port keeps the same rule, so that the frontend of
efbX reads the answer of the backend without knowing the port.
