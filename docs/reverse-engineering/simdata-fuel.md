# The legacy fuel routes of the simulator

The original connector answers seven routes under `/efbx/simdata` that carry
the fuel of the aircraft and the state of the order of the fuel. They are the
legacy API of the electronic briefing: the modern API is `/efbx/fuel/set`,
`/efbx/fuel/check-order` and `/efbx/fuel/reset-aircraft`, which the port
already serves.

The routes are registered in the endpoint policy of the original, but the
frontend that ships with efbX 5.x does not call them — the installed
`efbFiles/index.html` only uses `/simdata/status`. They matter for older
frontends and for third-party tools, so the port serves them anyway.

All findings below come from the decompiled `WebServer.cs` of
`efbPro_Connector` (see `tools/work/decompiled/`).

## `GET /efbx/simdata/getfuel`

The original answers with the dictionary `Data.FuelTanksStatus`, which holds
one `FuelStatus` per tank of the enumeration `Data.FuelTank`:

```json
{
  "LEFT":     { "Capacity": 5000.0, "Level": 1000.0 },
  "RIGHT":    { "Capacity": 5000.0, "Level": 1000.0 },
  "LEFTAUX":  { "Capacity": 0.0,    "Level": 0.0 },
  ...
}
```

Details:

- The keys are the names of the enumeration, in the order `LEFT`, `RIGHT`,
  `LEFTAUX`, `RIGHTAUX`, `CENTER`, `CENTER2`, `CENTER3`, `EXTERNAL1`,
  `EXTERNAL2`, `RIGHTTIP`, `LEFTTIP`. All eleven tanks are always present,
  even before the simulator reported their capacities.
- `Capacity` and `Level` are in **kilograms**. The original reads the gallons
  of the simulator and converts them with
  `liters = gallons * 3.78541; kilograms = liters * 0.8`
  (`FuelStatus.SetCapacityConvertGallonsToKg`).
- The answer is written with `System.Text.Json` and `WriteIndented = true`,
  then served as `application/json`.

The port answers with the same eleven keys and the same units. It reads the
tanks through the `AircraftOps` seam, which falls back to the eleven empty
tanks exactly like the original.

## `POST /efbx/simdata/setfuel`

The body is the `TanksData` class of the original: one object per tank with
a `Level` (and an optional `Capacity`), plus the `duration` of the delivery
in seconds.

```json
{
  "LEFT":  { "Level": 3000 },
  "RIGHT": { "Level": 1000 },
  "duration": 0
}
```

The original:

1. refuses the order when the aircraft is not supported;
2. reads the body as `TanksData` and refuses it when it cannot be read;
3. cancels the job of GSX when the order is not the job of GSX;
4. resets the status of the fuel (`ResetFuelingStatusForNewOrder`);
5. sums the levels of the tanks into the amount of the fuel, clamped to the
   capacity that the simulator reported
   (`GetCapacityClampedTankMap` / `GetRequestedFinalFuelKg`) — the FBW A380X
   is the only aircraft that is not clamped;
6. resolves the route of the fuel of the aircraft and hands the amount to the
   adapter of that route (TFDi MD-11, PMDG CDU, iniBuilds, FBW, FS Labs,
   Fenix, or the generic tanks of Microsoft Flight Simulator);
7. fills the tanks at once when `duration` is zero and ramps them up in the
   background otherwise.

The port reuses its unified fuel orchestrator (`fuel_api::apply_fuel_order`),
so the legacy API reaches exactly the same adapters as `/efbx/fuel/set`. The
amount is the sum of the clamped levels, and the delivery is `instant` when
the duration is zero and `progressive` otherwise.

The original answers the generic path with an empty body (it writes nothing
after the fill). The port answers with the document of the orchestrator, which
is a superset of the empty body and keeps the two APIs consistent.

## `GET /efbx/simdata/fuelingstatus`

The original answers with `BuildFuelingStatusPayload()`. The port publishes
the same fields:

