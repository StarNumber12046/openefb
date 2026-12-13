# The door and ground-equipment routes of the connector

The connector answers four routes that operate the aircraft:

| Route | Method | Purpose |
| --- | --- | --- |
| `/efbx/doors/set` | POST | Opens or closes one door of the aircraft. |
| `/efbx/doors/equipment/release` | POST | Releases the stairs or the loader of the PMDG 737. |
| `/efbx/ground-equipment/gpu` | POST | Switches the ground power unit of the aircraft. |
| `/efbx/doors/fenix/state` | GET | Reports the position of the doors of the Fenix aircraft. |

The source of truth is the decompiled `WebServer.cs` and `Program.cs` of
`efbPro_Connector`.

## The identity of the aircraft

Every route that writes to the aircraft compares the aircraft that the
frontend saw with the aircraft that the connector sees now:

* `aircraftTitle` must be equal to the title of the loaded aircraft. The
  comparison is exact.
* `aircraftFolder` must be equal to the folder of the loaded aircraft. The
  comparison ignores the case.

The routes also require `Program.SimOperationDataReady` (`Program.cs` 3874):
the simulator runs, the location is connected, the SimConnect session exists
and the last report of the aircraft is not older than five seconds. The
aircraft must be on the ground.

## The doors of the profile

The door page of the frontend is built from the `doors` section of the
aircraft profile (`ResolveManualPageDoors`, `WebServer.cs` 13693). A control
of the profile reaches the page when:

* `showOnDoorsPage` is true and `id` is not blank;
* no earlier control has the same identifier;
* the route of the aircraft can operate the control.

The route rules are:

| Route | Rule |
| --- | --- |
| `pmdg_737_lvar` | The control has an `event` and its `lvar` is one of the eight PMDG door variables. |
| `msfs2024_native` | The interactive point of the control is between 0 and 19. |
| `fenix_graphql` | The control has a `dataRef`. |
| `bbs_757_toggle` | The `doorId` of the control is between 1 and 8. |
| `tfdi_md11_lvars` | The `lvar` of the control is one of the twelve TFDi door variables. |

The PMDG door variables are

```
L:FwdLeftCabinDoor, L:AftLeftCabinDoor, L:FwdLwrCargoDoor,
L:AftLwrCargoDoor, L:MainCargoDoor, L:FwdRightCabinDoor,
L:AftRightCabinDoor, L:AirStairs
```

The TFDi door variables are `L:MD11_EXT_DOOR_<name>` with one of the names
`PAX_1L`, `PAX_2L`, `PAX_3L`, `PAX_4L`, `PAX_1R`, `PAX_2R`, `PAX_3R`,
`PAX_4R`, `CARGO_1R`, `CARGO_2R`, `CARGO_BULK`, `CARGO_MAIN`.

The identifier of a door on the page is the `id` of its control. The index of
the section of GSX is the index of the mapped GSX door or `100 + i`, where `i`
is the index of the control in the profile.

When the door route is `msfs2024_native` and the payload route is
`ifly_737max_zfw`, the connector adds one door for the stairway of the iFly
737 MAX. Its identifier is `airstairs`, its route is
`ifly_737max_airstair`, its section is `1000` and its variable is
`L:VC_Airstair_Display_VAL`.

## `POST /efbx/doors/set`

`HandleManualDoorSetAsync` (`WebServer.cs` 14076).

The body must carry a boolean `open` and a section that is not blank.

| Condition | Status | Body |
| --- | --- | --- |
| The body has no boolean `open` or no section | 400 | `{"success":false,"error":"A door section and boolean open value are required."}` |
| The aircraft is not ready, not on the ground or changed | 409 | `{"success":false,"error":"Aircraft changed or is not ready on the ground. Refresh and try again."}` |
| The section has no control | 409 | `{"success":false,"error":"This door has no supported control mapping."}` |
| Another command operates the door | 409 | `{"success":false,"error":"This door is currently being operated. Try again when it has finished."}` |
| The command was sent | 202 | `{"success":true,"accepted":true,"completed":false,"commandId":<n>,"section":<id>,"open":<bool>}` |

The answer of the accepted command carries `Cache-Control: no-store`. The
command runs in the background with a timeout of 65 seconds, so the answer
never reports the result of the command. The number of the command comes from
a counter that the process never resets.

Every failure of the route is answered with the status 409 and the message of
the exception. A body that is not a JSON document therefore reaches the
client as a 409 with the message of the parser.

The commands themselves are written by the adapters of the aircraft:

* `msfs2024_native` writes `INTERACTIVE POINT GOAL:<index>` with 1.0 for an
  open door and 0.0 for a closed door and then waits for the position of the
  point.
* `pmdg_737_lvar` maps the event of the control with
  `SimConnect_MapClientEventToSimEvent` and sends it with
  `SimConnect_TransmitClientEvent` in the group `1` of the PMDG events.
* `bbs_757_toggle` writes `L:BBS_EFBX_SET_DOOR` with the number of the door.
* `tfdi_md11_lvars` writes `L:MD11_EXT_DOOR_CMD_<name>` with 100 for an open
  door and 0 for a closed door.
* `fenix_graphql` calls the GraphQL service of the aircraft.
* `ifly_737max_airstair` drives the electronic flight bag of the aircraft.

## `POST /efbx/doors/equipment/release`

`HandlePmdgExternalEquipmentReleaseAsync` (`WebServer.cs` 14193).

