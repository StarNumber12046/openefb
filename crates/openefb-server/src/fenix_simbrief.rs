//! The import of the plan of SimBrief into the electronic flight bag of the
//! Fenix aircraft.
//!
//! The original connector answers `POST /efbx/fenix/simbrief/apply` and
//! `POST /efbx/fenix/simbrief/import` with the same route. The route names
//! the account of SimBrief in the settings of the electronic flight bag of
//! the aircraft, asks the aircraft to apply the plan of SimBrief that the
//! connector holds and waits until the cabin of the aircraft holds the
//! booking of that plan.
//!
//! The aircraft only applies the plan when the electronic flight bag of the
//! aircraft imports it, so the original opens that electronic flight bag in
//! a hidden window of WebView2 and clicks the control of the import. The
//! port keeps that window behind the seam of `fenix_efb`.
//!
//! The source is the decompiled `WebServer.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use crate::fenix::FenixClient;
use crate::fenix_efb::{FenixEfbError, FenixEfbImporter};
use crate::sim_state::round_to_even;
use crate::simbrief::SimBriefPlan;

use super::AppState;

/// The route of the payload of the Fenix aircraft.
const FENIX_PAYLOAD_ROUTE: &str = "fenix_graphql";

/// The time that the account of SimBrief needs to settle in the aircraft.
const ACCOUNT_SETTLE_DELAY: Duration = Duration::from_millis(1500);

/// The time that the cabin of the aircraft has to hold the booking.
const READINESS_TIMEOUT: Duration = Duration::from_secs(60);

/// The time that the hidden electronic flight bag has to become ready.
const NATIVE_IMPORT_DEADLINE: Duration = Duration::from_secs(90);

/// The pause between two readings of the booking of the cabin.
const READINESS_INTERVAL: Duration = Duration::from_millis(250);

/// The time that the booking of the cabin has to stay unchanged.
const BOOKING_STABILITY: Duration = Duration::from_secs(1);

/// The moments at which the original clicks the control of the import again.
///
/// The original waits ten seconds for the first booking, then twenty-five
/// seconds for the second one and then forty-five seconds for the last one.
const RETRY_MOMENTS: [Duration; 3] = [
    Duration::from_secs(10),
    Duration::from_secs(25),
    Duration::from_secs(45),
];

/// The factor that turns pounds into kilograms.
const POUNDS_TO_KILOGRAMS: f64 = 0.45359237;