| Field | Meaning |
|---|---|
| `FuelVerificationComplete` | the plan of the loadsheet is the plan of the order and the readback of the fuel was accepted |
| `Active`, `TaskRunning` | an order of the fuel runs |
| `UpliftedKg` | the fuel that the aircraft received |
| `TfdiMd11EfbReadback` | the verified readback of the TFDi MD-11 |
| `MeasuredGsxFuel`, `MeasuredGsxFuelFinished` | the meter belongs to the job of GSX |
| `FuelAlreadyAtTarget` | the aircraft already carried the fuel that was ordered |
| `meterStart`, `meterOrdered`, `totalOrderedKG` | the meter of the order |
| `request_id`, `RequestId` | the plan of SimBrief that the order belongs to |
| `PmdgSdkData`, `WarningCode`, `Warning` | the broadcast of the SDK of PMDG |
| `PayloadProgressAvailable`, `PayloadProgressActive`, `PayloadPassengersLoaded`, `PayloadPassengersTarget`, `PayloadPassengerPercent`, `PayloadCargoLoadedKg`, `PayloadCargoTargetKg`, `PayloadCargoPercent`, `PayloadDeliveryMethod`, `PayloadRoute`, `PayloadZfw` | the progress of the loading of the payload |

The port fills the meter from the order of the fuel: `fuel_api` remembers the
fuel that the aircraft had and the fuel that the operator ordered, and a
background task samples the tanks of the simulator until the aircraft carries
the ordered fuel. The readback is accepted when the aircraft is within one
percent of the ordered amount, like `FuelAlreadyAtTarget` of the original.

### The broadcast of the SDK of PMDG

`PmdgSdkData` holds the state of the broadcast of the data of the two PMDG
aircraft, in the order of the original: the PMDG 737 first and the PMDG 777
second. The original keeps the state in the static fields of the program and
publishes it in `Program.GetPmdgSdkBroadcastStatuses()` (`Program.cs:19747`).

Every entry of the array carries these fields:

| Field | Meaning |
|---|---|
| `Aircraft`, `DisplayName`, `OptionsFile` | the aircraft, its title and the file of its options |
| `PackageName`, `OptionsPath`, `OptionsPathFound`, `OptionsPathSource`, `OptionsFolder`, `OptionsFileRead` | where the file of the options was found |
| `EnableDataBroadcastFound`, `EnableDataBroadcastEnabled`, `EnableDataBroadcastValue`, `EnableCduBroadcast0Enabled`, `EnableCduBroadcast1Enabled`, `OptionsDiagnostics`, `CandidateOptionsPaths` | what the file of the options says |
| `Checked`, `SubscriptionAttempted`, `Subscribed` | whether the connector asked the simulator for the data |
| `BroadcastAvailable`, `BroadcastMissing`, `WeightInKg`, `Unit` | what the simulator answered |
| `AircraftModel`, `AircraftVariant` | the model of the aircraft |
| `WarningCode`, `Warning` | why the broadcast is missing |
| `LastCheckedUtc`, `LastUpdatedUtc` | the moments of the last reading and of the last value |

The port reads the unit of the weight of the aircraft before it writes the
fuel, exactly as the original does, and it keeps the answer in
`crates/openefb-server/src/pmdg_broadcast.rs`. The state of the broadcast
carries the unit that the simulator reported and not the unit that the pilot
chose by hand, because the manual unit only names the unit of the command of
the CDU.

The original reads the file of the options of the aircraft to write the
diagnosis of the broadcast, so the fields that name the file of the options
stay empty in the port. The warning of a missing broadcast keeps the text of
the original for the aircraft whose file of the options the port cannot find:

```text
PMDG 737 SDK data broadcast was not detected and efbX could not find 737_Options.ini for the active package. Add [SDK] EnableDataBroadcast=1 to 737_Options.ini, then reload/restart the aircraft or simulator. efbX will continue fuelling using KG as a fallback, but LBS/KG auto-detection is unavailable.
```

`WarningCode` and `Warning` of the answer of the state of the fuel come from
the first aircraft that was checked and whose broadcast is missing, like the
original.

One field of the original is not ported yet and keeps its neutral value:
`TfdiMd11EfbReadback` is `null`, because the port has no verified readback of
the TFDi MD-11.

## `POST /efbx/simdata/fuelingplan`

The body carries the plan of SimBrief and the action:

```json
{ "request_id": "plan-1", "action": "associate" }
```

The original reads the identifier of the plan from `request_id`, `requestId`,
`RequestId`, `simbriefRequestId` or `SimBriefRequestId`, and the action from
`action` (default `associate`).

