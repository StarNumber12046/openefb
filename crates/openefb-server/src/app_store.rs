//! The order of the applications and the journal of the onboarding.
//!
//! The original connector keeps the order that the pilot chose in two places:
//!
//! - The catalogue of the account publishes the order of the applications of
//!   the backend. The connector applies that order to the programs of the
//!   frontend.
//! - When the pilot chooses another order, the connector keeps the choice in
//!   a draft on the disk of the account and sends it to the backend the next
//!   time the session of the account is loaded.
//!
//! The onboarding of the applications works the same way. The connector
//! installs the applications of the onboarding one after the other and keeps
//! the identifiers of the installed applications in a journal on the disk of
//! the account, until the backend has remembered them.
//!
//! The source is the decompiled `WebServer.cs` of `efbPro_Connector` under
//! `tools/work/decompiled/efbX/efbPro_Connector/`.

use std::path::PathBuf;
use std::sync::RwLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The draft of the order of the applications.
///
/// The original names the fields in PascalCase, so the draft on the disk has
/// the same names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct AppOrderDraft {
    /// The revision of the order of the backend that the draft is based on.
    #[serde(rename = "BaseRevision", default)]
    pub base_revision: Option<String>,
    /// The order of the backend that the draft is based on.
    #[serde(rename = "BaseOrder", default)]
    pub base_order: Vec<String>,
    /// The order that the pilot chose.
    #[serde(rename = "Order", default)]
    pub order: Vec<String>,
}

/// An application that the onboarding installed and that the backend has not
/// remembered yet.
///
/// The original names the fields in PascalCase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PendingOnboardingApp {
    /// The identifier of the package of the application.
    #[serde(rename = "Id")]
    pub id: String,
    /// The folder of the application.
    #[serde(rename = "Folder")]
    pub folder: String,
}

/// The order of the applications and the journal of the onboarding.
#[derive(Debug, Default)]
pub(crate) struct AppStore {
    /// The order that the connector applies to the programs of the frontend.
    order: RwLock<Vec<String>>,
    /// The folder of the data of the account.
    root: RwLock<Option<PathBuf>>,
    /// The stream of the catalogue of the account.
    stream: RwLock<Option<String>>,
    /// The revision of the order of the backend of the account.
    ///
    /// The original reads the revision from the header of the answer of the
    /// catalogue and keeps it in the draft of the order.
    revision: RwLock<Option<String>>,
}

impl AppStore {
    /// The order that the connector applies to the programs of the frontend.
    pub(crate) fn order(&self) -> Vec<String> {
        self.order
            .read()
            .map(|order| order.clone())
            .unwrap_or_default()
    }

    /// Applies an order to the programs of the frontend.
    pub(crate) fn apply_order(&self, order: &[String]) {
        if let Ok(mut applied) = self.order.write() {
            *applied = order.to_vec();
        }
    }

    /// Selects the folder of the data of the account.
    pub(crate) fn set_root(&self, root: Option<PathBuf>) {
        if let Ok(mut configured) = self.root.write() {
            *configured = root;
        }
    }

    /// Selects the stream of the catalogue of the account.
    pub(crate) fn set_stream(&self, stream: Option<String>) {
        if let Ok(mut configured) = self.stream.write() {
            *configured = stream;
        }
    }

    /// The stream of the catalogue of the account.
    pub(crate) fn stream(&self) -> Option<String> {
        self.stream.read().ok().and_then(|stream| stream.clone())
    }

    /// Selects the revision of the order of the backend of the account.
    pub(crate) fn set_revision(&self, revision: Option<String>) {
        if let Ok(mut configured) = self.revision.write() {
            *configured = revision;
        }
    }

    /// The revision of the order of the backend of the account.
    pub(crate) fn revision(&self) -> Option<String> {
        self.revision
            .read()
            .ok()
            .and_then(|revision| revision.clone())
    }

    /// The file that holds the draft of the order.
    fn draft_path(&self) -> Option<PathBuf> {
        let root = self.root.read().ok().and_then(|root| root.clone())?;
        let stream = self.stream()?;
        Some(root.join(format!("app-order-{stream}.pending.json")))
    }

