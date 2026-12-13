//! The installer coordination of the connector.
//!
//! The original connector answers two routes of the application store that
//! do not need the backend of efbX:
//!
//! - `GET /efbx/apps/install/status` reports the state of the installation
//!   that the connector runs.
//! - `GET /efbx/apps/install/bin` serves the encrypted `app.bin` of an
//!   installed application from the frontend tree.
//!
//! The routes that download a package, install it and write the install
//! record to the backend of efbX are not ported yet. The state of the
//! installation therefore stays at its defaults until the backend of the
//! origin replacement is in place.
//!
//! The source is the decompiled `WebServer.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The state of the installation of an application.
///
/// The original keeps the state in the static fields of the connector and
/// publishes it on `GET /efbx/apps/install/status`.
#[derive(Debug, Clone, Default)]
pub(crate) struct InstallState {
    /// Whether an installation is running.
    pub active: bool,
    /// The folder of the application that is installed.
    pub folder_name: String,
    /// The identifier of the package in the repository.
    pub repo_id: String,
    /// The progress of the installation in percent.
    pub percent: i64,
    /// The stage of the installation.
    pub stage: String,
    /// Whether the last installation succeeded.
    pub succeeded: bool,
    /// The error of the last installation.
    pub error: String,
    /// Whether the installation fell back to the entitlement of the account.
    pub premium_fallback: bool,
    /// Whether the archive of the last installation is ready.
    pub bin_ready: bool,
}

impl InstallState {
    /// The answer of the original connector.
    ///
    /// The original names the fields in PascalCase.
    fn payload(&self) -> Value {
        json!({
            "Active": self.active,
            "FolderName": self.folder_name,
            "RepoId": self.repo_id,
            "Percent": self.percent,
            "Stage": self.stage,
            "Succeeded": self.succeeded,
            "Error": self.error,
            "PremiumFallback": self.premium_fallback,
            "BinReady": self.bin_ready
        })
    }
}

/// The state of the installation that the connector shares.
pub(crate) type SharedInstallState = Arc<RwLock<InstallState>>;

/// The response of `GET /efbx/apps/install/status`.
pub(crate) async fn install_status(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/apps/install/status");
    }

    let status = state
        .install_state
        .read()
        .map(|status| status.clone())
        .unwrap_or_default();

    let body = serde_json::to_vec(&status.payload()).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// The response of `GET /efbx/apps/install/bin`.
pub(crate) async fn install_bin(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/apps/install/bin");
    }

    let folder_name = query_parameter(query, "folderName").trim().to_owned();
    if folder_name.is_empty() {
        return text_error(StatusCode::BAD_REQUEST, "Missing folderName");
    }
    if !is_valid_folder_name(&folder_name) {
        return text_error(StatusCode::BAD_REQUEST, "Invalid folderName");
    }

    let Some(frontend_root) = state.frontend_root.as_ref() else {
        return text_error(
            StatusCode::NOT_FOUND,
            &format!("app.bin not found for {folder_name}"),
        );
    };

    let root = match frontend_root.canonicalize() {
        Ok(root) => root,
        Err(_) => {
            return text_error(
                StatusCode::NOT_FOUND,
                &format!("app.bin not found for {folder_name}"),
            )
        }
    };
    let candidate = root.join(&folder_name).join("app.bin");
    let resolved = match candidate.canonicalize() {
        Ok(resolved) => resolved,
        Err(_) => {
            return text_error(
                StatusCode::NOT_FOUND,
                &format!("app.bin not found for {folder_name}"),
            )
        }
    };
    if !resolved.starts_with(&root) {
        return text_error(StatusCode::BAD_REQUEST, "Invalid app.bin path");
    }

    match tokio::fs::read(&resolved).await {
        Ok(bytes) => {
            let mut response = Response::new(Body::from(bytes));
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/octet-stream"),
            );
            response
        }
        Err(_) => text_error(
            StatusCode::NOT_FOUND,
            &format!("app.bin not found for {folder_name}"),
        ),
    }
}

/// Whether the folder name is the name of a folder and not a path.
///
/// The original accepts the name of a file only and refuses the characters
/// that Windows does not allow in the name of a file. The names `.` and `..`
/// pass the check of the original, because Windows accepts them as the name
/// of a file. The route answers them with the error of the path.
fn is_valid_folder_name(value: &str) -> bool {
    if value.is_empty() {
        return false;
    }
    if value.contains('/') || value.contains('\\') {
        return false;
    }
    !value.chars().any(|character| {
        character.is_control() || matches!(character, '<' | '>' | ':' | '"' | '|' | '?' | '*')
    })
}

/// The value of a query parameter.
fn query_parameter(query: Option<&str>, name: &str) -> String {
    let Some(query) = query else {
        return String::new();
    };
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key.eq_ignore_ascii_case(name) {
            return super::percent_decode(value);
        }
    }
    String::new()
}

/// The text answer of the original connector.
///
/// The original writes the errors of this route as plain text.
fn text_error(status: StatusCode, message: &str) -> Response {
    let mut response = Response::new(Body::from(message.to_owned()));
    *response.status_mut() = status;
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

#[cfg(test)]
mod tests {
    use super::{is_valid_folder_name, query_parameter};

    #[test]
    fn accepts_the_name_of_a_folder() {
        assert!(is_valid_folder_name("eBrief"));
        assert!(is_valid_folder_name("navigraph"));
    }

    #[test]
    fn refuses_a_path_or_an_invalid_name() {
        assert!(!is_valid_folder_name(""));
        assert!(!is_valid_folder_name("../efbFiles"));
        assert!(!is_valid_folder_name("folder/name"));
        assert!(!is_valid_folder_name("folder\\name"));
        assert!(!is_valid_folder_name("C:"));
        assert!(!is_valid_folder_name("na*me"));
    }

    #[test]
    fn accepts_the_names_that_windows_accepts() {
        // The original only compares the name with the file name of the
        // path, so `.` and `..` reach the check of the path.
        assert!(is_valid_folder_name("."));
        assert!(is_valid_folder_name(".."));
    }

    #[test]
    fn reads_a_query_parameter() {
        assert_eq!(
            query_parameter(Some("folderName=eBrief"), "folderName"),
            "eBrief"
        );
        assert_eq!(
            query_parameter(Some("other=1&folderName=e%20Brief"), "folderName"),
            "e Brief"
        );
        assert_eq!(query_parameter(Some("other=1"), "folderName"), "");
        assert_eq!(query_parameter(None, "folderName"), "");
    }
}
