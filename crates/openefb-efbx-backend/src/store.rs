//! Local persistence for the efbx.io backend.
//!
//! The backend replaces the efbX cloud, so it owns its own account state,
//! application catalogue, billing records and social state. Everything lives
//! below one data root and is written atomically, so that a crash never
//! leaves a half-written document behind.

use reqwest::Client;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use serde_json::{Map, Value};
use tracing::{error, info};

/// The name of the per-user document that holds the catalogue of the
/// applications.
///
/// Every account owns its own document below the `users` folder of the data
/// root, for example `users/<user_id>/apps.json`. The document carries the
/// members of the answer of `getUserApps.php`: `apps`, `appOrder` and, when
/// the order has one, `orderRevision`. The document is read on every request,
/// so it may change while the backend runs.
pub const CATALOGUE_FILE_NAME: &str = "apps.json";

/// The name of the file of the data root that holds the catalogue of the
/// application store.
pub const APP_STORE_FILE_NAME: &str = "appstore.json";

/// The name of the document that holds the session of the sync tool.
///
/// The backend reads it only to migrate a legacy global catalogue into the
/// per-user document of the account that synced it.
const AUTH_FILE_NAME: &str = "auth.json";

/// The path of the per-user catalogue document of one account.
pub fn user_catalogue_path(root: &Path, user_id: &str) -> PathBuf {
    root.join("users")
        .join(sanitize_identifier(user_id))
        .join(CATALOGUE_FILE_NAME)
}

/// The account of one pilot.
#[derive(Debug, Clone, Default)]
pub struct Account {
    /// The user id of the account.
    pub user_id: String,
    /// The username of the pilot.
    pub username: String,
    /// The email address of the pilot.
    pub email: String,
    /// The first name of the pilot.
    pub first_name: String,
    /// The last name of the pilot.
    pub last_name: String,
    /// The profile image identifier of the pilot.
    pub user_img: String,
    /// The Base64 AES key that unlocks the encrypted application archives.
    pub aes_code: String,
    /// Whether the account has a premium subscription.
    pub premium: bool,
    /// Whether the account is a founder account.
    pub founder: bool,
    /// Whether the account may use the development environment.
    pub has_dev_env: bool,
    /// The folder of the development environment.
    pub dev_env_folder: String,
    /// The user group that selects the repository stream.
    pub user_group: i64,
    /// The device identity that the account is bound to.
    pub device_identity: String,
    /// The refresh token of the account.
    pub refresh_token: String,
}

impl Account {
    /// Reads an account from its stored document.
    fn from_value(value: &Value) -> Option<Self> {
        let map = value.as_object()?;
        let read = |key: &str| {
            map.get(key)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_owned()
        };
        let flag = |key: &str| map.get(key).and_then(Value::as_bool).unwrap_or(false);
        Some(Self {
            user_id: read("userId"),
            username: read("username"),
            email: read("email"),
            first_name: read("userFirst"),
            last_name: read("userLast"),
            user_img: read("userImg"),
            aes_code: read("aesCode"),
            premium: flag("isPremium"),
            founder: flag("isFounder"),
            has_dev_env: flag("hasDevEnv"),
            dev_env_folder: read("devEnvFolder"),
            user_group: map.get("userGroup").and_then(Value::as_i64).unwrap_or(0),
            device_identity: read("deviceIdentity"),
            refresh_token: read("refreshToken"),
        })
    }

    /// Writes the account to its stored document.
    fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("userId".to_owned(), Value::String(self.user_id.clone()));
        map.insert("username".to_owned(), Value::String(self.username.clone()));
        map.insert("email".to_owned(), Value::String(self.email.clone()));
        map.insert(
            "userFirst".to_owned(),
            Value::String(self.first_name.clone()),
        );
        map.insert("userLast".to_owned(), Value::String(self.last_name.clone()));
        map.insert("userImg".to_owned(), Value::String(self.user_img.clone()));
        map.insert("aesCode".to_owned(), Value::String(self.aes_code.clone()));
        map.insert("isPremium".to_owned(), Value::Bool(self.premium));
        map.insert("isFounder".to_owned(), Value::Bool(self.founder));
        map.insert("hasDevEnv".to_owned(), Value::Bool(self.has_dev_env));
        map.insert(
            "devEnvFolder".to_owned(),
            Value::String(self.dev_env_folder.clone()),
        );
        map.insert("userGroup".to_owned(), Value::from(self.user_group));
        map.insert(
            "deviceIdentity".to_owned(),
            Value::String(self.device_identity.clone()),
        );
        map.insert(
            "refreshToken".to_owned(),
            Value::String(self.refresh_token.clone()),
        );
        Value::Object(map)
    }
}

