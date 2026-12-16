//! The administrative routes of the connector of efbX.
//!
//! The original connector answers a small cluster of routes that the
//! frontend of efbX and the launcher of efbX use:
//!
//! - `GET /efbx/admin/ipv4` and `GET /efbx/admin/localips` publish the IPv4
//!   addresses of the machine, so that another device of the same network
//!   can reach the connector.
//! - `GET /efbx/admin/sessionid` publishes the identifier of the session of
//!   the connector.
//! - `GET /efbx/admin/killgui` closes the window of efbX while the connector
//!   keeps running.
//! - `GET /efbx/user/logout` and `POST /efbx/auth/retry` start the
//!   application of efbX again.
//! - `POST /efbx/settings/createuser` adds an account to the settings of the
//!   installation.
//! - `GET /efbx/image/get` publishes the custom background of the pilot.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{json, Value};

use super::local_ipv4::{local_ipv4_items, preferred_ipv4};
use super::settings_file::SettingsFile;
use super::AppState;

/// The port that the connector of efbX listens on.
///
/// The original publishes the address of the machine with this port, so that
/// another device of the network can reach the frontend of efbX.
const CONNECTOR_PORT: u16 = super::CONNECTOR_PORT;

/// The largest body that the route of the creation of a user accepts.
const MAX_USER_ID_BYTES: usize = 64 * 1024;

/// The response of `GET /efbx/admin/ipv4` and `GET /efbx/admin/localips`.
///
/// The original publishes the addresses of the machine and the address that
/// another device of the network has to use.
pub(crate) async fn local_ipv4(State(_state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/admin/ipv4");
    }

    match build_local_ipv4_payload() {
        Ok(payload) => no_cache_json_response(payload),
        Err(error) => {
            tracing::warn!(%error, "the local IPv4 addresses could not be detected");
            let mut response = json_response(json!({
                "success": false,
                "error": "local_ipv4_detection_failed",
                "detail": error.to_string(),
            }));
            *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            response
        }
    }
}

/// The response of `GET /efbx/admin/sessionid`.
///
/// The original publishes the identifier of the session of the connector. It
/// keeps the same identifier for the whole run of the connector.
pub(crate) async fn session_id(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/admin/sessionid");
    }

    json_response(json!({
        "sessionID": state.session_id(),
    }))
}

/// The response of `GET /efbx/admin/killgui`.
///
/// The original closes the window of efbX and keeps the connector in its host
/// mode. The port of efbX publishes the command in the shared control of the
/// window, which the shell of the port carries out.
pub(crate) async fn kill_gui(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/admin/killgui");
    }

    state.gui.request_kill_gui();
    json_response(json!({
        "guiKilled": true,
    }))
}

/// The response of `GET /efbx/admin/shutdown`.
///
/// The original answers the frontend and then shuts the whole application of
/// efbX down, the connector and the window together.
pub(crate) async fn shutdown(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/admin/shutdown");
    }

    state.gui.request_shutdown();
    json_response(json!({
        "success": true,
        "message": "efbX is shutting down.",
    }))
}

/// The response of `GET /efbx/user/logout`.
///
/// The original clears the session of VATSIM, answers the frontend and
/// starts the application of efbX again.
pub(crate) async fn logout(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/user/logout");
    }

    state
        .oauth
        .clear_connection(state.api_access.signed_in_account().as_deref());
    state.gui.request_restart();
    json_response(json!({
        "message": "Logging out and restarting.",
    }))
}

