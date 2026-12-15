# The adapters of the aircraft

The connector of efbX adapts the fuel and the payload of an aircraft to the
model that the aircraft expects. The profile of the aircraft names the route
of its fuel and the route of its payload, and the connector chooses the
adapter with that route. The routes of the adapters themselves are the routes
of the fuel of the iniBuilds aircraft, the fuel of the TFDi MD-11 and the
capacity and the planned fuel of the Fenix aircraft.

The source is the decompiled `WebServer.cs` and `Program.cs` of the connector
under `tools/work/decompiled/efbX/efbPro_Connector/`.

## The routes of the fuel

The profile of the aircraft names the route of its fuel. The original knows
these routes:

| Route | Adapter |
| --- | --- |
| `generic_msfs_tanks` | the tanks of the simulator |
| `ifly_737max` | the tanks of the simulator with the density of the electronic flight bag of the aircraft |
| `bbs_757_setfuel` | the local variable of the BlueBird 757 |
| `inibuilds_setfuel` | the event of the iniBuilds aircraft |
| `inibuilds_a380_commbus` | the CommBus of the simulator, the `RefuelEvent` |
| `inibuilds_a220_commbus` | the CommBus of the simulator, the `FuelEvent` |
| `flybywire_a32nx` | the local variables of the electronic flight bag of the A32NX |
| `flybywire_a380x` | the local variables of the electronic flight bag of the A380X |
| `fslabs_setfuel` | the HTTP service of the FS Labs aircraft |
| `fenix_graphql` | the GraphQL service of the Fenix aircraft |
| `pmdg_737`, `pmdg_777` | the FS Actions tool |
| `tfdi_md11` | the electronic flight bag of the MD-11 |

The route of the fuel of the aircraft is part of the answer of the order of
the fuel. The original names the adapter in the field `strategy`:

- `genericMsfsTanks` and `ifly737MaxSimConnectTanks` for the tanks of the
  simulator,
- `bbs757TotalFuelLvar` for the BlueBird 757,
- `iniBuildsSetFuelEvent`, `iniBuildsA380CommBusRefuelEvent` and
  `iniBuildsA220CommBusFuelEvent` for the iniBuilds aircraft,
- `fbwA32nxDistributedFuelTargetLvars` and
  `fbwA380xTotalFuelTargetLvars` for the FlyByWire aircraft,
- `fslabsSetFuelEndpoint` for the FS Labs aircraft,
- `fenixGraphQlFuel` for the Fenix aircraft,
- `tfdiMd11DirectTanks` for the TFDi MD-11.

### The BlueBird 757

The original writes the total fuel of the BlueBird 757 into the local
variable `L:BBS_EFBX_SET_TOTAL_FUEL_LBS`. The variable holds the amount in
pounds, so the connector multiplies the amount in kilograms with
`2.20462262185`.

### The iniBuilds aircraft

The original sends the event `INIB.SET_FUEL` of the simulator with the
amount of the fuel in kilograms as the data of the event. The connector maps
the event of its own enumeration (`Events.INIB_SET_FUEL`, the number `1`) to
the name of the simulator and sends it in the group of the aircraft
(`Groups.INI_EVENTS`, the number `0`) with the flag that names the group as
the priority group.

The iniBuilds A380 and the iniBuilds A220 do not listen to that event. They
read a message from the CommBus of the simulator:

- the A380 reads the message `RefuelEvent` with the body
  `{"EventName":0,"FuelAmount":<the amount in kilograms>}`,
- the A220 reads the message `FuelEvent` with the body
  `{"fuelAmountInKg":<the amount in kilograms>}` in a fixed payload of 32
  bytes that the connector fills with spaces.

The A380 broadcasts to the default receivers of the CommBus and falls back
to the mask `11`, the A220 broadcasts to the WASM receivers and falls back to
the mask `2`.

The amount of the fuel is rounded away from zero, while the rest of the
connector rounds to the nearest even number.

The original calls the managed wrapper of SimConnect, which offers the method
`CallCommBusEvent(string EventName, SIMCONNECT_COMM_BUS_BROADCAST_TO
BroadcastTo, object Data)`. The wrapper marshals the payload into a pointer
and a size: a string becomes its own bytes and its number of characters, a
structure becomes its own size. The native call of the library is

```c
HRESULT SimConnect_CallCommBusEvent(HANDLE hSimConnect, const char * EventName,
                                    SIMCONNECT_COMM_BUS_BROADCAST_TO BroadcastTo,
                                    DWORD BufferSize, const char * Data);
```

The enumeration of the places of the broadcast holds the values `1` for the
JavaScript gauges, `2` for the WASM gauges, `8` for the SimConnect clients
and `11` for the default, which is the union of the three places.

