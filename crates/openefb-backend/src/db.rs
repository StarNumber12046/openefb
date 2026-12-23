//! SQLite schema and migrations for the backend.
//!
//! The backend stores local accounts, their access and refresh tokens, the
//! application catalogue, and the index of ingested assets in a single
//! SQLite file.

use rusqlite::Connection;
use serde::Serialize;

/// A local account owned by this Instance.
#[derive(Debug, Clone, Serialize)]
pub struct Account {
    pub id: i64,
    pub username: String,
    pub email: String,
    pub is_premium: bool,
    pub is_founder: bool,
    pub is_developer: bool,
    pub device_identity: Option<String>,
}

/// Runs all migrations against the database. Safe to call repeatedly.
pub fn migrate(db: &Connection) -> Result<(), rusqlite::Error> {
    db.execute_batch(
        "
        -- Local accounts owned by this Instance.
        CREATE TABLE IF NOT EXISTS accounts (
            id               INTEGER PRIMARY KEY AUTOINCREMENT,
            username         TEXT NOT NULL UNIQUE,
            email            TEXT NOT NULL UNIQUE,
            password_hash    TEXT NOT NULL,
            is_premium       INTEGER NOT NULL DEFAULT 0,
            is_founder       INTEGER NOT NULL DEFAULT 0,
            is_developer     INTEGER NOT NULL DEFAULT 0,
            device_identity  TEXT,
            created_at       TEXT NOT NULL DEFAULT (datetime('now'))
        );

        -- Access and refresh tokens issued to local accounts.
        CREATE TABLE IF NOT EXISTS tokens (
            id               INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id       INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            access_token     TEXT NOT NULL UNIQUE,
            refresh_token    TEXT NOT NULL UNIQUE,
            device_identity  TEXT,
            created_at       TEXT NOT NULL DEFAULT (datetime('now')),
            expires_at       TEXT NOT NULL
        );

        -- The application catalogue visible to each account.
        CREATE TABLE IF NOT EXISTS catalogue_entries (
            id           TEXT NOT NULL,
            account_id   INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            folder_name  TEXT NOT NULL,
            app_name     TEXT,
            app_img      TEXT,
            app_hash     TEXT,
            app_description TEXT,
            auto_open    TEXT,
            PRIMARY KEY (id, account_id)
        );

        -- The order of applications for each account.
        CREATE TABLE IF NOT EXISTS app_order (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            position   INTEGER NOT NULL,
            app_id     TEXT NOT NULL,
            PRIMARY KEY (account_id, position)
        );

        -- Index of ingested assets, keyed by upstream revision/hash.
        CREATE TABLE IF NOT EXISTS asset_cache (
            key           TEXT PRIMARY KEY,
            upstream_url  TEXT NOT NULL,
            content_type  TEXT,
            content       BLOB NOT NULL,
            fetched_at    TEXT NOT NULL DEFAULT (datetime('now'))
        );

        -- Applications installed by a local account beyond the operator's
        -- upstream catalogue.
        CREATE TABLE IF NOT EXISTS removed_user_apps (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            app_id     TEXT NOT NULL,
            PRIMARY KEY (account_id, app_id)
        );

        -- Operator credential metadata (not the credential itself).
        CREATE TABLE IF NOT EXISTS operator (
            id              INTEGER PRIMARY KEY CHECK (id = 1),
            efbx_user_id    TEXT,
            last_refreshed  TEXT
        );

        CREATE TABLE IF NOT EXISTS social_requests (
            sender_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            recipient_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            PRIMARY KEY (sender_id, recipient_id), CHECK (sender_id <> recipient_id)
        );
        CREATE TABLE IF NOT EXISTS social_friends (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            friend_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            PRIMARY KEY (account_id, friend_id), CHECK (account_id <> friend_id)
        );
        CREATE TABLE IF NOT EXISTS social_blocks (
            account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            blocked_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            PRIMARY KEY (account_id, blocked_id), CHECK (account_id <> blocked_id)
        );
        CREATE TABLE IF NOT EXISTS social_privacy (
            account_id INTEGER PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
            presence TEXT NOT NULL DEFAULT 'friends',
            screenshots TEXT NOT NULL DEFAULT 'friends'
        );
        CREATE TABLE IF NOT EXISTS social_screenshots (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            owner_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            client_id TEXT NOT NULL,
            flight_id TEXT NOT NULL DEFAULT '', aircraft TEXT NOT NULL DEFAULT 'Unknown',
            latitude REAL, longitude REAL, location_mode TEXT NOT NULL DEFAULT 'none',
            taken_at TEXT NOT NULL DEFAULT '', image BLOB, thumbnail BLOB,
            share_key TEXT UNIQUE,
            created_at TEXT NOT NULL DEFAULT (datetime('now')),
            UNIQUE(owner_id, client_id)
        );
        CREATE TABLE IF NOT EXISTS social_screenshot_uploads (
            token TEXT PRIMARY KEY,
            owner_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            client_id TEXT NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('image','thumbnail')),
            content BLOB,
            created_at TEXT NOT NULL DEFAULT (datetime('now'))
        );
    ",
    )?;
    // Upgrade existing databases created before device_identity was added.
    let _ = db.execute("ALTER TABLE accounts ADD COLUMN device_identity TEXT", []);
    let _ = db.execute("ALTER TABLE tokens ADD COLUMN device_identity TEXT", []);
    Ok(())
}