/// The response of `POST /efbx/fenix/simbrief/apply` and
/// `POST /efbx/fenix/simbrief/import`.
///
/// The original connector refuses a request that does not come from the
/// connector itself, a request for an aircraft that is not a Fenix aircraft
/// and a request without a plan of SimBrief in its cache. It then imports
/// the plan into the electronic flight bag of the aircraft and waits until
/// the cabin of the aircraft holds the booking of that plan.
pub(crate) async fn import(
    State(state): State<AppState>,
    method: Method,
    headers: axum::http::HeaderMap,
) -> Response {
    if method != Method::POST {
        return no_store(error_response(
            StatusCode::METHOD_NOT_ALLOWED,
            json!({
                "success": false,
                "error": "post_required",
            }),
        ));
    }
    if !super::aircraft_adapters::same_origin_request(&headers) {
        return no_store(error_response(
            StatusCode::FORBIDDEN,
            json!({
                "success": false,
                "error": "cross_origin_denied",
            }),
        ));
    }
    if super::fuel_api::aircraft_routes(&state).payload_route != FENIX_PAYLOAD_ROUTE {
        return no_store(error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "fenix_not_detected",
            }),
        ));
    }
    let Some(plan) = state.simbrief_cache.get() else {
        return no_store(error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "no_cached_simbrief_plan",
            }),
        ));
    };

    // The original runs one import at a time.
    let gate = Arc::clone(&state.fenix_simbrief_gate);
    let Ok(_guard) = gate.try_lock() else {
        return no_store(error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "fenix_import_in_progress",
            }),
        ));
    };

    let user = match super::simbrief::configured_user(&state) {
        Ok(user) => user,
        Err(detail) => {
            return no_store(error_response(
                StatusCode::CONFLICT,
                json!({
                    "success": false,
                    "error": "simbrief_user_not_configured",
                    "detail": detail,
                }),
            ))
        }
    };
    let cached_user = plan.user.trim();
    if cached_user.is_empty() || !cached_user.eq_ignore_ascii_case(&user) {
        return no_store(error_response(
            StatusCode::CONFLICT,
            json!({
                "success": false,
                "error": "simbrief_cache_account_mismatch",
                "detail": "Refresh the efbX SimBrief plan before importing it into Fenix.",
            }),
        ));
    }

    let Some(fenix) = state.fenix.clone() else {
        return no_store(error_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "success": false,
                "nativeAccepted": false,
                "error": "fenix_planning_apply_failed",
                "detail": "The GraphQL service of the Fenix aircraft is unavailable.",
            }),
        ));
    };

    // The original names the account of SimBrief in the settings of the
    // electronic flight bag of the aircraft before it starts the import.
    if let Err(detail) = fenix.set_simbrief_id(&user).await {
        tracing::warn!("the Fenix aircraft refused the account of SimBrief: {detail}");
        return no_store(error_response(
            StatusCode::BAD_GATEWAY,
            json!({
                "success": false,
                "nativeAccepted": false,
                "error": "fenix_planning_apply_failed",
                "detail": detail,
            }),
        ));
    }
    tracing::info!("[Fenix SimBrief] Set Fenix simbrief_id to the cached account of efbX.");
    tokio::time::sleep(ACCOUNT_SETTLE_DELAY).await;

    // The original reads the identifier of the plan and the number of its
    // passengers before it reads the booking of the cabin of the aircraft.
    let plan_id = plan_id_of(&plan);
    let expected_pax = expected_pax_of(&plan);

    // The original reads the booking of the cabin before it starts the
    // import and clears the marker of the plan when the aircraft holds a
    // booking that does not belong to the plan that it imports.
    let before = match fenix.booking_before_import().await {
        Ok(before) => before,
        Err(detail) => return no_store(planning_failure(&detail)),
    };
    let capacity = match fenix.passenger_capacity().await {
        Ok(capacity) => capacity,
        Err(detail) => return no_store(planning_failure(&detail)),
    };
    let seats_match = seats_match(&before, capacity, expected_pax);
    if before.applied_plan_id == plan_id && !seats_match {
        if let Err(detail) = fenix.clear_applied_plan().await {
            tracing::warn!("the Fenix aircraft did not clear its stale marker: {detail}");
            return no_store(planning_failure(&detail));
        }
        tracing::info!("[Fenix SimBrief] Cleared stale applied-plan marker.");
    }

    // The original imports the plan into the electronic flight bag of the
    // aircraft when the cabin does not already hold the booking of the plan.
    let importer = if before.applied_plan_id == plan_id && seats_match {
        None
    } else {
        state.fenix_efb.importer()
    };

    let outcome = match importer.clone() {
        Some(importer) => run_native_import(&state, &fenix, importer, &plan).await,
        None => apply_planning(&state, &fenix, None, &plan).await,
    };

    match outcome {
        Ok(document) => no_store(json_response(StatusCode::OK, document)),
        Err(failure) => no_store(failure.into_response()),
    }
}

