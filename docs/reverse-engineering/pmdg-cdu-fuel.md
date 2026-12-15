# The fuel of the PMDG aircraft

The connector of efbX does not speak to a tool of FS Actions to fill the
tanks of a PMDG aircraft. It drives the CDU of the aircraft itself: it reads
the screen of the CDU through the client data of the simulator and it presses
the keys of the CDU with the events of the connector.

The source is the decompiled `Program.cs` and `WebServer.cs` of the connector
under `tools/work/decompiled/efbX/efbPro_Connector/`.

## The routes

The profile of the aircraft names the route `pmdg_737` or the route
`pmdg_777`. The connector chooses the adapter of the fuel with that route:

| Route | Strategy | CDU |
| --- | --- | --- |
| `pmdg_737` | `pmdg737CduFsActionsFuel` | the right CDU of the PMDG 737 |
| `pmdg_777` | `pmdg777CduFsActionsFuel` | the centre CDU of the PMDG 777 |

An order with a duration names the same strategy with the suffix
`Progressive` and the mode `progressive`.

## The unit of the weight

The connector has to know whether the aircraft shows the amount of the fuel in
kilograms or in pounds, because the CDU of the aircraft uses the unit of the
aircraft. It reads the unit out of the data of the electronic flight bag of
the aircraft:

| Aircraft | Area of client data | Definition | Offset | Size | Request |
| --- | --- | --- | --- | --- | --- |
| PMDG 737 | `PMDG_NG3_Data` (`1313289009`) | `1313289010` | 654 | 3 | `1313289025` |
| PMDG 777 | `PMDG_777X_Data` (`1347241031`) | `1347241032` | 543 | 1 | `1347241040` |

The data of the PMDG 737 holds the model of the aircraft as a number of two
bytes and the unit of its weight as one byte. A model of zero means that the
aircraft did not report its data, so the unit is unknown.

The connector waits 1.5 seconds for the unit. The PMDG 777 falls back to
kilograms when the unit does not arrive. The PMDG 737 refuses the order and
answers:

```text
PMDG 737 CDU units could not be detected. Select the aircraft's actual KG/LBS units before ordering; no fuel entry was sent.
```

The order of the frontend may name the unit itself. The connector reads the
first of these fields that holds a value:

`PmdgManualFuelUnits`, `pmdgManualFuelUnits`, `PmdgFuelUnitsOverride`,
`pmdgFuelUnitsOverride`, `PmdgFuelUnitOverride`, `ManualFuelUnits`,
`manualFuelUnits`.

A boolean asks for the kilograms when it is true and for the pounds when it
is false. A text is understood when it names the kilograms (`KG`, `KGS`,
`KILOGRAM`, `KILOGRAMS`) or the pounds (`LB`, `LBS`, `POUND`, `POUNDS`). Every
other text is ignored.

The amount of the fuel is rounded away from zero to a whole number of the unit
of the aircraft.

## The screen of the CDU

The screen of the right CDU of the PMDG 737 lives in the area of client data
`PMDG_NG3_CDU_1` (`1313289014`) under the definition `1313289017`. The
definition holds the whole screen in one datum of 1009 bytes.

The last byte of the datum tells whether the CDU has power. A byte that is
larger than one is an error:

```text
PMDG FO CDU Powered byte is invalid: 7.
```

The first 1008 bytes hold the glyphs of the screen. The screen has fourteen
lines of twenty-four glyphs and the glyph of the column `x` of the line `y`
lies at the offset `(x * 14 + y) * 3`. The bytes of the printable characters
of ASCII are the glyphs themselves, the bytes `161`, `162`, `163` and `164`
are the arrows `<`, `>`, `^` and `v`, and every other byte is a space.

The connector reads the screen with a timeout of two seconds and polls every
25 milliseconds. The thirteenth line is the scratchpad of the CDU and the
first thirteen lines are the page of the CDU.

The label of one of the keys of the CDU lies in the line above the line of the
key. The connector reads the label of the left column out of the first twelve
glyphs of the lines `2 * number - 1` and `2 * number` and the label of the
right column out of the last twelve glyphs of the same lines.

## The keys of the CDU

The connector maps every key of the CDU to the name `#<number>` of an event of
the simulator and adds the event to the group of the events of the aircraft,
so that the simulator reports it.

| Key | PMDG 737 | PMDG 777 |
| --- | --- | --- |
| MENU | 70255 | 70307 |
| MENU (second physical position) | 70261 | — |
| L1 | 70238 | 70285 |
| L2 | 70239 | — |
| L3 | 70240 | — |
| L4 | 70241 | — |
| L5 | 70242 | — |
| L6 | 70243 | — |
| R1 | 70244 | — |
| R2 | 70245 | — |
| R3 | 70246 | — |
| R4 | 70247 | — |
| R5 | 70248 | — |
| R6 | 70249 | 70296 |
| 0 | 70275 | 70321 |
| 1 | 70265 | 70311 |
| 2 | 70266 | 70312 |
| 3 | 70267 | 70313 |
| 4 | 70268 | 70314 |
| 5 | 70269 | 70315 |
| 6 | 70270 | 70316 |
| 7 | 70271 | 70317 |
| 8 | 70272 | 70318 |
| 9 | 70273 | 70319 |
| . | 70274 | — |
| CLR | 70306 | 70352 |
| NEXT PAGE | 70264 | — |

The group of the events of the PMDG 737 is the number `1` and the group of the
events of the PMDG 777 is the number `2`. The connector adds the keys of the
centre CDU of the PMDG 777 to the group of the PMDG 777, although it sends
them with the group of the PMDG 737.

