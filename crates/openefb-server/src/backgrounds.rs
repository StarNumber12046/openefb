//! The background of the home screen of the original connector.
//!
//! The original connector keeps a coordinator that prepares the background
//! preset of the airline of the operator and publishes the state of the
//! selection through `/efbx/backgrounds/state` and the settings stream.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;

use serde_json::{json, Value};

use super::legacy_migration::LEGACY_BACKGROUND_LOCATIONS;

/// The presets of the backgrounds of the airlines.
const PRESETS: &[&str] = &[
    "aer-lingus",
    "aeromexico",
    "air-canada",
    "air-china",
    "air-france",
    "anz",
    "alaska",
    "american-airlines",
    "ana",
    "british-airways3",
    "british-airways5",
    "cathay",
    "china-eastern",
    "china-southern",
    "delta",
    "easyjet2",
    "emirates2",
    "etihad",
    "fireflyair",
    "finnair",
    "hawaiian-airlines",
    "iberia",
    "ita",
    "jal",
    "jet2",
    "jetblue",
    "klm",
    "korean-air",
    "latam",
    "lufthansa",
    "monarch",
    "qantas",
    "qatar",
    "ryanair",
    "sas",
    "singapore",
    "southwest-airlines",
    "tui",
    "turkish",
    "united",
    "virgin-atlantic",
    "vueling",
    "wizz",
];

/// The slug of the background of every airline.
const SLUGS: &[(&str, &str)] = &[
    ("EIN", "aer-lingus"),
    ("AMX", "aeromexico"),
    ("ACA", "air-canada"),
    ("CCA", "air-china"),
    ("AFR", "air-france"),
    ("ANZ", "anz"),
    ("ASA", "alaska"),
    ("AAL", "american-airlines"),
    ("ANA", "ana"),
    ("BAW", "british-airways3"),
    ("SHT", "british-airways3"),
    ("CFE", "british-airways3"),
    ("EFW", "british-airways3"),
    ("CPA", "cathay"),
    ("CES", "china-eastern"),
    ("CSN", "china-southern"),
    ("DAL", "delta"),
    ("EZY", "easyjet2"),
    ("EJU", "easyjet2"),
    ("EZS", "easyjet2"),
    ("UAE", "emirates2"),
    ("ETD", "etihad"),
    ("FFA", "fireflyair"),
    ("FIN", "finnair"),
    ("HAL", "hawaiian-airlines"),
    ("IBE", "iberia"),
    ("ITY", "ita"),
    ("JAL", "jal"),
    ("EXS", "jet2"),
    ("JBU", "jetblue"),
    ("KLM", "klm"),
    ("KAL", "korean-air"),
    ("LAN", "latam"),
    ("TAM", "latam"),
    ("DLH", "lufthansa"),
    ("MON", "monarch"),
    ("QFA", "qantas"),
    ("QTR", "qatar"),
    ("RYR", "ryanair"),
    ("SAS", "sas"),
    ("SIA", "singapore"),
    ("SWA", "southwest-airlines"),
    ("TOM", "tui"),
    ("TUI", "tui"),
    ("THY", "turkish"),
    ("UAL", "united"),
    ("VIR", "virgin-atlantic"),
    ("VLG", "vueling"),
    ("WZZ", "wizz"),
    ("WUK", "wizz"),
    ("WMT", "wizz"),
];

/// The aliases of the airlines whose callsign does not name the airline.
const ALIASES: &[(&str, &str)] = &[
    ("EAI", "EIN"),
    ("EUK", "EIN"),
    ("CAO", "CCA"),
    ("CNM", "CCA"),
    ("AKX", "ANA"),
    ("CSG", "CSN"),
    ("IBS", "IBE"),
    ("JAC", "JAL"),
    ("ARE", "LAN"),
    ("LAE", "LAN"),
    ("LAP", "LAN"),
    ("LCO", "LAN"),
    ("LNE", "LAN"),
    ("LPE", "LAN"),
    ("LTG", "LAN"),
    ("LXP", "LAN"),
    ("QAF", "QTR"),
    ("QQE", "QTR"),
    ("RUK", "RYR"),
    ("BLX", "TOM"),
    ("JAF", "TOM"),
    ("TFL", "TOM"),
    ("QLK", "QFA"),
];

/// The local location of a manual background without a leading slash.
const RELATIVE_MANUAL_LOCATION: &str = "img/bgs/";

/// The location of a manual background.
const MANUAL_LOCATION: &str = "/img/bgs/";

/// The selection of the background of the home screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BackgroundSelection {
    pub user_id: String,
    pub manual: String,
    pub sync_airline: bool,
    pub premium: bool,
    pub preset: Option<String>,
}

