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
    pub discord_id: Option<String>,
    pub discord_username: Option<String>,
    pub discord_avatar: Option<String>,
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
            discord_id       TEXT UNIQUE,
            discord_username TEXT,
            discord_avatar   TEXT,
            created_at       TEXT NOT NULL DEFAULT (datetime('now'))
        );

        CREATE UNIQUE INDEX IF NOT EXISTS accounts_discord_id_idx
            ON accounts(discord_id) WHERE discord_id IS NOT NULL;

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
    // Upgrade existing databases created before device_identity or Discord
    // sign-in was added.
    let _ = db.execute("ALTER TABLE accounts ADD COLUMN device_identity TEXT", []);
    let _ = db.execute("ALTER TABLE tokens ADD COLUMN device_identity TEXT", []);
    let _ = db.execute("ALTER TABLE accounts ADD COLUMN discord_id TEXT", []);
    let _ = db.execute("ALTER TABLE accounts ADD COLUMN discord_username TEXT", []);
    let _ = db.execute("ALTER TABLE accounts ADD COLUMN discord_avatar TEXT", []);
    db.execute_batch(
        "CREATE UNIQUE INDEX IF NOT EXISTS accounts_discord_id_idx
             ON accounts(discord_id) WHERE discord_id IS NOT NULL;",
    )?;
    Ok(())
}

const ACCOUNT_COLUMNS: &str = "a.id, a.username, a.email, a.is_premium, a.is_founder,
    a.is_developer, a.device_identity, a.discord_id, a.discord_username, a.discord_avatar";

fn account_from_row(
    row: &rusqlite::Row<'_>,
    device_identity_index: usize,
) -> Result<Account, rusqlite::Error> {
    Ok(Account {
        id: row.get(0)?,
        username: row.get(1)?,
        email: row.get(2)?,
        is_premium: row.get::<_, i64>(3)? != 0,
        is_founder: row.get::<_, i64>(4)? != 0,
        is_developer: row.get::<_, i64>(5)? != 0,
        device_identity: row.get(device_identity_index)?,
        discord_id: row.get(device_identity_index + 1)?,
        discord_username: row.get(device_identity_index + 2)?,
        discord_avatar: row.get(device_identity_index + 3)?,
    })
}

fn optional_account(
    row: Result<Account, rusqlite::Error>,
) -> Result<Option<Account>, rusqlite::Error> {
    match row {
        Ok(account) => Ok(Some(account)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Generates an unusable password hash for Discord-only accounts.
///
/// `accounts.password_hash` stays `NOT NULL` for compatibility with existing
/// databases, but no password grant exists anymore.
fn unusable_password_hash() -> String {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes).expect("system randomness is available");
    hex::encode(bytes)
}

/// Sanitizes a Discord display name for use as a local username.
fn sanitize_display_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|character| !character.is_control())
        .map(|character| {
            if character.is_whitespace() {
                ' '
            } else {
                character
            }
        })
        .collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = cleaned.chars().take(32).collect();
    if truncated.trim().is_empty() {
        "Pilot".to_owned()
    } else {
        truncated.trim().to_owned()
    }
}

fn email_available(db: &Connection, email: &str) -> Result<bool, rusqlite::Error> {
    let exists: i64 = db.query_row(
        "SELECT COUNT(*) FROM accounts WHERE email = ?1",
        rusqlite::params![email],
        |row| row.get(0),
    )?;
    Ok(exists == 0)
}

fn username_available(db: &Connection, username: &str) -> Result<bool, rusqlite::Error> {
    let exists: i64 = db.query_row(
        "SELECT COUNT(*) FROM accounts WHERE username = ?1",
        rusqlite::params![username],
        |row| row.get(0),
    )?;
    Ok(exists == 0)
}