/// The identifier of the plan of SimBrief.
fn plan_id_of(plan: &SimBriefPlan) -> String {
    plan.plan
        .get("params")
        .and_then(|params| params.get("request_id"))
        .map(scalar_text)
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// The number of the passengers that the original expects in the cabin.
///
/// The original casts the number of the passengers of the plan to a whole
/// number before it compares the booking of the cabin with the plan.
fn expected_pax_of(plan: &SimBriefPlan) -> i32 {
    let value = plan
        .plan
        .get("weights")
        .and_then(|weights| weights.get("pax_count_actual"))
        .or_else(|| {
            plan.plan
                .get("weights")
                .and_then(|weights| weights.get("pax_count"))
        })
        .or_else(|| {
            plan.plan
                .get("general")
                .and_then(|general| general.get("passengers"))
        })
        .and_then(read_number);
    match value {
        Some(value) if value.is_finite() => round_to_even(value, 0) as i32,
        _ => 0,
    }
}

/// Whether the booking of the cabin holds the plan of SimBrief.
///
/// The original compares the number of the seats of the cabin with the
/// capacity of the aircraft, refuses a seat that is neither booked nor
/// free and compares the number of the booked seats with the number of
/// the passengers of the plan.
fn seats_match(before: &crate::fenix::FenixBookedLoad, capacity: i32, expected_pax: i32) -> bool {
    before.booked_seats.len() == capacity as usize
        && before
            .booked_seats
            .iter()
            .all(|seat| seat == "true" || seat == "false")
        && before
            .booked_seats
            .iter()
            .filter(|seat| seat.as_str() == "true")
            .count()
            == expected_pax as usize
}

/// The expectations of the booking of the cabin of the aircraft.
struct Expectations {
    /// The identifier of the plan of SimBrief.
    plan_id: String,
    /// The number of the passengers of the plan.
    pax: i32,
    /// The amount of the cargo of the plan in kilograms.
    cargo_kg: i32,
    /// The amount of the fuel of the ramp of the plan in kilograms.
    fuel_kg: i32,
    /// The number of the seats of the cabin of the aircraft.
    capacity: i32,
}

impl Expectations {
    /// Reads the expectations of the plan of SimBrief.
    ///
    /// The original refuses a plan without an identifier, without a number
    /// of passengers or without an amount of cargo or fuel, a plan that asks
    /// for more passengers than the cabin of the aircraft holds and a plan
    /// that asks for a number of passengers that is not a whole number.
    ///
    /// The original reads the expectations after it started the import of
    /// the plan, so a plan that it refuses never reaches the cabin of the
    /// aircraft.
    async fn of(plan: &SimBriefPlan, fenix: &FenixClient) -> Result<Self, String> {
        let plan_id = plan_id_of(plan);
        if plan_id.is_empty() {
            return Err("Cached SimBrief plan is missing request_id.".to_owned());
        }

        // The original scales the weights of the plan when the pilot asked
        // for pounds.
        let units = plan
            .plan
            .get("params")
            .and_then(|params| params.get("units"))
            .map(scalar_text)
            .unwrap_or_else(|| "kgs".to_owned())
            .trim()
            .to_lowercase();
        let scale = match units.as_str() {
            "lbs" | "lb" | "pounds" => POUNDS_TO_KILOGRAMS,
            _ => 1.0,
        };

        let weights = plan.plan.get("weights");
        let pax_value = weights
            .and_then(|weights| weights.get("pax_count_actual"))
            .or_else(|| weights.and_then(|weights| weights.get("pax_count")))
            .or_else(|| {
                plan.plan
                    .get("general")
                    .and_then(|general| general.get("passengers"))
            })
            .and_then(read_number);
        let cargo_value = weights
            .and_then(|weights| weights.get("cargo"))
            .and_then(read_number);
        let fuel_value = plan
            .plan
            .get("fuel")
            .and_then(|fuel| fuel.get("plan_ramp"))
            .and_then(read_number);
        let (Some(pax_value), Some(cargo_value), Some(fuel_value)) =
            (pax_value, cargo_value, fuel_value)
        else {
            return Err(
                "SimBrief cache has missing or invalid passenger, cargo or ramp fuel values."
                    .to_owned(),
            );
        };
        if !pax_value.is_finite()
            || !cargo_value.is_finite()
            || !fuel_value.is_finite()
            || pax_value < 0.0
            || pax_value > 500.0
            || pax_value != pax_value.trunc()
            || cargo_value < 0.0
            || fuel_value < 0.0
        {
            return Err(
                "SimBrief cache has missing or invalid passenger, cargo or ramp fuel values."
                    .to_owned(),
            );
        }

        let capacity = fenix.passenger_capacity().await?;
        let pax = pax_value as i32;
        if pax > capacity {
            return Err(format!(
                "SimBrief requests {pax} passengers but Fenix reports capacity {capacity}."
            ));
        }

        Ok(Self {
            plan_id,
            pax,
            cargo_kg: round_to_even(cargo_value * scale, 0) as i32,
            fuel_kg: round_to_even(fuel_value * scale, 0) as i32,
            capacity,
        })
    }
}

/// Runs the import of the plan into the hidden electronic flight bag of the
/// aircraft.
///
/// The original opens the electronic flight bag in a hidden window of
/// WebView2, clicks the control of the import and waits for the booking of
/// the cabin. It clicks the control again when the aircraft did not apply
/// the plan within the first seconds of the import.
async fn run_native_import(
    state: &AppState,
    fenix: &FenixClient,
    importer: Arc<dyn FenixEfbImporter>,
    plan: &SimBriefPlan,
) -> Result<Value, ImportFailure> {
    let aircraft_type = match fenix.aircraft_type().await {
        Ok(aircraft_type) => aircraft_type.trim().to_uppercase(),
        Err(detail) => return Err(ImportFailure::planning(detail)),
    };
    if !matches!(aircraft_type.as_str(), "A319" | "A320" | "A321") {
        return Err(ImportFailure::planning(
            "Fenix has not reported a supported aircraft type. Retry import once the aircraft is ready.",
        ));
    }

    if let Err(error) = importer
        .start_import(&aircraft_type, NATIVE_IMPORT_DEADLINE)
        .await
    {
        // The original closes the hidden electronic flight bag when the
        // import fails as well.
        importer.finish();
        return Err(ImportFailure::from_driver(error));
    }
    tracing::info!("[Fenix SimBrief] Invoked native EFB import in hidden WebView.");

    let outcome = apply_planning(state, fenix, Some(&importer), plan).await;
    importer.finish();
    outcome
}

/// Waits until the cabin of the aircraft holds the booking of the plan.
///
/// The original reads the plan that the aircraft applied, the number of the
/// passengers that the electronic flight bag planned and the seats that the
/// aircraft booked. The booking has to hold every seat of the cabin, it has
/// to name the plan of SimBrief and it has to stay unchanged for a second.
async fn apply_planning(
    state: &AppState,
    fenix: &FenixClient,
    importer: Option<&Arc<dyn FenixEfbImporter>>,
    plan: &SimBriefPlan,
) -> Result<Value, ImportFailure> {
    let expectations = match Expectations::of(plan, fenix).await {
        Ok(expectations) => expectations,
        Err(detail) => return Err(ImportFailure::planning(detail)),
    };
    let started = Instant::now();
    let aircraft_title = state.sim_state.snapshot().title.clone();
    let mut stable_booking: Option<String> = None;
    let mut stable_since = Instant::now();
    let mut next_retry = 0_usize;
    let mut last_booked_count: i64 = -1;
    let mut last_seat_count = 0_usize;
    let mut last_native_plan = String::new();

    loop {
        if started.elapsed() >= READINESS_TIMEOUT {
            return Err(ImportFailure::planning(format!(
                "Fenix booked load did not reach the correct cabin size and remain stable within 60 seconds. Requested passengers: {}; Fenix booked: {}; seat entries: {} (expected {}); expected plan: {}; Fenix plan: '{}'. Open the Fenix EFB and complete its SimBrief import, then retry ORDER. No seating plan was replaced.",
                expectations.pax,
                last_booked_count,
                last_seat_count,
                expectations.capacity,
                expectations.plan_id,
                last_native_plan,
            )));
        }

        // The original refuses the import when the aircraft changed while it
        // waited for the booking of the cabin.
        let snapshot = state.sim_state.snapshot();
        if !snapshot.connected || snapshot.title != aircraft_title {
            return Err(ImportFailure::planning(
                "Aircraft changed while waiting for Fenix's booked load.",
            ));
        }
        // The original refuses the import when the plan of SimBrief changed
        // while it waited for the booking of the cabin.
        let cached = state.simbrief_cache.get();
        let cached_plan_id = cached
            .as_ref()
            .and_then(|plan| plan.plan.get("params"))
            .and_then(|params| params.get("request_id"))
            .map(scalar_text)
            .unwrap_or_default()
            .trim()
            .to_owned();
        if cached_plan_id != expectations.plan_id {
            return Err(ImportFailure::planning(
                "SimBrief plan changed while waiting for Fenix's booked load.",
            ));
        }

        let load = match fenix.booked_load().await {
            Ok(load) => load,
            Err(detail) => return Err(ImportFailure::planning(detail)),
        };
        last_native_plan = load.applied_plan_id.clone();
        last_seat_count = load.booked_seats.len();
        let seats_are_valid = load
            .booked_seats
            .iter()
            .all(|seat| seat == "true" || seat == "false");
        last_booked_count = if seats_are_valid {
            load.booked_seats
                .iter()
                .filter(|seat| seat.as_str() == "true")
                .count() as i64
        } else {
            -1
        };
        let cabin_matches =
            load.booked_seats.len() == expectations.capacity as usize && seats_are_valid;
        let native_pax_matches = load
            .planned_passengers
            .is_some_and(|passengers| passengers == expectations.pax as f64);
        let booking_matches = cabin_matches
            && load.applied_plan_id == expectations.plan_id
            && native_pax_matches
            && last_booked_count == expectations.pax as i64;

        // The original clicks the control of the import again when the
        // aircraft did not apply the plan of SimBrief in time.
        if let Some(importer) = importer {
            while next_retry < RETRY_MOMENTS.len() && started.elapsed() >= RETRY_MOMENTS[next_retry]
            {
                next_retry += 1;
                if load.applied_plan_id != expectations.plan_id {
                    if let Err(error) = importer.retry_import().await {
                        return Err(ImportFailure::from_driver(error));
                    }
                    tracing::info!(
                        "[Fenix SimBrief] Native import retry at {}s.",
                        RETRY_MOMENTS[next_retry - 1].as_secs()
                    );
                }
            }
        }

        let current_booking = load.booked_seats.join(",");
        if !booking_matches {
            stable_booking = None;
        } else if stable_booking.as_deref() != Some(current_booking.as_str()) {
            stable_booking = Some(current_booking);
            stable_since = Instant::now();
        }
        if booking_matches && stable_since.elapsed() >= BOOKING_STABILITY {
            break;
        }

        tokio::time::sleep(READINESS_INTERVAL).await;
    }

    // The original refuses the import when the plan or the aircraft changed
    // while it read the booking of the cabin.
    let snapshot = state.sim_state.snapshot();
    if !snapshot.connected || snapshot.title != aircraft_title {
        return Err(ImportFailure::planning(
            "Flight or aircraft changed while reading Fenix's booked load.",
        ));
    }
    let cached = state.simbrief_cache.get();
    let cached_plan_id = cached
        .as_ref()
        .and_then(|plan| plan.plan.get("params"))
        .and_then(|params| params.get("request_id"))
        .map(scalar_text)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if cached_plan_id != expectations.plan_id {
        return Err(ImportFailure::planning(
            "Flight or aircraft changed while reading Fenix's booked load.",
        ));
    }

    Ok(json!({
        "success": true,
        "accepted": true,
        "completed": true,
        "mode": "fenix_v3_native_verified",
        "requestId": expectations.plan_id,
        "pax": expectations.pax,
        "cargoKg": expectations.cargo_kg,
        "fuelKg": expectations.fuel_kg,
        "verified": true,
    }))
}

/// The failure of the import of the plan of SimBrief.
enum ImportFailure {
    /// The import did not finish before its deadline.
    Timeout,
    /// The import failed and the original names the reason.
    Planning(String),
}

impl ImportFailure {
    /// A failure of the planning of the aircraft.
    fn planning(detail: impl Into<String>) -> Self {
        Self::Planning(detail.into())
    }

    /// A failure of the hidden electronic flight bag.
    fn from_driver(error: FenixEfbError) -> Self {
        if error.timed_out {
            Self::Timeout
        } else {
            Self::Planning(error.detail)
        }
    }

    /// The answer of the connector.
    fn into_response(self) -> Response {
        match self {
            Self::Timeout => error_response(
                StatusCode::GATEWAY_TIMEOUT,
                json!({
                    "success": false,
                    "nativeAccepted": false,
                    "error": "fenix_import_timeout",
                }),
            ),
            Self::Planning(detail) => error_response(
                StatusCode::BAD_GATEWAY,
                json!({
                    "success": false,
                    "nativeAccepted": false,
                    "error": "fenix_planning_apply_failed",
                    "detail": detail,
                }),
            ),
        }
    }
}

/// The answer of a failure of the planning of the aircraft.
fn planning_failure(detail: &str) -> Response {
    error_response(
        StatusCode::BAD_GATEWAY,
        json!({
            "success": false,
            "nativeAccepted": false,
            "error": "fenix_planning_apply_failed",
            "detail": detail,
        }),
    )
}

/// The text of a value of the document of SimBrief.
fn scalar_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        Value::Bool(flag) => {
            if *flag {
                "True".to_owned()
            } else {
                "False".to_owned()
            }
        }
        other => other.to_string(),
    }
}

