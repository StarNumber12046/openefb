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

/// Thread-safe snapshot of the authenticated installed-app catalogue.
#[derive(Default)]
pub(crate) struct AppCatalogue {
    entries: RwLock<HashMap<String, String>>,
}

impl AppCatalogue {
    pub(crate) fn replace(&self, entries: &[AppCatalogueEntry]) {
        let mut normalized = HashMap::with_capacity(entries.len());
        for entry in entries {
            let folder_name = entry.folder_name.trim();
            if folder_name.is_empty() {
                continue;
            }
            normalized.insert(entry.id.trim().to_ascii_lowercase(), folder_name.to_owned());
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
                .any(|entry| entry.eq_ignore_ascii_case(folder_name))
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
}