/// The state of the background of the home screen.
#[derive(Clone, Debug)]
pub(crate) struct BackgroundState {
    pub epoch: String,
    pub revision: i64,
    pub selection: BackgroundSelection,
    pub ready: bool,
}

/// The coordinator of the background of the home screen.
///
/// The original keeps the epoch of the coordinator, the revision of the
/// selection and the moment until which a failed preparation is not tried
/// again.
pub(crate) struct BackgroundSync {
    epoch: String,
    state: Mutex<Option<BackgroundState>>,
    running: AtomicBool,
    retry_after: Mutex<Option<SystemTime>>,
}

impl Default for BackgroundSync {
    fn default() -> Self {
        Self {
            epoch: new_epoch(),
            state: Mutex::new(None),
            running: AtomicBool::new(false),
            retry_after: Mutex::new(None),
        }
    }
}

impl BackgroundSync {
    /// The current state of the background.
    pub(crate) fn current(&self) -> Option<BackgroundState> {
        self.state.lock().ok().and_then(|state| state.clone())
    }

    /// Starts a new selection when the selection changed.
    ///
    /// The original keeps the selection when it did not change and the
    /// preparation is running or the last failure is still young.
    pub(crate) fn begin(&self, selection: BackgroundSelection) -> Option<i64> {
        let now = SystemTime::now();
        let mut state = self.state.lock().ok()?;
        if let Some(current) = state.as_ref() {
            let waiting = self
                .retry_after
                .lock()
                .ok()
                .and_then(|retry| *retry)
                .is_some_and(|retry| now < retry);
            if current.selection == selection
                && (current.ready || self.running.load(Ordering::Acquire) || waiting)
            {
                return None;
            }
        }
        let revision = state.as_ref().map(|current| current.revision).unwrap_or(0) + 1;
        *state = Some(BackgroundState {
            epoch: self.epoch.clone(),
            revision,
            selection,
            ready: false,
        });
        self.running.store(true, Ordering::Release);
        Some(revision)
    }

    /// Marks the preparation of a selection as finished.
    ///
    /// The original only accepts the answer of the preparation when the
    /// selection is still the current one. The result tells the caller
    /// whether the state of the selection changed.
    pub(crate) fn finish(&self, revision: i64, prepared: bool) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let Some(current) = state.as_mut() else {
            return false;
        };
        if current.revision != revision {
            return false;
        }
        current.ready = prepared;
        self.running.store(false, Ordering::Release);
        if !prepared {
            if let Ok(mut retry_after) = self.retry_after.lock() {
                *retry_after = Some(SystemTime::now() + std::time::Duration::from_secs(30));
            }
        }
        true
    }
}

/// The payload of the state of the background.
pub(crate) fn background_state_payload(state: Option<&BackgroundState>) -> Value {
    json!({
        "type": "background_state",
        "epoch": state.map(|state| state.epoch.clone()),
        "revision": state.map(|state| state.revision).unwrap_or(0),
        "userId": state.map(|state| state.selection.user_id.clone()),
        "preset": state.and_then(|state| state.selection.preset.clone()),
        "manual": state.map(|state| state.selection.manual.clone()),
        "ready": state.map(|state| state.ready).unwrap_or(false),
    })
}

/// Whether the name is a preset of the background of an airline.
pub(crate) fn is_preset(name: &str) -> bool {
    PRESETS.contains(&name)
}

/// Moves a legacy location of a background to the location of the frontend.
pub(crate) fn normalise_manual(value: &str) -> String {
    for legacy in LEGACY_BACKGROUND_LOCATIONS {
        if let Some(rest) = value.strip_prefix(legacy) {
            return format!("{MANUAL_LOCATION}{rest}");
        }
    }
    if let Some(rest) = value.strip_prefix(RELATIVE_MANUAL_LOCATION) {
        return format!("{MANUAL_LOCATION}{rest}");
    }
    value.to_owned()
}

