//! SQL client engine — GUI-only, modelled on the core's per-purpose managers.
//! The frontend's query screen talks to it exclusively through the thin
//! `commands::sql` handlers; nothing here crosses the IPC boundary directly.
//!
//! Two drivers, one surface: MySQL over `mysql_async`'s **text** protocol
//! (`query_iter` — every cell arrives as `Value::Bytes`, so no per-type decoding
//! is ever needed) and PostgreSQL over `tokio-postgres`'s **simple** protocol
//! (`simple_query` — same property, cells are text by construction, and a
//! statement is a single unparametrised string, which is all the client needs).
//! Dialect differences (metadata queries, `USE` vs `SET search_path`, quoting)
//! live in the two driver modules and nowhere else.

pub mod mysql;
pub mod postgres;
pub mod scripts;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use next_td_core::utils::platform::app_config_dir;

/// How many rows one statement may return before the rest are dropped. The
/// client is a query tool, not an exporter: big reads belong in a user-written
/// `LIMIT`, and the `truncated` flag on the outcome says when that happened.
pub(crate) const ROW_LIMIT: usize = 500;

/// One saved direct connection, persisted whole (password included) in
/// `~/.config/next-td/dbconns.toml`. Mirrors `hosts.toml`: plaintext secrets,
/// 0600, atomic writes. The IPC layer strips the password into `SqlConnectionDto`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SqlConnection {
    pub id: u32,
    pub name: String,
    pub kind: SqlKind,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub default_db: Option<String>,
    /// The API server this connection was imported from, when it was — the
    /// hosts' `api_server` twin, keyed by the server entry's id so the
    /// dashboard's per-server tabs can scope db cards the way they scope host
    /// cards. `None` for hand-added connections.
    #[serde(default)]
    pub api_server: Option<String>,
    /// Organisational tags, the hosts twin: first non-blank tag drives
    /// the dashboard db-card grouping, the way it drives host cards.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
}

/// The two supported wire protocols. Drives every dispatch in the driver layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SqlKind {
    MySql,
    Postgres,
}

/// TOML container for the saved connection list (`dbconns.toml`).
#[derive(Debug, Default, Serialize, Deserialize)]
struct DbConnsFile {
    #[serde(default)]
    connections: Vec<SqlConnection>,
}

/// Path of the persisted connection list; `None` only when the platform gives
/// us no config directory at all (same fallback story as `hosts_config_path`).
fn db_conns_path() -> Option<PathBuf> {
    app_config_dir().map(|d| d.join("dbconns.toml"))
}

/// Loads saved connections; an absent file is an empty list, a malformed one an
/// error (never silently discard a list the user typed passwords into).
pub fn load_connections() -> Result<Vec<SqlConnection>, String> {
    let Some(path) = db_conns_path() else {
        return Ok(Vec::new());
    };
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let file: DbConnsFile =
        toml::from_str(&raw).map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
    Ok(file.connections)
}