Every key is sent twice: the first time with the parameter `536870912`
(`0x20000000`), which presses the key, and the second time fifty milliseconds
later with the parameter `131072` (`0x20000`), which releases it. The
connector waits for the delay of the caller after the release. The delay of
the walkthrough is 450 milliseconds, the delay of a digit is 75 milliseconds
and the delay of the key that clears the scratchpad is 55 milliseconds.

## The walkthrough of the PMDG 737

The connector opens a session before it touches the CDU. The session refuses
to work when the aircraft does not report its screen, when the CDU has no
power, when the aircraft moves and when the connection or the aircraft
changes:

```text
PMDG 737 FO CDU readback is required. Enable EnableCDUBroadcast.1=1 under [SDK] in the active PMDG options INI file, then reload/restart the aircraft. If already enabled, check CDU power and the simulator connection.
PMDG FO CDU is not powered. CDU automation requires a powered screen.
PMDG FO CDU lost power during the operation.
PMDG FO CDU aircraft or connection changed.
PMDG CDU automation suspended: aircraft is airborne or moving.
```

The walkthrough of the PMDG 737 is:

1. the menu of the CDU. The connector presses the key of the menu and waits two
   seconds for the title of the page. When the page does not appear, it tries
   the second physical position of the key and, when that does not work
   either, the first position once more with a budget of five seconds. It then
   waits for the label `FS ACTIONS` on the fifth key of the right column,
2. the key `R5`, which opens the page of the FS Actions. The connector waits
   for the page that holds the text `FS ACTIONS` and then for the label `FUEL`
   on the first key of the left column,
3. the key `L1`, which opens the page of the fuel. The connector waits for the
   page that holds the text `FUEL` and then for the label `TOTAL` on the
   first key of the left column,
4. the amount of the fuel. The connector clears the scratchpad, writes the
   amount of the fuel digit by digit and confirms it with the key `L1`. It
   waits for the scratchpad to hold the amount and, after the confirmation,
   for the scratchpad to be empty again.

When the CDU already shows the page of the fuel, the connector skips the
walkthrough and writes the amount straight away. When the aircraft does not
confirm a step, the connector starts the walkthrough once more from the menu.

The messages of the failed steps are:

```text
PMDG FO CDU did not confirm MENU page title. Operation stopped; see connector log for screen text.
PMDG FO CDU did not confirm {the expected page or label}. Operation stopped; see connector log for screen text.
PMDG FO CDU page changed while clearing the scratchpad.
PMDG FO CDU scratchpad could not be cleared.
```

## The walkthrough of the PMDG 777

The connector does not read the screen of the centre CDU of the PMDG 777. It
presses the key of the menu, the key `R6` and the key `L1`, clears the
scratchpad ten times, waits eighty milliseconds, writes the amount of the
fuel digit by digit and confirms it with the key `L1`.

## The order of the fuel

The answer of a successful order of the PMDG 737 carries these fields:

```json
{
  "success": true,
  "aircraftTitle": "PMDG 737",
  "strategy": "pmdg737CduFsActionsFuel",
  "method": "instant",
  "methodNumber": 1,
  "mode": "instant",
  "durationSeconds": 0,
  "requestedDurationSeconds": 0,
  "currentFuelKg": 0.0,
  "requestedTotalKg": 1200.0,
  "appliedTotalKg": 1200.0,
  "targetFuelKg": 1200.0,
  "estimatedUpliftKg": 1200.0,
  "pmdgManualCduFuelUnit": "auto",
  "pmdgSdkData": [],
  "note": "Fuel command sent through the PMDG 737 right CDU FUEL page. Instant PMDG mode now uses the same command-only confirmation style as progressive fueling, so it does not wait for the slower generic MSFS tank readback before returning."
}
```

The field `pmdgManualCduFuelUnit` names the unit of the order: `auto` when the
connector found the unit itself, otherwise `KG` or `LBS`.

An order that fails answers `500` with the error `pmdg_cdu_fuel_failed` and
the message of the failure in the field `detail`. An order with a duration
that fails answers `500` with the error `pmdg_cdu_progressive_fuel_failed`.

The connector splits an order with a duration into `round(duration / 6)`
steps and ramps the amount of the fuel up over the duration of the order. The
first step walks the whole path of the CDU, the later steps assume that the
CDU still shows the page of the fuel.

## The port

The port speaks the protocol of the original in
`crates/openefb-server/src/pmdg_cdu.rs`. The module holds the decode of the
screen of the CDU, the decode of the unit of the weight, the table of the keys
and the walkthrough of the PMDG 737 and of the PMDG 777.

The port reads the screen of the CDU and the unit of the weight of the
aircraft through the seam of the aircraft
(`crates/openefb-server/src/aircraft_ops.rs`). The bridge of the simulator
(`crates/openefb-server/src/sim_bridge.rs`) maps the area of client data, adds
the definition of the area, asks the simulator for the data and decodes the
answer. It maps the key of the CDU to the name `#<number>`, adds it to the
group of the events of the aircraft and sends it twice.

The transport of the simulator (`crates/openefb-simconnect`) gained the five
calls of the client data that the protocol needs:
`SimConnect_MapClientDataNameToID`, `SimConnect_AddToClientDataDefinition`,
`SimConnect_ClearClientDataDefinition`, `SimConnect_RequestClientData` and
`SimConnect_AddClientEventToNotificationGroup`.

The port keeps the validation chain, the answers and the names of the adapter
of the original. It does not read the file of the options of the aircraft, so
the field `pmdgSdkData` of the answer only carries the unit that the port
read.