The `equipment` of the body must be one of `stairs_forward`, `stairs_aft`,
`loader_forward` and `loader_aft`.

| Condition | Status | Body |
| --- | --- | --- |
| The item is unknown | 409 | `{"success":false,"error":"Unknown external equipment item."}` |
| The aircraft is not the PMDG 737, is not ready or changed | 409 | `{"success":false,"error":"The PMDG 737 is not ready or has changed. Refresh and try again."}` |
| The item is already queued | 409 | `{"success":false,"error":"That item is already queued for release."}` |
| The CDU of the aircraft is busy | 409 | `{"success":false,"error":"PMDG FO CDU busy; external equipment release was not sent."}` |
| The item was released | 200 | `{"success":true,"equipment":<equipment>}` |

The route waits up to 120 seconds for the lock of the CDU of the aircraft. The
release itself drives the CDU: the menu `FS ACTIONS`, the entry `GROUND`, the
page `AIRPLANE SERVICE` and then the item of the request.

## `POST /efbx/ground-equipment/gpu`

`HandleProfileGpuSetAsync` (`WebServer.cs` 18184).

The body must carry a boolean `connected`. The route of the ground equipment
of the profile selects the adapter:

| Route | Provider | Answer |
| --- | --- | --- |
| `pmdg_737_cdu` | `pmdg_737_cdu` | 202, `{"success":true,"accepted":true,"connected":<bool>,"provider":"pmdg_737_cdu"}` |
| `fenix_graphql` | `fenix_graphql` | 202, `{"success":true,"accepted":true,"connected":<bool>,"provider":"fenix_graphql"}` |
| `ifly_737max_efb` | `ifly_737max_efb` | 202, `{"success":true,"accepted":true,"connected":<bool>,"provider":"ifly_737max_efb"}` |
| any other route | the monitor of the profile | 202, `{"success":true,"accepted":true,"connected":<bool>,"monitor":<lvar>,"value":<number>}` |

| Condition | Status | Body |
| --- | --- | --- |
| The body has no boolean `connected` | 409 | `{"success":false,"error":"connected must be true or false."}` |
| The aircraft is not ready, not on the ground, has no monitor or changed | 409 | `{"success":false,"error":"The aircraft GPU control is unavailable or the aircraft has changed. Refresh and try again."}` |
| The CDU of the PMDG 737 is busy | 409 | `{"success":false,"error":"PMDG CDU is busy."}` |

The monitor of the ground power unit lives in the `groundEquipment` section of
the profile as `stateMonitors.gpu`. It names a local variable of the
simulator and the values that mean that the unit is connected and that it is
disconnected. The two values must differ.

## `GET /efbx/doors/fenix/state`

`HandleFenixDoorStatesGetAsync` (`WebServer.cs` 13747).

The route always answers `Cache-Control: no-store`.

| Condition | Status | Body |
| --- | --- | --- |
| The method is not `GET` | 405 | `{"success":false,"error":"get_required"}` |
| The aircraft is not the Fenix aircraft or is not connected | 409 | `{"success":false,"error":"fenix_not_ready"}` |
| The service of the aircraft does not answer | 503 | `{"success":false,"error":"fenix_door_states_unavailable"}` |
| The service answered | 200 | `{"success":true,"aircraftTitle":...,"aircraftFolder":...,"fractions":{...}}` |

The fractions name six doors:

| Key | Data reference | Meaning |
| --- | --- | --- |
| `point_0` | `doors.control.d1l` | Left door of row one. |
| `point_4` | `doors.control.d1r` | Right door of row one. |
| `point_3` | `doors.control.d4l` | Left door of row four. |
| `point_7` | `doors.control.d4r` | Right door of row four. |
| `point_8` | `doors.cargo.forward` | Forward cargo door. |
| `point_9` | `doors.cargo.aft` | Aft cargo door. |

A passenger door reports `1` for a closed door and `2` for an open door, so
its fraction is `0.0` or `1.0`. A cargo door reports `false` or `0` for a
closed door and `true` or `1` for an open door. A door that the aircraft
does not report has no fraction at all.

## The GraphQL service of the Fenix aircraft

`SendFenixGraphQlAsync` (`WebServer.cs` 4500) posts the query and its
variables to `http://localhost:8083/graphql`. A status code that is not a
success raises `Fenix GraphQL returned HTTP <code>: <body>`, a body that is
not a JSON document raises `Fenix GraphQL returned an invalid JSON response.`
and the answer is read from `data.dataRef`.

The passenger doors use the mutation `EfbxGsxPassengerDoor` with
`writeInt(name, value)`, where the value is 2 for an open door and 1 for a
closed one. The cargo doors use the mutation `EfbxGsxCargoDoor` with
`writeBool(name, value)`. The service must answer `true` for the field of
the mutation, otherwise the connector raises
`Fenix did not accept the door command for <dataRef>.`.

The ground power unit uses the mutation `EfbxSetGroundPower`, which writes
the boolean `groundservice.groundpower`.

## What the port implements

The port keeps the routes, the status codes and the messages of the original.
The generic adapters of the aircraft write their local variables through
SimConnect, the native doors write their interactive points, the PMDG
aircraft maps and sends its events, the BlueBird 757 writes its door
variable and the Fenix aircraft is driven through its GraphQL service.

The CDU of the PMDG 737 and the electronic flight bag of the iFly 737 MAX are
not ported yet. The routes answer with the message of the original while
these adapters are missing, and the aircraft-specific adapters are part of
the next milestone of the roadmap.
