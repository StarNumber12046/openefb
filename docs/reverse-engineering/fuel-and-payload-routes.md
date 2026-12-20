# The fuel and payload routes of the connector

The connector answers four routes that write to the aircraft:

| Route | Method | Purpose |
| --- | --- | --- |
| `/efbx/fuel/set` | POST | Fills the tanks of the aircraft. |
| `/efbx/fuel/check-order` | POST | Names the items that an order would overload. |
| `/efbx/fuel/reset-aircraft` | POST | Clears the fuel and the payload of the aircraft. |
| `/efbx/setpayload` | POST | Writes the passenger and cargo weights into the stations. |

The source of truth is the decompiled `WebServer.cs` of
`efbPro_Connector` and the `Program.cs` of the same assembly.

## The aircraft profile

`RequireSupportedAircraft()` (`WebServer.cs` 8829) throws
`InvalidOperationException` when no profile matches the folder of the loaded
aircraft. The message is

> This aircraft is not supported by eBrief, or its aircraft folder has not
> been identified yet.

The profiles live in `AircraftProfiles.json` next to the assembly of the
original. The document has a `schemaVersion` of `2` and an `aircraft` array.
Every entry needs a name and at least one matcher:

* `aircraftFolderContains` — every token must appear in the folder,
* `aircraftFolderContainsAny` — one token must appear in the folder,
* `aircraftFolderEquals` — the folder must be equal to the token.

The first matching profile wins. The comparisons ignore the case.

Every profile carries two routes:

* the fuel route, normalized to one of `bbs_757_setfuel`, `ifly_737max`,
  `fenix_graphql`, `inibuilds_setfuel`, `inibuilds_a380_commbus`,
  `inibuilds_a220_commbus`, `fslabs_setfuel`, `pmdg_777`, `pmdg_737`,
  `tfdi_md11`, `flybywire_a32nx`, `flybywire_a380x`, `generic_msfs_tanks`;
* the payload route, normalized to one of `pmdg_737_cdu_zfw`,
  `inibuilds_a350_setzfw`, `inibuilds_a380_stations`, `ifly_737max_zfw`,
  `bbs_757_lvars`, `tfdi_md11_zfw`, `fenix_graphql`, `generic_msfs_stations`.

An unknown route name is normalized to the empty string, which makes the
profile invalid. The fuel route needs a positive `gsxRefuelRateKgPerMinute`
unless it is `inibuilds_setfuel`. The door route must be one of
`bbs_757_toggle`, `tfdi_md11_lvars`, `fenix_graphql`, `msfs2024_native` or
`pmdg_737_lvar`. The ground-equipment route must be one of `fenix_graphql`,
`lvars`, `pmdg_737_cdu` or `ifly_737max_efb`. The GPU state monitor must be a
SimConnect variable such as `L:FOUNDATION:BRT` and its connected and
disconnected values must differ.

## The tank model

The connector names the tanks with the enumeration `Data.FuelTank`:

```
LEFT, RIGHT, LEFTAUX, RIGHTAUX, CENTER, CENTER2, CENTER3,
EXTERNAL1, EXTERNAL2, RIGHTTIP, LEFTTIP
```

The order of the fueling priority is

```
[[LEFT, RIGHT], [LEFTTIP, RIGHTTIP], [CENTER], [CENTER2], [CENTER3],
 [EXTERNAL1], [EXTERNAL2], [LEFTAUX, RIGHTAUX]]
```

`BuildDistributedTanksData` (17278) reads the capacity of every tank that
reports one and keeps the order of the enumeration. It then compares the
order with the fuel that the aircraft carries:

* An order that only adds fuel keeps the levels of the tanks and shares the
  difference over the headroom of the first group of the priority list that
  can take it. A group that cannot take the whole difference is filled in
  the ratio of its headroom.
* An order that removes fuel empties every tank and puts the whole order
  into the first group of the priority list. A group with two tanks receives
  half of the order per tank.

`GetRequestedFinalFuelKg` sums the levels of the tanks after it clamped them
to the capacity of their tank.

