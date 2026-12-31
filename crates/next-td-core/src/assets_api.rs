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

/// The marker a credential field carries when the server encrypted it
/// (`enc1:` + base64 of nonce ‖ ciphertext ‖ tag, AES-256-GCM over a key
/// derived from the shared secret). A field without it is plaintext.
const ENC_PREFIX: &str = "enc1:";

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
    /// The login password the server hands out. A credential like the key
    /// below: inbound-only, blank reads as "none", and revealed from its
    /// `enc1:` envelope when the server encrypts.
    #[serde(default, alias = "pwd", deserialize_with = "flexible_secret")]
    pub password: Option<String>,
    /// A private key as PEM text, materialized into a local key file on
    /// import. Same locality and non-display rules as `password`.
    #[serde(default, alias = "privateKey", deserialize_with = "flexible_secret")]
    pub private_key: Option<String>,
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

/// Secrets arrive blank, or as the server's `-` sentinel, when the account
/// has none recorded — either reads as `None`, so a re-sync never wipes a
/// working local secret with an empty string.
fn flexible_secret<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(match raw.as_deref().map(str::trim) {
        Some(s) if s.is_empty() || s == "-" => None,
        Some(s) => Some(s.to_owned()),
        None => None,
    })
}

// ---------------------------------------------------------------------------
// Credential envelopes (`enc1:`)
// ---------------------------------------------------------------------------

/// The AES-256-GCM key a shared secret derives to: SHA-256 of the secret as
/// configured on the server — the same derivation both sides agree on, and a
/// string the wire never carries.
fn secret_key(shared: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(shared.as_bytes()).into()
}

/// Seals `plain` the way the server does, so tests can round-trip the real
/// envelope shape: `enc1:` + base64(12-byte nonce ‖ ciphertext ‖ tag).
#[cfg(test)]
pub(crate) fn seal_secret(plain: &str, shared: &str) -> String {
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use aes_gcm::{Aes256Gcm, Nonce};
    use base64::Engine;

    let key = secret_key(shared);
    let cipher = Aes256Gcm::new((&key).into());
    // A deterministic nonce is fine here: this helper only shapes test
    // envelopes, it is not the server's sealing code.
    let nonce_bytes: [u8; 12] = key[..12].try_into().expect("12 bytes");
    let nonce = Nonce::from_slice(&nonce_bytes);
    let sealed = cipher
        .encrypt(
            nonce,
            Payload {
                msg: plain.as_bytes(),
                aad: &[],
            },
        )
        .expect("AES-GCM encrypt");
    let mut wire = nonce_bytes.to_vec();
    wire.extend_from_slice(&sealed);
    format!(
        "{ENC_PREFIX}{}",
        base64::engine::general_purpose::STANDARD.encode(wire)
    )
}

/// Opens one credential field. Plaintext passes through untouched (a server
/// may encrypt gradually); every other shape fails loudly — an envelope with
/// no key configured, or one the key cannot open, is a configuration problem
/// the user must hear about, not a silent drop that surfaces later as a
/// mysteriously wrong password.
fn open_secret(field: &str, value: &str, key: Option<&[u8; 32]>) -> Result<String> {
    let Some(envelope) = value.strip_prefix(ENC_PREFIX) else {
        return Ok(value.to_owned());
    };
    let key = key.ok_or_else(|| {
        anyhow::anyhow!(
            "the {field} is encrypted (enc1) but no credential encryption key is configured"
        )
    })?;
    use aes_gcm::aead::{Aead, KeyInit, Payload};
    use aes_gcm::{Aes256Gcm, Nonce};
    use base64::Engine;

    let wire = base64::engine::general_purpose::STANDARD
        .decode(envelope.trim())
        .with_context(|| format!("the {field}'s enc1 envelope is not valid base64"))?;
    if wire.len() < 13 {
        bail!("the {field}'s enc1 envelope is too short to hold a nonce and a tag");
    }
    let (nonce, sealed) = wire.split_at(12);
    let plain = Aes256Gcm::new(key.into())
        .decrypt(Nonce::from_slice(nonce), Payload { msg: sealed, aad: &[] })
        .map_err(|_| anyhow::anyhow!("the {field}'s enc1 envelope did not open — the credential encryption key differs from the server's"))?;
    String::from_utf8(plain).with_context(|| format!("the {field}'s decrypted value is not UTF-8"))
}

