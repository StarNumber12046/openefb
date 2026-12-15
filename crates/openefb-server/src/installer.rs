//! The installer coordination of the connector.
//!
//! The original connector answers the routes of the application store that
//! do not need the backend of efbX:
//!
//! - `GET /efbx/apps/install/status` reports the state of the installation
//!   that the connector runs.
//! - `GET /efbx/apps/install/bin` serves the encrypted `app.bin` of an
//!   installed application from the frontend tree.
//!
//! The port also answers the routes that install and remove an application:
//!
//! - `POST /efbx/apps/install` starts the installation of a package of the
//!   repository of efbX.
//! - `POST /efbx/apps/onboarding/install` installs an application of the
//!   onboarding of the account.
//! - `POST /efbx/apps/uninstall` removes an installed application.
//! - `GET /efbx/admin/installstream` reads the stream of the installation.
//! - `POST /efbx/admin/installstream` writes the stream of the installation.
//! - `GET /efbx/apps/stream` publishes the stream of the repository that the
//!   account may use.
//!
//! The download of a package and the records of the installation live in
//! the backend of efbX. Their addresses are configurable and the port has
//! no address of its own: a missing address disables the parts that need it.
//!
//! The source is the decompiled `WebServer.cs` and `Program.cs` of
//! `efbPro_Connector` under `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::sync::{Arc, RwLock};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The largest body that the routes of the installer accept.
const MAX_BODY_BYTES: usize = 64 * 1024;

/// The folder of the application that the retired RouteManual Lite used.
const RETIRED_ROUTE_MANUAL_LITE_FOLDER: &str = "routemanuallite";

/// The identifier of the retired RouteManual Lite.
const RETIRED_ROUTE_MANUAL_LITE_REPO: &str = "RMLITE";

/// The folder of the RouteManual of Navigraph.
const ROUTE_MANUAL_FOLDER: &str = "routemanual";

/// The identifier of the RouteManual of Navigraph.
const ROUTE_MANUAL_REPO: &str = "WGE2Y4D";

/// The reason that the port cannot write the record of an uninstall.
const CLOUD_UNINSTALL_RECORD_UNAVAILABLE: &str =
    "The application was removed locally; the service of efbX for the record of the uninstall is not configured.";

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

/// The response of `POST /efbx/apps/install`.
///
/// The original answers the same way for the installation of an application
/// and for the installation of an application of the onboarding. The
/// installation of the onboarding keeps the identifier of the application in
/// a journal, until the backend of efbX has remembered it.
pub(crate) async fn install_app(
    State(state): State<AppState>,
    method: Method,
    request: Request,
    onboarding: bool,
) -> Response {
    let path = if onboarding {
        "/efbx/apps/onboarding/install"
    } else {
        "/efbx/apps/install"
    };
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint(path);
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return install_failed_to_start("the body of the request could not be read"),
    };
    let payload = match parse_app_request(&body, install_failed_to_start) {
        Ok(payload) => payload,
        Err(response) => return response,
    };

    // The original refuses the installation of the RouteManual of Navigraph
    // without the entitlement of the account.
    if is_route_manual(&payload.folder_name) || is_route_manual_repo(&payload.repo_id) {
        let refused =
            if is_route_manual(&payload.folder_name) && is_route_manual_repo(&payload.repo_id) {
                !route_manual_allowed(&state)
            } else {
                true
            };
        if refused {
            return json_response(
                StatusCode::FORBIDDEN,
                json!({
                    "success": false,
                    "error": "premium_apps_required"
                }),
            );
        }
    }

    // The original refuses the installation of the retired RouteManual Lite.
    if payload
        .repo_id
        .eq_ignore_ascii_case(RETIRED_ROUTE_MANUAL_LITE_REPO)
        || payload
            .folder_name
            .eq_ignore_ascii_case(RETIRED_ROUTE_MANUAL_LITE_FOLDER)
    {
        return json_response(
            StatusCode::GONE,
            json!({
                "success": false,
                "error": "routemanual_lite_retired"
            }),
        );
    }

    // The installation of the onboarding needs a verified session of the
    // account and a stream that the account may use.
    let stream = if onboarding {
        match onboarding_stream(&state) {
            Ok(stream) => stream,
            Err(detail) => return install_failed_to_start(&detail),
        }
    } else {
        String::new()
    };

    // The original refuses a second installation while the first one runs.
    // It reads the state and writes it under the same lock, so the port keeps
    // the check and the reset of the state in one lock as well.
    let install_state = Arc::clone(&state.install_state);
    {
        let Ok(mut status) = install_state.write() else {
            return install_failed_to_start("the state of the installation is not available");
        };
        if status.active {
            return text_error(
                StatusCode::CONFLICT,
                "Another install is already in progress",
            );
        }
        status.active = true;
        status.folder_name = payload.folder_name.clone();
        status.repo_id = payload.repo_id.clone();
        status.percent = 0;
        status.stage = "Starting".to_owned();
        status.succeeded = false;
        status.error = String::new();
        status.premium_fallback = false;
        status.bin_ready = false;
    }

    let worker = state.clone();
    tokio::spawn(async move {
        run_install(worker, payload, stream, onboarding, install_state).await;
    });

    json_response(StatusCode::ACCEPTED, json!({ "started": true }))
}

