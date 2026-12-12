# The SimConnect architecture of the original connector

The original connector talks to Microsoft Flight Simulator through SimConnect.
This document describes the parts that the Rust port has to reproduce: the
transport, the data definitions, the lifecycle with its recovery rules and the
mapping of a raw sample onto the published telemetry.

The findings come from the installed `efbX.dll`, the decompiled
`efbPro_Connector/Program.cs` and the IL of the methods that the decompiler
could not render.

## The transport

The connector uses the managed `Microsoft.FlightSimulator.SimConnect.dll`
wrapper, which sits on top of the native `SimConnect.dll`. The native
library exports a plain C API (`SimConnect_Open`, `SimConnect_AddToDataDefinition`,
`SimConnect_RequestDataOnSimObject`, `SimConnect_CallDispatch`, `SimConnect_Close`),
so the Rust port can bind it directly instead of going through COM.

The session is opened with the connector's own name:

```csharp
_simConnect = new SimConnect(
    "efbxConnector",
    IntPtr.Zero,
    0u,
    null,
    SimConnect.SIMCONNECT_OPEN_CONFIGINDEX_LOCAL);
```

`SIMCONNECT_OPEN_CONFIGINDEX_LOCAL` keeps the configuration in the per-user
SimConnect configuration file, exactly like the original.

The native library delivers its messages as window messages. The managed
wrapper hides that behind the `OnRecvOpen`, `OnRecvQuit`,
`OnRecvSimobjectDataBytype`, `OnRecvSystemState`, `OnRecvFacilityData`,
`OnRecvJetwayData` and `OnRecvEventFilename` events.

## The connection loop

`ManageConnection()` is the outer loop of the connector. It never exits:

```csharp
while (true)
{
    CheckSimConnectTelemetryWatchdog();
    ReportSimConnectRecoveryProgress();
    if (!Data.IsConnected)
    {
        DisconnectFromSimulator();
        if (!IsSimulatorProcessRunning())
        {
            await Task.Delay(_simConnectNoSimulatorPollInterval);   // 2 s
            continue;
        }
        Data.IsConnected = ConnectToSimulator();
        if (Data.IsConnected)
        {
            Data.IsRunning = true;
            consecutiveConnectionFailures = 0;
        }
        else
        {
            consecutiveConnectionFailures++;
            await Task.Delay(GetSimConnectRetryDelay(consecutiveConnectionFailures));
        }
    }
    await Task.Delay(500);
}
```

The retry delay backs off exponentially from five to thirty seconds:

```csharp
private static TimeSpan GetSimConnectRetryDelay(int consecutiveFailures)
{
    int exponent = Math.Clamp(consecutiveFailures - 1, 0, 3);
    return TimeSpan.FromSeconds(Math.Min(
        _simConnectInitialRetryDelay.TotalSeconds * Math.Pow(2.0, exponent),
        _simConnectMaximumRetryDelay.TotalSeconds));
}
```

so the sequence is 5 s, 10 s, 20 s, 30 s, 30 s, …

The simulator is considered running when a process called `FlightSimulator` or
`FlightSimulator2024` exists.

## The session identity

Every successful connection creates a new native session and increments a
process-wide counter:

```csharp
_simConnect = new SimConnect(...);
Interlocked.Exchange(ref _simConnectLastAircraftCallbackTicks, 0L);
long newSession = Interlocked.Increment(ref _simConnectSessionNumber);
```

The session number identifies the connection in the diagnostic log and in the
recovery bookkeeping. A callback from a session that is no longer the current
one is ignored:

```csharp
if (sender != _simConnect)
{
    return;
}
```

The connector also tracks the *operation ready* session. It is the session
that has delivered aircraft telemetry, and only that session may run an
operation such as setting the fuel or opening a door:

```csharp
Volatile.Write(ref _simOperationReadySession, sender);
```

`RequestSimOperationReconnect` clears it, which makes every operation wait
for a fresh session.

## The data definitions

`SetupSimconnectData()` builds the data definitions. It first asks the
simulator for the user aircraft once per second:

```csharp
_simConnect.RequestDataOnSimObject(
    SIMCONNECT_DATA_REQUEST_FLAG.DEFAULT,
    SIMCONNECT_SIMOBJECT_TYPE.USER,
    0u,
    SIMCONNECT_PERIOD.SECOND,
    SIMCONNECT_DATA_REQUEST_FLAG.DEFAULT,
    0u,
    50u,
    0u);
```

