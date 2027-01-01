//! SQL script CRUD (the `sqlscripts.toml` library). The db-side twin of
//! `commands/snippets.rs`: same load/persist shape, same upsert-by-name
//! contract for the one-off save, but no execution here — a script's
//! `content` is SQL the query window's draft consumes (`SqlSessionView`
//! loads it), never a command for a one-shot SSH run. The dashboard sync
//! does not pick items: `sql_mirror_scripts` replaces one server's whole
//! script set at once, so the tab reflects what that server holds.

use tauri::async_runtime::spawn_blocking;

use crate::db::scripts::{load_scripts, mirror_origin_scripts, save_scripts, SqlScript};
use crate::dto::{SqlScriptDto, SqlSyncCountsDto};
use crate::error::CommandError;

/// List saved scripts from `sqlscripts.toml`.
#[tauri::command]
#[specta::specta]
pub async fn sql_list_scripts() -> Result<Vec<SqlScriptDto>, CommandError> {
    let scripts = load().await?;
    Ok(scripts.iter().map(SqlScriptDto::from).collect())
}

/// Upsert a script by name and persist the whole list. A new name appends; an
/// existing name is replaced in place. A rename is a frontend delete-old +
/// save-new, since the contract keys scripts on `name` (the snippet twin).
#[tauri::command]
#[specta::specta]
pub async fn sql_save_script(script: SqlScriptDto) -> Result<(), CommandError> {
    persist(move |scripts| {
        let incoming: SqlScript = script.into();
        match scripts.iter_mut().find(|s| s.name == incoming.name) {
            Some(slot) => *slot = incoming,
            None => scripts.push(incoming),
        }
    })
    .await
}

/// Delete the script named `name` and persist. A missing name is a no-op
/// success — the desired end state (absent) already holds.
#[tauri::command]
#[specta::specta]
pub async fn sql_delete_script(name: String) -> Result<(), CommandError> {
    persist(move |scripts| scripts.retain(|s| s.name != name)).await
}

/// Mirror one API server's script library: every local entry attributed to
/// `origin` becomes exactly `scripts` — the server's current list, whole.
/// Additions land, edits update in place, deletions on the server drop out
/// here, and the server's own same-named commands stay separate rows (a
/// name-keyed upsert — the import dialog's contract — would collapse them).
/// Other origins and hand-written (origin-less) scripts are never touched.
#[tauri::command]
#[specta::specta]
pub async fn sql_mirror_scripts(
    origin: String,
    scripts: Vec<SqlScriptDto>,
) -> Result<SqlSyncCountsDto, CommandError> {
    let incoming: Vec<SqlScript> = scripts.into_iter().map(SqlScript::from).collect();
    let counts = spawn_blocking(move || {
        let existing = load_scripts()?;
        let (list, counts) = mirror_origin_scripts(existing, &origin, incoming);
        save_scripts(&list)?;
        Ok::<_, String>(counts)
    })
    .await
    .map_err(|e| CommandError {
        message: format!("script mirror task failed: {e}"),
    })?
    .map_err(|e| CommandError {
        message: e.to_string(),
    })?;
    Ok(counts.into())
}

/// Load the script list off the async worker (parsing is blocking I/O).
async fn load() -> Result<Vec<SqlScript>, CommandError> {
    spawn_blocking(load_scripts)
        .await
        .map_err(|e| CommandError {
            message: format!("script load task failed: {e}"),
        })?
        .map_err(|e| CommandError {
            message: e.to_string(),
        })
}

/// Load the list, apply `mutate`, and write it back atomically off the async worker.
async fn persist(
    mutate: impl FnOnce(&mut Vec<SqlScript>) + Send + 'static,
) -> Result<(), CommandError> {
    spawn_blocking(move || {
        let mut scripts = load_scripts()?;
        mutate(&mut scripts);
        save_scripts(&scripts)
    })
    .await
    .map_err(|e| CommandError {
        message: format!("script save task failed: {e}"),
    })?
    .map_err(|e| CommandError {
        message: e.to_string(),
    })
}