/// Creates a local account for a Discord user who signs in for the first time.
///
/// Both username and email are allocated uniquely so that unrelated accounts
/// with the same Discord display name (or a shared Discord email) never collide.
pub fn create_discord_account(
    db: &Connection,
    discord_id: &str,
    display_name: &str,
    email: Option<&str>,
    avatar: Option<&str>,
) -> Result<Account, rusqlite::Error> {
    if !discord_id.bytes().all(|byte| byte.is_ascii_digit()) || discord_id.is_empty() {
        return Err(rusqlite::Error::InvalidQuery);
    }
    let base_username = sanitize_display_name(display_name);
    let synthetic_email = format!("discord-{discord_id}@users.noreply.openefb");
    let email = match email.map(str::trim).filter(|value| !value.is_empty()) {
        Some(candidate) if email_available(db, candidate)? => candidate.to_owned(),
        _ => {
            let mut candidate = synthetic_email;
            for suffix in 1..=100 {
                if email_available(db, &candidate)? {
                    break;
                }
                candidate = format!("discord-{discord_id}+{suffix}@users.noreply.openefb");
            }
            candidate
        }
    };

    for suffix in 0..=100 {
        let username = if suffix == 0 {
            base_username.clone()
        } else {
            format!("{} {}", base_username, suffix)
        };
        if !username_available(db, &username)? {
            continue;
        }
        let result = db.execute(
            "INSERT INTO accounts (username, email, password_hash, discord_id, discord_username, discord_avatar)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                username,
                email,
                unusable_password_hash(),
                discord_id,
                display_name,
                avatar
            ],
        );
        match result {
            Ok(_) => {
                return Ok(Account {
                    id: db.last_insert_rowid(),
                    username,
                    email,
                    is_premium: false,
                    is_founder: false,
                    is_developer: false,
                    device_identity: None,
                    discord_id: Some(discord_id.to_owned()),
                    discord_username: Some(display_name.to_owned()),
                    discord_avatar: avatar.map(str::to_owned),
                });
            }
            Err(rusqlite::Error::SqliteFailure(error, _))
                if error.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Err(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
        Some("could not allocate a unique username".to_owned()),
    ))
}

/// Refreshes the Discord profile fields of an existing account on sign-in.
pub fn update_discord_profile(
    db: &Connection,
    account_id: i64,
    discord_username: &str,
    avatar: Option<&str>,
) -> Result<(), rusqlite::Error> {
    db.execute(
        "UPDATE accounts SET discord_username = ?1, discord_avatar = ?2 WHERE id = ?3",
        rusqlite::params![discord_username, avatar, account_id],
    )?;
    Ok(())
}

/// Finds the local account linked to a Discord user id.
pub fn find_account_by_discord_id(
    db: &Connection,
    discord_id: &str,
) -> Result<Option<Account>, rusqlite::Error> {
    let sql = format!("SELECT {ACCOUNT_COLUMNS} FROM accounts a WHERE a.discord_id = ?1");
    optional_account(db.query_row(&sql, rusqlite::params![discord_id], |row| {
        account_from_row(row, 6)
    }))
}

/// Finds an account by its current access token.
pub fn find_account_by_access_token(
    db: &Connection,
    access_token: &str,
) -> Result<Option<Account>, rusqlite::Error> {
    let sql = format!(
        "SELECT {ACCOUNT_COLUMNS}
          FROM tokens t
          JOIN accounts a ON a.id = t.account_id
          WHERE t.access_token = ?1
            AND CAST(t.expires_at AS INTEGER) > CAST(strftime('%s', 'now') AS INTEGER)"
    );
    optional_account(db.query_row(&sql, rusqlite::params![access_token], |row| {
        account_from_row(row, 6)
    }))
}

/// Finds an account by its refresh token.
pub fn find_account_by_refresh_token(
    db: &Connection,
    refresh_token: &str,
) -> Result<Option<Account>, rusqlite::Error> {
    let sql = format!(
        "SELECT {ACCOUNT_COLUMNS}
          FROM tokens t
          JOIN accounts a ON a.id = t.account_id
          WHERE t.refresh_token = ?1
            AND CAST(t.expires_at AS INTEGER) > CAST(strftime('%s', 'now') AS INTEGER)"
    );
    optional_account(db.query_row(&sql, rusqlite::params![refresh_token], |row| {
        account_from_row(row, 6)
    }))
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
