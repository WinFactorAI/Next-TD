//! The saved SQL script library (`sqlscripts.toml`) — GUI-only, the db-side
//! twin of the core's `snippets.toml`. Commands synced from a database-kind
//! API server (next-dbm) land here instead of `snippets.toml`: their content
//! is SQL meant for the query window, not shell for a one-shot SSH run, and
//! the SSH snippet runner must never see them. Same persistence shape as
//! `dbconns.toml`: TOML under the app config dir, atomic temp-file + rename,
//! 0600, `name` as the business key.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use next_td_core::utils::platform::app_config_dir;

/// One saved SQL script. `origin` is the API server entry id it was synced
/// from — the snippets' `origin` / connections' `api_server` twin — so the
/// import can upsert by name and the UI can attribute a script to its server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SqlScript {
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub origin: Option<String>,
}

/// TOML container for the saved script list (`sqlscripts.toml`).
#[derive(Debug, Default, Serialize, Deserialize)]
struct SqlScriptsFile {
    #[serde(default)]
    scripts: Vec<SqlScript>,
}

/// Path of the persisted script list; `None` only when the platform gives us
/// no config directory at all (same fallback story as `db_conns_path`).
fn sql_scripts_path() -> Option<PathBuf> {
    app_config_dir().map(|d| d.join("sqlscripts.toml"))
}

/// Loads saved scripts; an absent file is an empty list, a malformed one an
/// error (never silently discard a library the user synced in).
pub fn load_scripts() -> Result<Vec<SqlScript>, String> {
    let Some(path) = sql_scripts_path() else {
        return Ok(Vec::new());
    };
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = std::fs::read_to_string(&path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let file: SqlScriptsFile =
        toml::from_str(&raw).map_err(|e| format!("cannot parse {}: {e}", path.display()))?;
    Ok(file.scripts)
}

/// Persists the list: temp file + rename, then 0600 — the same atomic-write
/// shape as `save_connections`.
pub fn save_scripts(scripts: &[SqlScript]) -> Result<(), String> {
    let dir = app_config_dir().ok_or_else(|| "cannot determine config directory".to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let path = dir.join("sqlscripts.toml");
    let content = toml::to_string_pretty(&SqlScriptsFile {
        scripts: scripts.to_vec(),
    })
    .map_err(|e| format!("cannot serialise scripts: {e}"))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn save_load_round_trips_the_whole_record() {
        let scripts = vec![
            SqlScript {
                name: "清理订单表".into(),
                content: "TRUNCATE TABLE orders;".into(),
                origin: Some("server-1".into()),
            },
            SqlScript {
                name: "手写脚本".into(),
                content: "SELECT 1;".into(),
                origin: None,
            },
        ];
        // Serialise directly (no filesystem in unit tests): the TOML wire form
        // must carry every field verbatim, `origin` included when present.
        let raw = toml::to_string_pretty(&SqlScriptsFile {
            scripts: scripts.clone(),
        })
        .unwrap();
        let parsed: SqlScriptsFile = toml::from_str(&raw).unwrap();
        assert_eq!(parsed.scripts, scripts);
    }

    #[test]
    fn missing_origin_field_parses_as_none() {
        // An older or hand-edited file that omits `origin` still parses.
        let parsed: SqlScriptsFile =
            toml::from_str("[[scripts]]\nname = \"n\"\ncontent = \"SELECT 1\"\n").unwrap();
        assert_eq!(parsed.scripts.len(), 1);
        assert_eq!(parsed.scripts[0].origin, None);
    }
}
