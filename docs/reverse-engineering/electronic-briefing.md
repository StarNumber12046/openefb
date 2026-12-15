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

The port does not start the disembarkation of an arrival yet, so the phase of
the offer is always `idle`.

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