The definition set `Definitions.AircraftStatus` holds 49 entries plus two
loops. The order of the entries is the order of the bytes on the wire, so the
Rust port keeps the same order.

| # | Name | Unit | Type |
| - | ---- | ---- | ---- |
| 0 | `title` | | `STRING256` |
| 1 | `Plane Latitude` | degrees | `FLOAT64` |
| 2 | `Plane Longitude` | degrees | `FLOAT64` |
| 3 | `SEA LEVEL PRESSURE` | Millibars | `FLOAT64` |
| 4 | `PLANE HEADING DEGREES MAGNETIC` | degrees | `FLOAT64` |
| 5 | `GPS GROUND MAGNETIC TRACK` | radians | `FLOAT64` |
| 6 | `AIRSPEED INDICATED` | Knots | `FLOAT64` |
| 7 | `GROUND VELOCITY` | Knots | `FLOAT64` |
| 8 | `MAGVAR` | degrees | `FLOAT64` |
| 9 | `PLANE PITCH DEGREES` | degrees | `FLOAT64` |
| 10 | `PLANE BANK DEGREES` | degrees | `FLOAT64` |
| 11 | `TOTAL WEIGHT` | pounds | `FLOAT64` |
| 12 | `FUEL TOTAL QUANTITY WEIGHT` | pounds | `FLOAT64` |
| 13 | `EMPTY WEIGHT` | pounds | `FLOAT64` |
| 14 | `MAX GROSS WEIGHT` | pounds | `FLOAT64` |
| 15 | `CG PERCENT` | percent over 100 | `FLOAT64` |
| 16 | `CG PERCENT LATERAL` | percent over 100 | `FLOAT64` |
| 17 | `CG FWD LIMIT` | percent over 100 | `FLOAT64` |
| 18 | `CG AFT LIMIT` | percent over 100 | `FLOAT64` |
| 19 | `PAYLOAD STATION COUNT` | number | `FLOAT64` |
| 20 | `PAYLOAD STATION NAME:1` … `:24` | | `STRING256` |
| 21 | `PAYLOAD STATION WEIGHT:1` … `:24` | pounds | `FLOAT64` |
| 22 | `ZULU DAY OF YEAR` | number | `FLOAT64` |
| 23 | `ZULU TIME` | number | `FLOAT64` |
| 24 | `ZULU YEAR` | number | `FLOAT64` |
| 25 | `PLANE ALT ABOVE GROUND` | feet | `FLOAT64` |
| 26 | `VERTICAL SPEED` | feet per second | `FLOAT64` |
| 27 | `PLANE HEADING DEGREES TRUE` | degrees | `FLOAT64` |
| 28 | `GPS GROUND TRUE TRACK` | radians | `FLOAT64` |
| 29 | `GEAR TOTAL PCT EXTENDED` | Percent | `FLOAT64` |
| 30 | `PLANE ALTITUDE` | feet | `FLOAT64` |
| 31 | `INDICATED ALTITUDE` | feet | `FLOAT64` |
| 32 | `BRAKE PARKING POSITION` | Bool | `INT32` |
| 33 | `SIM ON GROUND` | | `INT32` |
| 34 | `SIMULATION RATE` | number | `FLOAT64` |
| 35 | `ENG COMBUSTION:1` … `:4` | Bool | `FLOAT64` |
| 36 | `TURB ENG N1:1` … `:4` | Percent | `FLOAT64` |
| 37 | `AMBIENT WIND DIRECTION` | degrees | `FLOAT64` |
| 38 | `AMBIENT WIND VELOCITY` | knots | `FLOAT64` |
| 39 | `AMBIENT VISIBILITY` | meters | `FLOAT64` |
| 40 | `AMBIENT IN CLOUD` | Bool | `INT32` |
| 41 | `ENV CLOUD DENSITY` | Percent Over 100 | `FLOAT64` |
| 42 | `PLANE TOUCHDOWN LATITUDE` | radians | `FLOAT64` |
| 43 | `PLANE TOUCHDOWN LONGITUDE` | radians | `FLOAT64` |
| 44 | `PLANE TOUCHDOWN NORMAL VELOCITY` | feet per second | `FLOAT64` |
| 45 | `FUEL TOTAL CAPACITY` | gallons | `FLOAT64` |

The two loops are:

```csharp
for (int i = 1; i <= 24; i++)
{
    _simConnect.AddToDataDefinition(Definitions.AircraftStatus, $"PAYLOAD STATION NAME:{i}", null, SIMCONNECT_DATATYPE.STRING256, 0f, SimConnect.SIMCONNECT_UNUSED);
    _simConnect.AddToDataDefinition(Definitions.AircraftStatus, $"PAYLOAD STATION WEIGHT:{i}", "pounds", SIMCONNECT_DATATYPE.FLOAT64, 0f, SimConnect.SIMCONNECT_UNUSED);
}
```

and the same shape for the four engines:

```csharp
for (int engineIndex = 1; engineIndex <= 4; engineIndex++)
{
    _simConnect.AddToDataDefinition(Definitions.AircraftStatus, $"ENG COMBUSTION:{engineIndex}", "Bool", SIMCONNECT_DATATYPE.FLOAT64, 0f, SimConnect.SIMCONNECT_UNUSED);
    _simConnect.AddToDataDefinition(Definitions.AircraftStatus, $"TURB ENG N1:{engineIndex}", "Percent", SIMCONNECT_DATATYPE.FLOAT64, 0f, SimConnect.SIMCONNECT_UNUSED);
}
```

The other definition sets of the connector are `FuelCapacityInfo` and
`FuelFillLevel` (both eleven tanks), `GsxLVarStatus` and
`Msfs2024InteractivePoints`. The per-aircraft sets (`Pmdg737DoorRead`,
`TfdiMd11DoorRead`, `Bbs757DoorRead`, …) belong to the aircraft adapters and
are described with them.

## The mapping of a sample

`simConnect_OnRecvSimobjectDataBytype` receives the sample and fills the
static `Location` class. The first callback of a session is the point where
the recovery is reported as successful:

```csharp
if (Interlocked.Exchange(ref _simConnectLastAircraftCallbackTicks, DateTime.UtcNow.Ticks) == 0L)
{
    ReportSimConnectRecoverySuccess(callbackSession, s1.title);
}
```

The mapping keeps three rounding rules:

- `Location.pressure = Math.Round(s1.pressure, 2)`,
- `Location.speed = Math.Round(s1.speed, 0)`,
- `Location.AGL = Math.Round(s1.agl, 0)`,
- `Location.SimRate = (double.IsFinite(s1.simRate) && s1.simRate > 0.0) ? Math.Round(s1.simRate, 3) : 1.0`.

`Math.Round` uses the midpoint-to-even rule, so the Rust port keeps its own
`round_to_even` helper instead of `f64::round`.

The magnetic and true tracks arrive in radians:

```csharp
Location.track = RadiansToDegreesIfValid(s1.track, normaliseTo360: true).GetValueOrDefault();
Location.TrackTrue = RadiansToDegreesIfValid(s1.trackTrue, normaliseTo360: true).GetValueOrDefault();
```

with

```csharp
private static double? RadiansToDegreesIfValid(double value, bool normaliseTo360 = false)
{
    if (double.IsNaN(value) || double.IsInfinity(value)) return null;
    double deg = value * 180.0 / Math.PI;
    if (normaliseTo360)
    {
        deg %= 360.0;
        if (deg < 0.0) deg += 360.0;
        return deg;
    }
    if (deg < -180.0 || deg > 180.0) return null;
    return deg;
}
```

The visibility is the prevailing visibility, not the raw ambient value:

```csharp
private static double? CalculatePrevailingVisibilityMetres(double ambientVisibilityM, bool ambientInCloud, double cloudDensity)
{
    double? ambient = (double.IsFinite(ambientVisibilityM) && ambientVisibilityM >= 0.0) ? ambientVisibilityM : null;
    if (ambientInCloud && double.IsFinite(cloudDensity) && cloudDensity > 0.0)
    {
        double cloudVisibilityM = 60.0 / cloudDensity;
        if (double.IsFinite(cloudVisibilityM) && cloudVisibilityM >= 0.0)
            return Math.Round(ambient.HasValue ? Math.Min(ambient.Value, cloudVisibilityM) : cloudVisibilityM, 0, MidpointRounding.AwayFromZero);
    }
    if (!ambient.HasValue) return null;
    return Math.Round(ambient.Value, 0, MidpointRounding.AwayFromZero);
}
```

Note that this rounds *away from zero*, unlike the other roundings.

An engine counts as running when it burns fuel, or when it reports an N1
above ten percent:

```csharp
private static bool IsEngineRunning(double combustion, double n1Percent)
{
    if (combustion == 0.0)
    {
        if (double.IsFinite(n1Percent)) return n1Percent > 10.0;
        return false;
    }
    return true;
}
```