/// The state that the backend owns.
pub struct Store {
    /// The directory that holds every document of the backend.
    root: PathBuf,
    /// The accounts of the backend, by access code.
    accounts: RwLock<BTreeMap<String, Account>>,
    /// The catalogue of the application store.
    app_store: RwLock<Value>,
    /// The developer keys of the backend.
    developer_keys: RwLock<Vec<String>>,
    /// The billing record of every account.
    billing: RwLock<BTreeMap<String, Value>>,
    /// The social state of every account.
    social: RwLock<BTreeMap<String, Value>>,
    /// The Discord link of every account.
    discord: RwLock<BTreeMap<String, Value>>,
    /// The Raven link of every account.
    raven: RwLock<BTreeMap<String, Value>>,
    /// The score of every account in the game of the bird that flies.
    flappybird: RwLock<BTreeMap<String, i64>>,
    /// The tickets that the backend gave to the pictures of Discord.
    tickets: RwLock<BTreeMap<String, String>>,
}

impl Store {
    /// Opens the store below the given root and loads its documents.
    pub fn open(root: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(root.join("users"))?;
        let store = Self {
            accounts: RwLock::new(BTreeMap::new()),
            app_store: RwLock::new(Value::Object(Map::new())),
            developer_keys: RwLock::new(Vec::new()),
            billing: RwLock::new(BTreeMap::new()),
            social: RwLock::new(BTreeMap::new()),
            discord: RwLock::new(BTreeMap::new()),
            raven: RwLock::new(BTreeMap::new()),
            flappybird: RwLock::new(BTreeMap::new()),
            tickets: RwLock::new(BTreeMap::new()),
            root,
        };
        store.load();
        Ok(store)
    }

    /// The root of the store.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Loads every document of the store.
    fn load(&self) {
        if let Some(value) = read_json(&self.root.join("accounts.json")) {
            if let Some(map) = value.as_object() {
                let mut accounts = self.accounts.write().unwrap_or_else(|e| e.into_inner());
                for (code, account) in map {
                    if let Some(account) = Account::from_value(account) {
                        accounts.insert(code.clone(), account);
                    }
                }
            }
        }
        if let Some(value) = read_json(&self.root.join("appstore.json")) {
            if let Ok(mut store) = self.app_store.write() {
                *store = value;
            }
        }
        if let Some(value) = read_json(&self.root.join("developer-keys.json")) {
            if let Some(keys) = value.as_array() {
                let keys = keys
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect();
                if let Ok(mut stored) = self.developer_keys.write() {
                    *stored = keys;
                }
            }
        }
        for (name, slot) in [
            ("billing.json", 0usize),
            ("social.json", 1),
            ("discord.json", 2),
            ("raven.json", 3),
            ("flappybird.json", 4),
        ] {
            let Some(value) = read_json(&self.root.join(name)) else {
                continue;
            };
            let Some(map) = value.as_object() else {
                continue;
            };
            let entries: BTreeMap<String, Value> = map
                .iter()
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            match slot {
                0 => self.set_map(&self.billing, entries),
                1 => self.set_map(&self.social, entries),
                2 => self.set_map(&self.discord, entries),
                3 => self.set_map(&self.raven, entries),
                _ => {
                    let mut converted = BTreeMap::new();
                    for (key, value) in entries {
                        if let Some(score) = value.as_i64() {
                            converted.insert(key, score);
                        }
                    }
                    if let Ok(mut stored) = self.flappybird.write() {
                        *stored = converted;
                    }
                }
            }
        }

        self.migrate_legacy_catalogue();
    }

    /// Replaces the content of a map slot.
    fn set_map(&self, slot: &RwLock<BTreeMap<String, Value>>, entries: BTreeMap<String, Value>) {
        if let Ok(mut stored) = slot.write() {
            *stored = entries;
        }
    }

