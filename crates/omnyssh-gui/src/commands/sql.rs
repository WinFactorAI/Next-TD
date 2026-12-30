//! SQL client commands (one module per domain, like `sftp`/`tunnels`): thin
//! handlers that resolve credentials backend-side, then drive the `db` module
//! through `DbHandle`'s dialect-dispatching methods. Pure request/response —
//! no events; a statement's outcome (or error) is the command's return value,
//! which is all a query grid needs.

use std::sync::Arc;
use std::time::{Duration, Instant};

use tauri::State;
use tokio::sync::Mutex;

use crate::db::{self, DbHandle, SqlConnection, SqlKind};
use crate::dto::{
    SqlColumnDto, SqlConnectDto, SqlConnectionDto, SqlConnectionInputDto, SqlKindDto, SqlResultDto,
    SqlTableDto,
};
use crate::error::CommandError;
use crate::state::GuiState;

/// One statement (or metadata query) may run this long before it is abandoned.
/// Without it a `SELECT` over a billion rows would pin the handle forever.
const EXEC_TIMEOUT: Duration = Duration::from_secs(30);
/// Connecting (TCP + auth + version probe) gets less patience than a query.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// Lists saved connections from `dbconns.toml`. Passwords stay backend-side.
#[tauri::command]
#[specta::specta]
pub async fn sql_list_connections() -> Result<Vec<SqlConnectionDto>, CommandError> {
    load()
        .await
        .map(|conns| conns.into_iter().map(SqlConnectionDto::from).collect())
}

/// Upserts a connection and persists the list. A blank/absent password on an
/// edit keeps the stored one — the editor's contract is "leave it blank to
/// keep", same as the host editor. New records get `max(id) + 1`, so ids stay
/// stable across deletes (no reuse, like the session registry).
#[tauri::command]
#[specta::specta]
pub async fn sql_save_connection(
    input: SqlConnectionInputDto,
) -> Result<SqlConnectionDto, CommandError> {
    if input.name.trim().is_empty() || input.host.trim().is_empty() {
        return Err(CommandError {
            message: "name and host are required".to_string(),
        });
    }
    let saved = persist(move |conns| {
        let record = resolve(&input, conns);
        match conns.iter_mut().find(|c| c.id == record.id) {
            Some(slot) => *slot = record.clone(),
            None => conns.push(record.clone()),
        }
        record
    })
    .await?;
    Ok(SqlConnectionDto::from(saved))
}

/// Deletes a saved connection. Live handles opened from it are untouched —
/// they are keyed by handle id, and an open query window should not die under
/// the user because the saved entry went away.
#[tauri::command]
#[specta::specta]
pub async fn sql_delete_connection(id: u32) -> Result<(), CommandError> {
    mutate(move |conns| conns.retain(|c| c.id != id)).await
}

/// Connects with the form's values (test-before-save) and returns the server
/// version; the connection is closed again. The "Test" button's handler.
#[tauri::command]
#[specta::specta]
pub async fn sql_test_connection(input: SqlConnectionInputDto) -> Result<String, CommandError> {
    let record = resolve(&input, &load().await?);
    let (handle, version) = connect_bounded(&record).await?;
    handle.disconnect().await;
    Ok(version)
}

/// Opens a saved connection by id and parks it in the manager. The returned
/// handle ids every later command; the version string is shown beside it.
#[tauri::command]
#[specta::specta]
pub async fn sql_connect(
    state: State<'_, GuiState>,
    id: u32,
) -> Result<SqlConnectDto, CommandError> {
    let record = load()
        .await?
        .into_iter()
        .find(|c| c.id == id)
        .ok_or_else(|| CommandError {
            message: format!("connection {id} not found"),
        })?;
    let (handle, version) = connect_bounded(&record).await?;
    Ok(SqlConnectDto {
        handle: state.add_sql_handle(handle),
        version,
    })
}

/// Closes a live connection: the handle leaves the manager and the last `Arc`
/// drops it (a statement still running finishes first). A missing handle is a
/// no-op success — the desired end state (closed) already holds.
#[tauri::command]
#[specta::specta]
pub async fn sql_disconnect(state: State<'_, GuiState>, handle: u32) -> Result<(), CommandError> {
    let _ = state.remove_sql_handle(handle);
    Ok(())
}