/// Reveals one optional credential: `None` stays `None`, anything else opens.
fn reveal(field: &str, value: Option<&str>, key: Option<&str>) -> Result<Option<String>> {
    let key = key.map(str::trim).filter(|k| !k.is_empty()).map(secret_key);
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        None => Ok(None),
        Some(value) => Ok(Some(open_secret(field, value, key.as_ref())?)),
    }
}

/// Materializes one synced PEM key on this machine: it lands as
/// `~/.ssh/next-td-sync-<host>.key` with 0600 permissions, written atomically
/// (a temp file renamed into place — a half-written key is never visible),
/// and only after the PEM shape is checked, so garbage never destroys a
/// working key. An identical key already on disk is left untouched — its
/// timestamp is not the user's to churn. Returns the path for the host's
/// `identity_file`.
pub fn materialize_synced_key(host_name: &str, pem: &str) -> Result<std::path::PathBuf> {
    use std::io::Write;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    let pem = pem.trim();
    if !pem.starts_with("-----BEGIN") || !pem.contains("-----END") {
        bail!("the asset's privateKey is not PEM private key text");
    }
    let ssh = dirs::home_dir()
        .map(|home| home.join(".ssh"))
        .context("no home directory for the synced key")?;
    std::fs::create_dir_all(&ssh).with_context(|| format!("cannot create {}", ssh.display()))?;
    // The host name is user text; the file name it becomes is not.
    let safe: String = host_name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let final_path = ssh.join(format!("next-td-sync-{safe}.key"));
    if let Ok(existing) = std::fs::read_to_string(&final_path) {
        if existing.trim() == pem {
            return Ok(final_path);
        }
    }
    let tmp = ssh.join(format!(".next-td-sync-{safe}.key.tmp"));
    let write = (|| -> std::io::Result<()> {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(format!("{pem}\n").as_bytes())?;
        file.flush()?;
        file.sync_all()
    })();
    write.with_context(|| format!("cannot write {}", tmp.display()))?;
    #[cfg(unix)]
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))
        .with_context(|| format!("cannot chmod {}", tmp.display()))?;
    #[cfg(not(unix))]
    {
        // `Permissions` has no constructor off unix — `readonly` is a getter —
        // so take the file's own permissions and clear the read-only bit, the
        // only bit a Windows Permissions carries. Compiled only on Windows, so
        // this had waited for the first Windows CI run to be exercised.
        let mut perms = std::fs::metadata(&tmp)?.permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(&tmp, perms)
            .with_context(|| format!("cannot prepare {}", tmp.display()))?;
    }
    std::fs::rename(&tmp, &final_path).context("cannot move the synced key into place")?;
    Ok(final_path)
}

// ---------------------------------------------------------------------------
// Client
// ---------------------------------------------------------------------------

/// An authenticated client for one API server.
pub struct ApiClient {
    base: String,
    token: String,
    /// The shared secret the server seals credential fields with, when one is
    /// configured. Never sent in any request or response.
    secret_key: Option<String>,
    http: reqwest::Client,
}

impl ApiClient {
    /// `base_url` is the server root (`http://host:8088`); a trailing slash is
    /// tolerated, anything but http(s) is refused.
    pub fn new(base_url: &str, token: &str) -> Result<Self> {
        Self::with_secret(base_url, token, None)
    }

