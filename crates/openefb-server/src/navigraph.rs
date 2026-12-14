//! The routes of the connection of Navigraph.
//!
//! `GET /efbx/navigraph/session` publishes the state of the connection of the
//! account and `POST /efbx/navigraph/disconnect` removes it. The credentials
//! live in the file `Navigraph.json` of the folder of the account, exactly
//! like the original does.
//!
//! The original asks the backend of efbX for the connection itself. That call
//! waits for the replacement of the origin, so the port only publishes and
//! removes the credentials that the account owns.

use std::path::PathBuf;
use std::sync::RwLock;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::response::Response;
use serde_json::{json, Value};

use super::AppState;

/// The credentials of the connection of Navigraph of an account.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct NavigraphCredentials {
    /// The token of the connection.
    pub(crate) access_token: String,
    /// The token that renews the connection.
    pub(crate) refresh_token: String,
    /// The kind of the token of the connection.
    pub(crate) token_type: String,
    /// The time that the token of the connection remains valid.
    pub(crate) expires_in: String,
}

/// The store of the credentials of Navigraph.
///
/// The original keeps the credentials of the account in the file
/// `Navigraph.json` below the folder of the account and refuses the
/// credentials that another account owns.
#[derive(Debug, Default)]
pub(crate) struct NavigraphStore {
    users_root: RwLock<Option<PathBuf>>,
}

impl NavigraphStore {
    /// Builds the store of the credentials.
    pub(crate) fn new() -> Self {
        Self {
            users_root: RwLock::new(None),
        }
    }

    /// Selects the root that holds the folders of the accounts.
    pub(crate) fn set_users_root(&self, root: Option<PathBuf>) {
        if let Ok(mut configured) = self.users_root.write() {
            *configured = root;
        }
    }

    /// The path of the credentials of an account.
    fn path(&self, account: &str) -> Option<PathBuf> {
        let root = self
            .users_root
            .read()
            .ok()
            .and_then(|root| root.as_deref().map(PathBuf::from))?;
        Some(
            root.join(super::oauth::safe_user_folder_name(account))
                .join("Navigraph.json"),
        )
    }

    /// The credentials of an account.
    ///
    /// The original reports no connection when the account owns no refresh
    /// token and refuses the credentials of another account.
    pub(crate) fn connection_for(&self, account: Option<&str>) -> Option<NavigraphCredentials> {
        let account = account?;
        let path = self.path(account)?;
        let bytes = std::fs::read(path).ok()?;
        let value: Value = serde_json::from_slice(&bytes).ok()?;

        let owner = value
            .get("ownerUserId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if owner != account {
            return None;
        }

        let credentials = NavigraphCredentials {
            access_token: credential(&value, "simbrief_access_token"),
            refresh_token: credential(&value, "simbrief_refresh_token"),
            token_type: credential(&value, "simbrief_token_type"),
            expires_in: credential(&value, "simbrief_expires_in"),
        };
        if credentials.refresh_token.trim().is_empty() {
            return None;
        }
        Some(credentials)
    }

    /// Removes the credentials of an account.
    ///
    /// The original reports the removal of the credentials as a success even
    /// when the account owns none.
    pub(crate) fn clear(&self, account: Option<&str>) -> bool {
        let Some(account) = account else {
            return false;
        };
        let Some(path) = self.path(account) else {
            return false;
        };
        match std::fs::remove_file(path) {
            Ok(()) => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(_) => false,
        }
    }
}

/// The text of a credential of the connection.
fn credential(value: &Value, key: &str) -> String {
    match value.get(key) {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// The response of `GET /efbx/navigraph/session`.
pub(crate) async fn session(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::GET {
        return super::frontend_api::unknown_post_endpoint("/efbx/navigraph/session");
    }

    let credentials = state
        .navigraph
        .connection_for(state.api_access.signed_in_account().as_deref());
    let connected = credentials.is_some();
    let credentials = credentials.unwrap_or_default();
    json_response(
        StatusCode::OK,
        json!({
            "connected": connected,
            "refresh_token_available": connected,
            "access_token": if connected { credentials.access_token } else { String::new() },
            "expires_in": if connected { credentials.expires_in } else { String::new() },
            "token_type": if connected { credentials.token_type } else { String::new() },
        }),
    )
}

/// The response of `POST /efbx/navigraph/disconnect`.
pub(crate) async fn disconnect(State(state): State<AppState>, method: Method) -> Response {
    if method != Method::POST {
        return super::frontend_api::unknown_post_endpoint("/efbx/navigraph/disconnect");
    }

    let account = state.api_access.signed_in_account();
    if state.navigraph.clear(account.as_deref()) {
        json_response(
            StatusCode::OK,
            json!({
                "success": true,
                "connected": false,
            }),
        )
    } else {
        json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({
                "success": false,
                "error": "disconnect_failed",
            }),
        )
    }
}

/// A JSON response with the content type of the original connector.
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

#[cfg(test)]
mod tests {
    use super::{credential, NavigraphStore};
    use serde_json::json;

    #[test]
    fn reads_the_credentials_of_the_account() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-navigraph-{}-{}",
            std::process::id(),
            "credentials"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("12345")).expect("the folder of the account");
        std::fs::write(
            directory.join("12345").join("Navigraph.json"),
            serde_json::to_vec(&json!({
                "version": 1,
                "ownerUserId": "12345",
                "simbrief_access_token": "access",
                "simbrief_refresh_token": "refresh",
                "simbrief_token_type": "Bearer",
                "simbrief_expires_in": "3600",
            }))
            .expect("the credentials"),
        )
        .expect("the credentials");

        let store = NavigraphStore::new();
        store.set_users_root(Some(directory.clone()));
        let credentials = store
            .connection_for(Some("12345"))
            .expect("the connection of the account");
        assert_eq!(credentials.access_token, "access");
        assert_eq!(credentials.refresh_token, "refresh");
        assert_eq!(credentials.token_type, "Bearer");
        assert_eq!(credentials.expires_in, "3600");

        // The original refuses the credentials of another account.
        assert!(store.connection_for(Some("67890")).is_none());
        // The original reports no connection without an account.
        assert!(store.connection_for(None).is_none());

        // The original removes the credentials of the account.
        assert!(store.clear(Some("12345")));
        assert!(store.connection_for(Some("12345")).is_none());
        // The original reports the removal of absent credentials as a success.
        assert!(store.clear(Some("12345")));
        // The original reports the removal without an account as a failure.
        assert!(!store.clear(None));

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn refuses_the_credentials_without_a_refresh_token() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-navigraph-{}-{}",
            std::process::id(),
            "refresh"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(directory.join("12345")).expect("the folder of the account");
        std::fs::write(
            directory.join("12345").join("Navigraph.json"),
            serde_json::to_vec(&json!({
                "version": 1,
                "ownerUserId": "12345",
                "simbrief_access_token": "access",
                "simbrief_refresh_token": "",
            }))
            .expect("the credentials"),
        )
        .expect("the credentials");

        let store = NavigraphStore::new();
        store.set_users_root(Some(directory.clone()));
        assert!(store.connection_for(Some("12345")).is_none());

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn reads_the_text_of_a_credential() {
        let value = json!({
            "simbrief_access_token": "access",
            "simbrief_expires_in": 3600,
        });
        assert_eq!(credential(&value, "simbrief_access_token"), "access");
        assert_eq!(credential(&value, "simbrief_expires_in"), "3600");
        assert_eq!(credential(&value, "simbrief_token_type"), "");
    }
}
