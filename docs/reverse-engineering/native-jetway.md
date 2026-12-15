# The native jetway of the simulator

The connector of efbX reads the jetway of Microsoft Flight Simulator 2024
through the facilities and the jetway data of SimConnect, and it moves the
jetway with the event `TOGGLE_JETWAY` of the simulator.

The source is the decompiled `Program.cs` and `WebServer.cs` of the connector
under `tools/work/decompiled/efbX/efbPro_Connector/`. The layout of the
packets comes from the managed wrapper of SimConnect under
`tools/work/decompiled/simconnect-wrapper/`.

## The calls of the library

The jetway needs three calls of `SimConnect.dll` that only exist in the
library of Microsoft Flight Simulator 2024:

| Call | Purpose |
| --- | --- |
| `SimConnect_AddToFacilityDefinition` | Builds the definition of the airport and of its taxi parkings. |
| `SimConnect_RequestFacilityData` | Asks for the facilities of an airport. |
| `SimConnect_RequestJetwayData` | Asks for the jetways of an airport. |

The x86 copies of the library below `WinSxS` do not export the call of the
jetway, so a connector that runs with them cannot move a jetway. The port
resolves the three calls as optional exports and refuses the jetway with the
error `MissingExport` when the library does not carry them. The rest of the
transport keeps working with the older library.

## The definition of the airport

The connector installs one definition of a facility and keeps it for the
session of the simulator. The definition has the number `1162887681` and the
fields, in that order:

```text
OPEN AIRPORT
LATITUDE
LONGITUDE
ICAO
OPEN TAXI_PARKING
TYPE
NAME
SUFFIX
NUMBER
HEADING
RADIUS
BIAS_X
BIAS_Z
CLOSE TAXI_PARKING
CLOSE AIRPORT
```

The port installs the same fields in the same order
(`crates/openefb-server/src/sim_bridge.rs`).

## The packets of the facilities

The packet of a facility has the number `29` and the packet that ends the
facilities of a request has the number `30`. Both carry the common header of
twelve bytes (`dwSize`, `dwVersion`, `dwID`).

The packet of a facility carries seven counters behind the common header:

| Field | Meaning |
| --- | --- |
| `UserRequestId` | The id of the request that asked for the facility. |
| `UniqueRequestId` | The id of the unique request of the facility. |
| `ParentUniqueRequestId` | The id of the unique request of the parent. |
| `Type` | The kind of the facility. |
| `IsListItem` | Whether the item belongs to a list. |
| `ItemIndex` | The index of the item in its list. |
| `ListSize` | The number of the items of the list. |

The item itself follows those counters and depends on the kind of the
facility:

| Kind | Value | Item |
| --- | --- | --- |
| `AIRPORT` | `0` | `double Latitude`, `double Longitude`, `char Icao[8]` |
| `TAXI_PARKING` | `15` | `int Type`, `int Name`, `int Suffix`, `uint Number`, `float Heading`, `float Radius`, `float BiasX`, `float BiasZ` |

The kinds of the facilities are the enumeration
`SIMCONNECT_FACILITY_DATA_TYPE` of the managed wrapper of SimConnect.

The ids of the requests of the facilities start at `1162887696`. The connector
counts them up and uses the id of the request in the field `UserRequestId` of
the answer. The port counts them up in the same way
(`crates/openefb-simconnect/src/adapter.rs`).

The connector keeps the parkings of an airport for ten minutes
(`AirportParkingFacilityCacheLifetime`), because the simulator answers them
slowly and the aircraft stands at the same stand for a long time. The port
keeps the same cache and drops it when the session of the simulator ends.

## The packet of the jetways

The packet of the jetways has the number `31`. It carries the common header
and the four counters of a list behind it: `dwRequestId`, `dwArraySize`,
`dwEntryNumber` and `dwOutOf`. The jetways follow those counters, one item of
160 bytes after another.

The item is the structure `SIMCONNECT_JETWAY_DATA` of the managed wrapper of
SimConnect:

| Field | Type | Offset |
| --- | --- | --- |
| `AirportIcao` | `char[8]` | 0 |
| `ParkingIndex` | `int` | 8 |
| `Lla` | `SIMCONNECT_DATA_LATLONALT` | 12 |
| `Pbh` | `SIMCONNECT_DATA_PBH` | 36 |
| `Status` | `int` | 48 |
| `Door` | `int` | 52 |
| `ExitDoorRelativePos` | `SIMCONNECT_DATA_XYZ` | 56 |
| `MainHandlePos` | `SIMCONNECT_DATA_XYZ` | 80 |
| `SecondaryHandle` | `SIMCONNECT_DATA_XYZ` | 104 |
| `WheelGroundLock` | `SIMCONNECT_DATA_XYZ` | 128 |
| `JetwayObjectId` | `uint` | 152 |
| `AttachedObjectId` | `uint` | 156 |

The answer of the simulator arrives in more than one piece when the airport
has many jetways. The last piece is the one where `dwOutOf` is zero or where
`dwEntryNumber + dwArraySize` reaches `dwOutOf`.

The connector asks the simulator for every jetway of the airport — the list of
the indexes of the stands is empty — and picks the jetway of the stand out of
the answer itself.

## The states of the jetway

