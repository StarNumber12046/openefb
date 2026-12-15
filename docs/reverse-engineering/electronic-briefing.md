# The electronic briefing routes

The electronic briefing tells the pilot what the aircraft needs before it
leaves the stand. The connector publishes the phase of the turnaround, the
state of the disembarkation of an arrival and the state of the jetway of the
simulator.

The source is the decompiled `WebServer.cs` and `Program.cs` of
`efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

## Access

The routes of this milestone belong to the caller `ebrief`:

- `GET /efbx/turnaround/status`,
- `POST /efbx/turnaround/action`,
- `GET /efbx/disembarkation/status`,
- `POST /efbx/disembarkation/*`,
- `GET /efbx/msfs/jetway`,
- `POST /efbx/msfs/jetway`.

The other routes of the electronic briefing (`/efbx/gsx/*`, `/efbx/fuel/*`,
`/efbx/doors/*`, `/efbx/setpayload`, `/efbx/simdata/*`,
`GET /efbx/fenix/*`, `GET /efbx/wf2024/aircraft`, `POST /ini/setfuel`,
`POST /tfdi/md11/setfuel` and `GET /efbx/flight/connections`) belong to the
milestones of GSX, of the fuel and the payload, of the doors and of the
aircraft adapters.

## `GET /efbx/turnaround/status`

The route publishes the phase of the turnaround of the aircraft and the two
buttons that the operator may press. The answer holds:

- `success`,
- `revision`: the number of the changes of the state,
- `flightId`: the identifier of the arrival or the number of the plan,
- `phase`: the phase of the turnaround,
- `phaseSinceUtc`: the moment of the last change of the phase in the format
  of .NET,
- `owner`: the owner of the phase,
- `couatl`: `connected` or `unavailable`,
- `aircraftSafeForReset`: whether the aircraft may be reset,
- `resetBlockReason`: the reason why the aircraft may not be reset,
- `disembarkation`: the fields `id`, `phase`, `error` and `securePhase`,
- `actions`: the buttons `left` and `right`.

Every button holds the fields `id`, `label`, `enabled`, `opacity` and
`reason`.

### The phases

The original names the phase of the turnaround in upper case:

| Phase | Owner | Meaning |
| --- | --- | --- |
| `RESETTING` | `connector` | The connector resets the aircraft. |
| `GSX_RECOVERY` | `recovery` | GSX does not run while a service runs. |
| `SECURING_AIRCRAFT` | `arrival` | The security of the aircraft runs. |
| `DISEMBARK_COMPLETING` | `arrival` | The disembarkation finishes. |
| `DISEMBARKING` | `arrival` | The disembarkation runs. |
| `ARRIVAL_ERROR` | `arrival` | The disembarkation failed. |
| `ARRIVAL_CLEANUP` | `arrival` | The aircraft waits for the order. |
| `ARRIVAL_READY` | `arrival` | The aircraft may begin the disembarkation. |
| `ARRIVAL_SHUTDOWN` | `arrival` | The arrival waits for the last shutdown. |
| `PUSHBACK` | `departure` | The departure runs. |
| `DEPARTURE_COMPLETED` | `departure` | The aircraft left the stand. |
| `IN_FLIGHT` | `flight` | The aircraft flies. |
| `LOADING` | `gsx` or `msfs` | The fuel or the payload runs. |
| `DEPARTURE_READY` | `departure` | The final loadsheet is issued. |
| `EXTERNAL_GSX_BUSY` | `external_gsx` | Another ground service of GSX runs. |
| `PREPARING` | `none` | The aircraft waits for the order. |

The original chooses the phase in that order. The recovery of GSX wins over
the security of the aircraft, and the phases of the arrival win over the
phases of the departure.

### The revision of the state

The original hashes the facts of the state and counts the changes of the
hash. The field `revision` holds that count, and the field `phaseSinceUtc`
holds the moment of the last change of the phase. The route
`POST /efbx/turnaround/action` refuses a command whose revision does not
match the revision of the state.

## `GET /efbx/disembarkation/status`

The route publishes the offer of the disembarkation of the arrival. The
answer holds the fields `id`, `phase`, `method`, `error`, `securePhase` and
`secureError`.

The original forgets the offer when the aircraft changed, when it no longer
stands on the ground, when it moves or when one of its engines runs. The
phase of an offer that runs is one of `requesting`, `triggered` and
`completing`; the field `method` only holds a method while such a phase
runs.

The offer of an empty state holds the identifier `""`, the phase `idle`, the
method `""`, the error `""`, the phase of the security `not_available` and
the error of the security `""`.

## `POST /efbx/turnaround/action`

The route lets the operator press one of the two buttons of the electronic
briefing. The body holds the field `revision`, which defaults to `-1`, and
the field `action`, which names the button.

- The route answers the status 409 with the error `turnaround_state_changed`
  and the state of the turnaround when the revision of the body does not
  match the revision of the state.
- The route answers the status 409 with the error `turnaround_action_unavailable`
  and the state of the turnaround when the action names no button that the
  connector offers and enables.
- The route answers the status 200 with the fields `success`, `authorised`
  and `status` when it accepts the action.

The original accepts the two decisions of the cleanup of the arrival
(`arrival.cleanup.decline` and `arrival.cleanup.secure`) while the phase of
the turnaround is `ARRIVAL_CLEANUP`, even when no button carries their name.
The decision `arrival.cleanup.decline` needs a disembarkation that ended, or
the route answers the status 409 with the error
`The arrival cleanup decision is no longer current.` and the state of the
turnaround. The decision sets the phase of the security of the aircraft to
`declined` and clears the error of the security.

## `POST /efbx/disembarkation/start`

The route starts the disembarkation of the arrival. The body holds the
field `id` of the arrival and the field `method`, which is either `gsx` or
`msfs_instant`.

- The route answers the status 409 with the code `disembarkation_start_failed`
  and the error `This aircraft is not supported by eBrief, or its aircraft
  folder has not been identified yet.` when eBrief does not support the
  aircraft of the simulator.
- The route answers the status 409 with the code `disembarkation_start_failed`
  and the error `Choose GSX or MSFS Instant to commence disembarkation.` when
  the method is missing or unknown.
- The route answers the status 409 with the code `disembarkation_start_failed`
  and the reason why the aircraft may not be reset when the simulator does not
  run, when the aircraft is not on the ground, when it moves, when the state
  of its engines is unknown or when one of its engines runs.
- The route answers the status 409 with the code `disembarkation_start_failed`
  and the error `This arrival is no longer current.` when the offer of the
  arrival is not the current one.
- The route answers the status 409 with the code `gsx_stand_not_detected` and
  the error `Aircraft not detected at a GSX stand, please move to a
  recognised GSX stand` when GSX does not offer the deboarding of the
  passengers, because the aircraft does not stand at a stand of GSX or
  because GSX asks the operator to choose the position of the aircraft.
- The route answers the status 409 with the code `disembarkation_start_failed`
  and the error `GSX exposed multiple Deboarding menu entries; none was
  selected.` when GSX offers the deboarding more than once, and with the
  error `GSX has disabled the Deboarding menu entry.` when GSX disables the
  entry of the deboarding.
- The route answers the status 409 with the code `disembarkation_start_failed`
  and the error `GSX did not begin deboarding.` when GSX does not begin the
  deboarding in the twelve seconds that follow the order.
- The route answers the status 200 with the state of the offer when it
  accepts the order.

The original offers the disembarkation of an arrival when the flight of the
pilot ends, and it forgets the offer when the flight broke. The port offers
the disembarkation from the tracker of the flight of the pilot, and it keeps
the offer while the aircraft stands still with its engines off.

### The deboarding of GSX

The original closes the menu of GSX, opens it again, waits until the menu
holds the same entries twice, chooses the single entry of the deboarding and
then waits until GSX began the deboarding. It watches the state of the
deboarding in the local variable `L:FSDT_GSX_DEBOARDING_STATE`, and it
accepts the states four and five, because they mean that GSX began the
deboarding. The state six means that the deboarding ended.

The original waits longer when GSX asks the operator how the passengers reach
the aircraft. It reads the timeout of the menu of GSX in the local variable
`L:FSDT_GSX_SET_MENU_TIMEOUT`, which holds thirty seconds by default.

## `POST /efbx/disembarkation/complete`

The route ends the deboarding of GSX early. The body holds the field `id` of
the arrival.

- The route answers the status 409 with the error `This arrival is no longer
  current.` when the offer of the arrival is not the current one.
- The route answers the status 409 with the error `GSX deboarding is not
  currently active.` when the deboarding does not run.
- The route answers the status 409 with the error of the failure when GSX
  does not stop the deboarding or when the payload of the aircraft does not
  clear.
- The route answers the status 200 with the fields `success` and `status`
  when it ends the deboarding.

The original stops the deboarding of GSX with the menu of the services of
GSX, where the order of the services is `Deboarding`, `Catering`,
`Refueling`, `Boarding` and `Departure`. It chooses the position of the
active service in that menu, so that it never stops another service.

## `POST /efbx/disembarkation/secure-aircraft`

The route removes the equipment of the passengers and closes the doors of the
aircraft. The body holds the field `id` of the arrival.

- The route answers the status 409 with the error `This completed
  disembarkation is no longer current.` when the offer of the arrival is not
  the current one or when its deboarding did not end.
- The route answers the status 409 with the error `The aircraft is already
  being secured.` when the security of the aircraft already runs.
- The route answers the status 409 with the error of the failure when the
  equipment of the passengers does not leave or when a door does not close.
- The route answers the status 200 with the fields `success` and `status`
  when it secures the aircraft.

The original asks GSX to stop the service of the jetways and the service of
the stairs, and it then closes every door that the profile of the aircraft
names.

## The clearing of the payload

The original clears the payload of the aircraft with its own route
`POST /efbx/fuel/reset-aircraft`, which keeps the levels of the fuel. The
port shares that work with the route of the fuel, so the two routes clear
the payload in the same way.

## `GET /efbx/msfs/jetway` and `POST /efbx/msfs/jetway`

The routes read and move the jetway of the simulator.

- `GET /efbx/msfs/jetway` answers the status of the jetway. The answer holds
  `success`, `available`, `canToggle`, `inMotion`, `state`, the phase of the
  jetway in the field `phase`, the code of the jetway in the field
  `statusCode`, the direction of the last command in the field
  `requestedDirection`, the flag `toggled`, the reason in the field `reason`
  and the details of the jetway in the fields `airportIcao`, `parking` and
  `jetway`.
- The status of the jetway is `detached` when the code of the jetway is `0`,
  `attached` when it is `7`, `attaching` and `detaching` while the jetway
  moves and `unknown` otherwise.
- The route answers the status 503 with the state `unavailable` and the reason
  `simulator_not_connected` when the simulator does not run.
- `POST /efbx/msfs/jetway` moves the jetway. The body holds the direction in
  the field `direction`; the direction is either `attach` or `detach`.
- The route answers the status 400 with the error `invalid_direction` and the
  message `direction must be either attach or detach` when the direction is
  missing or unknown.
- The route answers the status 202 with the reason `toggle_requested` when
  the simulator accepted the command, the status 409 when the jetway already
  moves in the other direction, the status 409 with the reason
  `already_in_requested_state` when the jetway already holds the wanted state
  and the status 503 with the reason `simconnect_unavailable` when the
  connector cannot talk to the simulator.

The original reads the jetways with the extension of SimConnect that answers
the `SIMCONNECT_RECV_JETWAY_DATA` message, and it moves the jetway with the
event `TOGGLE_JETWAY`. The port carries that extension: it reads the parkings
of the airport out of the facilities of the simulator, reads the jetway of the
stand out of the jetway data of the simulator and sends the event of the
jetway. The details of the protocol are in
[the native jetway of the simulator](native-jetway.md).
