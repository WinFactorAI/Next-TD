//! API-server import commands (§4.2): token self-check, paginated asset/command
//! fetch, and a bulk write that turns picked items into local hosts/snippets.
//! The token crosses the boundary inbound only — the same convention as a
//! `HostInputDto` password — and never appears in any returned DTO.

use next_td_core::assets_api::ApiClient;
use next_td_core::config::snippets::{load_snippets, save_snippets, Snippet};
use next_td_core::config::{load_hosts, save_hosts};
use next_td_core::ssh::client::Host;

use crate::commands::hosts::upsert;
use crate::commands::sql::resolve_import;
use crate::db;
use crate::db::scripts::{load_scripts, save_scripts};
use crate::dto::{
    ApiAssetBatchDto, ApiCommandBatchDto, ApiPingDto, HostInputDto, ImportSummaryDto, SnippetDto,
    SqlConnectionInputDto, SqlScriptDto,
};
use crate::error::CommandError;

fn client(url: &str, token: &str, secret_key: Option<&str>) -> Result<ApiClient, CommandError> {
    ApiClient::with_secret(url, token, secret_key).map_err(|e| CommandError {
        message: e.to_string(),
    })
}

/// Materializes one synced PEM key: it lands as `~/.ssh/next-td-sync-<host>.key`
/// with 0600 permissions, written atomically, and a write that would corrupt
/// the file never happens (the PEM shape is checked first). An identical key
/// already on disk is left untouched — its timestamp is not the user's to
/// churn. Returns the path for the host's `identity_file`.
#[tauri::command]
#[specta::specta]
pub fn save_synced_key(host_name: String, pem: String) -> Result<String, CommandError> {
    next_td_core::assets_api::materialize_synced_key(&host_name, &pem)
        .map(|path| path.to_string_lossy().into_owned())
        .map_err(|e| CommandError {
            message: e.to_string(),
        })
}

/// The core reports failures as `anyhow::Error`; this crate does not depend on
/// anyhow, so the mapping goes through `Display` instead of the concrete type.
fn error(e: impl std::fmt::Display) -> CommandError {
    CommandError {
        message: e.to_string(),
    }
}

/// Token self-check (`GET /api/v1/ping`): reports whose token it is.
#[tauri::command]
#[specta::specta]
pub async fn test_api_server(url: String, token: String) -> Result<ApiPingDto, CommandError> {
    client(&url, &token, None)?
        .ping()
        .await
        .map_err(error)
        .map(ApiPingDto::from)
}

/// Every asset the token can see, all pages walked server-side.
#[tauri::command]
#[specta::specta]
pub async fn fetch_api_assets(
    url: String,
    token: String,
    secret_key: Option<String>,
    name_filter: Option<String>,
) -> Result<ApiAssetBatchDto, CommandError> {
    let batch = client(&url, &token, secret_key.as_deref())?
        .fetch_all_assets(name_filter.as_deref())
        .await
        .map_err(error)?;
    Ok(ApiAssetBatchDto {
        items: batch.items.into_iter().map(Into::into).collect(),
        skipped: batch.skipped,
        total: batch.total,
    })
}

/// Every command the token can see, all pages walked server-side.
#[tauri::command]
#[specta::specta]
pub async fn fetch_api_commands(
    url: String,
    token: String,
    name_filter: Option<String>,
) -> Result<ApiCommandBatchDto, CommandError> {
    let batch = client(&url, &token, None)?
        .fetch_all_commands(name_filter.as_deref())
        .await
        .map_err(error)?;
    Ok(ApiCommandBatchDto {
        items: batch.items.into_iter().map(Into::into).collect(),
        skipped: batch.skipped,
        total: batch.total,
    })
}

