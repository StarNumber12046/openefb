use std::collections::HashMap;
use std::sync::RwLock;

/// One installed application in the authenticated application catalogue.
///
/// The original connector keys the catalogue by numeric application ID and
/// stores the on-disk folder separately. Only the folder is needed to decide
/// which disk-backed HTML documents receive an application API token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppCatalogueEntry {
    pub id: String,
    pub folder_name: String,
}

/// One catalogue entry as the original connector stores it.
#[derive(Debug, Clone)]
struct CatalogueEntry {
    /// The application identifier as the backend spells it. The private
    /// store hashes this value, so it must not be changed.
    id: String,
    folder_name: String,
}

/// Thread-safe snapshot of the authenticated installed-app catalogue.
#[derive(Default)]
pub(crate) struct AppCatalogue {
    entries: RwLock<HashMap<String, CatalogueEntry>>,
}

impl AppCatalogue {
    pub(crate) fn replace(&self, entries: &[AppCatalogueEntry]) {
        let mut normalized = HashMap::with_capacity(entries.len());
        for entry in entries {
            let folder_name = entry.folder_name.trim();
            if folder_name.is_empty() {
                continue;
            }
            normalized.insert(
                entry.id.trim().to_ascii_lowercase(),
                CatalogueEntry {
                    id: entry.id.trim().to_owned(),
                    folder_name: folder_name.to_owned(),
                },
            );
        }
        if let Ok(mut entries) = self.entries.write() {
            *entries = normalized;
        }
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut entries) = self.entries.write() {
            entries.clear();
        }
    }

    pub(crate) fn contains_folder(&self, folder_name: &str) -> bool {
        self.entries.read().is_ok_and(|entries| {
            entries
                .values()
                .any(|entry| entry.folder_name.eq_ignore_ascii_case(folder_name))
        })
    }

    /// The application identifier of an installed folder.
    ///
    /// The original connector compares the folder name of the request with
    /// the folder name of the catalogue with an ordinal comparison, so the
    /// match is case-sensitive.
    pub(crate) fn id_for_folder(&self, folder_name: &str) -> Option<String> {
        self.entries.read().ok().and_then(|entries| {
            entries
                .values()
                .find(|entry| entry.folder_name == folder_name)
                .map(|entry| entry.id.clone())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{AppCatalogue, AppCatalogueEntry};

    #[test]
    fn matches_installed_folders_case_insensitively() {
        let catalogue = AppCatalogue::default();
        catalogue.replace(&[AppCatalogueEntry {
            id: "42".to_owned(),
            folder_name: "eBrief".to_owned(),
        }]);

        assert!(catalogue.contains_folder("ebrief"));
        assert!(catalogue.contains_folder("EBRIEF"));
        assert!(!catalogue.contains_folder("routemanual"));

        catalogue.replace(&[]);
        assert!(!catalogue.contains_folder("ebrief"));
    }

    #[test]
    fn resolves_the_application_identifier_of_an_installed_folder() {
        let catalogue = AppCatalogue::default();
        catalogue.replace(&[AppCatalogueEntry {
            id: "42".to_owned(),
            folder_name: "eBrief".to_owned(),
        }]);

        assert_eq!(catalogue.id_for_folder("eBrief").as_deref(), Some("42"));
        assert_eq!(catalogue.id_for_folder("ebrief"), None);
    }
}