/// Persists the list: temp file + rename, then 0600 — the same atomic-write
/// shape as the core's `save_hosts`, so a crash mid-write never corrupts the
/// file and no other user on the machine can read the passwords.
pub fn save_connections(connections: &[SqlConnection]) -> Result<(), String> {
    let dir = app_config_dir().ok_or_else(|| "cannot determine config directory".to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join("dbconns.toml");
    let content = toml::to_string_pretty(&DbConnsFile {
        connections: connections.to_vec(),
    })
    .map_err(|e| format!("cannot serialise connections: {e}"))?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, &content).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "cannot rename {} to {}: {e}",
            tmp.display(),
            path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// A live driver connection. One variant per `SqlKind`; the tokio `Mutex` that
/// serialises statements against it lives in the `Arc` around it, so two query
/// tabs sharing a connection queue up instead of interleaving mid-protocol.
pub enum DbHandle {
    MySql(mysql_async::Conn),
    Postgres(tokio_postgres::Client),
}

impl DbHandle {
    /// The whole dialect dispatch, in one place: every command calls these and
    /// never matches on the variants itself.
    pub async fn databases(&mut self) -> Result<Vec<String>, String> {
        match self {
            DbHandle::MySql(conn) => mysql::databases(conn).await,
            DbHandle::Postgres(client) => postgres::databases(client).await,
        }
    }

    pub async fn use_database(&mut self, database: &str) -> Result<(), String> {
        match self {
            DbHandle::MySql(conn) => mysql::use_database(conn, database).await,
            DbHandle::Postgres(client) => postgres::use_database(client, database).await,
        }
    }

    pub async fn tables(&mut self, database: &str) -> Result<Vec<TableBrief>, String> {
        match self {
            DbHandle::MySql(conn) => mysql::tables(conn, database).await,
            DbHandle::Postgres(client) => postgres::tables(client, database).await,
        }
    }

    pub async fn columns(
        &mut self,
        database: &str,
        table: &str,
    ) -> Result<Vec<ColumnBrief>, String> {
        match self {
            DbHandle::MySql(conn) => mysql::columns(conn, database, table).await,
            DbHandle::Postgres(client) => postgres::columns(client, database, table).await,
        }
    }

    pub async fn execute(&mut self, sql: &str) -> Result<Outcome, String> {
        match self {
            DbHandle::MySql(conn) => mysql::execute(conn, sql).await,
            DbHandle::Postgres(client) => postgres::execute(client, sql).await,
        }
    }

    /// Graceful close, by value — only for handles the caller owns outright
    /// (the connect-then-drop test path). Manager-held handles are closed by
    /// dropping their `Arc`: a statement still running keeps the connection
    /// alive until it finishes, instead of being killed under the driver.
    pub async fn disconnect(self) {
        match self {
            DbHandle::MySql(conn) => {
                let _ = conn.disconnect().await;
            }
            // The spawned driver task exits when the client drops.
            DbHandle::Postgres(_) => {}
        }
    }
}

/// Bookkeeping for every live SQL connection, behind a std `Mutex` in
/// `GuiState`. The map values are `Arc<tokio::sync::Mutex<…>>`: the manager
/// lock is only held to look a handle up, never across a statement, so a 30s
/// query on one connection never blocks metadata browsing on another.
#[derive(Default)]
pub struct DbManager {
    next_handle: u32,
    handles: HashMap<u32, Arc<Mutex<DbHandle>>>,
}

impl DbManager {
    /// Store a fresh connection, handing back its handle id.
    pub fn insert(&mut self, handle: DbHandle) -> u32 {
        self.next_handle += 1;
        let id = self.next_handle;
        self.handles.insert(id, Arc::new(Mutex::new(handle)));
        id
    }

    /// The live handle for `id`, if it is still connected.
    pub fn get(&self, id: u32) -> Option<Arc<Mutex<DbHandle>>> {
        self.handles.get(&id).cloned()
    }

    /// Take the handle out (user disconnect); the caller closes it gracefully.
    pub fn remove(&mut self, id: u32) -> Option<Arc<Mutex<DbHandle>>> {
        self.handles.remove(&id)
    }
}

/// One table/view row of the metadata tree.
#[derive(Debug, Clone, PartialEq)]
pub struct TableBrief {
    pub name: String,
    pub is_view: bool,
}

/// One column row of the metadata tree. `key` carries MySQL's `COLUMN_KEY`
/// (`PRI`/`UNI`/`MUL`); PostgreSQL columns leave it `None` in v1.
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnBrief {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    pub key: Option<String>,
}

/// What one executed statement produced. `columns` empty means "no result
/// set" (DDL/DML) and `rows_affected` carries the count instead.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    pub rows_affected: Option<u64>,
    pub truncated: bool,
}

// ---------------------------------------------------------------------------
// Dialect quoting helpers
//
// Metadata SQL inlines names that came from information_schema itself (or from
// the user's connection form), so every interpolation goes through these
// escapers rather than being trusted. Doubling is the portable rule; MySQL
// additionally needs backslashes folded first because it treats `\` as an
// escape inside string literals by default.
// ---------------------------------------------------------------------------

/// Escapes `s` for a single-quoted MySQL string literal.
pub(crate) fn escape_mysql_literal(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\'', "''")
}

/// Escapes `s` for a single-quoted PostgreSQL string literal
/// (`standard_conforming_strings` is on by default — `''` is the whole rule).
pub(crate) fn escape_pg_literal(s: &str) -> String {
    s.replace('\'', "''")
}

/// Quotes `s` as a MySQL identifier (backticks).
pub(crate) fn quote_mysql_ident(s: &str) -> String {
    format!("`{}`", s.replace('`', "``"))
}

/// Quotes `s` as a PostgreSQL identifier (double quotes).
pub(crate) fn quote_pg_ident(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- Escapers: the property that matters is that a crafted name can never
    // --- break out of its literal/identifier slot.

    #[test]
    fn mysql_literal_folds_backslash_then_quotes() {
        assert_eq!(escape_mysql_literal("a\\b'c"), "a\\\\b''c");
    }

    #[test]
    fn pg_literal_doubles_quotes_only() {
        assert_eq!(escape_pg_literal("a\\b'c"), "a\\b''c");
    }

    #[test]
    fn quote_ident_doubles_the_delimiter() {
        assert_eq!(quote_mysql_ident("db`x"), "`db``x`");
        assert_eq!(quote_pg_ident("db\"x"), "\"db\"\"x\"");
    }

    #[test]
    fn save_load_round_trips_the_whole_record() {
        let conns = vec![SqlConnection {
            id: 7,
            name: "local mysql".into(),
            kind: SqlKind::MySql,
            host: "127.0.0.1".into(),
            port: 3306,
            username: "root".into(),
            password: "s3cret'\"\\".into(),
            default_db: Some("shop".into()),
            api_server: None,
            tags: vec!["prod".into()],
        }];
        // Serialise directly (no filesystem in unit tests): the TOML wire form
        // must carry every field, including the password, verbatim.
        let raw = toml::to_string_pretty(&DbConnsFile {
            connections: conns.clone(),
        })
        .unwrap();
        let parsed: DbConnsFile = toml::from_str(&raw).unwrap();
        assert_eq!(parsed.connections, conns);
    }
}