    /// The account that the access code names.
    pub fn account(&self, code: &str) -> Option<Account> {
        let code = code.trim();
        if code.is_empty() {
            return None;
        }
        self.accounts
            .read()
            .ok()
            .and_then(|accounts| accounts.get(code).cloned())
    }

    /// The account that owns the refresh token.
    pub fn account_by_refresh_token(&self, refresh_token: &str) -> Option<Account> {
        let refresh_token = refresh_token.trim();
        if refresh_token.is_empty() {
            return None;
        }
        self.accounts.read().ok().and_then(|accounts| {
            accounts
                .values()
                .find(|account| account.refresh_token == refresh_token)
                .cloned()
        })
    }

    /// The account that owns the user id.
    pub fn account_by_user_id(&self, user_id: &str) -> Option<Account> {
        let user_id = user_id.trim();
        if user_id.is_empty() {
            return None;
        }
        self.accounts.read().ok().and_then(|accounts| {
            accounts
                .values()
                .find(|account| account.user_id == user_id)
                .cloned()
        })
    }

    /// Adds an account and returns the access code that names it.
    pub fn insert_account(&self, code: String, account: Account) {
        if let Ok(mut accounts) = self.accounts.write() {
            accounts.insert(code, account);
        }
        let _ = self.save_accounts();
    }

    /// Binds the identity of an installation to an account.
    ///
    /// The original binds an account to the identity of the installation that
    /// reads it. The backend binds the identity that the portal of the
    /// account sends with the registration, and it binds the identity that a
    /// request names when the account has none.
    ///
    /// The answer is the account with its identity, or `None` when the access
    /// code names no account.
    pub fn bind_device_identity(&self, code: &str, identity: &str) -> Option<Account> {
        let identity = identity.trim();
        if identity.is_empty() {
            return self.account(code);
        }
        let account = self.account(code)?;
        if !account.device_identity.is_empty() {
            return Some(account);
        }
        let mut account = account;
        account.device_identity = identity.to_owned();
        self.insert_account(code.trim().to_owned(), account.clone());
        Some(account)
    }

    /// Gives an account the key of the encrypted archives.
    ///
    /// The key that the operator configured wins over the key that the
    /// account received when it was created, so that the operator can change
    /// the key of the archives without recreating the accounts.
    ///
    /// The answer is the account with its key, or `None` when the access code
    /// names no account.
    pub fn set_aes_code(&self, code: &str, aes_code: &str) -> Option<Account> {
        let aes_code = aes_code.trim();
        if aes_code.is_empty() {
            return self.account(code);
        }
        let mut account = self.account(code)?;
        if account.aes_code == aes_code {
            return Some(account);
        }
        account.aes_code = aes_code.to_owned();
        self.insert_account(code.trim().to_owned(), account.clone());
        Some(account)
    }

    /// Refreshes the access codes of all accounts that have a refresh token,
    /// by calling `refreshTokens.php` on the original efbX backend.
    ///
    /// This keeps the backend's access codes current without requiring the
    /// pilot to sign in again. Accounts whose refresh token has expired are
    /// left unchanged.
    pub async fn refresh_all_access_codes(&self, client: &Client, auth_origin: &str) {
        let accounts: Vec<(String, Account)> = {
            let guard = match self.accounts.read() {
                Ok(g) => g.clone(),
                Err(_) => return,
            };
            guard
                .iter()
                .map(|(code, acc)| (code.clone(), acc.clone()))
                .collect()
        };

        for (old_code, mut account) in accounts {
            let refresh_token = account.refresh_token.trim().to_owned();
            if refresh_token.is_empty() {
                continue;
            }

            let url = format!(
                "{}/auth/refreshTokens.php",
                auth_origin.trim_end_matches('/')
            );
            let response = match client
                .post(&url)
                .form(&[("refresh_token", &refresh_token)])
                .send()
                .await
            {
                Ok(r) => r,
                Err(_) => continue,
            };
            if !response.status().is_success() {
                continue;
            }
            let body = match response.text().await {
                Ok(b) => b,
                Err(_) => continue,
            };
            if body.trim() == "invalid" {
                continue;
            }
            let document: Value = match serde_json::from_str(&body) {
                Ok(d) => d,
                Err(_) => continue,
            };
            let Some(new_access_code) = document
                .get("token")
                .and_then(Value::as_str)
                .map(|t| t.trim().to_owned())
            else {
                continue;
            };
            let new_refresh_token = document
                .get("refresh_token")
                .and_then(Value::as_str)
                .map(|t| t.trim().to_owned())
                .unwrap_or(refresh_token.clone());

            account.refresh_token = new_refresh_token;

            if let Ok(mut guard) = self.accounts.write() {
                guard.remove(&old_code);
                guard.insert(new_access_code.clone(), account);
            }
            if let Err(error) = self.save_accounts() {
                error!(%error, "failed to persist refreshed account");
            } else {
                info!(
                    old_code = %old_code,
                    new_code = %new_access_code,
                    "refreshed access code for account"
                );
            }
        }
    }