- **Missing identifier** → `400` with
  `{ "success": false, "error": "missing_request_id", "detail": "Send the SimBrief request_id." }`.
- **Unknown action** → `400` with
  `{ "success": false, "error": "invalid_action", "detail": "Use associate or reset_if_different." }`.
- **`associate`** → remembers the plan, prepares the loadsheet for it and
  answers `{ "success": true, "reset": false, "request_id": "plan-1" }`.
- **`reset_if_different`** → resets the loadsheet when the plan of the
  loadsheet differs from the plan of the body, resets the order of the fuel
  when the plan of the order differs from it, and answers
  `{ "success": true, "reset": <bool>, "previous_request_id": "…", "request_id": "…" }`.

The subtlety: `ResetFuelingStatusForNewOrder` clears the identifier of the
order, so after a reset the answer of `reset_if_different` carries an empty
`request_id`. The plan of the **loadsheet** keeps the new plan, because
`EnsureFinalLoadsheetPlan` runs before the reset. The port keeps the two
identifiers apart for the same reason.

## `GET /efbx/simdata/cancelfueling`

The original stops the task of the order of the fuel, cancels the loading of
the payload, ends the refuelling of Fenix and resets the loadsheet for the
end of the flight. It answers:

```json
{ "cancelled": true }
```

## `GET /efbx/simdata/resetuplift`

The original forgets the uplift of the last order of the fuel and answers a
fixed document:

```json
{
  "reset": true,
  "Active": false,
  "TaskRunning": false,
  "UpliftedKg": 0,
  "meterStart": 0,
  "meterOrdered": 0,
  "totalOrderedKG": 0,
  "request_id": "",
  "RequestId": ""
}
```

## `GET /efbx/simdata/finalloadsheet`

The original answers with `BuildFinalLoadsheetDisplayPayloadAsync()`, which
is the state of the final loadsheet of the flight:

| Field | Meaning |
|---|---|
| `success` | always `true` |
| `request_id` | the plan of SimBrief that the loadsheet belongs to |
| `FuelOrdered`, `FuelComplete`, `FuelNoUplift`, `FuelWarning` | the state of the order of the fuel |
| `GsxManaged`, `GsxBoardingRequested` | whether GSX owns the order |
| `PassengersComplete`, `CargoComplete` | the readiness of the flight |
| `Ready`, `Issued`, `IssuedAtUtc` | whether the connector issued the loadsheet |
| `OperationPhase` | `idle`, `active` or `completed` |
| `CanCancel`, `CanOrder` | what the frontend may offer |
| `Snapshot` | the loadsheet that the connector issued |

When the aircraft owns the payload through Fenix, the original adds
`LoadsheetSource`, `FenixPreliminary`, `FenixFinal`,
`FenixFinalGenerationSuppressed` and `FenixLoadsheetStatus`. The port adds
the same fields for the Fenix route, with the preliminary and the final
loadsheet empty and the status
`"Waiting for an efbX SimBrief flight"`, because the port does not read the
loadsheet of the electronic flight bag of Fenix yet.

## The port

| Route | Port |
|---|---|
| `GET /efbx/simdata/getfuel` | `crates/openefb-server/src/simdata.rs` — `get_fuel` |
| `POST /efbx/simdata/setfuel` | `crates/openefb-server/src/simdata.rs` — `set_fuel` |
| `GET /efbx/simdata/fuelingstatus` | `crates/openefb-server/src/simdata.rs` — `fueling_status` |
| `POST /efbx/simdata/fuelingplan` | `crates/openefb-server/src/simdata.rs` — `fueling_plan` |
| `GET /efbx/simdata/cancelfueling` | `crates/openefb-server/src/simdata.rs` — `cancel_fueling` |
| `GET /efbx/simdata/resetuplift` | `crates/openefb-server/src/simdata.rs` — `reset_uplift` |
| `GET /efbx/simdata/finalloadsheet` | `crates/openefb-server/src/simdata.rs` — `final_loadsheet` |

The state of the refuelling and of the final loadsheet lives in
`simdata::FuelingStatusStore`, which every task of the connector shares. The
unified fuel orchestrator in `fuel_api.rs` writes the meter of the order, and
the payload route in `payload_api.rs` writes the progress of the loading.
