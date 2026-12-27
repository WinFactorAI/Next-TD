//! Client for asset-management servers that expose the companion REST API
//! (`/api/v1/ping`, `/api/v1/my-assets`, `/api/v1/my-commands`).
//!
//! The GUI offers these servers as an import source: assets become local hosts
//! and commands become snippets, written through the normal save path. This
//! module is plain HTTP + serde — no UI, no storage — mirroring `update.rs`.
//! Field names inside `items` are not pinned by the API docs, so the DTOs
//! accept a small alias set and treat anything missing as `None`; assets
//! without an address are skipped and counted rather than failing the page.

use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Deserialize;

/// Timeout for every request, matching the updater's budget.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// Page size requested from the server (the documented maximum).
const PAGE_SIZE: u32 = 1000;
/// Safety cap on pagination: a server that lies about `total` must not loop us.
const MAX_PAGES: u32 = 20;

// ---------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------

/// `GET /api/v1/ping` — who the token belongs to.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApiPing {
    #[serde(default, alias = "user", alias = "account")]
    pub username: Option<String>,
    #[serde(default, alias = "name", alias = "displayName")]
    pub nickname: Option<String>,
}

/// One asset of `GET /api/v1/my-assets`. Everything is optional; the fetcher
/// drops assets without an address.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApiAsset {
    #[serde(default, alias = "assetName", alias = "title")]
    pub name: Option<String>,
    /// 备注 — the other field the server's name filter matches.
    #[serde(
        default,
        alias = "comment",
        alias = "note",
        alias = "description",
        deserialize_with = "flexible_remark"
    )]
    pub remark: Option<String>,
    #[serde(default, alias = "ip", alias = "host", alias = "address")]
    pub hostname: Option<String>,
    #[serde(default, deserialize_with = "flexible_port")]
    pub port: Option<u16>,
    #[serde(default, alias = "account", alias = "user")]
    pub username: Option<String>,
    #[serde(default, alias = "proto")]
    pub protocol: Option<String>,
    #[serde(default, deserialize_with = "flexible_tags")]
    pub tags: Vec<String>,
    /// The real field is called `active` on the reference server.
    #[serde(default, alias = "active")]
    pub online: Option<bool>,
}

/// One command of `GET /api/v1/my-commands`.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct ApiCommand {
    #[serde(default, alias = "commandName", alias = "title")]
    pub name: Option<String>,
    #[serde(default, alias = "cmd", alias = "command", alias = "script")]
    pub content: Option<String>,
}

/// The `{"message", "total", "items"}` envelope every list endpoint returns.
/// `items` carries aliases for the common page shapes just in case.
#[derive(Debug, Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    total: Option<u64>,
    #[serde(default, alias = "data", alias = "list", alias = "records")]
    items: Vec<T>,
}

/// Everything one full (paginated) fetch produced.
#[derive(Debug, Default)]
pub struct ApiBatch<T> {
    pub items: Vec<T>,
    /// Items dropped because they lacked the fields an import needs.
    pub skipped: usize,
    /// The server's own grand total, when it reported one.
    pub total: Option<u64>,
}

// ---------------------------------------------------------------------------
// Lenient field readers
// ---------------------------------------------------------------------------

/// Ports arrive as numbers, but string ports are common enough to accept.
fn flexible_port<'de, D>(deserializer: D) -> Result<Option<u16>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Port {
        Number(u16),
        Text(String),
    }
    match Option::<Port>::deserialize(deserializer) {
        Ok(None) => Ok(None),
        Ok(Some(Port::Number(n))) => Ok(Some(n)),
        Ok(Some(Port::Text(s))) => s.trim().parse().map(Some).map_err(serde::de::Error::custom),
        Err(_) => Ok(None),
    }
}

/// The reference server writes "-" for an empty remark — the same sentinel it
/// uses for tags — which would otherwise import as a literal host note.
fn flexible_remark<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(match raw.as_deref().map(str::trim) {
        Some(r) if r == "-" || r.is_empty() => None,
        Some(r) => Some(r.to_owned()),
        None => None,
    })
}

/// Tags arrive as an array, or as the comma-separated form the query uses.
/// The reference server writes a literal `-` for "no tags" — that sentinel
/// reads as a tag everywhere else, so it drops out here.
fn flexible_tags<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Tags {
        List(Vec<String>),
        Text(String),
    }
    fn norm(tags: impl IntoIterator<Item = String>) -> Vec<String> {
        tags.into_iter()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty() && t != "-")
            .collect()
    }
    match Option::<Tags>::deserialize(deserializer) {
        Ok(None) | Err(_) => Ok(Vec::new()),
        Ok(Some(Tags::List(list))) => Ok(norm(list)),
        Ok(Some(Tags::Text(s))) => Ok(norm(s.split(',').map(str::to_owned))),
    }
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// An authenticated client for one API server.
pub struct ApiClient {
    base: String,
    token: String,
    http: reqwest::Client,
}

