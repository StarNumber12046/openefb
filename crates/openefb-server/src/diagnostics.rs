//! The diagnostics of the memory of the connector.
//!
//! The original connector answers `GET /efbx/diagnostics/memory` with a
//! picture of the memory that it uses: the memory of the process, the memory
//! of the garbage collector of .NET and the memory that the connector tracks
//! by itself.
//!
//! The port keeps the shape of the answer and the numbers that it can read
//! from its own stores. The section of the garbage collector of .NET has no
//! counterpart in Rust, so the port reports the numbers of its own allocator
//! there and leaves the generations empty.
//!
//! The source is the decompiled `WebServer.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`: the route at the line
//! 34104 and the snapshot of the tracker of the flight in `FlightTracker.cs`
//! at the line 1010.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The note that the original publishes with the answer.
const NOTE: &str = "Directly tracked bytes include retained strings and byte buffers only; \
object graphs and native allocations are measured by the GC/process totals.";

/// The number of the seconds that the archives of the applications stay in
/// memory without being used.
///
/// The original names this limit `AppBinCacheIdleLimit`.
const APP_ARCHIVE_IDLE_SECONDS: u64 = 900;

/// Answers `GET /efbx/diagnostics/memory`.
///
/// The original only accepts a reading and a heading, and it names the two
/// methods in the header `Allow` when it refuses another one.
pub(crate) async fn memory(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET && method != Method::HEAD {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::METHOD_NOT_ALLOWED;
        response
            .headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        return response;
    }

    let body = serde_json::to_vec(&snapshot(&state)).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = StatusCode::OK;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// The picture of the memory of the connector.
fn snapshot(state: &AppState) -> Value {
    let archives = state.archives.diagnostics();
    let zip_bytes = archives.iter().map(|row| row.zip_bytes).sum::<u64>();
    let decompressed_bytes = archives
        .iter()
        .map(|row| row.decompressed_bytes)
        .sum::<u64>();
    let chart_cache = state.origin_proxy.chart_cache_snapshot();
    let runways = state.runways.diagnostics();
    let airports = state.airports.diagnostics();
    let fir = state.fir_lookup.diagnostics();
    let grid_mora = state.grid_mora.diagnostics();
    let wf2024 = state.wf2024.diagnostics();
    let (airline_logo_count, airline_logo_bytes) = state.airline_logo.cache().diagnostics();
    let (aircraft_image_count, aircraft_image_bytes) = state.aircraft_images.diagnostics();
    let flight_tracker = state.flight_tracker.memory_diagnostics();
    let directly_tracked_bytes = zip_bytes
        + decompressed_bytes
        + chart_cache.bytes
        + runways.json_string_bytes
        + airline_logo_bytes
        + aircraft_image_bytes
        + flight_tracker.logbook_cached_json_bytes;

    json!({
        "capturedUtc": super::utc::format_utc(Some(std::time::SystemTime::now())),
        "note": NOTE,
        "process": process_snapshot(),
        "managed": managed_snapshot(),
        "tracked": {
            "directlyTrackedBytes": directly_tracked_bytes,
            "appArchives": {
                "count": archives.len(),
                "zipBytes": zip_bytes,
                "decompressedEntryBytes": decompressed_bytes,
                "directlyTrackedBytes": zip_bytes + decompressed_bytes,
                "idleExpirySeconds": APP_ARCHIVE_IDLE_SECONDS,
                "apps": archives
                    .iter()
                    .map(|row| json!({
                        "app": row.app,
                        "zipBytes": row.zip_bytes,
                        "archiveEntries": row.archive_entries,
                        "decompressedEntries": row.decompressed_entries,
                        "decompressedBytes": row.decompressed_bytes,
                        "directlyTrackedBytes": row.zip_bytes + row.decompressed_bytes,
                    }))
                    .collect::<Vec<Value>>(),
            },
            "chartPdfs": {
                "count": chart_cache.count,
                "bytes": chart_cache.bytes,
                "maximumCount": chart_cache.maximum_count,
                "maximumBytes": chart_cache.maximum_bytes,
            },
            "runway": {
                "jsonStringBytes": runways.json_string_bytes,
                "landingAirportCount": runways.landing_airport_count,
                "landingRunwayCount": runways.landing_runway_count,
            },
            "airports": {
                "airportCount": airports.airport_count,
                "airportCountryCount": airports.airport_country_count,
                "airportIdentCount": airports.airport_ident_count,
            },
            "fir": {
                "loaded": fir.loaded,
                "firCount": fir.fir_count,
                "firPolygonCount": fir.fir_polygon_count,
                "coordinateCount": fir.coordinate_count,
            },
            "countryBoundaries": {
                "loaded": false,
                "countryPolygonCount": 0,
                "coordinateCount": 0,
                "visitedCountryBytes": 0,
                "visitedMapJsonBytes": 0,
                "visitedMapGzipBytes": 0,
            },
            "gridMora": {
                "loaded": grid_mora.loaded,
                "cellCount": grid_mora.cell_count,
            },
            "wf2024Database": {
                "loadedInMemory": wf2024.loaded_in_memory,
                "encryptedFileBytes": wf2024.encrypted_file_bytes,
            },
            "responseCaches": {
                "airlineLogoCount": airline_logo_count,
                "airlineLogoBytes": airline_logo_bytes,
                "aircraftImageCount": aircraft_image_count,
                "aircraftImageBytes": aircraft_image_bytes,
                "screenshotCatalogueBytes": 0,
            },
            "retainedPayloads": {
                "settingsStringBytes": 0,
                "lastStateStringBytes": 0,
                "simBriefXmlBytes": 0,
                "simBriefJsonLoaded": false,
                "lastInstalledBinBytes": 0,
            },
            "flightTracker": {
                "logbookCacheLoaded": flight_tracker.logbook_cache_loaded,
                "logbookCachedJsonBytes": flight_tracker.logbook_cached_json_bytes,
                "logbookFileBytes": flight_tracker.logbook_file_bytes,
                "logbookAirportCodeCount": flight_tracker.logbook_airport_code_count,
                "logbookLocationCount": flight_tracker.logbook_location_count,
                "logbookDateCount": flight_tracker.logbook_date_count,
                "currentFlightSampleCount": flight_tracker.current_flight_sample_count,
                "retainedPresenceSampleCount": flight_tracker.retained_presence_sample_count,
                "liveTrackRevisionCount": flight_tracker.live_track_revision_count,
                "liveTrackPointCount": flight_tracker.live_track_point_count,
            },
        },
    })
}

/// The memory of the process of the connector.
///
/// The original reads the numbers of the process of .NET. The port reads the
/// same numbers of the process of Windows.
fn process_snapshot() -> Value {
    json!({
        "pid": std::process::id(),
        "ProcessName": process_name(),
        "workingSetBytes": process_memory().working_set,
        "privateMemoryBytes": process_memory().private,
        "virtualMemoryBytes": process_memory().virtual_memory,
        "peakWorkingSetBytes": process_memory().peak_working_set,
        "HandleCount": handle_count(),
        "threadCount": thread_count(),
        "is64Bit": cfg!(target_pointer_width = "64"),
    })
}

/// The memory of the garbage collector of the process.
///
/// The original reads the numbers of the garbage collector of .NET. The port
/// has no garbage collector, so it reports the numbers of its own allocator
/// and leaves the generations empty.
fn managed_snapshot() -> Value {
    let allocator = super::allocator::AllocatorSnapshot::current();
    json!({
        "liveHeapBytes": allocator.current_bytes,
        "committedHeapBytes": allocator.current_bytes,
        "heapSizeBytes": allocator.current_bytes,
        "fragmentedBytes": 0,
        "totalAllocatedBytes": allocator.total_bytes,
        "memoryLoadBytes": Value::Null,
        "highMemoryLoadThresholdBytes": Value::Null,
        "totalAvailableMemoryBytes": Value::Null,
        "gen0Collections": 0,
        "gen1Collections": 0,
        "gen2Collections": 0,
        "generations": Vec::<Value>::new(),
    })
}

/// The name of the process of the connector.
///
/// The original names the process without the extension of the file.
fn process_name() -> String {
    std::env::current_exe()
        .ok()
        .and_then(|path| {
            path.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| "openefb".to_owned())
}

/// The numbers of the memory of the process.
#[derive(Debug, Clone, Copy, Default)]
struct ProcessMemory {
    /// The number of the bytes of the pages that the process holds.
    working_set: u64,
    /// The number of the bytes that the process reserves for itself.
    private: u64,
    /// The number of the bytes that the process reserves for itself and for
    /// its children.
    virtual_memory: u64,
    /// The largest number of the bytes of the pages that the process held.
    peak_working_set: u64,
}

/// The numbers of the memory of the process.
///
/// The original reads them from the process of .NET. The port reads them
/// from the process of Windows, and it answers zeroes when the system does
/// not name them.
#[cfg(windows)]
fn process_memory() -> ProcessMemory {
    use windows::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
    };
    use windows::Win32::System::Threading::GetCurrentProcess;

    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // The original refreshes the process before it reads its numbers. The
    // port reads the numbers of the process that runs the connector.
    unsafe {
        // The larger counters of the process begin with the same fields as
        // the smaller ones, so the same call fills them.
        let pointer = std::ptr::from_mut(&mut counters).cast::<PROCESS_MEMORY_COUNTERS>();
        if K32GetProcessMemoryInfo(GetCurrentProcess(), pointer, counters.cb).as_bool() {
            ProcessMemory {
                working_set: counters.WorkingSetSize as u64,
                private: counters.PrivateUsage as u64,
                virtual_memory: virtual_memory_bytes(),
                peak_working_set: counters.PeakWorkingSetSize as u64,
            }
        } else {
            ProcessMemory::default()
        }
    }
}

/// The number of the bytes of the address space that the process reserves.
///
/// The original reads this number from the process of .NET. The port walks
/// the regions of the address space of the process of Windows.
#[cfg(windows)]
fn virtual_memory_bytes() -> u64 {
    use windows::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION};
    use windows::Win32::System::SystemInformation::{GetSystemInfo, SYSTEM_INFO};

    let mut system = SYSTEM_INFO::default();
    unsafe {
        GetSystemInfo(&mut system);
    }
    let minimum = system.lpMinimumApplicationAddress as usize;
    let maximum = system.lpMaximumApplicationAddress as usize;
    let mut address = minimum;
    let mut total = 0_u64;
    while address < maximum {
        let mut information = MEMORY_BASIC_INFORMATION::default();
        let read = unsafe {
            VirtualQuery(
                Some(address as *const core::ffi::c_void),
                &mut information,
                std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
            )
        };
        if read == 0 || information.RegionSize == 0 {
            break;
        }
        total += information.RegionSize as u64;
        address = information.BaseAddress as usize + information.RegionSize;
    }
    total
}