/// The response of `POST /efbx/auth/retry`.
///
/// The original answers the frontend and starts the application of efbX
/// again, so that it reads the credentials of the account once more.
pub(crate) async fn auth_retry(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    state.gui.request_restart();
    let mut response = json_response(json!({
        "restarting": true,
    }));
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// The response of `POST /efbx/settings/createuser`.
///
/// The original adds an account to the settings of the installation, with
/// the name `temp` and the identifier of the account.
pub(crate) async fn create_user(
    State(state): State<AppState>,
    method: Method,
    request: Request,
) -> Response {
    if method != Method::POST {
        return StatusCode::NOT_FOUND.into_response();
    }

    let body = match super::frontend_api::read_body(request, MAX_USER_ID_BYTES).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };

    let user_id = String::from_utf8_lossy(&body)
        .trim_matches(|character| matches!(character, '"' | ' ' | '\n' | '\r'))
        .to_owned();
    if user_id.trim().is_empty() {
        let mut response = json_response(json!({
            "error": "Invalid or missing user ID.",
        }));
        *response.status_mut() = StatusCode::BAD_REQUEST;
        return response;
    }

    let Some(settings_path) = state.app_data.settings_path() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };

    let mut settings = match SettingsFile::read(&settings_path) {
        Ok(settings) => settings,
        Err(super::settings_file::SettingsError::Io(error)) => {
            tracing::warn!(%error, "the efbX settings file could not be read");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        Err(error) => {
            tracing::warn!(?error, "the efbX settings file could not be read");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };

    if settings.contains_key(&user_id) {
        tracing::info!(user = %user_id, "the efbX user ID already exists");
    } else {
        settings.insert(
            user_id.clone(),
            json!({
                "index": {
                    "userID": user_id,
                    "username": "temp",
                }
            }),
        );
        if let Err(error) = SettingsFile::write(&settings_path, &Value::Object(settings)) {
            tracing::warn!(?error, "the efbX settings file could not be written");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
        // The original publishes the changed settings to the connected
        // clients.
        state.broadcast_settings_changed();
        tracing::info!(user = %user_id, "a new efbX user ID was created");
    }

    text_response("CreateUser data received and stored successfully.")
}

/// The response of `GET /efbx/image/get`.
///
/// The original publishes the custom background of the pilot, which lives in
/// the file `img/bg.json` of the data of the account.
pub(crate) async fn image_get(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/image/get");
    }

    let Some(path) = state
        .app_data
        .root()
        .map(|root| root.join("img").join("bg.json"))
    else {
        return json_response(json!({
            "success": false,
            "error": "custom_background_not_found",
        }));
    };

    if !path.is_file() {
        let mut response = json_response(json!({
            "success": false,
            "error": "custom_background_not_found",
        }));
        *response.status_mut() = StatusCode::NOT_FOUND;
        return response;
    }

    match std::fs::read(&path) {
        Ok(bytes) => {
            let mut response = Response::new(Body::from(bytes));
            response.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            no_cache(response)
        }
        Err(error) => {
            tracing::warn!(%error, "the custom background could not be read");
            let mut response = json_response(json!({
                "success": false,
                "error": "custom_background_read_failed",
                "detail": error.to_string(),
            }));
            *response.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            response
        }
    }
}

/// The payload of the addresses of the machine.
///
/// The original publishes the addresses of the interfaces of the machine, the
/// address that another device of the network has to use and the name of the
/// machine.
fn build_local_ipv4_payload() -> std::io::Result<Value> {
    let items = local_ipv4_items();
    let preferred = preferred_ipv4(&items);
    let remote_conn_addr = preferred
        .map(|item| format!("http://{}:{CONNECTOR_PORT}", item.ipv4_address))
        .unwrap_or_default();

    let interfaces: Vec<Value> = items
        .iter()
        .map(|item| {
            json!({
                "interfaceName": item.interface_name,
                "description": item.interface_description,
                "type": item.interface_type,
                "ipv4": item.ipv4_address,
                "subnetMask": item.subnet_mask,
                "isPrivate": item.is_private,
                "isLinkLocal": item.is_link_local,
                "hasDefaultGateway": item.has_default_gateway,
                "selected": preferred.is_some_and(|preferred| {
                    preferred.interface_name.eq_ignore_ascii_case(&item.interface_name)
                        && preferred.ipv4_address.eq_ignore_ascii_case(&item.ipv4_address)
                }),
            })
        })
        .collect();

    Ok(json!({
        "success": preferred.is_some(),
        "hostName": host_name(),
        "remoteConnAddr": remote_conn_addr,
        "remoteConnAddr_BU": remote_conn_addr,
        "count": items.len(),
        "addresses": items
            .iter()
            .map(|item| item.ipv4_address.clone())
            .collect::<Vec<String>>(),
        "interfaces": interfaces,
    }))
}

/// The name of the machine.
///
/// The original uses the name that the resolver of the system reports.
fn host_name() -> String {
    #[cfg(windows)]
    {
        use windows::core::PWSTR;
        use windows::Win32::System::SystemInformation::{
            ComputerNameDnsHostname, GetComputerNameExW,
        };

        let mut size: u32 = 256;
        let mut buffer = vec![0_u16; size as usize];
        let result = unsafe {
            GetComputerNameExW(
                ComputerNameDnsHostname,
                Some(PWSTR(buffer.as_mut_ptr())),
                &mut size,
            )
        };
        if result.is_ok() {
            let name = String::from_utf16_lossy(&buffer[..(size as usize).min(buffer.len())]);
            if !name.trim().is_empty() {
                return name;
            }
        }
    }

    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_default()
}

/// A JSON response with the content type of the original connector.
fn json_response(value: Value) -> Response {
    let body = serde_json::to_vec(&value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// A plain-text response with the content type of the original connector.
fn text_response(body: &str) -> Response {
    let mut response = Response::new(Body::from(body.to_owned()));
    response
        .headers_mut()
        .insert(header::CONTENT_TYPE, HeaderValue::from_static("text/plain"));
    response
}

/// A JSON response that the clients never keep.
fn no_cache_json_response(value: Value) -> Response {
    no_cache(json_response(value))
}

/// A response that the clients never keep.
fn no_cache(mut response: Response) -> Response {
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("no-store, no-cache, must-revalidate, max-age=0"),
    );
    response
        .headers_mut()
        .insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    response
}

#[cfg(test)]
mod tests {
    use super::{build_local_ipv4_payload, host_name};

    #[test]
    fn publishes_the_shape_of_the_payload_of_the_addresses() {
        let payload = build_local_ipv4_payload().expect("the addresses of the machine");
        for key in [
            "success",
            "hostName",
            "remoteConnAddr",
            "remoteConnAddr_BU",
            "count",
            "addresses",
            "interfaces",
        ] {
            assert!(payload.get(key).is_some(), "the payload has the key {key}");
        }
        assert_eq!(
            payload.get("remoteConnAddr"),
            payload.get("remoteConnAddr_BU"),
            "the original publishes the same address twice"
        );
        assert_eq!(
            payload
                .get("count")
                .and_then(Value::as_u64)
                .expect("the count"),
            payload
                .get("addresses")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or_default() as u64,
            "the count names the addresses of the machine"
        );
    }

    use serde_json::Value;

    #[test]
    fn names_the_machine() {
        assert!(!host_name().is_empty(), "the name of the machine is known");
    }
}