/// Runs the installation of an application in the background.
///
/// The original downloads the package of the repository, extracts it in the
/// folder of the application, writes the record of the installation to the
/// backend of efbX and validates the installed applications.
async fn run_install(
    state: AppState,
    payload: AppRequest,
    stream: String,
    onboarding: bool,
    install_state: SharedInstallState,
) {
    let folder_name = payload.folder_name.clone();
    let repo_id = payload.repo_id.clone();

    set_install_progress(&install_state, 10, "Downloading Package");

    let Some(root) = state.frontend_root.clone() else {
        finish_install_failed(
            &install_state,
            "The folder of the applications is not available.".to_owned(),
        );
        return;
    };

    let Some(token) = state.social_access_token() else {
        finish_install_failed(
            &install_state,
            "Cannot update cloud app install record because no access token is available."
                .to_owned(),
        );
        return;
    };

    let stream = if onboarding {
        stream
    } else {
        match state.app_stream().await {
            Some(stream) => stream,
            None => {
                finish_install_failed(
                    &install_state,
                    "Cannot resolve app stream without machine identity.".to_owned(),
                );
                return;
            }
        }
    };

    let repository = Arc::clone(&state.app_repository);
    let progress_state = Arc::clone(&install_state);
    let result = repository
        .download_package(
            &repo_id,
            &folder_name,
            &root,
            &stream,
            &token,
            &move |percent, stage| {
                set_install_progress(&progress_state, percent, stage);
            },
        )
        .await;
    if let Err(error) = result {
        finish_install_failed(&install_state, error.message().to_owned());
        return;
    }

    // The original refreshes the cache of the application and refuses an
    // installation that does not carry the `app.bin` of the application.
    set_install_progress(&install_state, 80, "Refreshing cache");
    state.archives.invalidate(&folder_name);
    if !root.join(&folder_name).join("app.bin").is_file() {
        finish_install_failed(
            &install_state,
            "Installed, but app.bin not found after install".to_owned(),
        );
        return;
    }

    if !onboarding {
        set_install_progress(&install_state, 90, "Updating cloud install record");
        if let Err(error) = repository
            .post_install_record(&repo_id, &stream, &token)
            .await
        {
            finish_install_failed(&install_state, error);
            return;
        }
        set_install_progress(&install_state, 94, "Validating installed apps");
        state.refresh_app_catalogue().await.ok();
    }

    state.archives.invalidate(&folder_name);
    set_install_progress(&install_state, 97, "Preparing app cache");

    if onboarding {
        if let Err(error) = state.app_store.queue_onboarding(&repo_id, &folder_name) {
            finish_install_failed(&install_state, error);
            return;
        }
    }

    let Ok(mut status) = install_state.write() else {
        return;
    };
    status.percent = 100;
    status.stage = "Complete".to_owned();
    status.succeeded = true;
    status.error = String::new();
    status.bin_ready = true;
    status.active = false;
}

/// Ends an installation that failed.
fn finish_install_failed(install_state: &SharedInstallState, error: String) {
    let Ok(mut status) = install_state.write() else {
        return;
    };
    status.error = error;
    status.stage = "Failed".to_owned();
    status.succeeded = false;
    status.active = false;
}

