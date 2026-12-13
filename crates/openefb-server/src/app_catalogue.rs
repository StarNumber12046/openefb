use std::sync::RwLock;

use serde_json::{Map, Value};

/// One installed application in the authenticated application catalogue.
///
/// The original connector keys the catalogue by numeric application ID and
/// stores the on-disk folder separately. Only the folder is needed to decide
/// which disk-backed HTML documents receive an application API token, but
/// the frontend also asks for the name, the icon and the description of
/// every application.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppCatalogueEntry {
    pub id: String,
    pub folder_name: String,
    /// The display name of the application.
    pub app_name: Option<String>,
    /// The icon of the application, either a URL or a data URL.
    pub app_img: Option<String>,
    /// The hash of the application package.
    pub app_hash: Option<String>,
    /// The short description of the application.
    pub app_description: Option<String>,
    /// Whether the application opens with the shell.
    pub auto_open: Option<String>,
}

impl AppCatalogueEntry {
    /// An entry that only names the application and its folder.
    pub fn new(id: impl Into<String>, folder_name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            folder_name: folder_name.into(),
            app_name: None,
            app_img: None,
            app_hash: None,
            app_description: None,
            auto_open: None,
        }
    }

    /// The document that the original publishes for the application.
    ///
    /// The original stores the catalogue in a dictionary of `AppItem` and
    /// publishes it with the names of the properties of that class.
    pub(crate) fn to_json(&self) -> Value {
        let mut item = Map::new();
        item.insert(
            "FolderName".to_owned(),
            Value::String(self.folder_name.clone()),
        );
        item.insert("AppName".to_owned(), optional(&self.app_name));
        item.insert("AppImg".to_owned(), optional(&self.app_img));
        item.insert("AppHash".to_owned(), optional(&self.app_hash));
        item.insert("AppDescription".to_owned(), optional(&self.app_description));
        item.insert("AutoOpen".to_owned(), optional(&self.auto_open));
        Value::Object(item)
    }
}

/// The value of an optional property of an application.
fn optional(value: &Option<String>) -> Value {
    value
        .as_ref()
        .map(|value| Value::String(value.clone()))
        .unwrap_or(Value::Null)
}

/// Thread-safe snapshot of the installed-app catalogue.
///
/// Account entries and locally installed entries are stored separately so an
/// account-catalogue refresh cannot remove a local application. Account
/// entries take precedence when both catalogues name the same identifier or
/// folder.
#[derive(Default)]
pub(crate) struct AppCatalogue {
    account_entries: RwLock<Vec<AppCatalogueEntry>>,
    local_entries: RwLock<Vec<AppCatalogueEntry>>,
}

impl AppCatalogue {
    /// Replaces the account catalogue.
    ///
    /// The original stores the catalogue in a dictionary that is keyed by the
    /// identifier of the application, so a later entry with the same
    /// identifier replaces the earlier one in place.
    pub(crate) fn replace(&self, entries: &[AppCatalogueEntry]) {
        if let Ok(mut account_entries) = self.account_entries.write() {
            *account_entries = normalize_entries(entries);
        }
    }

