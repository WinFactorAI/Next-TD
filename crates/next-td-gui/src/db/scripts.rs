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

/// What a mirror pass changed: `added`/`updated` counted per incoming row
/// (a name the origin's old set already had counts as updated, whether or
/// not the content differs), `removed` the old rows whose names did not
/// come back.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SqlSyncCounts {
    pub added: u32,
    pub updated: u32,
    pub removed: u32,
}

/// Mirror one API server's script set: every local script attributed to
/// `origin` becomes exactly `incoming` (stamped with that origin — the
/// caller passes the server's current list whole), while every other origin
/// and the hand-written (origin-less) rows keep their order and place. The
/// dashboard sync's contract: a db server's tab reflects what the server
/// holds right now, so additions land, edits update in place, deletions on
/// the server drop out here, and same-named commands stay separate rows
/// (synced entries are never keyed on `name` alone). Counting is name-based,
/// so a same-named old→new pair counts each side once.
pub fn mirror_origin_scripts(
    mut existing: Vec<SqlScript>,
    origin: &str,
    incoming: Vec<SqlScript>,
) -> (Vec<SqlScript>, SqlSyncCounts) {
    let mut counts = SqlSyncCounts::default();
    let old_names: Vec<&str> = existing
        .iter()
        .filter(|s| s.origin.as_deref() == Some(origin))
        .map(|s| s.name.as_str())
        .collect();
    for row in &incoming {
        if old_names.contains(&row.name.as_str()) {
            counts.updated += 1;
        } else {
            counts.added += 1;
        }
    }
    counts.removed = existing
        .iter()
        .filter(|s| s.origin.as_deref() == Some(origin))
        .filter(|s| !incoming.iter().any(|n| n.name == s.name))
        .count() as u32;

    // Everything not owned by this origin survives in file order; the fresh
    // set appends as one block.
    existing.retain(|s| s.origin.as_deref() != Some(origin));
    existing.extend(incoming.into_iter().map(|mut s| {
        s.origin = Some(origin.to_owned());
        s
    }));
    (existing, counts)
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

    fn script(name: &str, origin: Option<&str>) -> SqlScript {
        SqlScript {
            name: name.into(),
            content: format!("SELECT {name};"),
            origin: origin.map(str::to_owned),
        }
    }

    #[test]
    fn mirror_replaces_one_origin_wholesale_and_leaves_the_rest() {
        let existing = vec![
            script("a-one", Some("srv-a")),
            script("handwritten", None),
            script("b-one", Some("srv-b")),
            script("a-two", Some("srv-a")),
        ];
        let incoming = vec![
            script("a-one", Some("srv-a")), // same name → updated
            script("a-new", Some("srv-a")), // new name → added
                                            // "a-two" did not come back → removed
        ];
        let (list, counts) = mirror_origin_scripts(existing, "srv-a", incoming);

        // The survivors keep their order; the fresh set appends as one block.
        let shapes: Vec<(&str, Option<&str>)> = list
            .iter()
            .map(|s| (s.name.as_str(), s.origin.as_deref()))
            .collect();
        assert_eq!(
            shapes,
            vec![
                ("handwritten", None),
                ("b-one", Some("srv-b")),
                ("a-one", Some("srv-a")),
                ("a-new", Some("srv-a")),
            ]
        );
        assert_eq!(
            counts,
            SqlSyncCounts {
                added: 1,
                updated: 1,
                removed: 1
            }
        );
    }

    #[test]
    fn mirror_keeps_same_named_commands_as_separate_rows() {
        // The server's own list can carry one name twice with different SQL
        // (the cloud seed does exactly that); the mirror must not collapse
        // them the way a name-keyed upsert would.
        let incoming = vec![
            script("查询所有客户信息", Some("srv-a")),
            SqlScript {
                name: "查询所有客户信息".into(),
                content: "select * from adm.sys_dept;".into(),
                // Stamped by the mirror regardless of what it arrives with.
                origin: None,
            },
        ];
        let (list, counts) = mirror_origin_scripts(Vec::new(), "srv-a", incoming);
        assert_eq!(list.len(), 2);
        assert!(list.iter().all(|s| s.origin.as_deref() == Some("srv-a")));
        assert_eq!(list[1].content, "select * from adm.sys_dept;");
        assert_eq!(
            counts,
            SqlSyncCounts {
                added: 2,
                updated: 0,
                removed: 0
            }
        );
    }

    #[test]
    fn mirror_with_an_empty_incoming_clears_the_origin() {
        // A server whose command list emptied out mirrors to nothing here;
        // the hand-written rows are never the mirror's to touch.
        let existing = vec![script("a-one", Some("srv-a")), script("handwritten", None)];
        let (list, counts) = mirror_origin_scripts(existing, "srv-a", Vec::new());
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].origin, None);
        assert_eq!(
            counts,
            SqlSyncCounts {
                added: 0,
                updated: 0,
                removed: 1
            }
        );
    }
}
