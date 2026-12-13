//! The state of the turnaround of the aircraft.
//!
//! The original connector follows the turnaround of the aircraft so that the
//! frontend knows when the aircraft may leave the stand. The two routes of
//! the departure of the handover of GSX use this state.

use std::sync::{Arc, RwLock};

use serde_json::{json, Value};

/// The phase of the turnaround.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    /// The connector does not know the phase.
    #[default]
    Unknown,
    /// The aircraft may leave the stand.
    DepartureReady,
    /// The aircraft left the stand.
    DepartureCompleted,
}

impl Phase {
    /// The name of the phase, like the original.
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Unknown => "UNKNOWN",
            Phase::DepartureReady => "DEPARTURE_READY",
            Phase::DepartureCompleted => "DEPARTURE_COMPLETED",
        }
    }
}

/// The state of the turnaround of the aircraft.
#[derive(Clone, Default)]
pub struct Turnaround {
    inner: Arc<Inner>,
}

/// The state that the turnaround shares between its tasks.
#[derive(Default)]
struct Inner {
    /// The phase of the turnaround.
    phase: RwLock<Phase>,
    /// The reason of the last change.
    reason: RwLock<String>,
}

impl Turnaround {
    /// Builds a turnaround without a known phase.
    pub fn new() -> Self {
        Self::default()
    }

    /// The phase of the turnaround.
    pub fn phase(&self) -> Phase {
        self.inner
            .phase
            .read()
            .ok()
            .map(|phase| *phase)
            .unwrap_or(Phase::Unknown)
    }

    /// Notes that the aircraft left the stand without GSX.
    pub fn mark_departure_completed(&self, reason: &str) {
        if let Ok(mut phase) = self.inner.phase.write() {
            *phase = Phase::DepartureCompleted;
        }
        if let Ok(mut stored) = self.inner.reason.write() {
            *stored = reason.to_owned();
        }
    }

    /// The answer of the routes of the departure.
    ///
    /// The original names the fields of the answer after the fields of its
    /// structure.
    pub fn payload(&self, connected: bool, on_ground: bool, gsx_job_active: bool) -> Value {
        let phase = self.phase();
        let phase = match phase {
            Phase::Unknown if connected && on_ground && !gsx_job_active => Phase::DepartureReady,
            other => other,
        };
        json!({
            "phase": phase.as_str(),
            "reason": self
                .inner
                .reason
                .read()
                .ok()
                .map(|reason| reason.clone())
                .unwrap_or_default(),
            "gsxJobActive": gsx_job_active,
            "couatlAvailable": false,
            "gsxMenuShown": false,
            "externalGsxAction": false,
            "deboarding": json!({
                "phase": "idle",
                "error": "",
            }),
            "secure": json!({
                "phase": "not_available",
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{Phase, Turnaround};

    #[test]
    fn knows_that_the_aircraft_may_leave_the_stand() {
        let turnaround = Turnaround::new();
        assert_eq!(turnaround.phase(), Phase::Unknown);
        let payload = turnaround.payload(true, true, false);
        assert_eq!(payload["phase"], serde_json::json!("DEPARTURE_READY"));
    }

    #[test]
    fn knows_that_the_aircraft_left_the_stand() {
        let turnaround = Turnaround::new();
        turnaround.mark_departure_completed("efbx-msfs-pushback-handover");
        let payload = turnaround.payload(true, true, false);
        assert_eq!(payload["phase"], serde_json::json!("DEPARTURE_COMPLETED"));
        assert_eq!(
            payload["reason"],
            serde_json::json!("efbx-msfs-pushback-handover")
        );
    }
}