    /// Writes the accounts of the backend.
    fn save_accounts(&self) -> std::io::Result<()> {
        let accounts = self
            .accounts
            .read()
            .map_err(|e| std::io::Error::other(e.to_string()))?;
        let mut map = Map::new();
        for (code, account) in accounts.iter() {
            map.insert(code.clone(), account.to_value());
        }
        let value = Value::Object(map);
        let text = serde_json::to_vec_pretty(&value)?;
        let temporary = self.root.join("accounts.json.tmp");
        std::fs::write(&temporary, &text)?;
        std::fs::rename(&temporary, self.root.join("accounts.json"))?;
        Ok(())
    }

    /// The number of the accounts of the backend.
    pub fn account_count(&self) -> usize {
        self.accounts
            .read()
            .map(|accounts| accounts.len())
            .unwrap_or(0)
    }

    /// The number of the entries of the catalogue of the application store.
    pub fn app_store_entries(&self) -> usize {
        self.app_store()
            .get("apps")
            .and_then(Value::as_array)
            .map(Vec::len)
            .unwrap_or(0)
    }

    /// The catalogue of the applications of an account.
    ///
    /// The keys of the catalogue are the identifiers of the applications and
    /// every member carries the folder name of the application. The document
    /// of the account lives at `users/<user_id>/apps.json`.
    pub fn user_apps(&self, user_id: &str) -> Value {
        self.user_catalogue_document(user_id)
            .get("apps")
            .cloned()
            .unwrap_or_else(|| Value::Object(Map::new()))
    }

    /// Replaces the catalogue of the applications of an account.
    ///
    /// The `apps` member of the per-user document is replaced while the
    /// order and the order revision of the document are preserved.
    pub fn set_user_apps(&self, user_id: &str, value: Value) {
        let mut document = self.user_catalogue_document(user_id);
        if !document.is_object() {
            document = Value::Object(Map::new());
        }
        let map = document.as_object_mut().expect("the document is an object");
        map.insert("apps".to_owned(), value);
        write_json(
            &self.user_folder(user_id).join(CATALOGUE_FILE_NAME),
            &document,
        );
    }

    /// The per-user catalogue document of an account.
    ///
    /// The document lives at `users/<user_id>/apps.json` and holds the
    /// complete catalogue of the account: its applications, their order and
    /// the order revision.
    fn user_catalogue_document(&self, user_id: &str) -> Value {
        read_json(&self.user_folder(user_id).join(CATALOGUE_FILE_NAME))
            .unwrap_or_else(|| Value::Object(Map::new()))
    }

    /// The catalogue of the applications that the backend serves to an
    /// account.
    ///
    /// The per-user document of the account is the catalogue. It is read on
    /// every request, so it may change while the backend runs. The
    /// applications that the pilot adds or removes are kept in the same
    /// document: an added application overrides the catalogue and a removal
    /// of a catalogue application stays removed.
    pub fn catalogue_of(&self, user_id: &str) -> Catalogue {
        catalogue_of_document(&self.user_catalogue_document(user_id))
    }

    /// The catalogue of the application store.
    ///
    /// The document that the operator placed down is read on every request,
    /// so that it may change while the backend runs.
    pub fn app_store(&self) -> Value {
        if let Some(document) = read_json(&self.root.join(APP_STORE_FILE_NAME)) {
            return document;
        }
        self.app_store
            .read()
            .ok()
            .map(|store| store.clone())
            .unwrap_or_else(|| Value::Object(Map::new()))
    }