    /// Replaces the catalogue of locally installed applications.
    pub(crate) fn set_local(&self, entries: &[AppCatalogueEntry]) {
        if let Ok(mut local_entries) = self.local_entries.write() {
            *local_entries = normalize_entries(entries);
        }
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut account_entries) = self.account_entries.write() {
            account_entries.clear();
        }
        if let Ok(mut local_entries) = self.local_entries.write() {
            local_entries.clear();
        }
    }

    /// The catalogue in the order of the original, followed by local apps.
    pub(crate) fn entries(&self) -> Vec<AppCatalogueEntry> {
        let account_entries = self
            .account_entries
            .read()
            .map(|entries| entries.clone())
            .unwrap_or_default();
        let local_entries = self
            .local_entries
            .read()
            .map(|entries| entries.clone())
            .unwrap_or_default();

        let mut combined = account_entries;
        for local in local_entries {
            let conflicts_with_account = combined.iter().any(|account| {
                account.id.eq_ignore_ascii_case(&local.id)
                    || account.folder_name.eq_ignore_ascii_case(&local.folder_name)
            });
            if !conflicts_with_account {
                combined.push(local);
            }
        }
        combined
    }

    /// The folders named by the authenticated account catalogue.
    pub(crate) fn account_folders(&self) -> Vec<String> {
        self.account_entries
            .read()
            .map(|entries| {
                entries
                    .iter()
                    .map(|entry| entry.folder_name.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The catalogue as the original publishes it.
    pub(crate) fn to_json(&self) -> Value {
        let mut document = Map::new();
        for entry in self.entries() {
            document.insert(entry.id.clone(), entry.to_json());
        }
        Value::Object(document)
    }

    /// The identifiers of the applications in the order of the original.
    pub(crate) fn ids(&self) -> Value {
        Value::Array(
            self.entries()
                .into_iter()
                .map(|entry| Value::String(entry.id))
                .collect(),
        )
    }

    pub(crate) fn contains_folder(&self, folder_name: &str) -> bool {
        self.entries()
            .iter()
            .any(|entry| entry.folder_name.eq_ignore_ascii_case(folder_name))
    }

    /// The application identifier of an installed folder.
    ///
    /// The original connector compares the folder name of the request with
    /// the folder name of the catalogue with an ordinal comparison, so the
    /// match is case-sensitive.
    pub(crate) fn id_for_folder(&self, folder_name: &str) -> Option<String> {
        self.entries()
            .into_iter()
            .find(|entry| entry.folder_name == folder_name)
            .map(|entry| entry.id)
    }
}

/// Normalizes and de-duplicates catalogue entries by application identifier.
fn normalize_entries(entries: &[AppCatalogueEntry]) -> Vec<AppCatalogueEntry> {
    let mut normalized: Vec<AppCatalogueEntry> = Vec::with_capacity(entries.len());
    for entry in entries {
        let folder_name = entry.folder_name.trim();
        if folder_name.is_empty() {
            continue;
        }
        let candidate = AppCatalogueEntry {
            id: entry.id.trim().to_owned(),
            folder_name: folder_name.to_owned(),
            app_name: entry.app_name.clone(),
            app_img: entry.app_img.clone(),
            app_hash: entry.app_hash.clone(),
            app_description: entry.app_description.clone(),
            auto_open: entry.auto_open.clone(),
        };
        match normalized
            .iter_mut()
            .find(|existing| existing.id.eq_ignore_ascii_case(&candidate.id))
        {
            Some(existing) => *existing = candidate,
            None => normalized.push(candidate),
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::{AppCatalogue, AppCatalogueEntry};

    #[test]
    fn matches_installed_folders_case_insensitively() {
        let catalogue = AppCatalogue::default();
        catalogue.replace(&[AppCatalogueEntry::new("42", "eBrief")]);

        assert!(catalogue.contains_folder("ebrief"));
        assert!(catalogue.contains_folder("EBRIEF"));
        assert!(!catalogue.contains_folder("routemanual"));

        catalogue.replace(&[]);
        assert!(!catalogue.contains_folder("ebrief"));
    }

    #[test]
    fn resolves_the_application_identifier_of_an_installed_folder() {
        let catalogue = AppCatalogue::default();
        catalogue.replace(&[AppCatalogueEntry::new("42", "eBrief")]);

        assert_eq!(catalogue.id_for_folder("eBrief").as_deref(), Some("42"));
        assert_eq!(catalogue.id_for_folder("ebrief"), None);
    }

    #[test]
    fn publishes_the_catalogue_the_way_the_original_does() {
        let catalogue = AppCatalogue::default();
        catalogue.replace(&[
            AppCatalogueEntry {
                app_name: Some("eBrief".to_owned()),
                auto_open: Some("0".to_owned()),
                ..AppCatalogueEntry::new("42", "eBrief")
            },
            AppCatalogueEntry::new("7", "routeManual"),
        ]);

        let document = catalogue.to_json();
        let keys: Vec<&str> = document
            .as_object()
            .expect("the catalogue document")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, vec!["42", "7"]);
        assert_eq!(document["42"]["FolderName"], serde_json::json!("eBrief"));
        assert_eq!(document["42"]["AppName"], serde_json::json!("eBrief"));
        assert_eq!(document["42"]["AutoOpen"], serde_json::json!("0"));
        assert!(document["42"]["AppHash"].is_null());
        assert!(document["7"]["AppName"].is_null());

        assert_eq!(catalogue.ids(), serde_json::json!(["42", "7"]));
    }

    #[test]
    fn keeps_local_applications_across_account_refreshes() {
        let catalogue = AppCatalogue::default();
        catalogue.replace(&[AppCatalogueEntry::new("42", "eBrief")]);
        catalogue.set_local(&[AppCatalogueEntry::new("CS2", "CS2")]);

        catalogue.replace(&[AppCatalogueEntry::new("7", "routeManual")]);

        assert_eq!(catalogue.ids(), serde_json::json!(["7", "CS2"]));
        assert_eq!(catalogue.id_for_folder("CS2").as_deref(), Some("CS2"));
        assert!(catalogue.contains_folder("cs2"));
    }

    #[test]
    fn replaces_an_application_in_place() {
        let catalogue = AppCatalogue::default();
        catalogue.replace(&[
            AppCatalogueEntry::new("42", "eBrief"),
            AppCatalogueEntry::new("7", "routeManual"),
            AppCatalogueEntry::new("42", "eBrief2"),
        ]);

        let ids = catalogue.ids();
        assert_eq!(ids, serde_json::json!(["42", "7"]));
        assert_eq!(catalogue.id_for_folder("eBrief2").as_deref(), Some("42"));
    }
}
