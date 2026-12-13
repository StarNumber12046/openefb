# The GSX Remote API v2 of the connector

GSX (Couatl) is driven by the connector through the Remote API v2 of Couatl,
a WebSocket server that runs with the simulator. This document describes the
session, the command gate, the routes that use it and the fuel-job worker.

The source of truth is the decompiled `WebServer.cs` and `Program.cs` of
`efbPro_Connector`.

## The session

The connector connects to `ws://127.0.0.1:<port>`, where the port comes from
the key `remote_server_port` of `%APPDATA%\Virtuali\CouatlAddons.ini`. The
default port is `8744`.

The session starts only when the prerequisites run:

* a simulator process runs (`FlightSimulator` or `FlightSimulator2024`);
* a process whose name starts with `couatl64_MSFS` runs.

The client retries every two seconds, waits twelve seconds for the
connection and requires GSX to report that it runs within forty-five seconds,
otherwise it connects again.

When the session opens, the connector sends

```json
{ "type": "subscribe", "channels": [ "state", "prompts", "toasts" ] }
```

and forgets the progress of the departure, but keeps the departure of an
aircraft that left the stand without GSX.

The frames of the session are:

| Type | Effect |
| --- | --- |
| `hello` | Stores the greeting of GSX and the flag `gsxRunning`. |
| `snapshot` | Replaces the state of GSX. |
| `patch` | Applies a JSON-pointer style patch to the state of GSX. |
| `result`, `response`, `reply`, `command.result`, `commandResult` | Completes the command that waits for it. |

A frame that is not one of these types but that carries `ok`, `success`,
`error`, `payload` or `result` also completes the command.

The route `/efbx/gsx/v2/state` publishes the state of the session:

```json
{
  "Available": true,
  "Connected": true,
  "GsxRunning": true,
  "SessionGeneration": 1,
  "Port": 8744,
  "ConnectedAtUtc": "2026-01-01T00:00:00.0000000Z",
  "LastMessageUtc": "2026-01-01T00:00:01.0000000Z",
  "LastError": "",
  "Hello": { },
  "Snapshot": { },
  "MenuShown": false,
  "Message": null,
  "Receipt": null,
  "Refueling": null,
  "departureProgress": { }
}
```

## The command gate

The commands are frames of the form

```json
{ "type": "command", "id": "efbx-1", "verb": "menu.open", "args": { } }
```

The answer of GSX is correlated with the identifier of the command. The
connector waits thirty seconds for the answer.

`SendGsxRemoteV2CommandAsync` (`Program.cs` 8902) applies the gate in this
exact order:

1. `state.get` returns immediately, without the gate and without the settings.
2. The gate lock is taken, so that only one command runs at a time.
3. The value of `settings.set` is normalised: `detect_custom_refuel` becomes
   `0` and `disable_rear_stairs` becomes `1`.
4. When the session does not exist, the command is sent anyway.
5. The automation of GSX is disabled through the simulator.
6. When the verb is neither `settings.set` nor `handler.set`, the connector
   applies the settings of the session, checks the aircraft of GSX and the
   capability `handlerSet`, sets the handler of the refuelling and disables
   the automation of GSX again.
7. The command is sent.

The four settings of the session are `pushback_on_boarding = 0`,
`detect_custom_refuel = 0`, `disable_rear_stairs = 1` and
`refuel_always_progressive = 1`. The handler of the refuelling receives the
value of `UseGsxDefaultRefuelingForCurrentAircraft`, which is true for the
iniBuilds A350.

The automation of GSX is disabled with five local variables of the
simulator, all set to `0`:

```
L:FSDT_GSX_AUTOMATION_DOORS
L:FSDT_GSX_AUTOMATION_FUEL
L:FSDT_GSX_AUTOMATION_PAYLOAD
L:FSDT_GSX_AUTOMATION_GROUND_EQUIP
L:FSDT_GSX_SET_LOADERS_STAY_UNTIL_DEPARTURE
```

When the simulator does not run, the write fails with
`SimConnect is not connected.` and the command is not sent. The result then
carries the code `session_settings_failed` and the message

```
GSX command was not sent because session settings could not be reapplied: <reason>
```

The other codes of a failed command are `timeout`, `not_connected` and
`send_failed`.

