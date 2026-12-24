# Backend-owned sign-in

The frontend's sign-in hands off to `account.efbx.io`, and the mobile QR flow and `/efbx/admin/macent` CORS rule are tied to that portal. Sign-in and sign-up are replaced by Discord OAuth2 on the OpenEFB cloud service: the Connector redirects to `GET /auth/discord/login` on the backend, Discord returns a code to `GET /oauth/discord/callback`, and the Connector saves the issued local access/refresh tokens in `Settings.json` and restarts the shell. The Connector's `/efbx/auth/session` contract is preserved; mobile QR is deferred. This removes the last `account.efbx.io` dependency at the cost of the QR flow in v1.

Password-based `POST /signin` and `POST /signup` on the backend are gone; `POST /efbx/cloud/signin` and `POST /efbx/cloud/signup` on the Connector answer `410 Gone` and point at Discord sign-in.

Sign-in is restricted to members of the configured Discord server
(`1500496874153578608` by default, overridable with
`OPENEFB_BACKEND_DISCORD_REQUIRED_GUILD_ID`). The OAuth flow requests the
`guilds` scope and the backend verifies membership through
`GET /users/@me/guilds` before provisioning a local account or issuing
tokens.