/// The numbers of the memory of the process outside of Windows.
#[cfg(not(windows))]
fn process_memory() -> ProcessMemory {
    ProcessMemory::default()
}

/// The number of the handles that the process of the connector holds.
///
/// The original reads the number from the process of .NET. The port reads it
/// from the process of Windows.
#[cfg(windows)]
fn handle_count() -> u64 {
    use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

    let mut count = 0_u32;
    unsafe {
        if GetProcessHandleCount(GetCurrentProcess(), &mut count).is_ok() {
            count as u64
        } else {
            0
        }
    }
}

/// The number of the handles outside of Windows.
#[cfg(not(windows))]
fn handle_count() -> u64 {
    0
}

/// The number of the threads that the process of the connector holds.
///
/// The original counts the threads of the process of .NET. The port counts
/// the threads of the process of Windows.
#[cfg(windows)]
fn thread_count() -> u64 {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Thread32First, Thread32Next, TH32CS_SNAPTHREAD, THREADENTRY32,
    };

    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0) else {
            return 0;
        };
        let mut entry = THREADENTRY32 {
            dwSize: std::mem::size_of::<THREADENTRY32>() as u32,
            ..Default::default()
        };
        let mut count = 0_u64;
        if Thread32First(snapshot, &mut entry).is_ok() {
            loop {
                count += 1;
                if Thread32Next(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
        count
    }
}

/// The number of the threads outside of Windows.
#[cfg(not(windows))]
fn thread_count() -> u64 {
    0
}

#[cfg(test)]
mod tests {
    use super::{managed_snapshot, process_snapshot};

    #[test]
    fn publishes_the_shape_of_the_answer() {
        let process = process_snapshot();
        assert!(process.get("pid").is_some());
        assert!(process.get("ProcessName").is_some());
        assert!(process.get("workingSetBytes").is_some());

        let managed = managed_snapshot();
        assert!(managed.get("liveHeapBytes").is_some());
        assert!(managed.get("generations").is_some());
    }
}
