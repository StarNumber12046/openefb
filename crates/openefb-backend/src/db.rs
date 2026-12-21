//! SQLite schema and migrations for the backend.
//!
//! The backend stores local accounts, their access and refresh tokens, the
//! application catalogue, and the index of ingested assets in a single
//! SQLite file.

use serde::Serialize;
use rusqlite::Connection;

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
            created_at       TEXT NOT NULL DEFAULT (datetime('now'))
        );

        -- Access and refresh tokens issued to local accounts.
        CREATE TABLE IF NOT EXISTS tokens (
            id             INTEGER PRIMARY KEY AUTOINCREMENT,
            account_id     INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
            access_token   TEXT NOT NULL UNIQUE,
            refresh_token  TEXT NOT NULL UNIQUE,
            created_at     TEXT NOT NULL DEFAULT (datetime('now')),
            expires_at     TEXT NOT NULL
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

        -- Operator credential metadata (not the credential itself).
        CREATE TABLE IF NOT EXISTS operator (
            id              INTEGER PRIMARY KEY CHECK (id = 1),
            efbx_user_id    TEXT,
            last_refreshed  TEXT
        );
    "
    )?;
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
         WHERE t.access_token = ?1 AND t.expires_at > datetime('now')",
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
         WHERE t.refresh_token = ?1 AND t.expires_at > datetime('now')",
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

#[cfg(test)]
mod tests {
    use super::migrate;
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
        assert_eq!(count, 7);
    }
}