/// The stream that the installation of the onboarding may use.
///
/// The original accepts only a verified session of the account and only a
/// stream that the account may use.
fn onboarding_stream(state: &AppState) -> Result<String, String> {
    let Some(session) = state.verified_account_session() else {
        return Err("No verified onboarding session.".to_owned());
    };
    if session.user_id.trim().is_empty() {
        return Err("No verified onboarding session.".to_owned());
    }
    let Some(stream) = state.app_store_stream() else {
        return Err("No verified onboarding session.".to_owned());
    };
    if !matches!(stream.as_str(), "public" | "alpha" | "beta" | "dev") {
        return Err("No verified onboarding session.".to_owned());
    }
    Ok(stream)
}

/// The response of `POST /efbx/apps/uninstall`.
pub(crate) async fn uninstall_app(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/apps/uninstall");
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => return uninstall_failed("the body of the request could not be read"),
    };
    let payload = match parse_app_request(&body, uninstall_failed) {
        Ok(payload) => payload,
        Err(response) => return response,
    };

    // The original requires a signed-in account before it removes an
    // application, because it writes the record of the uninstall to the
    // backend of efbX.
    let Some(session) = state.verified_account_session() else {
        return text_error(
            StatusCode::UNAUTHORIZED,
            "No authenticated efbX access token is available",
        );
    };
    if session.access_token.trim().is_empty() {
        return text_error(
            StatusCode::UNAUTHORIZED,
            "No authenticated efbX access token is available",
        );
    }

    // The original joins the name of the folder with the folder of the
    // applications and removes the result. The port refuses a name that is a
    // path, so that the removal cannot leave the tree of the frontend.
    if !is_removable_folder_name(&payload.folder_name) {
        return text_error(StatusCode::BAD_REQUEST, "Invalid folderName");
    }

    if let Some(frontend_root) = state.frontend_root.as_ref() {
        let folder = frontend_root.join(&payload.folder_name);
        match tokio::fs::remove_dir_all(&folder).await {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return uninstall_failed(&error.to_string()),
        }
    }
    state.archives.invalidate(&payload.folder_name);
    state.refresh_local_app_catalogue().await;

    // The original writes the record of the uninstall to the backend of efbX
    // and refreshes the catalogue of the account afterwards.
    let Some(stream) = state.app_stream().await else {
        return uninstall_failed(&format!(
            "Cannot update cloud app uninstall record because the app stream is unavailable. {CLOUD_UNINSTALL_RECORD_UNAVAILABLE}"
        ));
    };
    match state
        .app_repository
        .post_uninstall_record(&payload.repo_id, &stream, &session.access_token)
        .await
    {
        Ok(user_id) => {
            state.refresh_app_catalogue().await.ok();
            tracing::debug!(user_id, repo_id = %payload.repo_id, "the cloud record of the removal was written");
        }
        Err(error) => {
            return uninstall_failed(&format!("{error} {CLOUD_UNINSTALL_RECORD_UNAVAILABLE}"));
        }
    }

    json_response(StatusCode::OK, json!({ "uninstalled": true }))
}

/// The response of `GET /efbx/apps/stream`.
///
/// The original resolves the stream of the repository of the account and
/// publishes it to the frontend. The answer is never cached.
pub(crate) async fn apps_stream(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/apps/stream");
    }

    let mut response = match state.app_stream().await {
        Some(stream) => json_response(StatusCode::OK, json!({ "success": true, "stream": stream })),
        None => json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "success": false, "error": "app_stream_unavailable" }),
        ),
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The response of `GET /efbx/admin/installstream`.
///
/// The original reads the identifier of the account from the query of the
/// request, refuses the request without it and forwards the answer of the
/// backend of efbX.
pub(crate) async fn install_stream_get(
    State(state): State<AppState>,
    method: Method,
    query: Option<&str>,
) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/admin/installstream");
    }

    // The original reads the identifier of the account from the query of the
    // request and refuses the request without it.
    let user_id = query_parameter(query, "userID").trim().to_owned();
    if user_id.parse::<i32>().is_err() {
        return json_response(
            StatusCode::UNAUTHORIZED,
            json!({
                "success": false,
                "error": "missing_userID"
            }),
        );
    }

    let machine = state.device_identity_string();
    let mut response = match state
        .app_repository
        .get_install_stream(user_id.parse::<i64>().unwrap_or_default(), &machine)
        .await
    {
        Ok((status, bytes)) => {
            let mut response = Response::new(Body::from(bytes));
            *response.status_mut() = status;
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            response
        }
        Err(error) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": "install_stream_get_failed",
                "detail": error
            }),
        ),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