The original asks the managed wrapper for the name of the place of the
broadcast and falls back to the mask, when the wrapper does not know the
name. The managed enumeration names its members `JS`, `WASM`, `SIMCONNECT`
and `DEFAULT`, so the name of the native enumeration never matches and the
original always uses the mask: `11` for the A380 and `2` for the A220.

After the write, the original reads the fuel of the aircraft a quarter of a
second, three quarters of a second and two seconds later and writes the
values into its log.

### The FlyByWire aircraft

The original writes the amount of the fuel into the local variables of the
electronic flight bag of the aircraft. The A32NX knows its tanks and
receives the amount of every tank:

| Variable | Amount |
| --- | --- |
| `L:A32NX_FUEL_DESIRED` | the total amount in kilograms |
| `L:A32NX_FUEL_TOTAL_DESIRED` | the total amount in US gallons |
| `L:A32NX_FUEL_DESIRED_PERCENT` | the share of the fuel of the aircraft in percent |
| `L:A32NX_FUEL_LEFT_AUX_DESIRED` | the left outer tank in US gallons |
| `L:A32NX_FUEL_RIGHT_AUX_DESIRED` | the right outer tank in US gallons |
| `L:A32NX_FUEL_LEFT_MAIN_DESIRED` | the left main tank in US gallons |
| `L:A32NX_FUEL_RIGHT_MAIN_DESIRED` | the right main tank in US gallons |
| `L:A32NX_FUEL_CENTER_DESIRED` | the centre tank in US gallons |
| `L:A32NX_EFB_REFUEL_RATE_SETTING` | the rate of the refuelling, `2` |
| `L:A32NX_REFUEL_STARTED_BY_USR` | the signal that the user started the refuelling, `1` |

The connector fills the outer tanks first, then the main tanks and at last
the centre tank, and it gives both tanks of a pair the same amount. The
outer tanks of the A32NX are `LEFTAUX` and `RIGHTAUX`, the outer tanks of the
A380X are `LEFTTIP` and `RIGHTTIP`.

The A380X does not know its tanks in the connector. It only writes the
variables `L:A32NX_FUEL_DESIRED`, `L:A32NX_FUEL_TOTAL_DESIRED`,
`L:A32NX_FUEL_DESIRED_PERCENT`, `L:A32NX_EFB_REFUEL_RATE_SETTING` and
`L:A32NX_REFUEL_STARTED_BY_USR`, and the aircraft spreads the fuel itself.
The largest amount of fuel of the A380X is 259471 kg and the slider of its
electronic flight bag accepts 220000 kg.

The connector reads the capacity of the tanks from the simulator and falls
back to the capacities of the aircraft when the simulator does not report
them: 228 US gallons for every outer tank, 1816 US gallons for every main
tank and 2179 US gallons for the centre tank.

The amount of the fuel is converted to US gallons with the density of the
fuel of the aircraft: one US gallon holds 0.8 kilograms per litre and 3.78541
litres, so one US gallon holds 3.028328 kilograms.

### The FS Labs aircraft

The original writes the total fuel of the FS Labs aircraft through the
service that the aircraft runs on the loopback interface:

```text
GET http://localhost:8080/Sim/SetFuel?Fuel=<the total fuel in kilograms>
```

The amount is formatted with at most three decimals. The connector refuses
an answer of the service that does not carry a successful status.

### The Fenix aircraft

The original writes the fuel of the Fenix aircraft through the GraphQL
service that the simulator of the aircraft runs on the loopback interface:

1. it reads the amount of the fuel of the aircraft with the query
   `EfbxCurrentFuel`, which reads the data reference
   `aircraft.fuel.total.amount.kg`,
2. it switches the refuelling power of the aircraft on with the mutation
   `EfbxSetRefuelingPower`, which writes the data reference
   `aircraft.refuel.refuelingPower`,
3. it writes the target of the fuel with the mutation `EfbxSetFuelTarget`,
   which writes the data reference `aircraft.refuel.fuelTarget.kg`,
4. it writes the total fuel with the mutation `EfbxSetTotalFuel`, which
   writes the data reference `aircraft.fuel.total.amount.kg`,
5. it waits until the aircraft reports the amount of the fuel, at most five
   seconds, and reads it every quarter of a second,
6. it switches the refuelling power of the aircraft off.

### The PMDG aircraft

The original does not speak to a tool of FS Actions to fill the tanks of a
PMDG aircraft. It drives the CDU of the aircraft itself: it reads the screen
of the CDU through the client data of the simulator and it presses the keys of
the CDU with the events of the connector. The details of the protocol are in
[the fuel of the PMDG aircraft](pmdg-cdu-fuel.md).

The connector reads the unit of the weight of the aircraft out of the data of
its electronic flight bag, so that it writes the amount of the fuel in the
unit of the aircraft. The PMDG 777 falls back to kilograms when the unit does
not arrive, the PMDG 737 refuses the order.