The payload stations are collected with a local function that the decompiler
does not render. The IL of
`'<simConnect_OnRecvSimobjectDataBytype>g__AddPayloadStation|806_0'` shows the
rules:

```csharp
static void AddPayloadStation(int index, string name, double weightLb)
{
    // `index > payloadStationCount` and a blank name and no weight: skip.
    if (index > payloadStationCount && string.IsNullOrWhiteSpace(name) && weightLb <= 0.0)
        return;
    payloadStations.Add(new PayloadStationInfo
    {
        Index = index,
        Name = string.IsNullOrWhiteSpace(name) ? $"Station {index}" : name.Trim(),
        WeightLb = Math.Round(weightLb, 1)
    });
}
```

`payloadStationCount` is the reported count, rounded and clamped at zero:

```csharp
int payloadStationCount = Math.Max(0, (int)Math.Round(s1.payloadStationCount));
```

## The stale telemetry watchdog

The connector watches its own heartbeat. The heartbeat is the tick of the
last aircraft callback:

```csharp
private static void CheckSimConnectTelemetryWatchdog()
{
    if (!Data.IsConnected || !Data.IsRunning || !IsSimulatorProcessRunning()) return;
    long heartbeat = Interlocked.Read(in _simConnectLastAircraftCallbackTicks);
    if (heartbeat == 0L) return;
    double age = (DateTime.UtcNow.Ticks - heartbeat) / 10000000.0;
    if (age < 10.0)
    {
        Interlocked.Exchange(ref _simConnectStaleEpisodeSession, 0L);
        return;
    }
    if (lastRecovery != 0L && now.Ticks - lastRecovery < TimeSpan.FromSeconds(30.0).Ticks) return;
    // The recovery is queued while the lifecycle lock is free.
    if (!Monitor.TryEnter(_simConnectLifecycleLock, TimeSpan.FromSeconds(2.0))) return;
    RequestSimOperationReconnect(_simConnect, "stale_aircraft_telemetry");
}
```

So a session whose telemetry stopped for ten seconds is recovered, but not
more than once every thirty seconds.

## The recovery bookkeeping

The connector keeps the recovery state in a separate lock:

| Field | Meaning |
| ----- | ------- |
| `_simConnectRecoveryPending` | a recovery was requested and no aircraft arrived yet |
| `_simConnectRecoveryReason` | the reason of the first signal, for example `stale_aircraft_telemetry` or `manual_request` |
| `_simConnectRecoveryFromSession` | the session that was lost |
| `_simConnectRecoveryRequestedCount` | how often a recovery was requested |
| `_simConnectRecoverySucceededCount` | how often a recovery succeeded |
| `_simConnectRecoveryFailedConnectCount` | how often a connection attempt during a recovery failed |

A second signal while a recovery is pending is only logged; it does not
replace the first reason. The recovery succeeds when a callback arrives from
a session that is newer than the lost one.

A manual reconnect is refused while the simulator is not running or while the
lifecycle lock is busy:

```csharp
internal static (bool accepted, string reason) RequestManualSimConnectReconnect()
{
    if (!IsSimulatorProcessRunning()) return (false, "simulator_process_not_running");
    if (!Monitor.TryEnter(_simConnectLifecycleLock, TimeSpan.FromSeconds(2.0))) return (false, "lifecycle_lock_busy");
    ...
    return (true, "reconnect_queued");
}
```

## The open and quit events

`SimConnect_OnRecvOpen` records the simulator identity and selects the
simulator specific data definitions:

```csharp
if (data.dwApplicationVersionMajor == 12)      // MSFS 2024
    SetupMsfs2024InteractivePointData();
else if (data.dwApplicationVersionMajor == 11) // MSFS 2020
    Console.WriteLine("Detected MSFS 2020");
```

`SimConnect_OnRecvQuit` clears the connection, the running flag and the
aircraft identity, and lets the connection loop reconnect when the simulator
comes back.

## The native packet layout

The Rust port binds the native library directly, so it decodes the packets
itself. The layout is the one of the public `SimConnect.h` and was verified
against the managed wrapper of the installed application
(`Microsoft.FlightSimulator.SimConnect.dll`) and against the published
header.

Every packet starts with the common header:

```c
#pragma pack(push, 1)
struct SIMCONNECT_RECV {
    DWORD dwSize;     // the size of the packet
    DWORD dwVersion;  // the version of the interface
    DWORD dwID;       // see SIMCONNECT_RECV_ID
};
```