impl ApiClient {
    /// `base_url` is the server root (`http://host:8088`); a trailing slash is
    /// tolerated, anything but http(s) is refused.
    pub fn new(base_url: &str, token: &str) -> Result<Self> {
        let base = base_url.trim().trim_end_matches('/').to_owned();
        if !base.starts_with("http://") && !base.starts_with("https://") {
            bail!("server address must start with http:// or https://");
        }
        let http = reqwest::Client::builder()
            .user_agent(concat!("omnyssh/", env!("CARGO_PKG_VERSION")))
            .timeout(HTTP_TIMEOUT)
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            base,
            token: token.to_owned(),
            http,
        })
    }

    /// Token self-check: returns the account the token belongs to.
    pub async fn ping(&self) -> Result<ApiPing> {
        self.get_json("/api/v1/ping", &[]).await
    }

    /// Every asset the token can see, all pages walked. Assets without an
    /// address are counted in `skipped`, not returned.
    pub async fn fetch_all_assets(&self, name: Option<&str>) -> Result<ApiBatch<ApiAsset>> {
        let mut batch = ApiBatch::default();
        let mut page: u32 = 1;
        loop {
            let mut query = vec![
                ("pageIndex", page.to_string()),
                ("pageSize", PAGE_SIZE.to_string()),
            ];
            if let Some(name) = name {
                query.push(("name", name.to_owned()));
            }
            let envelope: Envelope<ApiAsset> = self.get_json("/api/v1/my-assets", &query).await?;
            let page_len = envelope.items.len();
            batch.total = envelope.total;
            for asset in envelope.items {
                if asset.hostname.as_deref().unwrap_or("").trim().is_empty() {
                    batch.skipped += 1;
                } else {
                    batch.items.push(asset);
                }
            }
            if should_stop(
                page,
                page_len,
                batch.items.len() + batch.skipped,
                batch.total,
            ) {
                return Ok(batch);
            }
            page += 1;
        }
    }

    /// Every command the token can see, all pages walked. Commands without a
    /// name or content are counted in `skipped`, not returned.
    pub async fn fetch_all_commands(&self, name: Option<&str>) -> Result<ApiBatch<ApiCommand>> {
        let mut batch = ApiBatch::default();
        let mut page: u32 = 1;
        loop {
            let mut query = vec![
                ("pageIndex", page.to_string()),
                ("pageSize", PAGE_SIZE.to_string()),
            ];
            if let Some(name) = name {
                query.push(("name", name.to_owned()));
            }
            let envelope: Envelope<ApiCommand> =
                self.get_json("/api/v1/my-commands", &query).await?;
            let page_len = envelope.items.len();
            batch.total = envelope.total;
            for command in envelope.items {
                let unusable = command.name.as_deref().unwrap_or("").trim().is_empty()
                    || command.content.as_deref().unwrap_or("").trim().is_empty();
                if unusable {
                    batch.skipped += 1;
                } else {
                    batch.items.push(command);
                }
            }
            if should_stop(
                page,
                page_len,
                batch.items.len() + batch.skipped,
                batch.total,
            ) {
                return Ok(batch);
            }
            page += 1;
        }
    }

    /// One authenticated GET, decoding the body as `T`. A non-2xx body carries
    /// the server's own refusal message when there is one.
    async fn get_json<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<T> {
        let url = format!("{}{path}", self.base);
        let response = self
            .http
            .get(&url)
            .query(query)
            .bearer_auth(&self.token)
            .send()
            .await
            .with_context(|| format!("request to {path} failed"))?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            let body = body.trim().chars().take(200).collect::<String>();
            if body.is_empty() {
                bail!("server answered {status}");
            }
            bail!("server answered {status}: {body}");
        }
        response
            .json::<T>()
            .await
            .with_context(|| format!("failed to decode {path} response"))
    }
}

