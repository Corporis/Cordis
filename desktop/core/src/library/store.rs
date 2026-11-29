//! The SQLite database the snapshot is kept in.

use std::path::Path;

use serde_json::Value;

/// The database as the Mac app opens it: private to this account, WAL,
/// every commit synchronous.
pub(super) fn connect(path: &Path) -> Result<rusqlite::Connection, String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        private(dir, PRIVATE_FOLDER)?;
    }
    let db = rusqlite::Connection::open(path).map_err(|e| e.to_string())?;
    db.execute_batch(
        "PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS state (scope TEXT PRIMARY KEY, value BLOB NOT NULL);",
    )
    .map_err(|e| e.to_string())?;
    private(path, PRIVATE_FILE)?;
    Ok(db)
}

/// This account alone may list the folder, and read and write the database.
const PRIVATE_FOLDER: u32 = 0o700;
const PRIVATE_FILE: u32 = 0o600;

/// A database other accounts could read is refused, not opened quietly.
#[cfg(unix)]
fn private(path: &Path, mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|error| format!("{} could not be made private: {error}", path.display()))
}

#[cfg(not(unix))]
fn private(_path: &Path, _mode: u32) -> Result<(), String> {
    Ok(())
}

pub(super) fn read(db: &rusqlite::Connection, scope: &str) -> Result<Option<Value>, String> {
    let mut statement =
        db.prepare("SELECT value FROM state WHERE scope = ?1").map_err(|e| e.to_string())?;
    let mut rows = statement.query([scope]).map_err(|e| e.to_string())?;
    match rows.next().map_err(|e| e.to_string())? {
        Some(row) => {
            let bytes: Vec<u8> = row.get(0).map_err(|e| e.to_string())?;
            serde_json::from_slice(&bytes).map(Some).map_err(|e| e.to_string())
        }
        None => Ok(None),
    }
}

pub(super) fn write(db: &rusqlite::Connection, scope: &str, value: &Value) -> Result<(), String> {
    let bytes = serde_json::to_vec(value).map_err(|e| e.to_string())?;
    db.execute(
        "INSERT INTO state(scope, value) VALUES(?1, ?2) ON CONFLICT(scope) DO UPDATE SET value = excluded.value",
        rusqlite::params![scope, bytes],
    )
    .map(drop)
    .map_err(|e| format!("Could not persist identity data ({e})."))
}