/// The response of `POST /efbx/admin/installstream`.
///
/// The original writes the stream of the installation of the account to the
/// backend of efbX.
pub(crate) async fn install_stream_post(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/admin/installstream");
    }

    let body = match axum::body::to_bytes(request.into_body(), MAX_BODY_BYTES).await {
        Ok(body) => body,
        Err(_) => {
            return text_error(
                StatusCode::BAD_REQUEST,
                "Missing or invalid userID or stream",
            )
        }
    };
    let document = serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null);
    let user_id = string_value(document.get("userID")).unwrap_or_default();
    let stream = string_value(document.get("stream")).unwrap_or_default();
    if user_id.trim().parse::<i32>().is_err() || stream.trim().is_empty() {
        return text_error(
            StatusCode::BAD_REQUEST,
            "Missing or invalid userID or stream",
        );
    }
    if !is_valid_stream(&stream.trim().to_ascii_lowercase()) {
        return text_error(StatusCode::BAD_REQUEST, "Invalid stream");
    }

    let machine = state.device_identity_string();
    match state
        .app_repository
        .post_install_stream(
            user_id.trim().parse::<i64>().unwrap_or_default(),
            stream.trim().to_ascii_lowercase().as_str(),
            &machine,
        )
        .await
    {
        Ok(()) => json_response(
            StatusCode::OK,
            json!({ "updated": true, "stream": stream.trim().to_ascii_lowercase() }),
        ),
        Err(error) => text_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("Install stream update failed: {error}"),
        ),
    }
}

/// The folder and the identifier of the package that a request names.
#[derive(Debug, Clone)]
struct AppRequest {
    folder_name: String,
    repo_id: String,
}

/// The failure of a field of the body of a request.
enum FieldError {
    /// The field is missing or empty.
    Missing,
    /// The field carries a value that is not a text.
    NotAText,
}

/// Reads the folder and the identifier of the package that a request names.
///
/// The original reads a dictionary of texts. A document that is not such a
/// dictionary fails the request with the error of the route, and a document
/// without the folder or the identifier of the package fails it with the
/// message of the original.
fn parse_app_request(body: &[u8], failure: fn(&str) -> Response) -> Result<AppRequest, Response> {
    let text = std::str::from_utf8(body).unwrap_or("");
    if text.trim().is_empty() {
        return Err(missing_app_payload());
    }
    let Ok(document) = serde_json::from_str::<Value>(text) else {
        return Err(failure("the body is not a JSON document"));
    };
    let Some(object) = document.as_object() else {
        if document.is_null() {
            return Err(missing_app_payload());
        }
        return Err(failure("the body is not a JSON document with fields"));
    };

    let folder_name = string_field(object, "folderName");
    let repo_id = string_field(object, "repoId");
    match (folder_name, repo_id) {
        (Ok(folder_name), Ok(repo_id)) => Ok(AppRequest {
            folder_name,
            repo_id,
        }),
        (Err(FieldError::NotAText), _) | (_, Err(FieldError::NotAText)) => {
            Err(failure("the body carries a field that is not a text"))
        }
        _ => Err(missing_app_payload()),
    }
}

/// Reads a field of the body of a request.
///
/// The original reads a dictionary of texts, so a number or a boolean of the
/// document becomes the text of its value. A document or an array cannot
/// become a text and fails the request with the error of the route.
fn string_field(object: &serde_json::Map<String, Value>, name: &str) -> Result<String, FieldError> {
    match object.get(name) {
        None | Some(Value::Null) => Err(FieldError::Missing),
        Some(value) => {
            let Some(text) = string_value(Some(value)) else {
                return Err(FieldError::NotAText);
            };
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Err(FieldError::Missing)
            } else {
                Ok(trimmed.to_owned())
            }
        }
    }
}

/// The text of a value of a document.
///
/// The original reads a dictionary of texts, so a number and a boolean become
/// the text of their value and a document or an array cannot become a text.
fn string_value(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(if *flag { "True" } else { "False" }.to_owned()),
        _ => None,
    }
}

/// The answer of the original connector when the body of the request does not
/// name the application.
fn missing_app_payload() -> Response {
    text_error(
        StatusCode::BAD_REQUEST,
        "Missing or invalid folderName or repoId",
    )
}