The aircraft of GSX is known when `snapshot.handlerData.aircraft` is an
object. The capability `handlerSet` is read from `hello.capabilities` and
compared without regard to the case.

## The routes

| Route | Method | Purpose |
| --- | --- | --- |
| `/efbx/gsx/v2/state` | GET | Publishes the state of the session. |
| `/efbx/gsx/v2/command` | POST | Sends one command to GSX. |
| `/efbx/gsx/v2/menu` | POST | Opens, closes or toggles the menu of GSX. |
| `/efbx/gsx/v2/menu/pick` | POST | Chooses an entry of the menu of GSX. |
| `/efbx/gsx/v2/refuel` | POST | Triggers the refuelling service of GSX. |
| `/efbx/gsx/v2/departure-equipment` | GET | Reports the ground equipment of the departure. |
| `/efbx/gsx/v2/msfs-departure-handover` | POST | Hands the departure over to the simulator. |
| `/efbx/gsx/v2/self-manoeuvring-departure` | POST | Confirms the departure of an aircraft that leaves on its own. |
| `/efbx/gsx/fuel/order` | POST | Creates an order of refuelling that efbX owns. |
| `/efbx/gsx/fuel/status` | GET | Reports the state of the order of refuelling. |
| `/efbx/gsx/fuel/abort` | POST | Aborts the order of refuelling. |
| `/efbx/gsx/order/cancel` | POST | Finishes the order of efbX. |
| `/efbx/gsx/timeout-health` | GET | Reports the timer of the stall of GSX. |
| `/efbx/gsx/timeout-health/keep-waiting` | POST | Restarts the timer of the stall. |
| `/efbx/gsx/restart-couatl` | POST | Restarts the scripting engine of Couatl. |
| `/efbx/gsx/stands` | GET | Reports the stands that GSX publishes. |
| `/efbx/gsx/stand-route-manual-offer` | GET | Reports the manual offer of the route. |
| `/efbx/gsx/fuel/operator-logo` | GET | Serves the logo of the operator of the tanker. |
| `/efbx/gsx/setmessageverbosity` | POST | Sets the verbosity of the messages of GSX. |
| `/gsx/setpax` | POST | Sets the number of passengers of GSX. |

The command route refuses a body without a verb with `400` and the code
`missing_verb`, and a body that is not a JSON document with `400` and the
code `invalid_json`. A command that fails answers `409` when the session
exists and `503` when it does not.

## The departure of the aircraft

The connector watches the service `Departure` of GSX and the speed of the
aircraft, so that the frontend knows whether the aircraft waits for the
pushback, whether it is pushed back and whether the pushback has finished.

The stages are `UNKNOWN`, `INACTIVE`, `REQUESTED`, `PREPARING`,
`READY_FOR_PUSH`, `AWAITING_BRAKE_RELEASE`, `AWAITING_PARKING_BRAKE`,
`PUSHBACK_IN_PROGRESS`, `AWAITING_ENGINE_START_CONFIRMATION`,
`FINALISING_PUSHBACK` and `COMPLETED`.

The progress is published with the state of GSX under the key
`departureProgress`:

```json
{
  "state": "INACTIVE",
  "directionSelected": null,
  "selectedDirection": null,
  "parkingBrakeSet": false,
  "groundSpeedKt": 0.0,
  "movementDetected": false,
  "gsxPhase": "",
  "confirmed": false,
  "evidence": "gsx-departure-service",
  "lastMenuObservationUtc": null,
  "stateChangedUtc": "2026-01-01T00:00:00.0000000Z"
}
```

The rules of the update (`UpdateGsxDepartureProgressLocked`,
`Program.cs` 7683):

* the service of the departure reports `completed` or `performed`, or it
  reports `available` after the pushback was seen, and the stage becomes
  `COMPLETED`;
* when the service does not prepare the departure, the stage becomes
  `INACTIVE`, unless the request of the departure is younger than fifteen
  seconds;
* when the service prepares the departure but does not perform it, the stage
  becomes `PREPARING`;
* a speed of the aircraft of at least two knots means that the pushback runs;
* the phases of GSX decide the other stages: the phases about the towbar and
  the nose gear mean `FINALISING_PUSHBACK`, the phases about the engines mean
  `AWAITING_ENGINE_START_CONFIRMATION`, the phases about the parking brake
  mean `AWAITING_PARKING_BRAKE`, and the phase `Pushing back` means
  `PUSHBACK_IN_PROGRESS`;