/// Databases (MySQL) or schemas (PostgreSQL) of a live connection.
#[tauri::command]
#[specta::specta]
pub async fn sql_list_databases(
    state: State<'_, GuiState>,
    handle: u32,
) -> Result<Vec<String>, CommandError> {
    let mut guard = live_handle(&state, handle)?.lock_owned().await;
    bounded(guard.databases()).await
}

/// Switches the session's default database/schema (`USE` / `SET search_path`).
#[tauri::command]
#[specta::specta]
pub async fn sql_use_database(
    state: State<'_, GuiState>,
    handle: u32,
    database: String,
) -> Result<(), CommandError> {
    let mut guard = live_handle(&state, handle)?.lock_owned().await;
    bounded(guard.use_database(&database)).await
}

/// Tables and views of one database/schema, for the metadata tree.
#[tauri::command]
#[specta::specta]
pub async fn sql_list_tables(
    state: State<'_, GuiState>,
    handle: u32,
    database: String,
) -> Result<Vec<SqlTableDto>, CommandError> {
    let mut guard = live_handle(&state, handle)?.lock_owned().await;
    let tables = bounded(guard.tables(&database)).await?;
    Ok(tables.into_iter().map(SqlTableDto::from).collect())
}

/// Columns of one table, for the metadata tree's third level.
#[tauri::command]
#[specta::specta]
pub async fn sql_list_columns(
    state: State<'_, GuiState>,
    handle: u32,
    database: String,
    table: String,
) -> Result<Vec<SqlColumnDto>, CommandError> {
    let mut guard = live_handle(&state, handle)?.lock_owned().await;
    let columns = bounded(guard.columns(&database, &table)).await?;
    Ok(columns.into_iter().map(SqlColumnDto::from).collect())
}

/// Runs **one** statement (the frontend splits multi-statement input and calls
/// this per piece). The driver's outcome maps straight onto `SqlResultDto`;
/// the wall-clock duration covers the statement, timeout included.
#[tauri::command]
#[specta::specta]
pub async fn sql_execute(
    state: State<'_, GuiState>,
    handle: u32,
    sql: String,
) -> Result<SqlResultDto, CommandError> {
    let started = Instant::now();
    let mut guard = live_handle(&state, handle)?.lock_owned().await;
    let outcome = bounded(guard.execute(&sql)).await?;
    Ok(SqlResultDto {
        columns: outcome.columns,
        rows: outcome.rows,
        rows_affected: outcome.rows_affected,
        duration_ms: started.elapsed().as_millis() as u64,
        truncated: outcome.truncated,
    })
}

// --- Helpers -----------------------------------------------------------------

/// Looks a live handle up under the manager's std lock (never held across a
/// statement). The caller's `lock().await` on the returned `Arc` is what
/// serialises statements against the connection.
fn live_handle(state: &GuiState, id: u32) -> Result<Arc<Mutex<DbHandle>>, CommandError> {
    state.sql_handle(id).ok_or_else(|| CommandError {
        message: format!("connection {id} is not open"),
    })
}

/// Applies the statement timeout and flattens driver errors into `CommandError`.
async fn bounded<T>(
    future: impl std::future::Future<Output = Result<T, String>>,
) -> Result<T, CommandError> {
    match tokio::time::timeout(EXEC_TIMEOUT, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(message)) => Err(CommandError { message }),
        Err(_) => Err(CommandError {
            message: format!("timed out after {}s", EXEC_TIMEOUT.as_secs()),
        }),
    }
}

/// Opens a driver connection by kind with the connect timeout applied. Every
/// connect site funnels through here so timeout and error wording stay uniform.
async fn connect_bounded(record: &SqlConnection) -> Result<(DbHandle, String), CommandError> {
    let connect = async {
        match record.kind {
            SqlKind::MySql => db::mysql::connect(record)
                .await
                .map(|(conn, version)| (DbHandle::MySql(conn), version)),
            SqlKind::Postgres => db::postgres::connect(record)
                .await
                .map(|(client, version)| (DbHandle::Postgres(client), version)),
        }
    };
    match tokio::time::timeout(CONNECT_TIMEOUT, connect).await {
        Ok(Ok((handle, version))) => Ok((handle, version)),
        Ok(Err(message)) => Err(CommandError { message }),
        Err(_) => Err(CommandError {
            message: format!("connect timed out after {}s", CONNECT_TIMEOUT.as_secs()),
        }),
    }
}