| Code | Phase | Meaning |
| --- | --- | --- |
| `0` | `rest` | The jetway rests at the terminal. |
| `1` | `approach_outside` | The jetway drives to the aircraft. |
| `2` | `approach_door` | The jetway reaches the door. |
| `3` | `hood_connect` | The hood of the jetway connects. |
| `4` | `hood_disconnect` | The hood of the jetway disconnects. |
| `5` | `retract_outside` | The jetway drives back. |
| `6` | `retract_home` | The jetway reaches the terminal. |
| `7` | `fully_attached` | The jetway serves the aircraft. |

The status of the jetway of the route is `detached` for the code `0`,
`attached` for the code `7`, `attaching` for the codes `1` to `3`,
`detaching` for the codes `4` to `6` and `unknown` for every other code.

The jetway may only move when it rests (`0`), when it is attached (`7`) and
when the aircraft moves slower than 0.5 knots.

## The stand of the aircraft

The connector finds the stand of the aircraft in three steps:

1. it names the airport that is closest to the aircraft and that lies within
   five nautical miles. The distance is the great circle distance of the
   connector, `3440.065 * c` for the angle `c` between the two positions,
2. it reads the parkings of that airport out of the facilities of the
   simulator. The position of a parking lies at the position of the airport
   plus the offset of the parking:

   ```text
   latitude  = airportLatitude + BiasZ / 6378137.0 * 180 / PI
   longitude = airportLongitude + BiasX / (6378137.0 * cos(airportLatitude * PI / 180)) * 180 / PI
   ```

   The offset of the longitude is skipped when the cosine of the latitude is
   smaller than `1e-06`,
3. it keeps the parking that is closest to the aircraft and refuses the stand
   when it lies further away than 35 meters. The distance is the haversine
   distance of the connector, `12742000.0 * atan2(sqrt(a), sqrt(1 - a))`.

The name of the stand follows the naming of GSX, so that the frontend may
offer the same stand that GSX offers. The prefix comes from the field `Name`
of the parking:

| Name | Prefix |
| --- | --- |
| `0` | `None` |
| `1` | `Parking` |
| `2` to `9` | `N Parking`, `NE Parking`, `E Parking`, `SE Parking`, `S Parking`, `SW Parking`, `W Parking`, `NW Parking` |
| `10` | `Gate` |
| `11` | `Dock` |
| `12` to `37` | `Gate A` to `Gate Z` |

The suffix of the stand comes from the field `Suffix` of the parking: `N`,
`NE`, `E`, `SE`, `S`, `SW`, `W`, `NW`, `G`, `D` for the values `2` to `11` and
the letters `A` to `Z` for the values `12` to `37`. The name of the stand is
the prefix, a space, the number of the parking and the suffix.

## The move of the jetway

The connector maps the event `52` of its own enumeration to the name
`TOGGLE_JETWAY` of an event of the simulator and sends it with the object
`SIMCONNECT_OBJECT_ID_USER`, the data `0`, the group `1`
(`Groups.PMDG_NG3_EVENTS`) and the flag `GROUPID_IS_PRIORITY`.

## The routes

`GET /efbx/msfs/jetway` answers the status of the jetway of the stand of the
aircraft. The answer holds:

- `success`,
- `available`: whether the connector found a jetway,
- `canToggle`: whether the jetway may move now,
- `inMotion`: whether the jetway moves,
- `state`: `detached`, `attached`, `attaching`, `detaching` or `unknown`,
- `phase`: the name of the state of the simulator,
- `statusCode`: the code of the state of the simulator,
- `requestedDirection`: the direction of the last command,
- `toggled`: whether the connector moved the jetway,
- `reason`: the reason why there is no jetway,
- `airportIcao`: the airport of the stand,
- `parking`: the fields `index`, `name` and `distanceMeters`,
- `jetway`: the fields `door`, `exitDoorRelativePosition`, `objectId`,
  `attachedObjectId`, `position` and `orientation`.

When the connector finds no jetway, the answer holds the state `unavailable`
and one of the reasons `simulator_not_connected`, `aircraft_not_on_ground` and
`no_jetway_at_current_parking`. The route answers the status `503` when the
simulator does not run and the status `200` otherwise.

`POST /efbx/msfs/jetway` moves the jetway. The body holds the direction in
the field `direction`; the direction is either `attach` or `detach`.

| Answer | Reason |
| --- | --- |
| `400` | `invalid_direction` with the message `direction must be either attach or detach` |
| `503` | `simulator_not_connected` or `simconnect_unavailable` |
| `409` | `no_jetway_at_current_parking` |
| `200` | `already_in_requested_state` |
| `202` | `already_moving_toward_requested_state` |
| `409` | `moving_opposite_direction` |
| `409` | `jetway_state_unknown` or `aircraft_moving` |
| `202` | `toggle_requested` |

The connector keeps one command of the jetway at a time, so that two requests
of the frontend cannot move the jetway twice.

## The port

The port speaks the protocol of the original in
`crates/openefb-server/src/jetway.rs`. The module holds the names of the
states of the jetway, the distance between the aircraft and the stand, the
name of the stand and the payload of the two routes.

The port reads the parkings and the jetways through the seam of the aircraft
(`crates/openefb-server/src/aircraft_ops.rs`). The bridge of the simulator
(`crates/openefb-server/src/sim_bridge.rs`) installs the definition of the
facility, asks the simulator for the facilities of the airport, asks the
simulator for the jetways of the airport and sends the event `TOGGLE_JETWAY`.

The transport of the simulator (`crates/openefb-simconnect`) gained the three
calls of the facilities and of the jetway, the three kinds of the answers
(`FacilityData`, `FacilityDataEnd` and `JetwayData`) and the decode of the
items in `crates/openefb-simconnect/src/jetway.rs`.