The PMDG 737 walks the menu of the right CDU, the page of the FS Actions and
the page of the fuel and writes the amount into the scratchpad of the CDU.
The PMDG 777 drives the centre CDU of the aircraft and does not read its
screen.

### The TFDi MD-11

The original writes the fuel of the TFDi MD-11 through the electronic flight
bag of the aircraft. The write has three steps:

1. it reads the option of the extended range of the aircraft from the local
   variable `L:MD11_OPT_ER` and keeps the answer for ten seconds,
2. it writes the amount of the fuel into the local variable
   `L:MD11_EFB_PAYLOAD_FUEL` in pounds, reads the variable back and refuses
   the write when the aircraft does not report the amount within fifty pounds.
   It tries three times,
3. it writes the direct tanks of the aircraft in US gallons:

| Variable | Tank |
| --- | --- |
| `L:MD11_EXTCTL_FUEL_TANK1` | the left main tank |
| `L:MD11_EXTCTL_FUEL_TANK3` | the right main tank |
| `L:MD11_EXTCTL_FUEL_TANK2` | the centre tank |
| `L:MD11_EXTCTL_FUEL_AUXUPR` | the upper auxiliary tank |
| `L:MD11_EXTCTL_FUEL_AUXLWR` | the lower auxiliary tank |
| `L:MD11_EXTCTL_FUEL_TAIL` | the tail tank |
| `L:MD11_EXTCTL_FUEL_FWDAUXL` | the left forward auxiliary tank of the ER |
| `L:MD11_EXTCTL_FUEL_FWDAUXR` | the right forward auxiliary tank of the ER |

The connector reads a local variable with a data definition of one number and
the unit `number`, asks the simulator for the data of the user aircraft and
waits two seconds for the answer.

The amount of the fuel is spread over the tanks of the aircraft the way the
original spreads it:

1. the two main tanks receive the same amount. The amount is a third of the
   amount of the fuel, at most the capacity of the main tank,
2. the centre tank, the upper and the lower auxiliary tank and the tail tank
   receive the rest of the amount of the fuel, one after the other,
3. the tanks of the extended range receive the rest of the amount of the
   fuel, when the option of the extended range is on.

The connector reads the capacity of the tanks of the aircraft from the
simulator and refuses the write when the simulator does not report the
capacity of a tank of the aircraft. It also refuses an amount of the fuel
that does not fit into the tanks of the aircraft.

The original writes the fuel of the aircraft once per second, while the
amount of the fuel rises from the amount that the aircraft carries to the
amount that the request asks for, when the order carries a duration.

The electronic flight bag of the aircraft also knows the weight of the
aircraft without the fuel. The original writes the weight into the local
variable `L:MD11_EFB_PAYLOAD_ZFW` in pounds, reads it back the same way and
then pulses the local variable `L:MD11_EFB_READ_READY` from zero to one, so
that the aircraft applies the load. The route of the fuel of the MD-11 does
not need that step, because it writes the tanks of the aircraft itself.

## `POST /ini/setfuel`

The route writes the total fuel of the aircraft. The body is a dictionary of
numbers:

```json
{ "totalKg": 1200 }
```

The original parses the whole body as a `Dictionary<string, double>`, so a
value that is not a number makes the whole document fail. The answer of the
route is a text:

```text
INI fuel target set to 1200 kg using route inibuilds_setfuel.
```

The route chooses the adapter with the route of the fuel of the aircraft: the
BlueBird 757 uses its local variable, the iniBuilds A380 and the iniBuilds
A220 use the CommBus of the simulator and every other aircraft uses the event
of the simulator. A body without the field `totalKg` answers `400` with the
text `Missing or invalid 'totalKg'.` and a body that is not a document of
numbers answers `500` with the text `Error: <the message>`.

## `POST /tfdi/md11/setfuel`

The route writes the fuel of the TFDi MD-11. The body names the amount of
the fuel and the duration of the order:

```json
{ "totalKg": 1200, "duration": 30 }
```

The original reads the amount of the fuel from the first of the fields
`totalKg`, `finalFuelKg` and `fuelKg` that holds one and falls back to zero
when none of them holds a number. It reads the duration from the first of
the fields `duration` and `durationSeconds` that holds one.

The answer of the route follows this chain:

1. an empty body answers `400` with the error `empty_body`,
2. a body that is not a document answers `400` with the error `invalid_json`,
3. an amount that is negative answers `400` with the error
   `missing_or_invalid_fuel` and the detail
   `Send totalKg, finalFuelKg, or fuelKg with a value of 0 or greater.`,
4. an order without a duration writes the fuel at once, an order with a
   duration writes the fuel in the background. The answer names the mode in
   the field `mode` and the amount of the fuel in the fields `currentFuelKg`,
   `finalFuelKg` and `finalFuelLb`. A write that the aircraft does not
   confirm answers `500` with the message of the failure in the field
   `error`.

