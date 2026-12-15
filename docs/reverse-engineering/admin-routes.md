# The administrative routes of the connector

The connector of efbX answers a small cluster of routes that the frontend and
the launcher use to reach the machine of the pilot: the addresses of the
network of the machine, the identifier of the session, the closing of the
window, the logout, the retry of the authentication, the creation of an
account in the settings and the background of the pilot. None of these routes
asks the backend of efbX, so the port serves them without an origin.

The source is the decompiled `WebServer.cs`, `Program.cs` and
`UserDataStorage.cs` of the connector under
`tools/work/decompiled/efbX/efbPro_Connector/`.

## `GET /efbx/admin/ipv4` and `GET /efbx/admin/localips`

Both routes answer the same payload, so that a device of the same network can
reach the connector of efbX:

```json
{
  "success": true,
  "hostName": "PILOT-PC",
  "remoteConnAddr": "http://192.168.1.10:35810",
  "remoteConnAddr_BU": "http://192.168.1.10:35810",
  "count": 2,
  "addresses": ["192.168.1.10", "172.20.0.1"],
  "interfaces": [
    {
      "interfaceName": "Ethernet",
      "description": "Intel(R) Ethernet Connection",
      "type": "Ethernet",
      "ipv4": "192.168.1.10",
      "subnetMask": "255.255.255.0",
      "isPrivate": true,
      "isLinkLocal": false,
      "hasDefaultGateway": true,
      "selected": true
    }
  ]
}
```

The response carries `Cache-Control: no-store, no-cache, must-revalidate,
max-age=0` and `Pragma: no-cache`. The port answers `500` with
`{"success":false,"error":"local_ipv4_detection_failed","detail":"…"}` when the
addresses cannot be read.

### The interfaces that the original keeps

The original enumerates the interfaces of .NET and keeps an interface when:

- its operational status is `Up`;
- its type is neither `Loopback` nor `Tunnel`;
- its addresses are IPv4, are not the loopback address and do not start with
  the byte `0`.

The port enumerates the same interfaces with `GetAdaptersAddresses` of
Windows. The name of the interface is the adapter name of Windows, like the
name that .NET reports, and the description is the description of the adapter.

The type of the interface is the name of the enumeration of .NET. The port
maps the type of the IANA registry the same way:

| The type of Windows | The name of the port |
| --- | --- |
| 6 | `Ethernet` |
| 9 | `TokenRing` |
| 15 | `Fddi` |
| 23, 26 | `Ppp` |
| 24 | `Loopback` |
| 28 | `Slip` |
| 35 | `Arnet` |
| 36 | `ArnetPlus` |
| 37 | `Atm` |
| 71 | `Wireless80211` |
| 131 | `Tunnel` |
| 243 | `Wwanpp` |
| 244 | `Wwanpp2` |
| anything else | `Unknown` |

The mask of the address comes from the length of the prefix of the interface.
The original reads the mask of .NET, which is the same mask.

The list is sorted the way the original sorts it: the private addresses come
first, then the name of the interface and then the address. An address that
belongs to the same interface twice is kept once.

### The address that the connector publishes

The original prefers the address of the default route of the machine. It opens
a socket of UDP, connects it to `8.8.8.8:65530` and reads the local address of
the socket. The socket sends nothing, but the operating system chooses the
address of the default route.

The order of the choice is:

1. the address of the default route, when it is an address of a normal adapter
   of a local network;
2. a private address of a normal adapter of a local network that has a default
   gateway;
3. a private address of a normal adapter of a local network;
4. a private address that has a default gateway;
5. the first private address.

A private address is an address of `10.0.0.0/8`, `172.16.0.0/12` or
`192.168.0.0/16`. A link-local address is an address of `169.254.0.0/16`.

The normal adapters of a local network are the adapters of the types
`Ethernet`, `GigabitEthernet`, `FastEthernetFx`, `FastEthernetT` and
`Wireless80211`. An adapter whose name or whose description contains one of
the hints `virtual`, `hyper-v`, `vethernet`, `vmware`, `virtualbox`, `vpn`,
`tap`, `wireguard`, `tailscale`, `zerotier`, `docker` and `wsl` is never
published.

The port publishes the address with the port of the connector, `35810`, in the
fields `remoteConnAddr` and `remoteConnAddr_BU`. The original publishes the
same address in both fields.

## `GET /efbx/admin/sessionid`

The route answers the identifier of the session of the connector:

```json
{ "sessionID": "1768471200123-a1b2c3d4e5f6" }
```

The identifier is the moment of the start in milliseconds, a dash and six
random bytes in hexadecimal. The original keeps the same identifier for the
whole run of the connector.

## `GET /efbx/admin/killgui`

The route closes the window of efbX while the connector keeps running, and it
answers:

```json
{ "guiKilled": true }
```

The original owns the window of efbX and closes it itself. The port splits the
connector and the window: the connector publishes the command in a shared
control and the shell of the port carries it out.

## `GET /efbx/user/logout`

The route clears the connection of VATSIM of the account, answers the frontend
and starts the application of efbX again:

```json
{ "message": "Logging out and restarting." }
```

The original starts itself again with the arguments
`--efbx-launched-by-launcher` and `--efbx-restart-wait=<the process>` and
leaves. The new process waits for the process to leave before it takes the
mutex of the single instance.

## `POST /efbx/auth/retry`

The route answers the frontend and starts the application of efbX again, so
that it reads the credentials of the account once more:

```json
{ "restarting": true }
```

The response carries `Cache-Control: no-store`.

## `POST /efbx/settings/createuser`

The route adds an account to the settings of the installation. The body of the
request is the identifier of the account. The original trims the quotes, the
spaces and the line breaks of the body.

A body without an identifier is refused with `400` and

```json
{ "error": "Invalid or missing user ID." }
```

A successful request adds the entry to `Settings.json`:

```json
{
  "54321": {
    "index": {
      "userID": "54321",
      "username": "temp"
    }
  }
}
```

An identifier that already exists is kept as it is. The original answers the
text `CreateUser data received and stored successfully.`, because its switch
of the routes of `POST` falls into the common answer of the success. A failed
write answers `500` with an empty body.

## `GET /efbx/image/get`

The route publishes the background that the pilot chose. The file is
`img/bg.json` of the data of the account:

```json
{ "image": "data:image/png;base64,AA==" }
```

A pilot that never chose a background is refused with `404` and

```json
{ "success": false, "error": "custom_background_not_found" }
```

A file that cannot be read is refused with `500` and

```json
{ "success": false, "error": "custom_background_read_failed", "detail": "…" }
```

The answer of a successful request carries `Cache-Control: no-store,
no-cache, must-revalidate, max-age=0` and `Pragma: no-cache`.

## The seams of the port

The connector and the window of efbX live in different threads of the port, so
the commands of the window travel through a shared control:

- `GuiControl` carries the command and `ServerHandle::take_gui_command` takes
  it. `ServerHandle::gui_control` hands the control to the shell.
- `GuiCommand::KillGui` closes the window of efbX and leaves the connector
  running, like the host mode of the original.
- `GuiCommand::Restart` starts the application again with the arguments of the
  original and leaves the current process.

A restart wins over a request to close the window, because the application
leaves in both cases and the restart is the stronger request.

The port answers the JSON with the content type `application/json`, while the
original answers some of the routes with `application/json; charset=utf-8`.
The content type of the port is the same for every JSON answer, so that the
frontend never has to know which route it asked.