/// Builds the persisted record from the form input against one existing entry
/// (when there is one): a blank password keeps the stored secret, an absent
/// `api_server` keeps the stored source — the editor never shows either field,
/// so its saves must not blank them.
fn merge(
    input: &SqlConnectionInputDto,
    existing: Option<&SqlConnection>,
    id: u32,
) -> SqlConnection {
    let password = match input.password.as_deref() {
        Some(p) if !p.is_empty() => p.to_string(),
        _ => existing.map(|c| c.password.clone()).unwrap_or_default(),
    };
    let api_server = match input.api_server.as_deref() {
        Some(s) if !s.is_empty() => Some(s.to_string()),
        _ => existing.and_then(|c| c.api_server.clone()),
    };
    SqlConnection {
        id,
        name: input.name.trim().to_string(),
        kind: match input.kind {
            SqlKindDto::MySql => SqlKind::MySql,
            SqlKindDto::Postgres => SqlKind::Postgres,
        },
        host: input.host.trim().to_string(),
        port: input.port,
        username: input.username.trim().to_string(),
        password,
        default_db: input
            .default_db
            .as_deref()
            .map(str::trim)
            .filter(|db| !db.is_empty())
            .map(str::to_string),
        api_server,
        // The form owns tags outright (unlike the two secrets above), so they
        // replace the stored list — the `upsert` hosts twin.
        tags: input.tags.clone(),
    }
}

/// The editor's save: the form's `id` names the entry it edits.
fn resolve(input: &SqlConnectionInputDto, stored: &[SqlConnection]) -> SqlConnection {
    let id = match input.id {
        Some(id) => id,
        None => stored.iter().map(|c| c.id).max().unwrap_or(0) + 1,
    };
    merge(input, stored.iter().find(|c| c.id == id), id)
}

/// The import path's save: a synced batch carries no local ids, so the name
/// matches first (`import_api_data` upserts by name the way hosts do); only a
/// name-less fallback would ever consult `input.id`. A blank password still
/// keeps the stored secret, so a re-sync never clobbers a working login.
pub(crate) fn resolve_import(
    input: &SqlConnectionInputDto,
    stored: &[SqlConnection],
) -> SqlConnection {
    let existing = stored
        .iter()
        .find(|c| c.name == input.name.trim())
        .or_else(|| input.id.and_then(|id| stored.iter().find(|c| c.id == id)));
    let id = existing
        .map(|c| c.id)
        .unwrap_or_else(|| stored.iter().map(|c| c.id).max().unwrap_or(0) + 1);
    merge(input, existing, id)
}

/// Loads the saved list off the async worker (file I/O is blocking).
async fn load() -> Result<Vec<SqlConnection>, CommandError> {
    tauri::async_runtime::spawn_blocking(db::load_connections)
        .await
        .map_err(|e| CommandError {
            message: format!("connection load task failed: {e}"),
        })?
        .map_err(|message| CommandError { message })
}

/// Load, mutate, persist — off the async worker, atomically on disk.
async fn mutate(
    mutate: impl FnOnce(&mut Vec<SqlConnection>) + Send + 'static,
) -> Result<(), CommandError> {
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let mut conns = db::load_connections()?;
        mutate(&mut conns);
        db::save_connections(&conns)
    })
    .await
    .map_err(|e| CommandError {
        message: format!("connection save task failed: {e}"),
    })?
    .map_err(|message| CommandError { message })
}