/// Write the picked items as local data in one pass: hosts upsert by name with
/// the edit-form preservation rules (secrets and metadata survive an update),
/// snippets upsert by name the same way `save_snippet` does. One atomic write
/// per file. The frontend follows this with `reload_hosts` (whose
/// `hosts-loaded` event refreshes the store) and `list_snippets`. DB
/// connections are the third cargo: database-protocol assets (`mysql`/
/// `postgresql`) land in `dbconns.toml` attributed to their server, upserted
/// by name the way hosts are (a re-sync updates in place, and a blank
/// password keeps the stored secret). SQL scripts are the fourth cargo:
/// commands synced from a database-kind server (next-dbm) land in
/// `sqlscripts.toml` — they are SQL for the query window, not shell for the
/// SSH snippet runner, so the snippet cargo stays empty for those servers.
#[tauri::command]
#[specta::specta]
pub async fn import_api_data(
    hosts: Vec<HostInputDto>,
    snippets: Vec<SnippetDto>,
    db_connections: Vec<SqlConnectionInputDto>,
    sql_scripts: Vec<SqlScriptDto>,
) -> Result<ImportSummaryDto, CommandError> {
    if hosts.is_empty()
        && snippets.is_empty()
        && db_connections.is_empty()
        && sql_scripts.is_empty()
    {
        return Err(CommandError {
            message: "nothing to import".to_owned(),
        });
    }
    tauri::async_runtime::spawn_blocking(move || {
        let mut summary = ImportSummaryDto::default();

        if !hosts.is_empty() {
            let mut list: Vec<Host> = load_hosts().map_err(error)?;
            for input in hosts {
                if list.iter().any(|h| h.name == input.name) {
                    summary.hosts_updated += 1;
                } else {
                    summary.hosts_added += 1;
                }
                // API imports have no ~/.ssh/config twin to salvage, so no
                // `imported` snapshot rides along (unlike save_host's adopt).
                upsert(&mut list, input, None);
            }
            save_hosts(&list).map_err(error)?;
        }

        if !snippets.is_empty() {
            let mut list: Vec<Snippet> = load_snippets().map_err(error)?;
            for dto in snippets {
                let snippet: Snippet = dto.into();
                match list.iter().position(|s| s.name == snippet.name) {
                    Some(i) => {
                        list[i] = snippet;
                        summary.snippets_updated += 1;
                    }
                    None => {
                        list.push(snippet);
                        summary.snippets_added += 1;
                    }
                }
            }
            save_snippets(&list).map_err(error)?;
        }

        if !db_connections.is_empty() {
            let mut conns = db::load_connections().map_err(error)?;
            for input in db_connections {
                let record = resolve_import(&input, &conns);
                match conns.iter().position(|c| c.name == record.name) {
                    Some(i) => {
                        conns[i] = record;
                        summary.dbs_updated += 1;
                    }
                    None => {
                        conns.push(record);
                        summary.dbs_added += 1;
                    }
                }
            }
            db::save_connections(&conns).map_err(error)?;
        }

        if !sql_scripts.is_empty() {
            let mut list = load_scripts().map_err(error)?;
            for dto in sql_scripts {
                let script = db::scripts::SqlScript::from(dto);
                // Keyed by (name, origin), not name alone: an import picks
                // items, and picking one server's command must never
                // overwrite another server's same-named script. Same-named
                // commands from one server collapse here still — the pick
                // flow's contract; the dashboard sync mirrors the whole
                // set instead (`sql_mirror_scripts`).
                match list
                    .iter()
                    .position(|s| s.name == script.name && s.origin == script.origin)
                {
                    Some(i) => {
                        list[i] = script;
                        summary.scripts_updated += 1;
                    }
                    None => {
                        list.push(script);
                        summary.scripts_added += 1;
                    }
                }
            }
            save_scripts(&list).map_err(error)?;
        }

        Ok(summary)
    })
    .await
    .map_err(|e| CommandError {
        message: e.to_string(),
    })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dto::MonitorModeDto;
    use next_td_core::utils::platform::app_config_dir;
    use std::path::PathBuf;

    /// The full command path the Import button drives — parse a real-world
    /// `hosts.toml` (passwords, CJK tags, key metadata), upsert the picked
    /// items, write back — against a temp HOME so nothing real is touched.
    #[tokio::test]
    async fn import_api_data_round_trips_against_a_realistic_hosts_file() {
        let tmp = std::env::temp_dir().join(format!("next-td-import-test-{}", std::process::id()));

        struct Restore(std::path::PathBuf);
        impl Drop for Restore {
            fn drop(&mut self) {
                std::env::set_var("HOME", &self.0);
                let _ = std::fs::remove_dir_all(
                    std::env::temp_dir()
                        .join(format!("next-td-import-test-{}", std::process::id())),
                );
            }
        }
        let _guard = Restore(PathBuf::from(std::env::var("HOME").unwrap_or_default()));
        std::env::set_var("HOME", &tmp);
        // The fixtures must land where the app itself resolves its store for
        // the repointed HOME — `Library/Application Support/next-td` on macOS,
        // `.config/next-td` on Linux — not at a path hand-rolled for macOS
        // that a Linux runner would never read.
        let cfg = app_config_dir().expect("temp HOME must yield a config dir");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(
            cfg.join("hosts.toml"),
            r##"[[hosts]]
name = "SSSys-dev"
hostname = "10.0.0.83"
user = "root"
port = 22
identity_file = "/Users/x/.ssh/next_td_SSSys-dev_ed25519"
notes = "SSSys-dev"
source = "manual"
key_setup_date = "2026-12-25T06:14:44.234157+00:00"
password_auth_disabled = true

[[hosts]]
name = "127.0.0.1"
hostname = "127.0.0.1"
user = "zhengbin"
port = 22
password = "123QWE!@#"
tags = ["测试"]
source = "manual"
"##,
        )
        .unwrap();
        // A pre-existing connection under the name a synced db asset reuses:
        // the import must keep its id and (blank incoming password) secret.
        std::fs::write(
            cfg.join("dbconns.toml"),
            r##"[[connections]]
id = 3
name = "prod-db"
kind = "mySql"
host = "10.0.0.5"
port = 3306
username = "app"
password = "kept-secret"
            "##,
        )
        .unwrap();

        let host = HostInputDto {
            name: "R740DX-VM-ESXI".to_owned(),
            hostname: "10.0.0.31".to_owned(),
            user: String::new(),
            port: 22,
            identity_file: None,
            password: None,
            proxy_jump: None,
            tags: vec![],
            notes: Some("1111".to_owned()),
            api_server: None,
            monitoring: Some(MonitorModeDto::Ssh),
            monitor_port: None,
            local_forwards: vec![],
            tunnel_autostart: false,
            forward_agent: false,
        };
        let snippet = SnippetDto {
            name: "11".to_owned(),
            command: "for h in a b; do echo $h; done".to_owned(),
            scope: crate::dto::SnippetScopeDto::Global,
            host: None,
            tags: None,
            params: None,
            origin: None,
        };
        // A db-server command cargo: SQL text, attributed to its server.
        let sql_script = SqlScriptDto {
            name: "清理订单表".to_owned(),
            content: "TRUNCATE TABLE orders;".to_owned(),
            origin: Some("srv1".to_owned()),
        };

        let db_update = SqlConnectionInputDto {
            id: None,
            name: "prod-db".to_owned(),
            kind: crate::dto::SqlKindDto::MySql,
            host: "10.0.0.5".to_owned(),
            port: 3307,
            username: "app".to_owned(),
            // Blank: the import keeps the stored secret instead of clobbering it.
            password: None,
            default_db: None,
            api_server: Some("srv1".to_owned()),
            tags: vec!["prod".to_owned()],
        };
        let db_new = SqlConnectionInputDto {
            id: None,
            name: "analytics".to_owned(),
            kind: crate::dto::SqlKindDto::Postgres,
            host: "10.0.0.9".to_owned(),
            port: 5432,
            username: "ro".to_owned(),
            password: Some("fresh".to_owned()),
            default_db: None,
            api_server: Some("srv1".to_owned()),
            tags: vec![],
        };

        let summary = import_api_data(
            vec![host],
            vec![snippet],
            vec![db_update, db_new],
            vec![sql_script],
        )
        .await
        .expect("import must succeed against a parseable hosts.toml");
        assert_eq!(summary.hosts_added, 1);
        assert_eq!(summary.hosts_updated, 0);
        assert_eq!(summary.snippets_added, 1);
        assert_eq!(summary.dbs_added, 1);
        assert_eq!(summary.dbs_updated, 1);
        assert_eq!(summary.scripts_added, 1);
        assert_eq!(summary.scripts_updated, 0);

        let hosts = load_hosts().unwrap();
        assert_eq!(hosts.len(), 3, "the two existing hosts survive");
        assert!(hosts.iter().any(|h| h.name == "R740DX-VM-ESXI"));
        assert!(load_snippets().unwrap().iter().any(|s| s.name == "11"));
        // The db-server command landed in the script library, and nowhere near
        // the SSH snippet runner's file.
        let scripts = load_scripts().unwrap();
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].name, "清理订单表");
        assert_eq!(scripts[0].content, "TRUNCATE TABLE orders;");
        assert_eq!(scripts[0].origin.as_deref(), Some("srv1"));
        assert!(!load_snippets()
            .unwrap()
            .iter()
            .any(|s| s.name == "清理订单表"));

        // A re-sync with the same name updates in place (upsert semantics),
        // and stays out of the other three cargos.
        let changed = SqlScriptDto {
            name: "清理订单表".to_owned(),
            content: "TRUNCATE TABLE orders_archive;".to_owned(),
            origin: Some("srv1".to_owned()),
        };
        let resummary = import_api_data(vec![], vec![], vec![], vec![changed])
            .await
            .expect("script-only re-import must succeed");
        assert_eq!(resummary.scripts_added, 0);
        assert_eq!(resummary.scripts_updated, 1);
        let scripts = load_scripts().unwrap();
        assert_eq!(scripts.len(), 1);
        assert_eq!(scripts[0].content, "TRUNCATE TABLE orders_archive;");
        assert_eq!(load_hosts().unwrap().len(), 3, "no host touched");
        assert_eq!(load_snippets().unwrap().len(), 1, "no snippet touched");

        let conns = db::load_connections().unwrap();
        assert_eq!(conns.len(), 2);
        let prod = conns.iter().find(|c| c.name == "prod-db").unwrap();
        // The by-name upsert kept the entry's id and secret, and attributed it.
        assert_eq!(prod.id, 3);
        assert_eq!(prod.port, 3307, "fields the batch carries do update");
        assert_eq!(prod.password, "kept-secret");
        assert_eq!(prod.api_server.as_deref(), Some("srv1"));
        assert_eq!(prod.tags, vec!["prod".to_owned()]);
        let analytics = conns.iter().find(|c| c.name == "analytics").unwrap();
        assert_eq!(analytics.id, 4, "a new connection mints the next id");
        assert_eq!(analytics.password, "fresh");
        assert_eq!(analytics.api_server.as_deref(), Some("srv1"));
        assert_eq!(analytics.tags, Vec::<String>::new());
    }
}