## `GET /efbx/fenix/fuel/capacity`

The route reads the capacity of the fuel of the Fenix aircraft. The original
answers `405` with the error `get_required` when the route is called with
another method and `409` with the error `fenix_not_detected` when the route
of the payload of the aircraft is not `fenix_graphql`.

The original reads the settings of the aircraft with the query
`EfbxFenixFuelConfiguration` and a timeout of five seconds. The settings
hold the type of the aircraft in the setting `type_code` and the number of
the auxiliary tanks in the setting `act_count`. The capacity of the fuel
follows the type:

| Type | Capacity |
| --- | --- |
| `A319`, `A320` | 19004 kg |
| `A321` | 18644 kg and 2349 kg for every auxiliary tank |

A service that does not answer within five seconds or that does not report a
known type answers `503` with the error `fenix_fuel_capacity_unavailable`.
The answer of the route carries the header
`Cache-Control: no-store, no-cache, must-revalidate, max-age=0`.

## `POST /efbx/fenix/fuel/planned`

The route writes the planned fuel of the electronic flight bag of the Fenix
aircraft. The body names the plan of SimBrief and the amount of the fuel:

```json
{ "requestId": "plan-1", "fuelKg": 1000 }
```

The answer of the route follows this chain:

1. another method answers `405` with the error `post_required`,
2. a request of another origin answers `403` with the error
   `cross_origin_denied`,
3. a body that is larger than eight kilobytes answers `413` with the error
   `request_too_large`,
4. an aircraft that is not a Fenix aircraft answers `409` with the error
   `fenix_not_detected`,
5. a body that is not a document answers `400` with the error `invalid_json`,
6. a plan of SimBrief that is not the plan that the connector holds answers
   `409` with the error `simbrief_plan_changed`,
7. an amount that is not a whole number between zero and a hundred thousand
   kilograms answers `400` with the error `invalid_planned_fuel`,
8. an amount that does not fit in the tanks of the aircraft answers `409`
   with the error `fenix_fuel_over_capacity` and the field
   `maxFuelCapacityKg`,
9. a service that does not answer answers `503` with the error
   `fenix_fuel_capacity_unavailable`,
10. an import that runs answers `409` with the error
    `fenix_import_in_progress`.

The original writes the planned fuel into the data reference
`fenix.efb.ui.plannedFuel` and the target of the fuel into the data
reference `aircraft.refuel.fuelTarget.kg`, reads both of them back and
refuses the write when the aircraft does not report the amount. The answer of
a successful write is `{"success":true,"requestId":"plan-1","fuelKg":1000,"verified":true}`
and the answer of a failed write is `502` with the error
`fenix_planned_fuel_failed`. The answer carries the header
`Cache-Control: no-store`.

## The port

The Rust connector keeps the routes of the adapters in
`crates/openefb-server/src/aircraft_adapters.rs` and the adapters of the fuel
in `crates/openefb-server/src/aircraft_fuel.rs`. The client of the GraphQL
service of the Fenix aircraft lives in `crates/openefb-server/src/fenix.rs`
and the client of the service of the FS Labs aircraft lives in
`crates/openefb-server/src/fslabs.rs`.

The port keeps the validation chain, the answers and the names of the
adapters of the original. It writes the fuel of the BlueBird 757, the
iniBuilds aircraft, the iniBuilds A380, the iniBuilds A220, the FlyByWire
aircraft, the FS Labs aircraft, the Fenix aircraft, the PMDG 737, the PMDG
777 and the TFDi MD-11.

The port speaks the CommBus of the simulator through the native call of the
library of Microsoft Flight Simulator 2024. The export of the call is
optional, so an older library keeps the rest of the transport working and
only refuses the events of the CommBus. The port sends the message of the
A380 with the size of its own bytes and the message of the A220 with the
size of its fixed payload of thirty-two bytes, the way the managed wrapper
of the original hands the payload over.

The port reads a local variable of the simulator through the same seam that
writes it: the SimConnect adapter asks the simulator for the data of the user
aircraft with a data definition of one number and waits two seconds for the
answer. The port reads the option of the extended range of the MD-11 on
every order, where the original keeps the answer for ten seconds.

The port does not hold a plan of SimBrief yet, because the import of the
plan into the electronic flight bag of the Fenix aircraft needs the hidden
window that drives the electronic flight bag of the aircraft. The route of
the planned fuel therefore answers `409` with the error
`simbrief_plan_changed` until the import of the plan exists.

The port drives the CDU of the PMDG aircraft itself, the way the original
does. The transport of the simulator reads the screen of the CDU through the
client data of the simulator and sends the keys of the CDU as the events of
the aircraft.