/// Like [`mutate`] but returns the value `mutate` produced.
async fn persist<T: Send + 'static>(
    mutate: impl FnOnce(&mut Vec<SqlConnection>) -> T + Send + 'static,
) -> Result<T, CommandError> {
    tauri::async_runtime::spawn_blocking(move || -> Result<T, String> {
        let mut conns = db::load_connections()?;
        let out = mutate(&mut conns);
        db::save_connections(&conns)?;
        Ok(out)
    })
    .await
    .map_err(|e| CommandError {
        message: format!("connection save task failed: {e}"),
    })?
    .map_err(|message| CommandError { message })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(id: Option<u32>, password: Option<&str>) -> SqlConnectionInputDto {
        SqlConnectionInputDto {
            id,
            name: "local".into(),
            kind: SqlKindDto::MySql,
            host: "127.0.0.1".into(),
            port: 3306,
            username: "root".into(),
            password: password.map(str::to_string),
            default_db: Some("  ".into()), // trims to None
            api_server: None,
            tags: vec![],
        }
    }

    fn stored(id: u32, password: &str) -> SqlConnection {
        SqlConnection {
            id,
            name: "local".into(),
            kind: SqlKind::MySql,
            host: "127.0.0.1".into(),
            port: 3306,
            username: "root".into(),
            password: password.into(),
            default_db: None,
            api_server: None,
            tags: vec![],
        }
    }

    #[test]
    fn blank_password_on_edit_keeps_the_stored_one() {
        let list = vec![stored(4, "old-secret")];
        let record = resolve(&input(Some(4), Some("")), &list);
        assert_eq!(record.password, "old-secret");
        assert_eq!(record.id, 4);
    }

    #[test]
    fn absent_password_on_edit_keeps_the_stored_one() {
        let list = vec![stored(4, "old-secret")];
        let record = resolve(&input(Some(4), None), &list);
        assert_eq!(record.password, "old-secret");
    }

    #[test]
    fn a_typed_password_replaces_the_stored_one() {
        let list = vec![stored(4, "old-secret")];
        let record = resolve(&input(Some(4), Some("new-secret")), &list);
        assert_eq!(record.password, "new-secret");
    }

    #[test]
    fn a_new_record_gets_max_id_plus_one_and_a_blank_password() {
        let list = vec![stored(2, "x"), stored(7, "y")];
        let record = resolve(&input(None, None), &list);
        assert_eq!(record.id, 8);
        assert_eq!(record.password, "");
        // Whitespace-only optional fields collapse to None.
        assert_eq!(record.default_db, None);
    }

    #[test]
    fn an_edit_keeps_the_stored_api_server() {
        // The editor never shows the source field, so its saves arrive
        // without one — a synced connection must not lose its attribution.
        let mut synced = stored(4, "old-secret");
        synced.api_server = Some("srv1".to_owned());
        let record = resolve(&input(Some(4), None), &[synced]);
        assert_eq!(record.api_server.as_deref(), Some("srv1"));
    }

    #[test]
    fn the_import_resolution_matches_by_name_and_mints_ids() {
        let mut prod = stored(9, "kept");
        prod.name = "prod-db".to_owned();
        let list = vec![stored(2, "x"), prod];
        // A name match with a blank password: the entry's id and secret stay.
        let update = resolve_import(
            &SqlConnectionInputDto {
                id: None,
                name: "prod-db".to_owned(),
                kind: SqlKindDto::MySql,
                host: "10.0.0.5".to_owned(),
                port: 3306,
                username: "app".to_owned(),
                password: None,
                default_db: None,
                api_server: Some("srv1".to_owned()),
                tags: vec!["prod".to_owned()],
            },
            &list,
        );
        assert_eq!(update.id, 9);
        assert_eq!(update.password, "kept");
        assert_eq!(update.api_server.as_deref(), Some("srv1"));
        assert_eq!(update.tags, vec!["prod".to_owned()]);
        // No name match: the next id, fresh (here empty) secret. (The helper
        // `input` is named "local", which stored(2) also is — a by-name match
        // by design — so the no-match case needs its own name.)
        let fresh = resolve_import(
            &SqlConnectionInputDto {
                id: None,
                name: "fresh-db".to_owned(),
                kind: SqlKindDto::MySql,
                host: "10.0.0.6".to_owned(),
                port: 3306,
                username: "root".to_owned(),
                password: None,
                default_db: None,
                api_server: None,
                tags: vec![],
            },
            &list,
        );
        assert_eq!(fresh.id, 10);
        assert_eq!(fresh.password, "");
        assert_eq!(fresh.api_server, None);
        assert_eq!(fresh.tags, Vec::<String>::new());
    }

    #[test]
    fn typed_tags_replace_the_stored_ones() {
        // Tags belong to the form (unlike the password/api_server secrets),
        // so a save says what the list should be — the `upsert` hosts twin.
        let mut tagged = stored(4, "old-secret");
        tagged.tags = vec!["old".to_owned()];
        let mut payload = input(Some(4), None);
        payload.tags = vec!["prod".to_owned(), "web".to_owned()];
        let record = resolve(&payload, &[tagged]);
        assert_eq!(record.tags, vec!["prod".to_owned(), "web".to_owned()]);
    }
}