    /// The file that holds the journal of the onboarding.
    fn journal_path(&self) -> Option<PathBuf> {
        let root = self.root.read().ok().and_then(|root| root.clone())?;
        let stream = self.stream()?;
        Some(root.join(format!("onboarding-apps-{stream}.pending.json")))
    }

    /// Reads the draft of the order from the disk.
    ///
    /// The original ignores a draft that it cannot read and answers with the
    /// order of the backend.
    pub(crate) fn read_draft(&self) -> Option<AppOrderDraft> {
        let path = self.draft_path()?;
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str::<AppOrderDraft>(&text).ok()
    }

    /// Writes the draft of the order to the disk.
    ///
    /// The original writes the draft to a temporary file and moves it over the
    /// draft, so that a failure of the write does not destroy the draft that
    /// is already on the disk. A draft of `None` removes the file.
    pub(crate) fn persist_draft(&self, draft: Option<&AppOrderDraft>) -> std::io::Result<()> {
        let Some(path) = self.draft_path() else {
            return Ok(());
        };
        match draft {
            None => match std::fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(error) => Err(error),
            },
            Some(draft) => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                let text = serde_json::to_string(draft)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
                let temporary = path.with_extension("json.tmp");
                std::fs::write(&temporary, text)?;
                std::fs::rename(&temporary, &path)?;
                Ok(())
            }
        }
    }

    /// Reads the journal of the onboarding.
    ///
    /// The original refuses a journal that it cannot read, because it cannot
    /// know which applications the backend has not remembered yet.
    pub(crate) fn read_journal(&self) -> Result<Vec<PendingOnboardingApp>, String> {
        let Some(path) = self.journal_path() else {
            return Ok(Vec::new());
        };
        if !path.exists() {
            return Ok(Vec::new());
        }
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("Unable to read the onboarding journal: {error}"))?;
        serde_json::from_str::<Vec<PendingOnboardingApp>>(&text)
            .map_err(|_| "Invalid onboarding app journal.".to_owned())
    }

    /// Adds an application to the journal of the onboarding.
    ///
    /// The original keeps the order of the applications and does not add an
    /// application twice.
    pub(crate) fn queue_onboarding(&self, id: &str, folder: &str) -> Result<(), String> {
        let mut apps = self.read_journal()?;
        if !apps.iter().any(|app| app.id == id) {
            apps.push(PendingOnboardingApp {
                id: id.to_owned(),
                folder: folder.to_owned(),
            });
            self.write_journal(&apps)?;
        }
        Ok(())
    }

    /// Removes the journal of the onboarding.
    pub(crate) fn clear_journal(&self) -> Result<(), String> {
        let Some(path) = self.journal_path() else {
            return Ok(());
        };
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(format!("Unable to remove the onboarding journal: {error}")),
        }
    }

    /// Writes the journal of the onboarding to the disk.
    fn write_journal(&self, apps: &[PendingOnboardingApp]) -> Result<(), String> {
        let Some(path) = self.journal_path() else {
            return Err("The onboarding journal is unavailable.".to_owned());
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("Unable to create the onboarding journal: {error}"))?;
        }
        let text = serde_json::to_string(apps)
            .map_err(|error| format!("Unable to write the onboarding journal: {error}"))?;
        let temporary = path.with_extension("json.tmp");
        std::fs::write(&temporary, text)
            .map_err(|error| format!("Unable to write the onboarding journal: {error}"))?;
        std::fs::rename(&temporary, &path)
            .map_err(|error| format!("Unable to write the onboarding journal: {error}"))?;
        Ok(())
    }
}

/// Reads the order of the applications of a request.
///
/// The original accepts only an array of texts that are not empty and keeps
/// the first occurrence of every identifier.
pub(crate) fn parse_app_order(value: &Value) -> Result<Vec<String>, String> {
    let Some(array) = value.as_array() else {
        return Err("Invalid app order.".to_owned());
    };
    let mut order: Vec<String> = Vec::with_capacity(array.len());
    for item in array {
        let Some(text) = item.as_str() else {
            return Err("Invalid app order.".to_owned());
        };
        if text.trim().is_empty() {
            return Err("Invalid app order.".to_owned());
        }
        if !order.iter().any(|known| known == text) {
            order.push(text.to_owned());
        }
    }
    Ok(order)
}