/// Reads a number of the document of SimBrief.
///
/// The original reads the numbers with the invariant culture, so a number
/// keeps its value and a text that holds a number is read as one.
fn read_number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse::<f64>().ok(),
        _ => None,
    }
}

/// A JSON response with a status code.
fn json_response(status: StatusCode, value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// A JSON response that names a failure.
fn error_response(status: StatusCode, value: Value) -> Response {
    json_response(status, value)
}

/// Keeps the answer of the route out of the caches.
fn no_store(mut response: Response) -> Response {
    let headers = response.headers_mut();
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

#[cfg(test)]
mod tests {
    use super::{expected_pax_of, plan_id_of, read_number, scalar_text, seats_match};
    use crate::fenix::FenixBookedLoad;
    use serde_json::json;

    #[test]
    fn reads_the_text_of_a_value() {
        assert_eq!(scalar_text(&json!("plan")), "plan");
        assert_eq!(scalar_text(&json!(42)), "42");
        assert_eq!(scalar_text(&json!(true)), "True");
        assert_eq!(scalar_text(&serde_json::Value::Null), "");
    }

    #[test]
    fn reads_a_number_of_the_plan() {
        assert_eq!(read_number(&json!(180)), Some(180.0));
        assert_eq!(read_number(&json!("180.5")), Some(180.5));
        assert_eq!(read_number(&json!("many")), None);
    }

    /// A plan of SimBrief with four passengers.
    fn plan() -> crate::simbrief::SimBriefPlan {
        crate::simbrief::SimBriefPlan {
            plan: json!({
                "params": { "request_id": "plan-42", "units": "kgs" },
                "weights": { "pax_count_actual": 4, "cargo": 1200 },
                "fuel": { "plan_ramp": 9500 },
            }),
            xml: String::new(),
            user: "pilot".to_owned(),
            fetched_at: String::new(),
            request_id: Some("plan-42".to_owned()),
        }
    }

    #[test]
    fn reads_the_identifier_and_the_passengers_of_the_plan() {
        let plan = plan();
        assert_eq!(plan_id_of(&plan), "plan-42");
        assert_eq!(expected_pax_of(&plan), 4);
    }

    #[test]
    fn compares_the_booking_of_the_cabin_with_the_plan() {
        let booked = FenixBookedLoad {
            applied_plan_id: "plan-42".to_owned(),
            planned_passengers: Some(4.0),
            booked_seats: vec![
                "true".to_owned(),
                "true".to_owned(),
                "true".to_owned(),
                "true".to_owned(),
            ],
        };
        assert!(seats_match(&booked, 4, 4));
        assert!(!seats_match(&booked, 5, 4));
        assert!(!seats_match(&booked, 4, 3));

        let invalid = FenixBookedLoad {
            applied_plan_id: "plan-42".to_owned(),
            planned_passengers: Some(4.0),
            booked_seats: vec!["true".to_owned(), "maybe".to_owned()],
        };
        assert!(!seats_match(&invalid, 2, 1));
    }
}