The iFly 737 MAX needs a correction, because its electronic flight bag uses
another density. `ApplyAircraftFuelCorrectionToRequestedKg` (17262) multiplies
the order with `0.9964658` and names the correction
`ifly_737max_efb_density`.

## The delivery method

`ResolveFuelDeliverySelection` (17110) reads the method from `method`, the
number from `methodNumber`, `methodNum` or `currentFuelMethod` and the
duration from `durationSeconds` or `duration`.

| Method | Number | Reported method | Duration |
| --- | --- | --- | --- |
| `gsx`, `gsx_triggered`, `gsx-triggered` | 0 | `gsx` | 60 s |
| `instant`, `now` | 1 | `instant` | 0 s |
| `progressive`, `progressive60`, `progressive_60`, `fast` | 2 | `progressive`, `fast` | 60 s |
| `progressive120`, `progressive_120`, `realistic`, `real`, `realtime`, `slow` | 3 | `progressive`, `realistic` | 120 s |
| anything else | 1 | `instant` | 0 s |

The name of the method wins over its number. The duration is clamped at zero.

## `POST /efbx/fuel/set`

`HandleUnifiedFuelSetAsync` (16678) works in this order:

1. `RequireSupportedAircraft()` — an unsupported aircraft is reported as
   `500 fuel_orchestrator_failed`.
2. An empty body is `400 missing_body`.
3. A body that is not a JSON document is `400 invalid_json`.
4. `safeAircraftReset: true` with a block reason is
   `409 aircraft_reset_not_safe`.
5. The amount is read from `totalKg`, `totalFuelKg`, `finalFuelKg` and
   `fuelKg`. An amount that is not a finite number of zero or more is
   `400 missing_or_invalid_fuel`. The amount is rounded to one decimal.
6. A request that names `gsxManaged` but not the running GSX job is
   `500 fuel_orchestrator_failed`.
7. A request that is not a GSX request while a GSX job is active is
   `409 gsx_fuel_job_active`.
8. The order that the aircraft already carries is answered with
   `200` and the strategy `already_at_target`. The aircraft is at the target
   when the difference is at most one percent of the target.

The successful answer names the aircraft, the strategy, the method, the mode
and the fuel that the aircraft carried, that was requested, that was applied
and that the distribution asks for.

## `POST /efbx/fuel/check-order`

`HandleFuelOrderCheckAsync` (16541) reads the amount from `totalKg` or
`targetFuelKg` and needs a snapshot of the aircraft that is at most ten
seconds old and that carries the title of the loaded aircraft. A snapshot
that is missing or too old is `409 loading_check_unavailable`.

The answer names the items that the order would overload. The list holds
`Fuel`, `ZFW`, `Passengers` and `Cargo`. `requiresInstant` is true when the
list is not empty.

## `POST /efbx/fuel/reset-aircraft`

`HandleSafeAircraftResetAsync` (9813) refuses the reset with
`409 aircraft_reset_not_safe` while

* the simulator is not connected — *The simulator is not connected.*,
* the aircraft is not on the ground — *The aircraft is not on the ground.*,
* the aircraft moves faster than 0.5 knots,
* the state of the engines is unknown, or
* an engine runs.

A capacity that is unknown is `409 fuel_capacity_unavailable`. Otherwise the
route sets the fuel to five percent of the capacity, rounded away from zero
to one decimal, clears the payload and reports both results. The option
`preserveFuelLevels` keeps the levels of the tanks. A partial failure is
`500 aircraft_reset_partially_failed`.

## `POST /efbx/setpayload`

`HandleUnifiedPayloadSetAsync` (39733) reads the order from these aliases:

| Meaning | Aliases |
| --- | --- |
| payload | `payloadWeightKg`, `totalPayloadKg`, `payloadKg` |
| zero fuel weight | `zfwKg`, `zeroFuelWeightKg`, `plannedZfwKg` |
| passenger weight | `passengerWeightKg`, `paxWeightKg` |
| cargo weight | `cargoWeightKg`, `freightWeightKg` |
| passenger count | `passengerCount`, `paxCount` |

Only finite numbers of zero or more are values (`ReadPayloadNumber` 38953).

The route refuses