#[cfg(test)]
mod tests {
    use super::{parse_app_order, AppOrderDraft, AppStore, PendingOnboardingApp};
    use serde_json::json;

    #[test]
    fn reads_the_order_of_the_applications() {
        let order = parse_app_order(&json!(["EBRIEF", "WGE2Y4D", "EBRIEF"])).expect("the order");
        assert_eq!(order, vec!["EBRIEF".to_owned(), "WGE2Y4D".to_owned()]);
    }

    #[test]
    fn refuses_an_order_that_is_not_an_array_of_texts() {
        assert!(parse_app_order(&json!({"id": "EBRIEF"})).is_err());
        assert!(parse_app_order(&json!(["EBRIEF", 7])).is_err());
        assert!(parse_app_order(&json!(["EBRIEF", ""])).is_err());
        assert!(parse_app_order(&json!(["EBRIEF", "  "])).is_err());
    }

    #[test]
    fn applies_the_order_to_the_programs() {
        let store = AppStore::default();
        assert!(store.order().is_empty());

        store.apply_order(&["EBRIEF".to_owned()]);

        assert_eq!(store.order(), vec!["EBRIEF".to_owned()]);
    }

    #[test]
    fn keeps_the_draft_of_the_order_on_the_disk() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-app-store-{}-{}",
            std::process::id(),
            "draft"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("the folder");

        let store = AppStore::default();
        store.set_root(Some(directory.clone()));
        store.set_stream(Some("public".to_owned()));

        let draft = AppOrderDraft {
            base_revision: Some("a".repeat(64)),
            base_order: vec!["EBRIEF".to_owned()],
            order: vec!["WGE2Y4D".to_owned(), "EBRIEF".to_owned()],
        };
        store.persist_draft(Some(&draft)).expect("the draft");

        let read = store.read_draft().expect("the draft of the disk");
        assert_eq!(read, draft);

        store.persist_draft(None).expect("the removal of the draft");
        assert!(store.read_draft().is_none());

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn keeps_the_journal_of_the_onboarding_on_the_disk() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-app-store-{}-{}",
            std::process::id(),
            "journal"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("the folder");

        let store = AppStore::default();
        store.set_root(Some(directory.clone()));
        store.set_stream(Some("public".to_owned()));

        assert!(store.read_journal().expect("the journal").is_empty());

        store
            .queue_onboarding("EBRIEF", "ebrief")
            .expect("the application of the journal");
        store
            .queue_onboarding("EBRIEF", "ebrief")
            .expect("the application of the journal");

        let journal = store.read_journal().expect("the journal");
        assert_eq!(journal.len(), 1);
        assert_eq!(journal[0].id, "EBRIEF");
        assert_eq!(journal[0].folder, "ebrief");

        store.clear_journal().expect("the removal of the journal");
        assert!(store.read_journal().expect("the journal").is_empty());

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn refuses_a_journal_that_is_not_a_list() {
        let directory = std::env::temp_dir().join(format!(
            "openefb-app-store-{}-{}",
            std::process::id(),
            "broken"
        ));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("the folder");
        std::fs::write(directory.join("onboarding-apps-public.pending.json"), b"{}")
            .expect("the file");

        let store = AppStore::default();
        store.set_root(Some(directory.clone()));
        store.set_stream(Some("public".to_owned()));

        assert!(store.read_journal().is_err());

        let _ = std::fs::remove_dir_all(&directory);
    }

    #[test]
    fn names_the_fields_of_the_journal_the_way_the_original_does() {
        let app = PendingOnboardingApp {
            id: "EBRIEF".to_owned(),
            folder: "ebrief".to_owned(),
        };
        let text = serde_json::to_string(&app).expect("the journal");
        assert_eq!(text, r#"{"Id":"EBRIEF","Folder":"ebrief"}"#);
    }
}
