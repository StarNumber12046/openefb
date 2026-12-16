//! The recovery of the flight of the pilot.
//!
//! The original connector writes the flight that it follows into
//! `Flights/current_flight_state.json` every five seconds, so that the flight
//! of the pilot survives a crash of the connector. It reads the file when it
//! starts: a flight that had already ended goes into the logbook of the
//! account and a flight that was still running becomes the flight that the
//! connector follows.
//!
//! The source is the decompiled `FlightTracker.cs` of the connector under
//! `tools/work/decompiled/efbX/efbPro_Connector/`:
//!
//! - `FlightTracker.cs:273` — the path of the file and of its backup.
//! - `FlightTracker.cs:2697` — `MaybePersist`, the write every five seconds.
//! - `FlightTracker.cs:2744` — `QueueCurrentFlightRecovery`, the write of the
//!   flight in the background.
//! - `FlightTracker.cs:4713` — `TryRestoreCurrentFlight`, the read of the file
//!   when the connector starts.
//! - `FlightTracker.cs:4671` — `DeleteCurrentFlightStateFiles`, the removal of
//!   the file when the flight is in the logbook.

use std::path::{Path, PathBuf};

use crate::flight_tracker::TrackedFlight;

/// The name of the file that holds the flight of the pilot.
const CURRENT_STATE_FILE_NAME: &str = "current_flight_state.json";

/// The name of the rolling backup of the file that holds the flight.
///
/// The original replaces the file with `File.Replace`, which keeps the
/// previous content of the file in this file.
const CURRENT_STATE_BACKUP_FILE_NAME: &str = "current_flight_state.json.bak";

/// The path of the file that holds the flight of the pilot.
pub(crate) fn state_path(folder: &Path) -> PathBuf {
    folder.join(CURRENT_STATE_FILE_NAME)
}

/// The path of the rolling backup of the file that holds the flight.
pub(crate) fn backup_path(folder: &Path) -> PathBuf {
    folder.join(CURRENT_STATE_BACKUP_FILE_NAME)
}

/// Writes the flight of the pilot into the recovery file.
///
/// The original writes the file through a temporary file that replaces the
/// destination, and it keeps the previous content of the file in the rolling
/// backup. It writes the file in the background, so that the samples of the
/// route do not delay the snapshots of the simulator.
pub(crate) fn write_state(folder: &Path, flight: &TrackedFlight) -> Result<(), String> {
    let json = serde_json::to_string_pretty(flight).map_err(|error| error.to_string())?;
    let destination = state_path(folder);
    let backup = backup_path(folder);
    if let Some(parent) = destination.parent() {
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    }
    // The original keeps the previous content of the file in the rolling
    // backup before it replaces the file.
    if destination.is_file() {
        let _ = std::fs::copy(&destination, &backup);
    }
    crate::settings_file::write_document_atomically(&destination, json.as_bytes())
        .map_err(|error| error.to_string())
}

/// Reads the flight of the pilot from the recovery file.
///
/// The original reads the file and falls back to the rolling backup when the
/// file is unreadable. It writes the content of the backup back into the file
/// when it recovers the flight from it.
pub(crate) fn read_state(folder: &Path) -> Option<TrackedFlight> {
    let destination = state_path(folder);
    if let Some(flight) = read_flight(&destination) {
        return Some(flight);
    }
    let backup = backup_path(folder);
    let flight = read_flight(&backup)?;
    // The original writes the content of the backup back into the file.
    if let Ok(json) = serde_json::to_string_pretty(&flight) {
        let _ = crate::settings_file::write_document_atomically(&destination, json.as_bytes());
    }
    Some(flight)
}

/// Reads the flight of the pilot from one file.
///
/// The original refuses a file that carries no identifier or no moment of the
/// start of the flight.
fn read_flight(path: &Path) -> Option<TrackedFlight> {
    let bytes = std::fs::read(path).ok()?;
    let mut flight: TrackedFlight = serde_json::from_slice(&bytes).ok()?;
    if flight.id.trim().is_empty() || flight.started_utc.trim().is_empty() {
        return None;
    }
    // The original computes the number of the landings from the list of the
    // landings, so that the file of an older version of the connector does
    // not carry a number that no longer matches.
    flight.landings = flight.landing_events.len();
    Some(flight)
}

/// Removes the recovery file and its backup.
///
/// The original removes both files when the flight of the pilot is in the
/// logbook of the account.
pub(crate) fn delete_state(folder: &Path) {
    let _ = std::fs::remove_file(state_path(folder));
    let _ = std::fs::remove_file(backup_path(folder));
}

#[cfg(test)]
mod tests {
    use super::{backup_path, delete_state, read_state, state_path, write_state};
    use crate::flight_tracker::TrackedFlight;

    /// A flight of the pilot that ended.
    fn flight() -> TrackedFlight {
        TrackedFlight {
            id: "20240504_120000_a320".to_owned(),
            aircraft_title: Some("A320".to_owned()),
            started_utc: "2024-05-04T12:00:00.0000000Z".to_owned(),
            status: "tracking".to_owned(),
            ..TrackedFlight::default()
        }
    }

    /// A temporary folder for the recovery file.
    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!(
            "openefb-flight-recovery-{}-{name}",
            std::process::id()
        ));
        std::fs::create_dir_all(&folder).expect("create the folder of the recovery file");
        folder
    }

    #[test]
    fn writes_the_flight_of_the_pilot_and_reads_it_again() {
        let folder = folder("round-trip");
        write_state(&folder, &flight()).expect("write the recovery file");
        assert!(state_path(&folder).is_file());

        let restored = read_state(&folder).expect("read the recovery file");
        assert_eq!(restored.id, "20240504_120000_a320");
        assert_eq!(restored.started_utc, "2024-05-04T12:00:00.0000000Z");

        delete_state(&folder);
        assert!(!state_path(&folder).is_file());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn keeps_the_previous_content_of_the_file_in_the_backup() {
        let folder = folder("backup");
        let mut first = flight();
        first.status = "tracking".to_owned();
        write_state(&folder, &first).expect("write the recovery file");
        let mut second = flight();
        second.status = "airborne".to_owned();
        write_state(&folder, &second).expect("write the recovery file");

        assert!(backup_path(&folder).is_file());
        let restored = read_state(&folder).expect("read the recovery file");
        assert_eq!(restored.status, "airborne");

        delete_state(&folder);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn reads_the_backup_when_the_file_is_unreadable() {
        let folder = folder("recover");
        write_state(&folder, &flight()).expect("write the recovery file");
        // The original keeps the previous content of the file in the rolling
        // backup, so the second write creates the backup.
        let mut second = flight();
        second.status = "airborne".to_owned();
        write_state(&folder, &second).expect("write the recovery file");
        std::fs::write(state_path(&folder), b"not json").expect("break the recovery file");

        let restored = read_state(&folder).expect("read the recovery file");
        assert_eq!(restored.id, "20240504_120000_a320");

        delete_state(&folder);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn refuses_a_file_without_an_identifier() {
        let folder = folder("invalid");
        std::fs::write(
            state_path(&folder),
            br#"{"Id":"","StartedUtc":"2024-05-04T12:00:00.0000000Z"}"#,
        )
        .expect("write the recovery file");
        assert!(read_state(&folder).is_none());
        let _ = std::fs::remove_dir_all(&folder);
    }
}