* a body that is not a JSON document — `400 invalid_json`,
* a request that names both the count and the weight of the passengers —
  `400 ambiguous_passenger_value`,
* a count that does not fit into a 32 bit integer —
  `400 invalid_passenger_count`,
* a weight of one passenger that is not a positive number —
  `400 invalid_passenger_weight`,
* a request that names no mode or more than one mode —
  `400 invalid_payload_mode`,
* a zero fuel weight that lies below the empty weight of the aircraft —
  `400 zfw_below_empty_weight`.

The empty weight of the aircraft is `Location.EmptyWeight` in pounds, which
the route converts with `0.45359237`.

The route reports the route of the aircraft, the label of the route, how the
route was found, the mode of the order, the empty weight, the requested and
the applied payload, the applied zero fuel weight and the stations that it
wrote.

## The adapters of the payload

The route chooses the adapter of the payload with the route that the profile
of the loaded aircraft names. The four adapters that hand the load to the
aircraft itself answer with their own fields, and so do the three adapters
that write into the stations of the aircraft or through the service of the
simulator.

### The absolute zero fuel weight

The routes `tfdi_md11_zfw` and `inibuilds_a350_setzfw` take the whole load
of the aircraft, so they answer with these fields:

| Field | Meaning |
| --- | --- |
| `aircraftTitle` | the title of the loaded aircraft |
| `route`, `routeLabel`, `matchedBy` | the adapter and the way it was found |
| `inputMode` | the mode of the order |
| `strategy` | `tfdiMd11EfbZfwLvar` or `iniA350SetZfw` |
| `transport` | `SimConnect LVAR` or `SimConnect event` |
| `plannedZfwKg` | the zero fuel weight that the order asked for |
| `appliedZfwKg` | the zero fuel weight that the aircraft reported |
| `appliedPayloadKg` | the applied zero fuel weight without the empty weight |
| `passengerCount`, `cargoWeightKg` | the values of the order |
| `zfwMatched` | whether the aircraft reported the amount |
| `zfwToleranceKg` | the tolerance of the reading |

The target of the order is `zfwKg` when the order names it and the empty
weight of the aircraft plus the requested payload otherwise. A target that
lies below the empty weight of the aircraft is an `InvalidOperationException`
with the message *Aircraft payload requires valid aircraft empty weight and
target ZFW.*

The original answers with `200` even when the aircraft does not report the
amount: the state of the load is then `capacity_limited` and `zfwMatched` is
false. The zero fuel weight that the aircraft reported may be missing in the
answer of the TFDi MD-11, when the aircraft reported nothing at all.

### The PMDG 737

The route `pmdg_737_cdu_zfw` drives the right CDU of the aircraft to the page
of the payload and answers with these fields:

| Field | Meaning |
| --- | --- |
| `route`, `routeLabel` | the adapter |
| `inputMode` | the mode of the order |
| `strategy` | `pmdg737CduFsActionsPayload` |
| `plannedZfwKg` | the zero fuel weight that the order asked for |
| `commandedZfwKg` | the amount that the CDU accepted, in kilograms |
| `appliedZfwKg` | the zero fuel weight that the aircraft reported |
| `appliedPayloadKg` | the applied zero fuel weight without the empty weight |
| `zfwMatched` | whether the aircraft confirmed the amount |
| `capacityLimited` | whether the aircraft was full |
| `zfwToleranceKg` | the difference between the target and the amount of the CDU, plus two kilograms |

An order that asks for the reset of the aircraft, but that names no zero fuel
weight and no payload, answers with the strategy `pmdg737CduLoadLevelReset`
and the field `loadLevel` zero, after the original wrote the level of the
load into the third key of the right column of the page of the payload.

When the aircraft does not confirm the amount within twenty-five seconds, the
original throws an `InvalidOperationException`, so the route answers with an
error instead of an amount.

### The BlueBird 757

The route `bbs_757_lvars` writes the weight of the passengers and the weight
of the cargo into two local variables of the aircraft and answers with these
fields:

| Field | Meaning |
| --- | --- |
| `aircraftTitle` | the title of the loaded aircraft |
| `route`, `routeLabel`, `matchedBy` | the adapter and the way it was found |
| `inputMode` | the mode of the order |
| `strategy` | `bbs757PassengerCargoLvars` |
| `transport` | `SimConnect LVAR` |
| `emptyWeightKg` | the empty weight of the aircraft |
| `requestedPayloadKg` | the payload that the order asked for |
| `appliedPayloadKg` | the payload that the adapter wrote |
| `appliedZfwKg` | the empty weight plus the applied payload |
| `passengerWeightKg`, `cargoWeightKg` | the weights of the order |
| `passengerCount` | the number of the passengers of the order |

The details of the four adapters are in [the adapters of the
aircraft](aircraft-adapters.md).

### The iniBuilds A380

The route `inibuilds_a380_stations` writes the load of the aircraft into the
stations three to twelve and answers with these fields:

| Field | Meaning |
| --- | --- |
| `route`, `routeLabel` | the adapter |
| `inputMode` | the mode of the order |
| `plannedZfwKg` | the zero fuel weight that the order asked for |
| `appliedZfwKg` | the zero fuel weight that the aircraft reported |
| `appliedPayloadKg` | the payload that the adapter wrote |
| `passengerCount` | the number of the passengers of the load |
| `passengerWeightPerPersonKg` | the weight of one passenger of the load |
| `passengerWeightKg` | the weight of the passengers of the load |
| `cargoWeightKg` | the weight of the cargo of the load |
| `zfwMatched` | always true |
| `zfwToleranceKg` | one kilogram |

An order that asks for the reset of the aircraft, that names a split of the
passengers and the cargo and that names no payload, answers with the strategy
`iniA380EmptyPayloadStations` and the field `payloadStationsCleared` true,
after the original emptied the ten stations of the aircraft.

### The iFly 737 MAX

The route `ifly_737max_zfw` writes the load of the aircraft into its nine
stations and answers with the same fields as the A380. Every passenger of the
aircraft weighs 88 kilograms and the cargo is divided between the forward hold
and the aft hold.

An order that names no zero fuel weight falls to the generic stations of the
simulator, exactly like the original.

### The Fenix aircraft

The route `fenix_graphql` writes the load of the aircraft through the GraphQL
service of the simulator and answers with these fields:

| Field | Meaning |
| --- | --- |
| `aircraftTitle` | the title of the loaded aircraft |
| `route`, `routeLabel`, `matchedBy` | the adapter and the way it was found |
| `strategy` | `fenixGraphQlLoadedPayload` |
| `inputMode` | the mode of the order |
| `plannedZfwKg` | the zero fuel weight that the order asked for |
| `requestedPassengerCount` | the number of the passengers of the order |
| `appliedPassengerCount` | the number of the passengers after the clamp |
| `passengerCapacity` | the capacity of the cabin of the aircraft |
| `passengerWeightPerPersonKg` | the weight of one passenger of the order |
| `estimatedPassengerWeightKg` | the weight of the passengers of the load |
| `cargoWeightKg` | the weight of the cargo of the order |
| `forwardCargoKg`, `aftCargoKg`, `bulkCargoKg` | the weight of the three holds |
| `estimatedPayloadKg` | the weight of the passengers plus the cargo |
| `passengerCountClamped` | whether the aircraft could not hold every passenger |

An order that names no split of the passengers and the cargo falls to the
generic stations of the simulator, exactly like the original.

## The payload stations

`Program.SetPayloadStationWeightsKgCore` (15094) writes the weight of a
station in **kilograms** through the SimConnect variable
`PAYLOAD STATION WEIGHT:<index>`. The index must lie between 1 and 24 and
the weight must be a finite number of zero or more.

`DistributePayloadEvenly` (38966) shares the weight over the stations of the
plan. Every station receives `total / count` and the last station receives
the remainder. An empty list of stations with a weight that is not zero is
an `InvalidOperationException`.

`PayloadStationNameContainsAny` (14916) normalizes the name of a station to
lower case words of letters and digits and matches a term at the start of a
word, allowing trailing digits. `CapturePassengerCargoPayloadLoadPlan`
(14922) uses the stations that the profile names. Without such a mapping it
reads the name of every station and separates the passengers from the cargo.
A station that names the crew is never loaded.
