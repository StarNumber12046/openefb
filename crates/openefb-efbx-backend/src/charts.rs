//! The charts of the account.
//!
//! Replicates the service of efbX that holds the charts of the account:
//!
//! - `GET /charts/getCharts.php?endpoint=<endpoint>`
//!
//! The charts are the last family of the efbx.io API to be implemented,
//! because the client of the charts needs the whole pipeline of the archives:
//! the list of the charts, the files of the charts and the cache of the
//! files. The route exists so that the client app can already point at this
//! backend, but it reports that the charts are not available yet.

use axum::{
    extract::{RawQuery, State},
    http::StatusCode,
    response::Response,
};
use serde_json::json;
use std::sync::Arc;

use super::{json_response, query_value, AppState};

/// The endpoints of the charts that the original accepts.
const CHART_ENDPOINTS: [&str; 7] = [
    "listCharts",
    "airportCharts",
    "chartFile",
    "file",
    "manualChapters",
    "manualPages",
    "manualFile",
];

/// Handles `GET /charts/getCharts.php`.
///
/// The request names the endpoint of the charts that the client asks for.
pub(crate) async fn get_charts(
    State(_state): State<Arc<AppState>>,
    RawQuery(query): RawQuery,
) -> Response {
    let endpoint = query_value(query.as_deref(), "endpoint").unwrap_or_default();
    if !CHART_ENDPOINTS.contains(&endpoint.as_str()) {
        return chart_error(
            StatusCode::BAD_REQUEST,
            "invalid",
            "Invalid endpoint",
        );
    }

    chart_error(
        StatusCode::SERVICE_UNAVAILABLE,
        "error",
        "The charts are not available yet",
    )
}

/// The failure of the service of the charts.
///
/// The original answers the failure of the charts with the fields `status` and
/// `error`.
fn chart_error(status: StatusCode, state: &str, error: &str) -> Response {
    json_response(status, json!({ "status": state, "error": error }))
}

#[cfg(test)]
mod tests {
    use super::CHART_ENDPOINTS;

    #[test]
    fn accepts_the_endpoints_that_the_original_accepts() {
        assert!(CHART_ENDPOINTS.contains(&"listCharts"));
        assert!(CHART_ENDPOINTS.contains(&"chartFile"));
        assert!(!CHART_ENDPOINTS.contains(&"unknown"));
    }
}