* a white message of GSX that asks to release the parking brakes means
  `AWAITING_BRAKE_RELEASE`;
* the menu `Select pushback direction` means `READY_FOR_PUSH`.

### The command of the departure

A command with the verb `service.trigger` and the service `Departure` is
prepared before it is sent:

1. When the profile of the aircraft has a section `groundEquipment`, the
   connector checks that GSX runs and that the service of the departure
   allows it to start. Otherwise it answers `409` with

   ```
   GSX is no longer ready for departure. Please wait until it is available again.
   ```

2. The connector removes the ground equipment of the aircraft, so that the
   tug does not drive away with the equipment still connected. The routes are
   `lvars`, `fenix_graphql`, `pmdg_737_cdu` and `ifly_737max_efb`.

3. The connector asks GSX for a fresh state and waits ten seconds for the
   state that GSX pushes after the request. When the state does not arrive, it
   answers `409` with

   ```
   GSX did not send a fresh snapshot. The order was stopped before requesting equipment.
   ```

4. The connector checks the service of the departure again. Otherwise it
   answers `409` with

   ```
   GSX departure is no longer available. The departure command was not sent.
   ```

5. The command is sent. When GSX accepts it, the stage of the departure
   becomes `REQUESTED` and the evidence becomes
   `efbx-departure-command-accepted`.

The removal of the ground equipment writes the `departureActions` of the
profile of the aircraft. Every action names a local variable that begins with
`L:` and a finite number. The actions of the Fenix aircraft are written
through the GraphQL service of the aircraft instead.

### The departure without GSX

An aircraft that leaves the stand on its own is confirmed with
`/efbx/gsx/v2/self-manoeuvring-departure`. The route requires that the
simulator is connected and that the aircraft is on the ground, and that the
stand of GSX says `no pushback`. The route removes the ground equipment
before the confirmation and checks the stand again. The handover of the
departure to the simulator uses `/efbx/gsx/v2/msfs-departure-handover`.

## The order of refuelling

The order of refuelling is the part of the connector that owns a service of
GSX. The route `/efbx/gsx/fuel/order` requires the source `eBrief`, a target
of refuelling of zero kilograms or more and a value of the order with the
unit `KG` or `LBS`. It refuses a second order while one runs.

The state of the order is published with `/efbx/gsx/fuel/status`:

```json
{
  "success": true,
  "active": false,
  "phase": "idle",
  "statusText": "",
  "menuEntries": []
}
```

The phases of the worker are `preparing_gsx`, `requesting_gsx`,
`truck_enroute`, `selecting_custom_refuel`, `waiting_for_truck`,
`truck_ready`, `starting_aircraft_fuel`, `fueling_aircraft`,
`completing_gsx`, `waiting_for_aircraft_fuel`, `completed` and `aborted`.

The worker

* selects the custom refuelling of GSX in the menu;
* waits for the tanker to ask for the fuel of the aircraft;
* asks the route `/efbx/fuel/set` of the connector for the fuel of the
  aircraft, with the flag `gsxManaged`;
* completes the refuelling of GSX with the menu `Complete Now`;
* watches the fuel of the aircraft with a tolerance of 35 kilograms.

The duration of the refuelling comes from the rate of the profile of the
aircraft and from the setting `refueling_time_acceleration` of GSX. The
PMDG 737 has its own limit, because the fuel of the aircraft is not read in
the same way.

The route `/efbx/gsx/fuel/abort` only cancels the order when GSX runs and
the live service of the refuelling is in the state `requested`.

## The timer of the stall

The timer of the stall of GSX comes from the settings of the account:
`settings[userId].index.gsxStallTimeoutSeconds`, limited to the range from
30 to 900 seconds. The default is 200 seconds. The route
`/efbx/gsx/timeout-health/keep-waiting` restarts the timer for the order of
the operator.

## The restart of Couatl

The route `/efbx/gsx/restart-couatl` accepts only a request of the same
origin or of the loopback interface. It closes the window of Couatl, kills
the process after four seconds and waits twenty seconds for a new scripting
engine. The answer carries the previous and the new process.