/// Hashes a password with SHA-256.
fn hash_password(password: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(password.as_bytes());
    hex::encode(hasher.finalize())
}

/// Finds an account by its current access token.
pub fn find_account_by_access_token(
    db: &Connection,
    access_token: &str,
) -> Result<Option<Account>, rusqlite::Error> {
    let row = db.query_row(
        "SELECT a.id, a.username, a.email, a.is_premium, a.is_founder, a.is_developer,
                 t.device_identity
         FROM tokens t
         JOIN accounts a ON a.id = t.account_id
         WHERE t.access_token = ?1
           AND CAST(t.expires_at AS INTEGER) > CAST(strftime('%s', 'now') AS INTEGER)",
        rusqlite::params![access_token],
        |row| {
            Ok(Account {
                id: row.get(0)?,
                username: row.get(1)?,
                email: row.get(2)?,
                is_premium: row.get::<_, i64>(3)? != 0,
                is_founder: row.get::<_, i64>(4)? != 0,
                is_developer: row.get::<_, i64>(5)? != 0,
                device_identity: row.get(6)?,
            })
        },
    );
    match row {
        Ok(a) => Ok(Some(a)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Finds an account by its refresh token.
pub fn find_account_by_refresh_token(
    db: &Connection,
    refresh_token: &str,
) -> Result<Option<Account>, rusqlite::Error> {
    let row = db.query_row(
        "SELECT a.id, a.username, a.email, a.is_premium, a.is_founder, a.is_developer,
                 t.device_identity
         FROM tokens t
         JOIN accounts a ON a.id = t.account_id
         WHERE t.refresh_token = ?1
           AND CAST(t.expires_at AS INTEGER) > CAST(strftime('%s', 'now') AS INTEGER)",
        rusqlite::params![refresh_token],
        |row| {
            Ok(Account {
                id: row.get(0)?,
                username: row.get(1)?,
                email: row.get(2)?,
                is_premium: row.get::<_, i64>(3)? != 0,
                is_founder: row.get::<_, i64>(4)? != 0,
                is_developer: row.get::<_, i64>(5)? != 0,
                device_identity: row.get(6)?,
            })
        },
    );
    match row {
        Ok(a) => Ok(Some(a)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Creates a new local account.
pub fn create_account(
    db: &Connection,
    username: &str,
    email: &str,
    password: &str,
) -> Result<Account, rusqlite::Error> {
    let password_hash = hash_password(password);
    db.execute(
        "INSERT INTO accounts (username, email, password_hash)
         VALUES (?1, ?2, ?3)",
        rusqlite::params![username, email, password_hash],
    )?;
    let id = db.last_insert_rowid();
    Ok(Account {
        id,
        username: username.to_owned(),
        email: email.to_owned(),
        is_premium: false,
        is_founder: false,
        is_developer: false,
        device_identity: None,
    })
}

/// Verifies account credentials and returns the account if valid.
pub fn verify_account(
    db: &Connection,
    username: &str,
    password: &str,
) -> Result<Option<Account>, rusqlite::Error> {
    let password_hash = hash_password(password);
    let row = db.query_row(
        "SELECT id, username, email, is_premium, is_founder, is_developer, device_identity
         FROM accounts
         WHERE username = ?1 AND password_hash = ?2",
        rusqlite::params![username, password_hash],
        |row| {
            Ok(Account {
                id: row.get(0)?,
                username: row.get(1)?,
                email: row.get(2)?,
                is_premium: row.get::<_, i64>(3)? != 0,
                is_founder: row.get::<_, i64>(4)? != 0,
                is_developer: row.get::<_, i64>(5)? != 0,
                device_identity: row.get(6)?,
            })
        },
    );
    match row {
        Ok(a) => Ok(Some(a)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Rotates the access token of an account after validation.
pub fn rotate_access_token(
    db: &Connection,
    old_token: &str,
    new_token: &str,
) -> Result<(), rusqlite::Error> {
    db.execute(
        "UPDATE tokens SET access_token = ?1 WHERE access_token = ?2",
        rusqlite::params![new_token, old_token],
    )?;
    Ok(())
}

/// Records an application installed by a local account.
pub fn add_user_app(
    db: &Connection,
    account_id: i64,
    app_id: &str,
    folder_name: &str,
) -> Result<(), rusqlite::Error> {
    db.execute(
        "INSERT OR REPLACE INTO catalogue_entries (id, account_id, folder_name)
         VALUES (?1, ?2, ?3)",
        rusqlite::params![app_id, account_id, folder_name],
    )?;
    db.execute(
        "DELETE FROM removed_user_apps WHERE account_id = ?1 AND app_id = ?2",
        rusqlite::params![account_id, app_id],
    )?;
    Ok(())
}

/// Records an application uninstalled by a local account.
pub fn remove_user_app(
    db: &Connection,
    account_id: i64,
    app_id: &str,
) -> Result<(), rusqlite::Error> {
    db.execute(
        "DELETE FROM catalogue_entries WHERE account_id = ?1 AND id = ?2",
        rusqlite::params![account_id, app_id],
    )?;
    db.execute(
        "INSERT OR REPLACE INTO removed_user_apps (account_id, app_id) VALUES (?1, ?2)",
        rusqlite::params![account_id, app_id],
    )?;
    Ok(())
}

/// Applications installed by a local account beyond the upstream catalogue.
pub fn user_apps(
    db: &Connection,
    account_id: i64,
) -> Result<Vec<(String, String)>, rusqlite::Error> {
    let mut statement =
        db.prepare("SELECT id, folder_name FROM catalogue_entries WHERE account_id = ?1")?;
    let rows = statement.query_map([account_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    rows.collect()
}

/// Applications a local account explicitly uninstalled.
pub fn removed_user_apps(db: &Connection, account_id: i64) -> Result<Vec<String>, rusqlite::Error> {
    let mut statement = db.prepare("SELECT app_id FROM removed_user_apps WHERE account_id = ?1")?;
    let rows = statement.query_map([account_id], |row| row.get(0))?;
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::{add_user_app, migrate, remove_user_app, removed_user_apps, user_apps};
    use rusqlite::Connection;

    #[test]
    fn creates_all_tables() {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        let count: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 8);
    }

    #[test]
    fn records_installs_and_removals_per_account() {
        let db = Connection::open_in_memory().unwrap();
        migrate(&db).unwrap();
        db.execute(
            "INSERT INTO accounts (username, email, password_hash) VALUES ('pilot', 'pilot@test', 'hash')",
            [],
        )
        .unwrap();
        add_user_app(&db, 1, "OVD5DHV", "windy").unwrap();
        assert_eq!(
            user_apps(&db, 1).unwrap(),
            vec![("OVD5DHV".to_owned(), "windy".to_owned())]
        );
        assert!(user_apps(&db, 2).unwrap().is_empty());
        remove_user_app(&db, 1, "OVD5DHV").unwrap();
        assert!(user_apps(&db, 1).unwrap().is_empty());
        assert_eq!(
            removed_user_apps(&db, 1).unwrap(),
            vec!["OVD5DHV".to_owned()]
        );
        add_user_app(&db, 1, "OVD5DHV", "windy").unwrap();
        assert!(removed_user_apps(&db, 1).unwrap().is_empty());
    }
}