The ids that the connector needs are `SIMCONNECT_RECV_ID_EXCEPTION = 1`,
`SIMCONNECT_RECV_ID_OPEN = 2`, `SIMCONNECT_RECV_ID_QUIT = 3`,
`SIMCONNECT_RECV_ID_SIMOBJECT_DATA = 8` and
`SIMCONNECT_RECV_ID_SIMOBJECT_DATA_BYTYPE = 9`. The last two share the same
layout; the managed wrapper derives the second one from the first one without
adding a field.

```c
struct SIMCONNECT_RECV_SIMOBJECT_DATA : public SIMCONNECT_RECV {
    DWORD dwRequestID;
    DWORD dwObjectID;
    DWORD dwDefineID;
    DWORD dwFlags;
    DWORD dwentrynumber;
    DWORD dwoutof;
    DWORD dwDefineCount;
    DWORD dwData;     // the sample starts here
};
```

The header of a data packet is therefore 40 bytes, and the sample follows
immediately. The open packet holds a name of 256 bytes and ten counters:

```c
struct SIMCONNECT_RECV_OPEN : public SIMCONNECT_RECV {
    char  szApplicationName[256];
    DWORD dwApplicationVersionMajor;
    DWORD dwApplicationVersionMinor;
    DWORD dwApplicationBuildMajor;
    DWORD dwApplicationBuildMinor;
    DWORD dwSimConnectVersionMajor;
    DWORD dwSimConnectVersionMinor;
    DWORD dwSimConnectBuildMajor;
    DWORD dwSimConnectBuildMinor;
    DWORD dwReserved1;
    DWORD dwReserved2;
};
```

The constants that the port uses are:

| Constant | Value |
| -------- | ----- |
| `SIMCONNECT_UNUSED` | `0xFFFFFFFF` |
| `SIMCONNECT_OPEN_CONFIGINDEX_LOCAL` | `0xFFFFFFFF` |
| `SIMCONNECT_DATATYPE_FLOAT64` | 4 |
| `SIMCONNECT_DATATYPE_STRING256` | 9 |
| `SIMCONNECT_PERIOD_SECOND` | 4 |
| `SIMCONNECT_SIMOBJECT_TYPE_USER` | 0 |

The epsilon of every `AddToDataDefinition` call of the original is `0f`, and
the datum id is always `SIMCONNECT_UNUSED`.

The library is found next to the executable, in `%ProgramFiles%\efbX` or
through the `OPENEFB_SIMCONNECT_DLL` environment variable. The port binds the
exports `SimConnect_Open`, `SimConnect_Close`, `SimConnect_AddToDataDefinition`,
`SimConnect_RequestDataOnSimObject`, `SimConnect_RequestDataOnSimObjectType`
and `SimConnect_CallDispatch` at run time, so the shell does not need the
library at build time.

## The porting consequences

- The native transport belongs in its own crate behind a trait, so that the
  lifecycle and the mapping can be tested without a running simulator.
- The definition set has to keep its order, because the sample is decoded
  positionally.
- The lifecycle rules — the two second poll without a simulator, the
  exponential backoff, the ten second stale detection and the thirty second
  recovery cooldown — are pure logic and are ported as such.
- The mapping keeps the .NET rounding rules, including the midpoint-to-even
  rule and the visibility that rounds away from zero.
- The native library is bound at run time, so that the connector starts even
  when the simulator is not installed. The binding resolves the exports of
  `SimConnect.dll` with `GetProcAddress`.

## The binding of the native library

The installed application ships `SimConnect.dll` next to `efbX.dll`, and the
managed wrapper `Microsoft.FlightSimulator.SimConnect.dll` imports it. The
port binds the native C API directly and looks for the library in this order:

1. the `OPENEFB_SIMCONNECT_DLL` environment variable,
2. the directory of the running executable,
3. `%ProgramFiles%\efbX\SimConnect.dll`.

The exports of the installed library are the plain C names, without a
calling-convention decoration:

```
SimConnect_Open
SimConnect_Close
SimConnect_AddToDataDefinition
SimConnect_RequestDataOnSimObject
SimConnect_RequestDataOnSimObjectType
SimConnect_CallDispatch
```

The name of an export is a null terminated string. A Rust string literal is
**not** null terminated, and the compiler is free to merge a literal with the
bytes that follow it. A `GetProcAddress` call that receives the address of a
plain literal therefore reads past the name and fails with
`ERROR_PROC_NOT_FOUND`, even though the export exists. The name has to be
copied into a null terminated buffer first.

The same trap applies to every other native call of the port that takes a
string, so the transport builds a `CString` for the name of the session and
for every datum name and unit.