/// The answer of the original connector when the installation does not start.
fn install_failed_to_start(detail: &str) -> Response {
    text_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        &format!("Install failed to start: {detail}"),
    )
}

/// The answer of the original connector when the removal fails.
fn uninstall_failed(detail: &str) -> Response {
    text_error(
        StatusCode::INTERNAL_SERVER_ERROR,
        &format!("Uninstall failed: {detail}"),
    )
}

/// Whether the name of the folder belongs to the RouteManual of Navigraph.
fn is_route_manual(folder_name: &str) -> bool {
    folder_name.eq_ignore_ascii_case(ROUTE_MANUAL_FOLDER)
}

/// Whether the identifier of the package belongs to the RouteManual of
/// Navigraph.
fn is_route_manual_repo(repo_id: &str) -> bool {
    repo_id.eq_ignore_ascii_case(ROUTE_MANUAL_REPO)
}

/// Whether the account may install the RouteManual of Navigraph.
///
/// The original verifies the entitlement of the account with the backend of
/// efbX before it installs the RouteManual. The port uses the entitlement of
/// the verified session, because the backend of the origin replacement is
/// not reachable yet.
fn route_manual_allowed(state: &AppState) -> bool {
    state
        .verified_account_session()
        .is_some_and(|session| session.premium)
}

/// Whether the name of the stream of the installation is valid.
///
/// The original accepts the letters, the digits, the underline and the dash
/// of a name of at most 32 characters.
fn is_valid_stream(stream: &str) -> bool {
    !stream.is_empty()
        && stream.len() <= 32
        && stream.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_' || byte == b'-'
        })
}

/// Publishes the progress of the installation.
fn set_install_progress(install_state: &SharedInstallState, percent: i64, stage: &str) {
    let Ok(mut status) = install_state.write() else {
        return;
    };
    status.percent = percent;
    status.stage = stage.to_owned();
}

/// A JSON answer with the content type of the original connector.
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

/// Whether the folder name is the name of a folder and not a path.
///
/// The original joins the name of the folder with the folder of the
/// applications and removes the result. The port refuses the names `.` and
/// `..`, so that the removal cannot leave the tree of the frontend.
fn is_removable_folder_name(value: &str) -> bool {
    is_valid_folder_name(value) && value != "." && value != ".."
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
    use super::{
        is_valid_folder_name, is_valid_stream, parse_app_request, query_parameter, string_value,
    };
    use serde_json::json;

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

    #[test]
    fn accepts_the_names_of_a_stream() {
        // The original accepts the letters, the digits, the underline and the
        // dash of a name of at most 32 characters.
        assert!(is_valid_stream("public"));
        assert!(is_valid_stream("beta-1"));
        assert!(is_valid_stream("a_b-c9"));
        assert!(!is_valid_stream(""));
        assert!(!is_valid_stream("Public"));
        assert!(!is_valid_stream("public stream"));
        assert!(!is_valid_stream("public/beta"));
        assert!(!is_valid_stream(&"a".repeat(33)));
        assert!(is_valid_stream(&"a".repeat(32)));
    }

    #[test]
    fn reads_the_text_of_a_value() {
        // The original reads a dictionary of texts, so a number and a boolean
        // become the text of their value.
        assert_eq!(
            string_value(Some(&json!("eBrief"))),
            Some("eBrief".to_owned())
        );
        assert_eq!(string_value(Some(&json!(42))), Some("42".to_owned()));
        assert_eq!(string_value(Some(&json!(true))), Some("True".to_owned()));
        assert_eq!(string_value(Some(&json!(null))), None);
        assert_eq!(string_value(Some(&json!({"a": 1}))), None);
        assert_eq!(string_value(Some(&json!([1]))), None);
        assert_eq!(string_value(None), None);
    }

    #[test]
    fn reads_the_application_of_a_request() {
        let payload =
            parse_app_request(br#"{"folderName":"eBrief","repoId":"EBRIEF"}"#, |detail| {
                panic!("the request failed: {detail}")
            })
            .expect("the application of the request");
        assert_eq!(payload.folder_name, "eBrief");
        assert_eq!(payload.repo_id, "EBRIEF");
    }

    #[test]
    fn refuses_a_request_without_an_application() {
        let response = parse_app_request(br#"{"folderName":"eBrief"}"#, |detail| {
            super::install_failed_to_start(detail)
        })
        .expect_err("the request without the identifier of the package");
        assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
    }
}