    /// Replaces the catalogue of the application store.
    pub fn set_app_store(&self, value: Value) {
        if let Ok(mut store) = self.app_store.write() {
            *store = value;
        }
        write_json(&self.root.join("appstore.json"), &self.app_store());
    }

    /// Every developer key of the backend, in the form `<user id>:<key>`.
    pub fn all_developer_keys(&self) -> Vec<String> {
        self.developer_keys
            .read()
            .ok()
            .map(|keys| keys.clone())
            .unwrap_or_default()
    }

    /// The developer key of an account.
    pub fn developer_key(&self, user_id: &str) -> Option<String> {
        self.developer_keys.read().ok().and_then(|keys| {
            keys.iter()
                .find_map(|entry| entry.strip_prefix(&format!("{user_id}:")))
                .map(str::to_owned)
        })
    }

    /// Replaces the developer key of an account.
    pub fn set_developer_key(&self, user_id: &str, key: String) {
        if let Ok(mut keys) = self.developer_keys.write() {
            let prefix = format!("{user_id}:");
            keys.retain(|entry| !entry.starts_with(&prefix));
            if !key.trim().is_empty() {
                keys.push(format!("{prefix}{}", key.trim()));
            }
        }
        let value = Value::Array(
            self.all_developer_keys()
                .into_iter()
                .map(Value::String)
                .collect(),
        );
        write_json(&self.root.join("developer-keys.json"), &value);
    }

