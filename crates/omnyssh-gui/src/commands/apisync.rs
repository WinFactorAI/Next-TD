//! API-server import commands (§4.2): token self-check, paginated asset/command
//! fetch, and a bulk write that turns picked items into local hosts/snippets.
//! The token crosses the boundary inbound only — the same convention as a
//! `HostInputDto` password — and never appears in any returned DTO.

use omnyssh_core::assets_api::ApiClient;
use omnyssh_core::config::snippets::{load_snippets, save_snippets, Snippet};
use omnyssh_core::config::{load_hosts, save_hosts};
use omnyssh_core::ssh::client::Host;

use crate::commands::hosts::upsert;
use crate::dto::{
    ApiAssetBatchDto, ApiCommandBatchDto, ApiPingDto, HostInputDto, ImportSummaryDto, SnippetDto,
};
use crate::error::CommandError;

fn client(url: &str, token: &str, secret_key: Option<&str>) -> Result<ApiClient, CommandError> {
    ApiClient::with_secret(url, token, secret_key).map_err(|e| CommandError {
        message: e.to_string(),
    })
}

/// Materializes one synced PEM key: it lands as `~/.ssh/omnyssh-sync-<host>.key`
/// with 0600 permissions, written atomically, and a write that would corrupt
/// the file never happens (the PEM shape is checked first). An identical key
/// already on disk is left untouched — its timestamp is not the user's to
/// churn. Returns the path for the host's `identity_file`.
#[tauri::command]
#[specta::specta]
pub fn save_synced_key(host_name: String, pem: String) -> Result<String, CommandError> {
    omnyssh_core::assets_api::materialize_synced_key(&host_name, &pem)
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
/// `hosts-loaded` event refreshes the store) and `list_snippets`.
#[tauri::command]
#[specta::specta]
pub async fn import_api_data(
    hosts: Vec<HostInputDto>,
    snippets: Vec<SnippetDto>,
) -> Result<ImportSummaryDto, CommandError> {
    if hosts.is_empty() && snippets.is_empty() {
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
    use std::path::PathBuf;

    /// The full command path the Import button drives — parse a real-world
    /// `hosts.toml` (passwords, CJK tags, key metadata), upsert the picked
    /// items, write back — against a temp HOME so nothing real is touched.
    #[tokio::test]
    async fn import_api_data_round_trips_against_a_realistic_hosts_file() {
        let tmp = std::env::temp_dir().join(format!("omnyssh-import-test-{}", std::process::id()));
        let cfg = tmp.join("Library/Application Support/omnyssh");
        std::fs::create_dir_all(&cfg).unwrap();
        std::fs::write(
            cfg.join("hosts.toml"),
            r##"[[hosts]]
name = "SSSys-dev"
hostname = "10.0.0.83"
user = "root"
port = 22
identity_file = "/Users/x/.ssh/omnyssh_SSSys-dev_ed25519"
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

        struct Restore(std::path::PathBuf);
        impl Drop for Restore {
            fn drop(&mut self) {
                std::env::set_var("HOME", &self.0);
                let _ = std::fs::remove_dir_all(
                    std::env::temp_dir()
                        .join(format!("omnyssh-import-test-{}", std::process::id())),
                );
            }
        }
        let _guard = Restore(PathBuf::from(std::env::var("HOME").unwrap_or_default()));
        std::env::set_var("HOME", &tmp);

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

        let summary = import_api_data(vec![host], vec![snippet])
            .await
            .expect("import must succeed against a parseable hosts.toml");
        assert_eq!(summary.hosts_added, 1);
        assert_eq!(summary.hosts_updated, 0);
        assert_eq!(summary.snippets_added, 1);

        let hosts = load_hosts().unwrap();
        assert_eq!(hosts.len(), 3, "the two existing hosts survive");
        assert!(hosts.iter().any(|h| h.name == "R740DX-VM-ESXI"));
        assert!(load_snippets().unwrap().iter().any(|s| s.name == "11"));
    }
}