    /// [`ApiClient::new`] with the shared secret the server encrypts
    /// credentials with. An empty secret is none: the server's plaintext
    /// fields still pass through.
    pub fn with_secret(base_url: &str, token: &str, shared_secret: Option<&str>) -> Result<Self> {
        let base = base_url.trim().trim_end_matches('/').to_owned();
        if !base.starts_with("http://") && !base.starts_with("https://") {
            bail!("server address must start with http:// or https://");
        }
        let http = reqwest::Client::builder()
            .user_agent(concat!("next-td/", env!("CARGO_PKG_VERSION")))
            .timeout(HTTP_TIMEOUT)
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            base,
            token: token.to_owned(),
            secret_key: shared_secret
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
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
            for mut asset in envelope.items {
                if asset.hostname.as_deref().unwrap_or("").trim().is_empty() {
                    batch.skipped += 1;
                } else {
                    // Credentials first, failures loud (see open_secret).
                    asset.password = reveal(
                        "password",
                        asset.password.as_deref(),
                        self.secret_key.as_deref(),
                    )?;
                    asset.private_key = reveal(
                        "privateKey",
                        asset.private_key.as_deref(),
                        self.secret_key.as_deref(),
                    )?;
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
    fn a_secret_round_trips_and_a_wrong_key_says_so() {
        let sealed = seal_secret("s3cret", "shared");
        assert!(sealed.starts_with("enc1:"));
        // The right shared secret opens it.
        assert_eq!(
            reveal("password", Some(&sealed), Some("shared"))
                .unwrap()
                .as_deref(),
            Some("s3cret")
        );
        // A different secret cannot, and the error names the field.
        let wrong = reveal("password", Some(&sealed), Some("other")).unwrap_err();
        assert!(wrong.to_string().contains("password"), "{wrong:#}");
        // No secret configured at all is its own loud error.
        let bare = reveal("privateKey", Some(&sealed), None).unwrap_err();
        assert!(
            bare.to_string().contains("no credential encryption key"),
            "{bare:#}"
        );
        // Plaintext passes through untouched; blank reads as none.
        assert_eq!(
            reveal("password", Some("hunter2"), Some("shared"))
                .unwrap()
                .as_deref(),
            Some("hunter2")
        );
        assert_eq!(reveal("password", Some("   "), None).unwrap(), None);
    }

    #[test]
    fn a_synced_key_lands_as_a_0600_file_and_stays_when_identical() {
        let dir = tempfile::tempdir().expect("tempdir");
        // Point HOME at the temp dir so nothing real is touched.
        let home = dir.path().to_path_buf();
        let old_home = std::env::var("HOME").ok();
        std::env::set_var("HOME", &home);

        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nabc\n-----END OPENSSH PRIVATE KEY-----";
        let path = materialize_synced_key("web-1", pem).expect("materialized");
        assert!(path.ends_with(".ssh/next-td-sync-web-1.key"), "{path:?}");
        assert_eq!(std::fs::read_to_string(&path).unwrap().trim(), pem);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "private");
        }

        // Host names with separators cannot escape the .ssh dir.
        let odd = materialize_synced_key("../evil name", pem).expect("materialized");
        assert!(
            odd.ends_with(".ssh/next-td-sync-.._evil_name.key"),
            "{odd:?}"
        );

        // An identical rewrite leaves the file's timestamp alone; a changed
        // key replaces it; garbage refuses to touch anything.
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        materialize_synced_key("web-1", pem).expect("materialized again");
        assert_eq!(
            std::fs::metadata(&path).unwrap().modified().unwrap(),
            before
        );
        materialize_synced_key(
            "web-1",
            "-----BEGIN OPENSSH PRIVATE KEY-----\nnew\n-----END OPENSSH PRIVATE KEY-----",
        )
        .expect("replaced");
        assert!(std::fs::read_to_string(&path).unwrap().contains("\nnew\n"));
        assert!(materialize_synced_key("web-1", "not pem").is_err());
        assert!(
            std::fs::read_to_string(&path).unwrap().contains("BEGIN"),
            "refusal kept the key"
        );

        match old_home {
            Some(h) => std::env::set_var("HOME", h),
            None => std::env::remove_var("HOME"),
        }
    }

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