    /// The version that the backend publishes.
    ///
    /// The launcher of efbX compares the version that it publishes with the
    /// version that it has installed. The backend keeps the version in the
    /// file `version.json` of its data root and publishes the version of the
    /// connector when the file is missing.
    pub fn latest_version(&self) -> String {
        read_json(&self.root.join("version.json"))
            .and_then(|value| {
                value
                    .get("latestVersion")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|version| !version.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "1.0.0".to_owned())
    }

    /// The address of the installer of the update.
    ///
    /// The address names the service of the update of `api2.efbx.io`, which
    /// the backend serves on the path `/update`.
    pub fn updater_url(&self) -> String {
        read_json(&self.root.join("version.json"))
            .and_then(|value| {
                value
                    .get("autoDownload")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|url| !url.is_empty())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "https://api2.efbx.io/update/efbX_Updater.exe".to_owned())
    }

    /// The accounts that played the game of the bird that flies.
    pub fn flappybird_users(&self) -> Vec<String> {
        self.flappybird
            .read()
            .ok()
            .map(|scores| scores.keys().cloned().collect())
            .unwrap_or_default()
    }

    /// Whether the backend gave the ticket.
    ///
    /// The ticket carries a picture of Discord or a picture of the social
    /// network of efbX.
    pub fn has_ticket(&self, ticket: &str) -> bool {
        let ticket = ticket.trim();
        if ticket.is_empty() {
            return false;
        }
        self.tickets
            .read()
            .ok()
            .map(|tickets| tickets.contains_key(ticket))
            .unwrap_or(false)
    }

    /// Records a ticket that the backend gave.
    pub fn add_ticket(&self, ticket: &str, purpose: &str) {
        if let Ok(mut tickets) = self.tickets.write() {
            tickets.insert(ticket.to_owned(), purpose.to_owned());
        }
    }

    /// Writes a picture under the name of its ticket.
    ///
    /// The pictures live below the folder `screenshots` of the data root.
    pub fn save_screenshot(&self, ticket: &str, bytes: &[u8]) {
        let folder = self.root.join("screenshots");
        if std::fs::create_dir_all(&folder).is_err() {
            return;
        }
        let path = folder.join(format!("{}.bin", sanitize_identifier(ticket)));
        let _ = std::fs::write(path, bytes);
    }

    /// Reads an asset of the backend from the `assets` folder of the data
    /// root.
    ///
    /// The path is relative and may not leave the folder.
    pub fn read_asset(&self, relative: &str) -> Option<Vec<u8>> {
        let path = self.root.join("assets").join(relative);
        let canonical_root = self.root.join("assets").canonicalize().ok()?;
        let canonical = path.canonicalize().ok()?;
        if !canonical.starts_with(&canonical_root) {
            return None;
        }
        std::fs::read(canonical).ok()
    }

    /// Replaces the developer keys of the backend.
    pub fn set_developer_keys(&self, keys: Vec<String>) {
        if let Ok(mut stored) = self.developer_keys.write() {
            *stored = keys;
        }
        let value = Value::Array(
            self.all_developer_keys()
                .into_iter()
                .map(Value::String)
                .collect(),
        );
        write_json(&self.root.join("developer-keys.json"), &value);
    }

    /// The order of the applications of an account.
    ///
    /// The order travels in the `appOrder` member of the per-user catalogue
    /// document of the account.
    pub fn app_order(&self, user_id: &str) -> Vec<String> {
        self.user_catalogue_document(user_id)
            .get("appOrder")
            .and_then(Value::as_array)
            .map(|entries| {
                entries
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Replaces the order of the applications of an account.
    ///
    /// The `appOrder` member of the per-user catalogue document is replaced
    /// while the applications and the order revision are preserved.
    pub fn set_app_order(&self, user_id: &str, order: Vec<String>) {
        let mut document = self.user_catalogue_document(user_id);
        if !document.is_object() {
            document = Value::Object(Map::new());
        }
        let map = document.as_object_mut().expect("the document is an object");
        map.insert(
            "appOrder".to_owned(),
            Value::Array(order.iter().cloned().map(Value::String).collect()),
        );
        write_json(
            &self.user_folder(user_id).join(CATALOGUE_FILE_NAME),
            &document,
        );
    }

    /// The revision of the order of the applications of an account.
    ///
    /// The revision travels in the `orderRevision` member of the per-user
    /// catalogue document of the account.
    pub fn order_revision(&self, user_id: &str) -> Option<String> {
        self.user_catalogue_document(user_id)
            .get("orderRevision")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|revision| !revision.is_empty())
            .map(str::to_owned)
    }

    /// Replaces the revision of the order of the applications of an account.
    pub fn set_order_revision(&self, user_id: &str, revision: String) {
        let mut document = self.user_catalogue_document(user_id);
        if !document.is_object() {
            document = Value::Object(Map::new());
        }
        let map = document.as_object_mut().expect("the document is an object");
        map.insert("orderRevision".to_owned(), Value::String(revision));
        write_json(
            &self.user_folder(user_id).join(CATALOGUE_FILE_NAME),
            &document,
        );
    }

    /// The billing record of an account.
    pub fn billing(&self, user_id: &str) -> Value {
        self.read_slot(&self.billing, user_id, "billing")
    }

    /// Replaces the billing record of an account.
    pub fn set_billing(&self, user_id: &str, value: Value) {
        self.write_slot(&self.billing, user_id, "billing", value);
    }

    /// The social state of an account.
    pub fn social(&self, user_id: &str) -> Value {
        self.read_slot(&self.social, user_id, "social")
    }

    /// Replaces the social state of an account.
    pub fn set_social(&self, user_id: &str, value: Value) {
        self.write_slot(&self.social, user_id, "social", value);
    }

    /// The Discord link of an account.
    pub fn discord(&self, user_id: &str) -> Value {
        self.read_slot(&self.discord, user_id, "discord")
    }

    /// Replaces the Discord link of an account.
    pub fn set_discord(&self, user_id: &str, value: Value) {
        self.write_slot(&self.discord, user_id, "discord", value);
    }

    /// The Raven link of an account.
    pub fn raven(&self, user_id: &str) -> Value {
        self.read_slot(&self.raven, user_id, "raven")
    }

    /// Replaces the Raven link of an account.
    pub fn set_raven(&self, user_id: &str, value: Value) {
        self.write_slot(&self.raven, user_id, "raven", value);
    }

    /// The score of an account in the game of the bird that flies.
    pub fn flappybird_score(&self, user_id: &str) -> i64 {
        self.flappybird
            .read()
            .ok()
            .and_then(|scores| scores.get(user_id).copied())
            .unwrap_or_default()
    }

    /// Replaces the score of an account in the game of the bird that flies.
    pub fn set_flappybird_score(&self, user_id: &str, score: i64) {
        if let Ok(mut scores) = self.flappybird.write() {
            scores.insert(user_id.to_owned(), score);
        }
        self.save_map(
            "flappybird.json",
            &self
                .flappybird
                .read()
                .map(|scores| {
                    scores
                        .iter()
                        .map(|(key, value)| (key.clone(), Value::from(*value)))
                        .collect()
                })
                .unwrap_or_default(),
        );
    }

    /// Reads the document of one account of a slot.
    fn read_slot(
        &self,
        slot: &RwLock<BTreeMap<String, Value>>,
        user_id: &str,
        name: &str,
    ) -> Value {
        let stored = slot
            .read()
            .ok()
            .and_then(|entries| entries.get(user_id).cloned())
            .unwrap_or_else(|| Value::Object(Map::new()));
        if stored.as_object().is_some_and(|map| !map.is_empty()) {
            return stored;
        }
        // The document of an account may also live in its own folder.
        read_json(&self.user_folder(user_id).join(format!("{name}.json")))
            .unwrap_or_else(|| Value::Object(Map::new()))
    }

    /// Writes the document of one account of a slot.
    fn write_slot(
        &self,
        slot: &RwLock<BTreeMap<String, Value>>,
        user_id: &str,
        name: &str,
        value: Value,
    ) {
        if let Ok(mut entries) = slot.write() {
            entries.insert(user_id.to_owned(), value.clone());
        }
        write_json(
            &self.user_folder(user_id).join(format!("{name}.json")),
            &value,
        );
    }

    /// The folder that holds the documents of one account.
    fn user_folder(&self, user_id: &str) -> PathBuf {
        self.root.join("users").join(sanitize_identifier(user_id))
    }

    /// Migrates the legacy global catalogue document into the per-user
    /// document of the account that the sync tool synced.
    ///
    /// The backend used to serve one global `apps.json` to every account. The
    /// document is moved into `users/<user_id>/apps.json` of the local
    /// account, derived from the refresh token of the sync tool session
    /// matched against `accounts.json`, so that the pilot does not lose their
    /// home screen. The migration only runs when the per-user document does
    /// not exist yet, so a previously migrated catalogue is never
    /// overwritten by the stale global document.
    fn migrate_legacy_catalogue(&self) {
        let global = self.root.join(CATALOGUE_FILE_NAME);
        let Some(document) = read_json(&global) else {
            return;
        };
        let Some(user_id) = self.local_user_id_from_session() else {
            return;
        };
        let target = user_catalogue_path(&self.root, &user_id);
        if target.is_file() {
            return;
        }
        write_json(&target, &document);
    }

    /// The local user id of the account that the sync tool synced.
    ///
    /// The refresh token of the sync tool session (`auth.json`) is matched
    /// against the accounts of `accounts.json` (the same semantics as
    /// `account_by_refresh_token`). When several accounts share the refresh
    /// token, the first match wins, which is the account that synced the
    /// catalogue.
    fn local_user_id_from_session(&self) -> Option<String> {
        let session = read_json(&self.root.join(AUTH_FILE_NAME))?;
        let refresh_token = session
            .get("refreshToken")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|token| !token.is_empty())?;
        let accounts = read_json(&self.root.join("accounts.json"))?;
        let map = accounts.as_object()?;
        for (_code, account) in map {
            if let Some(account) = Account::from_value(account) {
                if account.refresh_token == refresh_token {
                    return Some(account.user_id);
                }
            }
        }
        None
    }

    /// Writes a map of documents to a file of the root.
    fn save_map(&self, name: &str, entries: &BTreeMap<String, Value>) {
        let mut map = Map::new();
        for (key, value) in entries {
            map.insert(key.clone(), value.clone());
        }
        write_json(&self.root.join(name), &Value::Object(map));
    }
}

/// Reads a JSON document and returns `None` when it is missing or malformed.
fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// The catalogue of the applications that the backend serves to an account.
#[derive(Debug, Default, Clone)]
pub struct Catalogue {
    /// The applications of the account, by identifier.
    pub apps: Map<String, Value>,
    /// The identifiers of the applications in the order of the home screen.
    pub order: Vec<String>,
    /// The revision of the order, when the order has one.
    pub revision: Option<String>,
}

/// Reads the catalogue that a document of the data root names.
///
/// The document carries the members of the answer of `getUserApps.php`. A
/// document without the `apps` member is read as the map of the applications
/// itself, so that the operator may place a bare catalogue down.
fn catalogue_of_document(document: &Value) -> Catalogue {
    let Some(map) = document.as_object() else {
        return Catalogue::default();
    };

    let apps = match map.get("apps") {
        Some(Value::Object(apps)) => apps.clone(),
        _ if map.contains_key("apps") => Map::new(),
        // The document is the map of the applications itself.
        _ => map.clone(),
    };
    let order = map
        .get("appOrder")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let revision = map
        .get("orderRevision")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|revision| !revision.is_empty())
        .map(str::to_owned);

    Catalogue {
        apps,
        order,
        revision,
    }
}

/// Writes a JSON document through a temporary file and an atomic rename.
fn write_json(path: &Path, value: &Value) {
    let Some(parent) = path.parent() else {
        return;
    };
    if std::fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(text) = serde_json::to_vec_pretty(value) else {
        return;
    };
    let temporary = parent.join(format!(
        "{}.tmp",
        path.file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "document".to_owned())
    ));
    if std::fs::write(&temporary, &text).is_err() {
        return;
    }
    if std::fs::rename(&temporary, path).is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
}

