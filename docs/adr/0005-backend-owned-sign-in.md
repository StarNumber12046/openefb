# Backend-owned sign-in

The frontend's sign-in hands off to `account.efbx.io`, and the mobile QR flow and `/efbx/admin/macent` CORS rule are tied to that portal. The new backend hosts its own sign-in page and token endpoints, preserving the Connector's `/efbx/auth/session` contract; mobile QR is deferred. This removes the last `account.efbx.io` dependency at the cost of the QR flow in v1.