/// Pagination stop rule, split out so the arithmetic is testable: stop on an
/// empty or short page, on reaching the reported total, or on the page cap.
fn should_stop(pages_done: u32, last_page_len: usize, seen: usize, total: Option<u64>) -> bool {
    if last_page_len == 0 || pages_done >= MAX_PAGES {
        return true;
    }
    if (last_page_len as u32) < PAGE_SIZE {
        return true;
    }
    match total {
        Some(total) => seen as u64 >= total,
        None => false,
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_url_normalization() {
        let client = ApiClient::new(" http://localhost:8088/ ", "t").unwrap();
        assert_eq!(client.base, "http://localhost:8088");
        assert!(ApiClient::new("ftp://example.com", "t").is_err());
        assert!(ApiClient::new("not a url", "t").is_err());
    }

    #[test]
    fn assets_accept_alias_fields_and_lenient_types() {
        let json = r#"{"total":1,"items":[{
            "name":"web-prod","comment":"primary web",
            "ip":"10.0.0.5","port":"2222","account":"deploy",
            "proto":"ssh","tags":"prod, web","online":true
        }]}"#;
        let env: Envelope<ApiAsset> = serde_json::from_str(json).unwrap();
        let a = &env.items[0];
        assert_eq!(a.name.as_deref(), Some("web-prod"));
        assert_eq!(a.remark.as_deref(), Some("primary web"));
        assert_eq!(a.hostname.as_deref(), Some("10.0.0.5"));
        assert_eq!(a.port, Some(2222));
        assert_eq!(a.username.as_deref(), Some("deploy"));
        assert_eq!(a.protocol.as_deref(), Some("ssh"));
        assert_eq!(a.tags, vec!["prod".to_owned(), "web".to_owned()]);
        assert_eq!(a.online, Some(true));
    }

    #[test]
    fn assets_tolerate_missing_fields_and_tag_arrays() {
        let json = r#"{"items":[{"host":"10.0.0.6","tags":["db"],"port":22}]}"#;
        let env: Envelope<ApiAsset> = serde_json::from_str(json).unwrap();
        let a = &env.items[0];
        assert_eq!(a.hostname.as_deref(), Some("10.0.0.6"));
        assert_eq!(a.name, None);
        assert_eq!(a.port, Some(22));
        assert_eq!(a.tags, vec!["db".to_owned()]);
        assert_eq!(env.total, None);
    }

    /// Verbatim shape of the reference server (next-terminal) as observed on
    /// a live instance: `description`/`ip`/`active` field names, `tags` as the
    /// `-` sentinel, commands with `content` and extra fields to ignore.
    #[test]
    fn assets_parse_reference_server_payload() {
        let json = r#"{"items":[{
            "id":"86b2c8eb-98ca-4697-9d78-4f9b52dbcd04","name":"R740DX-VM-ESXI",
            "description":"1111","protocol":"ssh","ip":"10.0.0.31","port":22,
            "tags":"-","active":false
        },{
            "id":"401fc3e9","name":"10.0.0.58","description":"-",
            "protocol":"ssh","ip":"10.0.0.58","port":22,"tags":"-","active":false
        }],"message":"success","total":2}"#;
        let env: Envelope<ApiAsset> = serde_json::from_str(json).unwrap();
        let a = &env.items[0];
        assert_eq!(a.name.as_deref(), Some("R740DX-VM-ESXI"));
        assert_eq!(a.remark.as_deref(), Some("1111"));
        assert_eq!(a.hostname.as_deref(), Some("10.0.0.31"));
        assert_eq!(a.port, Some(22));
        assert_eq!(a.protocol.as_deref(), Some("ssh"));
        assert!(a.tags.is_empty());
        assert_eq!(a.online, Some(false));
        assert_eq!(env.items[1].remark, None);

        let json = r#"{"items":[{"id":"31db5cd1","name":"11","content":"getent ahostsv4 $h",
            "created":"2026-12-04 09:34:26","owner":"abcdefghijklmnopqrstuvwxyz","ownerName":""}],
            "message":"success","total":1}"#;
        let env: Envelope<ApiCommand> = serde_json::from_str(json).unwrap();
        assert_eq!(env.items[0].name.as_deref(), Some("11"));
        assert_eq!(env.items[0].content.as_deref(), Some("getent ahostsv4 $h"));
    }

    #[test]
    fn commands_accept_alias_fields() {
        let json = r#"{"total":1,"items":[{"name":"磁盘","cmd":"df -h"}]}"#;
        let env: Envelope<ApiCommand> = serde_json::from_str(json).unwrap();
        assert_eq!(env.items[0].name.as_deref(), Some("磁盘"));
        assert_eq!(env.items[0].content.as_deref(), Some("df -h"));
    }

    #[test]
    fn envelope_accepts_data_alias_for_items() {
        let json = r#"{"message":"success","total":2,"data":[{"name":"a"},{"name":"b"}]}"#;
        let env: Envelope<ApiCommand> = serde_json::from_str(json).unwrap();
        assert_eq!(env.items.len(), 2);
    }

    #[test]
    fn ping_aliases() {
        let ping: ApiPing = serde_json::from_str(r#"{"user":"ops","name":"Ops 夜班"}"#).unwrap();
        assert_eq!(ping.username.as_deref(), Some("ops"));
        assert_eq!(ping.nickname.as_deref(), Some("Ops 夜班"));
    }

    #[test]
    fn pagination_stops_on_short_empty_or_cap() {
        // A short page means the end regardless of total.
        assert!(should_stop(1, 40, 40, Some(1000)));
        // An empty page is always the end.
        assert!(should_stop(3, 0, 3000, None));
        // A full page below the cap continues…
        assert!(!should_stop(
            1,
            PAGE_SIZE as usize,
            PAGE_SIZE as usize,
            None
        ));
        // …until the reported total is reached…
        assert!(should_stop(2, PAGE_SIZE as usize, 2000, Some(2000)));
        // …or the page cap hits (a server that lies about its total).
        assert!(should_stop(
            MAX_PAGES,
            PAGE_SIZE as usize,
            20 * PAGE_SIZE as usize,
            Some(100_000)
        ));
    }
}