/// Keeps only the characters that may appear in a folder name.
fn sanitize_identifier(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "unknown".to_owned()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use super::{read_json, sanitize_identifier, Account, Store};
    use serde_json::json;

    #[test]
    fn reads_and_writes_an_account() {
        let account = Account {
            user_id: "42".to_owned(),
            username: "Pilot".to_owned(),
            premium: true,
            ..Account::default()
        };
        let value = account.to_value();
        let restored = Account::from_value(&value).expect("the account");
        assert_eq!(restored.user_id, "42");
        assert_eq!(restored.username, "Pilot");
        assert!(restored.premium);
    }

    #[test]
    fn keeps_the_folder_name_safe() {
        assert_eq!(sanitize_identifier("../etc"), "___etc");
        assert_eq!(sanitize_identifier(""), "unknown");
        assert_eq!(sanitize_identifier("ok-name_1"), "ok-name_1");
    }

    #[test]
    fn migrates_the_legacy_catalogue_into_the_per_user_document() {
        let directory = tempfile::tempdir().expect("the folder of the test");
        let root = directory.path();
        std::fs::write(
            root.join("apps.json"),
            r#"{ "apps": { "42": { "folderName": "42" } }, "appOrder": ["42"] }"#,
        )
        .expect("write the global catalogue");
        std::fs::write(
            root.join("auth.json"),
            r#"{ "accessCode": "abc", "refreshToken": "refresh-1" }"#,
        )
        .expect("write the session");
        std::fs::write(
            root.join("accounts.json"),
            r#"{ "code-1": { "userId": "7", "refreshToken": "refresh-1" } }"#,
        )
        .expect("write the accounts");

        let _store = Store::open(root.to_path_buf()).expect("open the store");

        let migrated = root.join("users").join("7").join("apps.json");
        assert!(migrated.is_file(), "the legacy catalogue is migrated");
        let document = read_json(&migrated).expect("read the migrated catalogue");
        assert_eq!(document["apps"]["42"]["folderName"], json!("42"));
        assert_eq!(document["appOrder"], json!(["42"]));
    }

    #[test]
    fn does_not_overwrite_an_existing_per_user_catalogue() {
        let directory = tempfile::tempdir().expect("the folder of the test");
        let root = directory.path();
        std::fs::write(
            root.join("apps.json"),
            r#"{ "apps": { "99": { "folderName": "99" } } }"#,
        )
        .expect("write the global catalogue");
        std::fs::write(root.join("auth.json"), r#"{ "refreshToken": "refresh-1" }"#)
            .expect("write the session");
        std::fs::write(
            root.join("accounts.json"),
            r#"{ "code-1": { "userId": "7", "refreshToken": "refresh-1" } }"#,
        )
        .expect("write the accounts");
        std::fs::create_dir_all(root.join("users").join("7")).expect("create the users folder");
        std::fs::write(
            root.join("users").join("7").join("apps.json"),
            r#"{ "apps": { "42": { "folderName": "42" } } }"#,
        )
        .expect("write the per-user catalogue");

        let _store = Store::open(root.to_path_buf()).expect("open the store");

        let document = read_json(&root.join("users").join("7").join("apps.json"))
            .expect("read the per-user catalogue");
        assert_eq!(document["apps"]["42"]["folderName"], json!("42"));
        assert!(
            document["apps"].get("99").is_none(),
            "the legacy catalogue is not merged"
        );
    }
}
