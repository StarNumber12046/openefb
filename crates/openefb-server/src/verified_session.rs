//! The verified efbX account session of the running connector.
//!
//! The original connector keeps the session in a static dictionary and
//! publishes it in `/efbx/auth/session`. The port keeps the same facts in a
//! small store so the HTTP layer can answer the route without repeating the
//! validation of the access token.

use std::sync::RwLock;

use serde_json::{Map, Value};

/// The failure the original reports when no account is signed in.
pub(crate) const SIGN_IN_REQUIRED: &str = "sign_in_required";

/// The failure the original reports when the backend could not be reached.
pub(crate) const AUTHENTICATION_UNAVAILABLE: &str = "authentication_unavailable";

/// The facts of a verified efbX account session.
///
/// The original connector publishes these values as a dictionary with the
/// keys `status`, `userId`, `username`, `useremail`, `userFirst` and
/// `userLast`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifiedSession {
    pub user_id: String,
    pub username: String,
    pub email: String,
    pub first_name: String,
    pub last_name: String,
}

impl VerifiedSession {
    /// The document that the original publishes for a verified session.
    pub(crate) fn to_json(&self) -> Value {
        let mut document = Map::new();
        document.insert("status".to_owned(), Value::String("valid".to_owned()));
        document.insert("userId".to_owned(), Value::String(self.user_id.clone()));
        document.insert("username".to_owned(), Value::String(self.username.clone()));
        document.insert("useremail".to_owned(), Value::String(self.email.clone()));
        document.insert(
            "userFirst".to_owned(),
            Value::String(self.first_name.clone()),
        );
        document.insert("userLast".to_owned(), Value::String(self.last_name.clone()));
        Value::Object(document)
    }
}

#[derive(Debug)]
struct Inner {
    session: Option<VerifiedSession>,
    /// The reason the session is not available.
    ///
    /// The original keeps this in `Program.AuthenticationFailure`, which
    /// starts as `sign_in_required` and is cleared when the session is
    /// verified.
    failure: String,
}

/// The verified account session of the running connector.
#[derive(Debug)]
pub struct VerifiedSessionStore {
    inner: RwLock<Inner>,
}

impl Default for VerifiedSessionStore {
    fn default() -> Self {
        Self {
            inner: RwLock::new(Inner {
                session: None,
                failure: SIGN_IN_REQUIRED.to_owned(),
            }),
        }
    }
}

impl VerifiedSessionStore {
    /// Publishes a verified account session.
    pub(crate) fn set_valid(&self, session: VerifiedSession) {
        if let Ok(mut inner) = self.inner.write() {
            inner.session = Some(session);
            inner.failure.clear();
        }
    }

    /// Records that no account is signed in.
    pub(crate) fn set_failure(&self, reason: &str) {
        if let Ok(mut inner) = self.inner.write() {
            inner.session = None;
            inner.failure = reason.trim().to_owned();
        }
    }

    /// The verified session and the reason it is unavailable.
    pub(crate) fn snapshot(&self) -> (Option<VerifiedSession>, String) {
        self.inner
            .read()
            .map(|inner| (inner.session.clone(), inner.failure.clone()))
            .unwrap_or_else(|_| (None, SIGN_IN_REQUIRED.to_owned()))
    }
}

#[cfg(test)]
mod tests {
    use super::{VerifiedSession, VerifiedSessionStore, AUTHENTICATION_UNAVAILABLE};

    #[test]
    fn starts_without_a_session() {
        let store = VerifiedSessionStore::default();
        let (session, failure) = store.snapshot();
        assert!(session.is_none());
        assert_eq!(failure, "sign_in_required");
    }

    #[test]
    fn publishes_the_session_the_way_the_original_does() {
        let store = VerifiedSessionStore::default();
        store.set_valid(VerifiedSession {
            user_id: "12345".to_owned(),
            username: "Pilot".to_owned(),
            email: "pilot@example.com".to_owned(),
            first_name: "Jane".to_owned(),
            last_name: "Pilot".to_owned(),
        });

        let (session, failure) = store.snapshot();
        assert!(failure.is_empty());
        let session = session.expect("the verified session");
        assert_eq!(session.user_id, "12345");

        let document = session.to_json();
        let keys: Vec<&str> = document
            .as_object()
            .expect("the session document")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            vec![
                "status",
                "userId",
                "username",
                "useremail",
                "userFirst",
                "userLast"
            ]
        );
        assert_eq!(document["status"], serde_json::json!("valid"));
        assert_eq!(
            document["useremail"],
            serde_json::json!("pilot@example.com")
        );
    }

    #[test]
    fn records_the_reason_of_a_failure() {
        let store = VerifiedSessionStore::default();
        store.set_failure(AUTHENTICATION_UNAVAILABLE);
        let (session, failure) = store.snapshot();
        assert!(session.is_none());
        assert_eq!(failure, AUTHENTICATION_UNAVAILABLE);
    }
}