/// The preset of the background of the airline of the callsign.
///
/// The original only follows the airline when the operator asked for it and
/// the account is a premium account.
pub(crate) fn resolve_preset(
    callsign: &str,
    sync: bool,
    premium: bool,
    manual: &str,
) -> Option<String> {
    let manual = normalise_manual(manual);
    let manual_preset = manual
        .strip_prefix(MANUAL_LOCATION)
        .and_then(|value| value.strip_suffix(".jpg"))
        .filter(|value| is_preset(value))
        .map(str::to_owned);

    if !sync || !premium {
        return manual_preset;
    }

    let trimmed = callsign.trim().to_ascii_uppercase();
    if trimmed.is_empty() {
        return manual_preset;
    }
    let prefix = &trimmed[..trimmed.len().min(3)];
    let airline = ALIASES
        .iter()
        .find(|(alias, _)| *alias == prefix)
        .map(|(_, airline)| *airline)
        .unwrap_or(prefix);
    let Some((_, slug)) = SLUGS.iter().find(|(code, _)| *code == airline) else {
        return manual_preset;
    };
    if matches!(prefix, "BAW" | "SHT" | "CFE")
        && manual_preset.as_deref() == Some("british-airways5")
    {
        return manual_preset;
    }
    Some((*slug).to_owned())
}

/// The epoch of a coordinator.
fn new_epoch() -> String {
    let mut bytes = [0_u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        return "00000000000000000000000000000000".to_owned();
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        background_state_payload, normalise_manual, resolve_preset, BackgroundSelection,
        BackgroundState, LEGACY_BACKGROUND_LOCATIONS,
    };

    #[test]
    fn moves_the_legacy_locations_to_the_frontend() {
        assert_eq!(
            normalise_manual(&format!("{}lufthansa.jpg", LEGACY_BACKGROUND_LOCATIONS[0])),
            "/img/bgs/lufthansa.jpg"
        );
        assert_eq!(
            normalise_manual(&format!("{}lufthansa.jpg", LEGACY_BACKGROUND_LOCATIONS[1])),
            "/img/bgs/lufthansa.jpg"
        );
        assert_eq!(
            normalise_manual("img/bgs/lufthansa.jpg"),
            "/img/bgs/lufthansa.jpg"
        );
        assert_eq!(normalise_manual("/img/bgpatt.jpg"), "/img/bgpatt.jpg");
    }

    #[test]
    fn follows_the_airline_only_for_a_premium_account() {
        assert_eq!(
            resolve_preset("DLH1234", true, false, "/img/bgpatt.jpg"),
            None
        );
        assert_eq!(
            resolve_preset("DLH1234", true, true, "/img/bgpatt.jpg"),
            Some("lufthansa".to_owned())
        );
        assert_eq!(
            resolve_preset("DLH1234", false, true, "/img/bgpatt.jpg"),
            None
        );
    }

    #[test]
    fn keeps_the_manual_preset_of_an_unknown_airline() {
        assert_eq!(
            resolve_preset("ZZZ1234", true, true, "/img/bgs/wizz.jpg"),
            Some("wizz".to_owned())
        );
        assert_eq!(
            resolve_preset("ZZZ1234", true, true, "/img/bgs/unknown.jpg"),
            None
        );
    }

    #[test]
    fn follows_the_alias_of_the_airline() {
        assert_eq!(
            resolve_preset("EAI1234", true, true, "/img/bgpatt.jpg"),
            Some("aer-lingus".to_owned())
        );
        assert_eq!(
            resolve_preset("RUK1234", true, true, "/img/bgpatt.jpg"),
            Some("ryanair".to_owned())
        );
    }

    #[test]
    fn keeps_the_fifth_background_of_british_airways() {
        assert_eq!(
            resolve_preset("BAW1234", true, true, "/img/bgs/british-airways5.jpg"),
            Some("british-airways5".to_owned())
        );
        assert_eq!(
            resolve_preset("BAW1234", true, true, "/img/bgs/british-airways3.jpg"),
            Some("british-airways3".to_owned())
        );
    }

    #[test]
    fn publishes_the_state_of_the_background() {
        let payload = background_state_payload(None);
        assert_eq!(payload["type"], "background_state");
        assert_eq!(payload["epoch"], serde_json::Value::Null);
        assert_eq!(payload["revision"], serde_json::json!(0));
        assert_eq!(payload["ready"], serde_json::json!(false));

        let state = BackgroundState {
            epoch: "abc".to_owned(),
            revision: 3,
            selection: BackgroundSelection {
                user_id: "5374".to_owned(),
                manual: "/img/bgs/wizz.jpg".to_owned(),
                sync_airline: true,
                premium: true,
                preset: Some("wizz".to_owned()),
            },
            ready: true,
        };
        let payload = background_state_payload(Some(&state));
        assert_eq!(payload["epoch"], serde_json::json!("abc"));
        assert_eq!(payload["revision"], serde_json::json!(3));
        assert_eq!(payload["userId"], serde_json::json!("5374"));
        assert_eq!(payload["preset"], serde_json::json!("wizz"));
        assert_eq!(payload["manual"], serde_json::json!("/img/bgs/wizz.jpg"));
        assert_eq!(payload["ready"], serde_json::json!(true));
    }
}
