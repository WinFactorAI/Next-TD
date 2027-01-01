//! DTOs crossing the IPC boundary (tech-gui.md §4.1). Every type derives serde +
//! `specta::Type` so `bindings.ts` is generated, never hand-written. Secret
//! fields (`password`, key material) never appear here.

use serde::{Deserialize, Serialize};

use next_td_core::config::app_config::UpdateConfig;
use next_td_core::config::snippets::{Snippet, SnippetScope};
use next_td_core::diff::{
    AppliedMerge, BlockDecision, DiffBlock, DiffKind, DiffOutcome, LineSpan, SideMeta, TextDiff,
};
use next_td_core::event::{
    DetectedService, DiskInfo, MetricValue, Metrics, ProcessInfo, ServiceKind, ServiceMetric,
};
use next_td_core::ssh::client::{ConnectionStatus, Host, HostSource, MonitorMode};
use next_td_core::ssh::key_setup::KeySetupStep;
use next_td_core::ssh::sftp::FileEntry;
use next_td_core::ssh::tunnel::{LocalForward, TunnelStatus};
use next_td_core::update::UpdateInfo;

/// Host origin, mirrors `next_td_core::ssh::client::HostSource`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum HostSourceDto {
    SshConfig,
    Manual,
}

/// How a host is watched, mirrors `next_td_core::ssh::client::MonitorMode`
/// (tech-gui.md §4.1). `tcpPort` means reachability only — no login, no metrics.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum MonitorModeDto {
    Ssh,
    TcpPort,
}

impl From<MonitorMode> for MonitorModeDto {
    fn from(mode: MonitorMode) -> Self {
        match mode {
            MonitorMode::Ssh => Self::Ssh,
            MonitorMode::TcpPort => Self::TcpPort,
        }
    }
}

impl From<MonitorModeDto> for MonitorMode {
    fn from(mode: MonitorModeDto) -> Self {
        match mode {
            MonitorModeDto::Ssh => Self::Ssh,
            MonitorModeDto::TcpPort => Self::TcpPort,
        }
    }
}

/// A host as the frontend sees it — password and private-key material omitted
/// (tech-gui.md §3.4). `hasKey` reports whether an identity file is configured;
/// the key path itself never crosses the boundary.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HostDto {
    pub name: String,
    pub hostname: String,
    pub user: String,
    pub port: u16,
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
    pub source: HostSourceDto,
    /// The API server entry id this host was imported from, when it was — the
    /// dashboard groups hosts by it. Never a secret; not the server address.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_server: Option<String>,
    pub has_key: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_auth_disabled: Option<bool>,
    pub monitoring: MonitorModeDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monitor_port: Option<u16>,
    pub local_forwards: Vec<LocalForwardDto>,
    pub tunnel_autostart: bool,
    pub forward_agent: bool,
}

/// One `ssh -L` rule (tech-gui.md §4.1): listen on `bindAddress:bindPort` here and
/// reach `remoteHost:remotePort` as the host resolves it. No `bindAddress` means the
/// loopback, as with ssh.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LocalForwardDto {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bind_address: Option<String>,
    pub bind_port: u16,
    pub remote_host: String,
    pub remote_port: u16,
}

/// Where a host's tunnel stands (tech-gui.md §4.1). Internally tagged on `kind`,
/// like `ConnectionStatusDto`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum TunnelStatusDto {
    Connecting,
    Up,
    Retrying { message: String },
    Failed { message: String },
    Stopped,
}

/// Inbound host form payload for `save_host` (tech-gui.md §4.1, Stage 4.1). Always
/// builds a **manual** `Host`: editing an SSH-config import saves a copy that shadows
/// it, and `~/.ssh/config` itself is never written.
/// `password`/`identityFile` arrive here (the create/edit form owns them) but never
/// travel back out: the outbound `HostDto` omits both (§3.4). Inbound only, so it
/// derives `Deserialize` (not `Serialize`).
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct HostInputDto {
    pub name: String,
    pub hostname: String,
    pub user: String,
    pub port: u16,
    #[serde(default)]
    pub identity_file: Option<String>,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub proxy_jump: Option<String>,
    // `tags[]` is required on the wire (tech-gui.md §4.1); the form always sends an
    // array, so no `serde(default)` — that would emit an optional `tags?` and drift.
    pub tags: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
    /// The API server entry id an import attributes this host to; absent from
    /// the editor form, where `save_host` carries the existing one over.
    #[serde(default)]
    pub api_server: Option<String>,
    #[serde(default)]
    pub monitoring: Option<MonitorModeDto>,
    #[serde(default)]
    pub monitor_port: Option<u16>,
    pub local_forwards: Vec<LocalForwardDto>,
    pub tunnel_autostart: bool,
    pub forward_agent: bool,
}

/// What this desktop allows the tray (tech-gui.md §4.2 `set_tray_behavior`): an icon
/// at all, and hiding a minimized window into it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TraySupportDto {
    pub available: bool,
    pub minimize: bool,
}

/// Live connection state for a host (tech-gui.md §4.1). Internally tagged so the
/// frontend consumes a discriminated union keyed on `kind`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ConnectionStatusDto {
    Unknown,
    Connecting,
    Connected,
    Failed { message: String },
}

/// A single process in the "top processes" panel (tech-gui.md §4.1).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ProcessDto {
    pub name: String,
    pub cpu_percent: f64,
    pub mem_percent: f64,
}

/// One filesystem mount of the host-details disk table.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiskDto {
    pub mount: String,
    pub percent: f64,
    pub used_kb: u64,
    pub total_kb: u64,
}

/// A metrics snapshot for a host (tech-gui.md §4.1). The core's `Instant` is
/// flattened to `ageSeconds` (seconds since the sample) so it can serialise.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct MetricsDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disk_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uptime: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub load_avg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_info: Option<String>,
    pub top_processes: Vec<ProcessDto>,
    /// Every real filesystem mount, most-used first (empty when the host
    /// reported none).
    pub disks: Vec<DiskDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_used_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ram_total_bytes: Option<u64>,
    /// Network throughput in bytes per second (one-second sample).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_in_bps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub net_out_bps: Option<f64>,
    pub age_seconds: u64,
}

/// A service kind detected on a host, mirrors `next_td_core::event::ServiceKind`.
/// Wire names are lowercase (`docker`, `nginx`, `postgresql`, `redis`, `nodejs`);
/// if the core adds a kind, extend this enum so it is never silently dropped
/// (tech-gui.md §4.1).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum ServiceKindDto {
    Docker,
    Nginx,
    PostgreSQL,
    Redis,
    NodeJS,
}

/// One quick-scan metric for a detected service (tech-gui.md §4.1). `MetricValue`
/// is integer-only today; widen this if the core adds a non-integral variant.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceMetricDto {
    pub name: String,
    pub value: i64,
}

/// A service detected on a host with its quick-scan metrics (tech-gui.md §4.1).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ServiceDto {
    pub kind: ServiceKindDto,
    pub metrics: Vec<ServiceMetricDto>,
}

/// Snippet scope, mirrors `next_td_core::config::snippets::SnippetScope`. Wire
/// names are lowercase (`global`, `host`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "lowercase")]
pub enum SnippetScopeDto {
    Global,
    Host,
}

/// A saved command snippet as the frontend sees it (tech-gui.md §4.1). Crosses the
/// boundary both ways — outbound for `list_snippets`, inbound for `save_snippet` —
/// so it derives `Deserialize` too. Optional fields are omitted when absent, matching
/// the sparse `snippets.toml` the TUI writes.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SnippetDto {
    pub name: String,
    pub command: String,
    pub scope: SnippetScopeDto,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub params: Option<Vec<String>>,
    /// The API server entry id this snippet was imported from, when it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// A saved SQL script as the frontend sees it. The db-side twin of `SnippetDto`:
/// commands synced from a database-kind API server (next-dbm) import into
/// `sqlscripts.toml` — their `content` is SQL for the query window's draft, not
/// shell for the SSH snippet runner. Crosses the boundary both ways — outbound
/// for `sql_list_scripts`, inbound for `sql_save_script` and the import's
/// script cargo — so it derives `Deserialize` too.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlScriptDto {
    pub name: String,
    pub content: String,
    /// The API server entry id this script was imported from, when it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
}

/// A file or directory in an SFTP panel listing (tech-gui.md §4.1). Maps from the
/// core `FileEntry`; `path` is the absolute path the frontend marks entries by.
/// `modified` is Unix seconds, `null` when unknown.
/// One deep-search hit under a remote root: the path and whether it is a
/// directory (for the icon and the click action).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchHitDto {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FileEntryDto {
    pub name: String,
    pub path: String,
    pub size: u64,
    pub is_dir: bool,
    pub modified: Option<i64>,
}

/// Live progress for one SFTP upload/download (tech-gui.md §4.1). The GUI allocates
/// `transferId` when it issues the transfer and resolves its owning `sessionId` via
/// `transfer_owner` (§3.4); `done`/`total` are byte counts (`total` is `0` when the
/// remote size could not be determined).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct TransferProgressDto {
    pub session_id: u64,
    pub transfer_id: u64,
    pub done: u64,
    pub total: u64,
}

/// One side of a compare the frontend picked: a local file, or a remote one
/// on an open SFTP session (tech-gui.md §4.1). Inbound only — `diff_open`
/// resolves the session's manager from the id.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DiffEndpointDto {
    /// A file on the local machine.
    Local { path: String },
    /// A file on the host of an open SFTP session.
    Remote {
        /// Enum fields do not take the enum's `rename_all`, so this one is
        /// renamed by hand to the boundary's camelCase.
        #[serde(rename = "sessionId")]
        session_id: u64,
        path: String,
    },
}

/// The facts a compare shows about one side (tech-gui.md §4.1). `modified` is
/// Unix seconds (`null` when unknown); `sha256` is the hex hash, equal hashes
/// being an equal file.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SideMetaDto {
    pub path: String,
    pub size: u64,
    pub modified: Option<i64>,
    pub sha256: String,
}

/// A half-open `[start, start + len)` range of lines, 0-based — the line
/// numbers rendered are `start + 1`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct LineSpanDto {
    pub start: u32,
    pub len: u32,
}

/// One block of a text compare: the lines it replaces on each side. A side's
/// `len` of `0` is an insertion or a deletion on the other.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffBlockDto {
    pub left: LineSpanDto,
    pub right: LineSpanDto,
}

/// The text of a text compare: the line arrays with their endings kept,
/// and the blocks (tech-gui.md §4.1). Outbound inside `DiffKindDto::Text`,
/// inbound again for `diff_apply`'s merge.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffTextDto {
    pub left_lines: Vec<String>,
    pub right_lines: Vec<String>,
    pub blocks: Vec<DiffBlockDto>,
}

/// One block's decision (tech-gui.md §4.1): keep it as the diff shows it,
/// splice its **left** lines over its **right** ones (`toRight`), or the
/// reverse (`toLeft`).
#[derive(Debug, Clone, Copy, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum BlockDecisionDto {
    Keep,
    ToRight,
    ToLeft,
}

/// Both sides' merged contents `diff_apply` builds (tech-gui.md §4.1). A side
/// is `null` when no block was applied toward it — then that file is not
/// written at all.
#[derive(Debug, Clone, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffMergeDto {
    pub left: Option<String>,
    pub right: Option<String>,
}

/// What a compare found (tech-gui.md §4.1). Internally tagged on `kind`, like
/// `TunnelStatusDto`: `same` is byte-identical; `text` carries the text the
/// side-by-side view renders and the per-block apply works over; `binary`
/// and `tooLarge` are metadata-only — nothing to apply.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DiffKindDto {
    Same,
    Text { diff: DiffTextDto },
    Binary,
    TooLarge,
}

/// A compare's whole result: what kind of difference, plus each side's
/// facts.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiffResultDto {
    pub kind: DiffKindDto,
    pub left: SideMetaDto,
    pub right: SideMetaDto,
}

/// A newer release the app can offer (tech-gui.md §4.1). `version` is the latest
/// version (no leading `v`); `url` is the release page; `canSelfUpdate` mirrors the
/// core's self-update eligibility. The core `UpdateInfo` has no release-notes field, so
/// none is invented (§4.1).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfoDto {
    pub version: String,
    pub url: String,
    pub tag: String,
    pub can_self_update: bool,
}

/// Update-checker preferences, mirrors core `UpdateConfig` (tech-gui.md §4.3). Crosses
/// both ways: outbound for the settings screen, inbound for `save_update_config`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateConfigDto {
    pub check_on_startup: bool,
    pub skip_version: String,
}

/// One step of the auto key-setup flow, for the progress view (tech-gui.md §4.2/§4.3).
/// `index` is 1-based (`1..=total`); `description` is the core's human-readable label.
/// Maps from the core `KeySetupStep`.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct KeySetupStepDto {
    pub index: u8,
    pub total: u8,
    pub description: String,
}

/// Raw PTY output bytes for a terminal session's per-session `Channel` (tech-gui.md
/// §3.3/§3.6). Deliberately **not** `Serialize`: that dodges the blanket
/// `Serialize -> IpcResponse` mapping (which would JSON-encode to a slow `number[]`),
/// so the bytes ride the channel as a raw `ArrayBuffer` that xterm writes directly.
/// Only ever sent, never received — the sole non-DTO on the boundary.
#[derive(specta::Type)]
#[specta(transparent)]
pub struct TerminalBytes(pub Vec<u8>);

impl tauri::ipc::IpcResponse for TerminalBytes {
    fn body(self) -> tauri::Result<tauri::ipc::InvokeResponseBody> {
        Ok(tauri::ipc::InvokeResponseBody::Raw(self.0))
    }
}

impl From<&HostSource> for HostSourceDto {
    fn from(source: &HostSource) -> Self {
        match source {
            HostSource::SshConfig => Self::SshConfig,
            HostSource::Manual => Self::Manual,
        }
    }
}

impl From<&LineSpan> for LineSpanDto {
    fn from(span: &LineSpan) -> Self {
        Self {
            start: span.start,
            len: span.len,
        }
    }
}

impl From<LineSpanDto> for LineSpan {
    fn from(span: LineSpanDto) -> Self {
        Self {
            start: span.start,
            len: span.len,
        }
    }
}

impl From<&DiffBlock> for DiffBlockDto {
    fn from(block: &DiffBlock) -> Self {
        Self {
            left: (&block.left).into(),
            right: (&block.right).into(),
        }
    }
}

impl From<DiffBlockDto> for DiffBlock {
    fn from(block: DiffBlockDto) -> Self {
        Self {
            left: block.left.into(),
            right: block.right.into(),
        }
    }
}

impl From<&SideMeta> for SideMetaDto {
    fn from(meta: &SideMeta) -> Self {
        Self {
            path: meta.path.clone(),
            size: meta.size,
            modified: meta.modified,
            sha256: meta.sha256.clone(),
        }
    }
}

impl From<DiffTextDto> for TextDiff {
    fn from(dto: DiffTextDto) -> Self {
        Self {
            left_lines: dto.left_lines,
            right_lines: dto.right_lines,
            blocks: dto.blocks.into_iter().map(DiffBlock::from).collect(),
        }
    }
}

impl From<BlockDecisionDto> for BlockDecision {
    fn from(dto: BlockDecisionDto) -> Self {
        match dto {
            BlockDecisionDto::Keep => Self::Keep,
            BlockDecisionDto::ToRight => Self::ToRight,
            BlockDecisionDto::ToLeft => Self::ToLeft,
        }
    }
}

impl From<AppliedMerge> for DiffMergeDto {
    fn from(merge: AppliedMerge) -> Self {
        Self {
            left: merge.left,
            right: merge.right,
        }
    }
}

impl From<&DiffOutcome> for DiffResultDto {
    fn from(outcome: &DiffOutcome) -> Self {
        let kind = match &outcome.kind {
            DiffKind::Same => DiffKindDto::Same,
            DiffKind::Text(diff) => DiffKindDto::Text {
                diff: DiffTextDto {
                    left_lines: diff.left_lines.clone(),
                    right_lines: diff.right_lines.clone(),
                    blocks: diff.blocks.iter().map(DiffBlockDto::from).collect(),
                },
            },
            DiffKind::Binary => DiffKindDto::Binary,
            DiffKind::TooLarge => DiffKindDto::TooLarge,
        };
        Self {
            kind,
            left: (&outcome.left).into(),
            right: (&outcome.right).into(),
        }
    }
}

impl From<&Host> for HostDto {
    fn from(host: &Host) -> Self {
        Self {
            name: host.name.clone(),
            hostname: host.hostname.clone(),
            user: host.user.clone(),
            port: host.port,
            tags: host.tags.clone(),
            notes: host.notes.clone(),
            source: (&host.source).into(),
            api_server: host.api_server.clone(),
            has_key: host.identity_file.is_some(),
            password_auth_disabled: host.password_auth_disabled,
            monitoring: host.monitoring.into(),
            monitor_port: host.monitor_port,
            local_forwards: host.local_forwards.iter().map(Into::into).collect(),
            tunnel_autostart: host.tunnel_autostart,
            forward_agent: host.forward_agent,
        }
    }
}

impl From<&LocalForward> for LocalForwardDto {
    fn from(forward: &LocalForward) -> Self {
        Self {
            bind_address: forward.bind_address.clone(),
            bind_port: forward.bind_port,
            remote_host: forward.remote_host.clone(),
            remote_port: forward.remote_port,
        }
    }
}

impl From<LocalForwardDto> for LocalForward {
    fn from(dto: LocalForwardDto) -> Self {
        Self {
            bind_address: dto.bind_address,
            bind_port: dto.bind_port,
            remote_host: dto.remote_host,
            remote_port: dto.remote_port,
        }
    }
}

/// Rejects a rule `hosts.toml` could not read back. Rules are stored in the `ssh -L`
/// notation, so one that does not survive it — a zero port, an empty host — would be
/// saved, then dropped with a warning on the next load.
pub fn check_forwards(forwards: &[LocalForwardDto]) -> Result<(), String> {
    for dto in forwards {
        let forward = LocalForward::from(dto.clone());
        if forward.to_string().parse::<LocalForward>().as_ref() != Ok(&forward) {
            return Err(format!("'{forward}' is not a valid port forward"));
        }
    }
    Ok(())
}

impl From<&TunnelStatus> for TunnelStatusDto {
    fn from(status: &TunnelStatus) -> Self {
        match status {
            TunnelStatus::Connecting => Self::Connecting,
            TunnelStatus::Up => Self::Up,
            TunnelStatus::Retrying(message) => Self::Retrying {
                message: message.clone(),
            },
            TunnelStatus::Failed(message) => Self::Failed {
                message: message.clone(),
            },
            TunnelStatus::Stopped => Self::Stopped,
        }
    }
}

impl From<HostInputDto> for Host {
    /// Build a **manual** host from the form payload (tech-gui.md §4.1, Stage 4.1).
    /// `source` is forced to `Manual` (the form only ever authors manual entries);
    /// blank optional fields collapse to `None` so an empty identity path never reads
    /// as `hasKey` and an empty password is not persisted. Key-setup metadata
    /// (`password_auth_disabled`, `key_setup_date`) and the SSH-config rename origin
    /// are not the form's to set — `save_host` carries them over across an edit.
    fn from(dto: HostInputDto) -> Self {
        // The frontend already trims; collapse an exact-empty string to `None` as a
        // last guard. Password is not trimmed — its bytes are preserved verbatim.
        let non_empty = |s: Option<String>| s.filter(|v| !v.is_empty());
        let monitoring: MonitorMode = dto.monitoring.map(Into::into).unwrap_or_default();
        Host {
            name: dto.name,
            hostname: dto.hostname,
            user: dto.user,
            port: dto.port,
            identity_file: non_empty(dto.identity_file),
            // Read from `~/.ssh/config` only; `save_host` carries it over.
            identities_only: false,
            password: non_empty(dto.password),
            proxy_jump: non_empty(dto.proxy_jump),
            tags: dto.tags,
            notes: non_empty(dto.notes),
            source: HostSource::Manual,
            // An import attributes the host to its server; the editor form
            // sends none and `save_host` carries the existing one over.
            api_server: non_empty(dto.api_server),
            original_ssh_host: None,
            monitoring,
            // Port 0 is not dialable, and an SSH host has nothing to probe: drop
            // both, so a later mode switch cannot inherit a stale target.
            monitor_port: dto
                .monitor_port
                .filter(|&p| p != 0 && monitoring == MonitorMode::TcpPort),
            local_forwards: dto.local_forwards.into_iter().map(Into::into).collect(),
            tunnel_autostart: dto.tunnel_autostart,
            forward_agent: dto.forward_agent,
            key_setup_date: None,
            password_auth_disabled: None,
        }
    }
}

impl From<&ConnectionStatus> for ConnectionStatusDto {
    fn from(status: &ConnectionStatus) -> Self {
        match status {
            ConnectionStatus::Unknown => Self::Unknown,
            ConnectionStatus::Connecting => Self::Connecting,
            ConnectionStatus::Connected => Self::Connected,
            ConnectionStatus::Failed(message) => Self::Failed {
                message: message.clone(),
            },
        }
    }
}

impl From<&ProcessInfo> for ProcessDto {
    fn from(process: &ProcessInfo) -> Self {
        Self {
            name: process.name.clone(),
            cpu_percent: process.cpu_percent,
            mem_percent: process.mem_percent,
        }
    }
}

impl From<&DiskInfo> for DiskDto {
    fn from(disk: &DiskInfo) -> Self {
        Self {
            mount: disk.mount.clone(),
            percent: disk.percent,
            used_kb: disk.used_kb,
            total_kb: disk.total_kb,
        }
    }
}

impl From<&Metrics> for MetricsDto {
    fn from(metrics: &Metrics) -> Self {
        Self {
            cpu_percent: metrics.cpu_percent,
            ram_percent: metrics.ram_percent,
            disk_percent: metrics.disk_percent,
            uptime: metrics.uptime.clone(),
            load_avg: metrics.load_avg.clone(),
            os_info: metrics.os_info.clone(),
            top_processes: metrics
                .top_processes
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(ProcessDto::from)
                .collect(),
            disks: metrics
                .disks
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(DiskDto::from)
                .collect(),
            ram_used_bytes: metrics.ram_used,
            ram_total_bytes: metrics.ram_total,
            net_in_bps: metrics.net_in_bps,
            net_out_bps: metrics.net_out_bps,
            age_seconds: metrics.last_updated.elapsed().as_secs(),
        }
    }
}

impl From<&ServiceKind> for ServiceKindDto {
    fn from(kind: &ServiceKind) -> Self {
        match kind {
            ServiceKind::Docker => Self::Docker,
            ServiceKind::Nginx => Self::Nginx,
            ServiceKind::PostgreSQL => Self::PostgreSQL,
            ServiceKind::Redis => Self::Redis,
            ServiceKind::NodeJS => Self::NodeJS,
        }
    }
}

impl From<&ServiceMetric> for ServiceMetricDto {
    fn from(metric: &ServiceMetric) -> Self {
        let MetricValue::Integer(value) = metric.value;
        Self {
            name: metric.name.clone(),
            value,
        }
    }
}

impl From<&DetectedService> for ServiceDto {
    fn from(service: &DetectedService) -> Self {
        Self {
            kind: (&service.kind).into(),
            metrics: service.metrics.iter().map(ServiceMetricDto::from).collect(),
        }
    }
}

impl From<&SnippetScope> for SnippetScopeDto {
    fn from(scope: &SnippetScope) -> Self {
        match scope {
            SnippetScope::Global => Self::Global,
            SnippetScope::Host => Self::Host,
        }
    }
}

impl From<&SnippetScopeDto> for SnippetScope {
    fn from(scope: &SnippetScopeDto) -> Self {
        match scope {
            SnippetScopeDto::Global => Self::Global,
            SnippetScopeDto::Host => Self::Host,
        }
    }
}

impl From<&Snippet> for SnippetDto {
    fn from(snippet: &Snippet) -> Self {
        Self {
            name: snippet.name.clone(),
            command: snippet.command.clone(),
            scope: (&snippet.scope).into(),
            host: snippet.host.clone(),
            tags: snippet.tags.clone(),
            params: snippet.params.clone(),
            origin: snippet.origin.clone(),
        }
    }
}

impl From<SnippetDto> for Snippet {
    fn from(dto: SnippetDto) -> Self {
        Self {
            name: dto.name,
            command: dto.command,
            scope: (&dto.scope).into(),
            host: dto.host,
            tags: dto.tags,
            params: dto.params,
            origin: dto.origin,
        }
    }
}

impl From<&crate::db::scripts::SqlScript> for SqlScriptDto {
    fn from(script: &crate::db::scripts::SqlScript) -> Self {
        Self {
            name: script.name.clone(),
            content: script.content.clone(),
            origin: script.origin.clone(),
        }
    }
}

impl From<SqlScriptDto> for crate::db::scripts::SqlScript {
    fn from(dto: SqlScriptDto) -> Self {
        Self {
            name: dto.name,
            content: dto.content,
            origin: dto.origin,
        }
    }
}

impl From<&FileEntry> for FileEntryDto {
    fn from(entry: &FileEntry) -> Self {
        Self {
            name: entry.name.clone(),
            path: entry.path.clone(),
            size: entry.size,
            is_dir: entry.is_dir,
            modified: entry.modified,
        }
    }
}

impl From<&UpdateInfo> for UpdateInfoDto {
    fn from(info: &UpdateInfo) -> Self {
        Self {
            version: info.latest.clone(),
            url: info.release_url(),
            tag: info.tag.clone(),
            can_self_update: info.can_self_update,
        }
    }
}

impl From<&UpdateConfig> for UpdateConfigDto {
    fn from(config: &UpdateConfig) -> Self {
        Self {
            check_on_startup: config.check_on_startup,
            skip_version: config.skip_version.clone(),
        }
    }
}

impl From<UpdateConfigDto> for UpdateConfig {
    fn from(dto: UpdateConfigDto) -> Self {
        Self {
            check_on_startup: dto.check_on_startup,
            skip_version: dto.skip_version,
        }
    }
}

impl From<KeySetupStep> for KeySetupStepDto {
    fn from(step: KeySetupStep) -> Self {
        Self {
            // The core enum is a plain C-like discriminant (`GenerateKey = 1 ..=
            // FinalCheck = 6`), so the cast is the 1-based position directly.
            index: step as u8,
            total: KeySetupStep::all_steps().len() as u8,
            description: step.description().to_string(),
        }
    }
}

// ---------------------------------------------------------------------------
// API-server import
// ---------------------------------------------------------------------------

/// Whose token a successful ping saw (`GET /api/v1/ping`).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ApiPingDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
}

/// One remote asset as the import list shows it. Every display decision (the
/// fallback display name, the username chain) is made frontend-side, so the
/// fields stay as raw as the server gave them.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ApiAssetDto {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remark: Option<String>,
    pub hostname: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    /// The login password the server hands out. A credential: it rides the
    /// local webview only and never renders anywhere.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// A private key as PEM text, materialized into a local key file on
    /// import. Same locality and non-display rules as `password`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub private_key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol: Option<String>,
    // Plain on purpose: no `skip_serializing_if` (an omitted empty array
    // crosses IPC as `undefined` and crashes the import dialog's slice) and
    // no `default` (specta would widen the wire type to `tags?: string[]`).
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub online: Option<bool>,
}

/// One remote command as the import list shows it.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ApiCommandDto {
    pub name: String,
    pub content: String,
}

/// One full asset/command fetch: the usable items, how many were dropped for
/// missing fields, and the server's own grand total when it reported one.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ApiAssetBatchDto {
    pub items: Vec<ApiAssetDto>,
    pub skipped: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

/// See [`ApiAssetBatchDto`].
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ApiCommandBatchDto {
    pub items: Vec<ApiCommandDto>,
    pub skipped: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
}

/// What one bulk import changed, shown inline by the import dialog.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ImportSummaryDto {
    pub hosts_added: u32,
    pub hosts_updated: u32,
    pub snippets_added: u32,
    pub snippets_updated: u32,
    /// DB connections imported from database-protocol assets (`mysql`/
    /// `postgresql`): the asset sync's third cargo, upserted by name the way
    /// hosts are.
    pub dbs_added: u32,
    pub dbs_updated: u32,
    /// SQL scripts imported from a database-kind server's commands
    /// (`/api/v1/my-commands`): the db-server twin of the snippet cargo,
    /// upserted by (name, origin) into `sqlscripts.toml` — an import picks
    /// items, it never removes. The dashboard sync mirrors the whole
    /// per-origin set instead (`sql_mirror_scripts`), folding its counts
    /// here too.
    pub scripts_added: u32,
    pub scripts_updated: u32,
    /// Rows the mirror pass dropped because the server no longer holds their
    /// names. Always 0 for an import (picking never removes); the dashboard
    /// sync's mirror reports what fell away.
    pub scripts_removed: u32,
}

/// What one mirror pass over a server's script set changed — the wire form of
/// the library's `SqlSyncCounts` for `sql_mirror_scripts`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlSyncCountsDto {
    pub added: u32,
    pub updated: u32,
    pub removed: u32,
}

impl From<crate::db::scripts::SqlSyncCounts> for SqlSyncCountsDto {
    fn from(counts: crate::db::scripts::SqlSyncCounts) -> Self {
        Self {
            added: counts.added,
            updated: counts.updated,
            removed: counts.removed,
        }
    }
}

impl From<next_td_core::assets_api::ApiPing> for ApiPingDto {
    fn from(ping: next_td_core::assets_api::ApiPing) -> Self {
        Self {
            username: ping.username,
            nickname: ping.nickname,
        }
    }
}

impl From<next_td_core::assets_api::ApiAsset> for ApiAssetDto {
    fn from(asset: next_td_core::assets_api::ApiAsset) -> Self {
        Self {
            name: asset.name,
            remark: asset.remark,
            hostname: asset.hostname.unwrap_or_default(),
            port: asset.port,
            username: asset.username,
            password: asset.password,
            private_key: asset.private_key,
            protocol: asset.protocol,
            tags: asset.tags,
            online: asset.online,
        }
    }
}

impl From<next_td_core::assets_api::ApiCommand> for ApiCommandDto {
    fn from(command: next_td_core::assets_api::ApiCommand) -> Self {
        Self {
            name: command.name.unwrap_or_default(),
            content: command.content.unwrap_or_default(),
        }
    }
}

// ---------------------------------------------------------------------------
// SQL client
// ---------------------------------------------------------------------------

/// Which wire protocol a saved SQL connection speaks. Tagged in camelCase like
/// `HostSourceDto`, so the TS side narrows on the same shape it persists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum SqlKindDto {
    MySql,
    Postgres,
}

/// A saved SQL client connection (`dbconns.toml`), outbound form. Like
/// `HostDto` it never carries the password: the backend keeps it, and the
/// editor's blank password field means "keep the stored one".
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlConnectionDto {
    pub id: u32,
    pub name: String,
    pub kind: SqlKindDto,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default_db: Option<String>,
    /// The API server entry the connection was imported from, when it was —
    /// absent for hand-added ones. Drives the dashboard's per-server tabs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub api_server: Option<String>,
    /// Organisational tags, the `HostDto` twin: the first non-blank tag drives
    /// the dashboard's db-card grouping. Always serialised — the dashboard
    /// slices it unguarded, so an empty list must cross as `[]`, not vanish.
    pub tags: Vec<String>,
}

/// Inbound form for save/test — the SQL twin of `HostInputDto`. `password`
/// arrives here but never travels back out; `None` on an edit keeps the
/// stored one. `id` absent means "assign a new id". `api_server` attributes an
/// API import to its server; absent on an edit keeps the stored source.
#[derive(Debug, Clone, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlConnectionInputDto {
    #[serde(default)]
    pub id: Option<u32>,
    pub name: String,
    pub kind: SqlKindDto,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub password: Option<String>,
    #[serde(default)]
    pub default_db: Option<String>,
    #[serde(default)]
    pub api_server: Option<String>,
    // `tags[]` is required on the wire like `HostInputDto`'s; the editor form
    // always sends an array, so no `serde(default)` — that would emit an
    // optional `tags?` and drift from the hosts shape.
    pub tags: Vec<String>,
}

/// A live connection as `sql_connect` hands it back: the handle id every
/// later command takes, plus the server version shown beside it.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlConnectDto {
    pub handle: u32,
    pub version: String,
}

/// One table/view under a database (MySQL) or schema (PostgreSQL).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlTableDto {
    pub name: String,
    pub is_view: bool,
}

/// One column of a table, as the metadata tree shows it.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlColumnDto {
    pub name: String,
    pub data_type: String,
    pub nullable: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// What one executed statement produced. Empty `columns` means "no result
/// set" (DDL/DML) and `rowsAffected` carries the count instead; `truncated`
/// marks that the row cap stopped collection early.
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SqlResultDto {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows_affected: Option<u64>,
    pub duration_ms: u64,
    pub truncated: bool,
}

impl From<crate::db::SqlKind> for SqlKindDto {
    fn from(kind: crate::db::SqlKind) -> Self {
        match kind {
            crate::db::SqlKind::MySql => Self::MySql,
            crate::db::SqlKind::Postgres => Self::Postgres,
        }
    }
}

impl From<crate::db::SqlConnection> for SqlConnectionDto {
    fn from(conn: crate::db::SqlConnection) -> Self {
        Self {
            id: conn.id,
            name: conn.name,
            kind: conn.kind.into(),
            host: conn.host,
            port: conn.port,
            username: conn.username,
            default_db: conn.default_db,
            api_server: conn.api_server,
            tags: conn.tags,
        }
    }
}

impl From<crate::db::TableBrief> for SqlTableDto {
    fn from(table: crate::db::TableBrief) -> Self {
        Self {
            name: table.name,
            is_view: table.is_view,
        }
    }
}

impl From<crate::db::ColumnBrief> for SqlColumnDto {
    fn from(column: crate::db::ColumnBrief) -> Self {
        Self {
            name: column.name,
            data_type: column.data_type,
            nullable: column.nullable,
            key: column.key,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_with_secret() -> Host {
        Host {
            name: "web-prod-1".to_string(),
            hostname: "10.0.0.1".to_string(),
            user: "deploy".to_string(),
            port: 2222,
            identity_file: Some("/home/me/.ssh/id_ed25519".to_string()),
            password: Some("s3cr3t-p4ss".to_string()),
            tags: vec!["prod".to_string()],
            notes: Some("primary".to_string()),
            source: HostSource::Manual,
            password_auth_disabled: Some(true),
            ..Host::default()
        }
    }

    #[test]
    fn host_dto_never_serialises_a_password_or_key() {
        let dto = HostDto::from(&host_with_secret());
        let json = serde_json::to_string(&dto).expect("serialise HostDto");
        // The wire form must carry neither the secret field nor its value.
        // (`passwordAuthDisabled` is a public boolean flag, not the password.)
        assert!(
            !json.contains(r#""password""#),
            "password field leaked: {json}"
        );
        assert!(!json.contains("s3cr3t"), "password value leaked: {json}");
        assert!(!json.contains("identityFile"), "key field leaked: {json}");
        assert!(!json.contains("id_ed25519"), "key path leaked: {json}");
    }

    /// The import dialog slices `tags` unguarded and the specta type promises
    /// `tags: string[]` — an empty array must cross the wire as `[]`, never be
    /// omitted (a skipped field arrives as `undefined` and crashes the run).
    #[test]
    fn api_asset_dto_always_serialises_tags_even_when_empty() {
        let dto = ApiAssetDto {
            name: Some("10.0.0.58".to_owned()),
            remark: None,
            hostname: "10.0.0.58".to_owned(),
            port: Some(22),
            username: None,
            password: None,
            private_key: None,
            protocol: Some("ssh".to_owned()),
            tags: vec![],
            online: Some(false),
        };
        let json = serde_json::to_string(&dto).expect("serialise ApiAssetDto");
        assert!(json.contains(r#""tags":[]"#), "tags omitted: {json}");
    }

    #[test]
    fn host_dto_maps_public_fields() {
        let dto = HostDto::from(&host_with_secret());
        assert_eq!(dto.name, "web-prod-1");
        assert_eq!(dto.hostname, "10.0.0.1");
        assert_eq!(dto.user, "deploy");
        assert_eq!(dto.port, 2222);
        assert_eq!(dto.tags, vec!["prod".to_string()]);
        assert_eq!(dto.notes.as_deref(), Some("primary"));
        assert!(matches!(dto.source, HostSourceDto::Manual));
        // `hasKey` is derived from the identity file, which itself stays backend-side.
        assert!(dto.has_key);
        assert_eq!(dto.password_auth_disabled, Some(true));
    }

    #[test]
    fn host_dto_has_key_is_false_without_identity_file() {
        let host = Host {
            identity_file: None,
            ..Host::default()
        };
        assert!(!HostDto::from(&host).has_key);
    }

    fn full_input() -> HostInputDto {
        HostInputDto {
            name: "web-prod-1".to_string(),
            hostname: "10.0.0.1".to_string(),
            user: "deploy".to_string(),
            port: 2222,
            identity_file: Some("/home/me/.ssh/id_ed25519".to_string()),
            password: Some("s3cr3t-p4ss".to_string()),
            proxy_jump: Some("bastion".to_string()),
            tags: vec!["prod".to_string()],
            notes: Some("primary".to_string()),
            api_server: None,
            monitoring: None,
            monitor_port: None,
            local_forwards: vec![],
            tunnel_autostart: false,
            forward_agent: false,
        }
    }

    #[test]
    fn host_input_maps_to_a_manual_host() {
        // The form only ever authors manual entries — editing an import produces a
        // manual copy (tech-gui.md §4.1) — so `source` is forced regardless of input.
        let host = Host::from(full_input());
        assert_eq!(host.name, "web-prod-1");
        assert_eq!(host.hostname, "10.0.0.1");
        assert_eq!(host.user, "deploy");
        assert_eq!(host.port, 2222);
        assert_eq!(
            host.identity_file.as_deref(),
            Some("/home/me/.ssh/id_ed25519")
        );
        assert_eq!(host.proxy_jump.as_deref(), Some("bastion"));
        assert_eq!(host.tags, vec!["prod".to_string()]);
        assert_eq!(host.notes.as_deref(), Some("primary"));
        assert_eq!(host.source, HostSource::Manual);
        // Key-setup metadata + rename origin are never the form's to set.
        assert!(host.original_ssh_host.is_none());
        assert!(host.key_setup_date.is_none());
        assert!(host.password_auth_disabled.is_none());
    }

    #[test]
    fn host_input_keeps_the_password_backend_side() {
        // The password rides inbound into the backend `Host`, then the outbound
        // `HostDto` must drop it: it never reaches the webview (§3.4).
        let host = Host::from(full_input());
        assert_eq!(host.password.as_deref(), Some("s3cr3t-p4ss"));
        let json = serde_json::to_string(&HostDto::from(&host)).expect("serialise HostDto");
        assert!(!json.contains("password"), "password leaked: {json}");
        assert!(!json.contains("s3cr3t"), "password value leaked: {json}");
    }

    #[test]
    fn host_input_collapses_blank_optionals_to_none() {
        // An empty identity path must not read as `hasKey`; an empty password/proxy/
        // notes must not persist an empty string.
        let host = Host::from(HostInputDto {
            name: "h".to_string(),
            hostname: "example.com".to_string(),
            user: "root".to_string(),
            port: 22,
            identity_file: Some(String::new()),
            password: Some(String::new()),
            proxy_jump: Some(String::new()),
            tags: vec![],
            notes: Some(String::new()),
            api_server: None,
            monitoring: None,
            monitor_port: None,
            local_forwards: vec![],
            tunnel_autostart: false,
            forward_agent: false,
        });
        assert!(host.identity_file.is_none());
        assert!(host.password.is_none());
        assert!(host.proxy_jump.is_none());
        assert!(host.notes.is_none());
        assert!(!HostDto::from(&host).has_key);
    }

    #[test]
    fn connection_status_dto_maps_every_variant() {
        assert!(matches!(
            ConnectionStatusDto::from(&ConnectionStatus::Unknown),
            ConnectionStatusDto::Unknown
        ));
        assert!(matches!(
            ConnectionStatusDto::from(&ConnectionStatus::Connecting),
            ConnectionStatusDto::Connecting
        ));
        assert!(matches!(
            ConnectionStatusDto::from(&ConnectionStatus::Connected),
            ConnectionStatusDto::Connected
        ));
        let failed = ConnectionStatusDto::from(&ConnectionStatus::Failed("boom".to_string()));
        match failed {
            ConnectionStatusDto::Failed { message } => assert_eq!(message, "boom"),
            other => panic!("expected Failed, got {other:?}"),
        }
    }

    #[test]
    fn connection_status_dto_tags_on_kind() {
        let json = serde_json::to_string(&ConnectionStatusDto::from(&ConnectionStatus::Failed(
            "down".to_string(),
        )))
        .expect("serialise status");
        assert_eq!(json, r#"{"kind":"failed","message":"down"}"#);
        let connected = serde_json::to_string(&ConnectionStatusDto::Connected).unwrap();
        assert_eq!(connected, r#"{"kind":"connected"}"#);
    }

    #[test]
    fn metrics_dto_passes_none_through() {
        let dto = MetricsDto::from(&Metrics::default());
        assert!(dto.cpu_percent.is_none());
        assert!(dto.ram_percent.is_none());
        assert!(dto.disk_percent.is_none());
        assert!(dto.uptime.is_none());
        assert!(dto.load_avg.is_none());
        assert!(dto.os_info.is_none());
        assert!(dto.top_processes.is_empty());
        // A freshly stamped sample is age zero.
        assert_eq!(dto.age_seconds, 0);
    }

    #[test]
    fn metrics_dto_maps_populated_fields() {
        let metrics = Metrics {
            cpu_percent: Some(42.5),
            ram_percent: Some(70.0),
            disk_percent: Some(12.0),
            uptime: Some("3 days".to_string()),
            load_avg: Some("0.5 0.4 0.3".to_string()),
            os_info: Some("Ubuntu 22.04".to_string()),
            top_processes: Some(vec![ProcessInfo {
                name: "postgres".to_string(),
                cpu_percent: 30.0,
                mem_percent: 15.0,
            }]),
            ..Metrics::default()
        };
        let dto = MetricsDto::from(&metrics);
        assert_eq!(dto.cpu_percent, Some(42.5));
        assert_eq!(dto.ram_percent, Some(70.0));
        assert_eq!(dto.disk_percent, Some(12.0));
        assert_eq!(dto.uptime.as_deref(), Some("3 days"));
        assert_eq!(dto.os_info.as_deref(), Some("Ubuntu 22.04"));
        assert_eq!(dto.top_processes.len(), 1);
        assert_eq!(dto.top_processes[0].name, "postgres");
        assert_eq!(dto.top_processes[0].cpu_percent, 30.0);
        assert_eq!(dto.top_processes[0].mem_percent, 15.0);
    }

    fn metric(name: &str, value: i64) -> ServiceMetric {
        ServiceMetric {
            name: name.to_string(),
            value: MetricValue::Integer(value),
        }
    }

    #[test]
    fn service_kind_dto_uses_lowercase_wire_names() {
        // The frontend switches on these exact strings (tech-gui.md §4.1).
        let names = [
            (ServiceKind::Docker, r#""docker""#),
            (ServiceKind::Nginx, r#""nginx""#),
            (ServiceKind::PostgreSQL, r#""postgresql""#),
            (ServiceKind::Redis, r#""redis""#),
            (ServiceKind::NodeJS, r#""nodejs""#),
        ];
        for (kind, wire) in names {
            let json = serde_json::to_string(&ServiceKindDto::from(&kind)).expect("serialise kind");
            assert_eq!(json, wire, "kind {kind:?} must map to {wire}");
        }
    }

    #[test]
    fn service_dto_maps_kind_and_integer_metrics() {
        let service = DetectedService {
            kind: ServiceKind::Docker,
            metrics: vec![
                metric("containers_running", 4),
                metric("containers_stopped", 1),
            ],
        };
        let dto = ServiceDto::from(&service);
        assert!(matches!(dto.kind, ServiceKindDto::Docker));
        assert_eq!(dto.metrics.len(), 2);
        assert_eq!(dto.metrics[0].name, "containers_running");
        assert_eq!(dto.metrics[0].value, 4);
        assert_eq!(dto.metrics[1].name, "containers_stopped");
        assert_eq!(dto.metrics[1].value, 1);
    }

    #[test]
    fn service_dto_keeps_an_empty_metric_list() {
        let dto = ServiceDto::from(&DetectedService {
            kind: ServiceKind::Nginx,
            metrics: vec![],
        });
        assert!(matches!(dto.kind, ServiceKindDto::Nginx));
        assert!(dto.metrics.is_empty());
    }

    fn full_snippet() -> Snippet {
        Snippet {
            name: "restart-svc".to_string(),
            command: "systemctl restart {{service}}".to_string(),
            scope: SnippetScope::Host,
            host: Some("web-1".to_string()),
            tags: Some(vec!["ops".to_string()]),
            params: Some(vec!["service".to_string()]),
            origin: None,
        }
    }

    #[test]
    fn snippet_dto_maps_every_field() {
        let dto = SnippetDto::from(&full_snippet());
        assert_eq!(dto.name, "restart-svc");
        assert_eq!(dto.command, "systemctl restart {{service}}");
        assert_eq!(dto.scope, SnippetScopeDto::Host);
        assert_eq!(dto.host.as_deref(), Some("web-1"));
        assert_eq!(dto.tags, Some(vec!["ops".to_string()]));
        assert_eq!(dto.params, Some(vec!["service".to_string()]));
    }

    #[test]
    fn snippet_scope_dto_uses_lowercase_wire_names() {
        // The frontend switches on these exact strings (tech-gui.md §4.1).
        let global = serde_json::to_string(&SnippetScopeDto::Global).unwrap();
        assert_eq!(global, r#""global""#);
        let host = serde_json::to_string(&SnippetScopeDto::Host).unwrap();
        assert_eq!(host, r#""host""#);
    }

    #[test]
    fn snippet_dto_omits_absent_optionals_on_the_wire() {
        let dto = SnippetDto::from(&Snippet {
            name: "ls".to_string(),
            command: "ls -la".to_string(),
            scope: SnippetScope::Global,
            host: None,
            tags: None,
            params: None,
            origin: None,
        });
        let json = serde_json::to_string(&dto).unwrap();
        assert_eq!(json, r#"{"name":"ls","command":"ls -la","scope":"global"}"#);
    }

    #[test]
    fn snippet_dto_round_trips_through_snippet() {
        let original = full_snippet();
        let back: Snippet = SnippetDto::from(&original).into();
        assert_eq!(back.name, original.name);
        assert_eq!(back.command, original.command);
        assert_eq!(back.scope, original.scope);
        assert_eq!(back.host, original.host);
        assert_eq!(back.tags, original.tags);
        assert_eq!(back.params, original.params);
    }

    #[test]
    fn snippet_dto_deserialises_a_sparse_inbound_payload() {
        // A minimal save_snippet payload: optionals absent -> None (tech-gui.md §4.1).
        let dto: SnippetDto =
            serde_json::from_str(r#"{"name":"pwd","command":"pwd","scope":"global"}"#).unwrap();
        assert_eq!(dto.scope, SnippetScopeDto::Global);
        assert!(dto.host.is_none());
        assert!(dto.tags.is_none());
        assert!(dto.params.is_none());
    }

    #[test]
    fn file_entry_dto_maps_a_file_and_a_directory() {
        let file = FileEntry {
            name: "config.toml".to_string(),
            path: "/etc/next-td/config.toml".to_string(),
            size: 4096,
            is_dir: false,
            modified: Some(1_700_000_000),
        };
        let dto = FileEntryDto::from(&file);
        assert_eq!(dto.name, "config.toml");
        assert_eq!(dto.path, "/etc/next-td/config.toml");
        assert_eq!(dto.size, 4096);
        assert!(!dto.is_dir);
        assert_eq!(dto.modified, Some(1_700_000_000));

        let dir = FileEntry {
            name: "..".to_string(),
            path: "/etc".to_string(),
            size: 0,
            is_dir: true,
            modified: None,
        };
        let dto = FileEntryDto::from(&dir);
        assert!(dto.is_dir);
        assert_eq!(dto.size, 0);
        assert!(dto.modified.is_none());
    }

    #[test]
    fn file_entry_dto_uses_camel_case_is_dir_on_the_wire() {
        // The frontend reads `isDir` (tech-gui.md §4.1); a snake-case leak would
        // silently render every entry as a file.
        let json = serde_json::to_string(&FileEntryDto::from(&FileEntry {
            name: "srv".to_string(),
            path: "/srv".to_string(),
            size: 0,
            is_dir: true,
            modified: Some(1_700_000_000),
        }))
        .expect("serialise FileEntryDto");
        assert_eq!(
            json,
            r#"{"name":"srv","path":"/srv","size":0,"isDir":true,"modified":1700000000}"#
        );
    }

    #[test]
    fn update_info_dto_maps_from_core_and_omits_notes() {
        use next_td_core::update::InstallMethod;
        let info = UpdateInfo {
            current: "1.0.0".to_string(),
            latest: "1.2.0".to_string(),
            tag: "v1.2.0".to_string(),
            method: InstallMethod::Manual,
            can_self_update: true,
        };
        let dto = UpdateInfoDto::from(&info);
        // `version` is the latest release, `url` the core's release page (tech-gui.md §4.1).
        assert_eq!(dto.version, "1.2.0");
        assert_eq!(dto.tag, "v1.2.0");
        assert_eq!(dto.url, info.release_url());
        assert!(dto.can_self_update);
        // No release-notes field is invented.
        let json = serde_json::to_string(&dto).expect("serialise UpdateInfoDto");
        assert!(!json.contains("notes"), "invented a notes field: {json}");
        assert!(
            json.contains(r#""canSelfUpdate":true"#),
            "wire name drift: {json}"
        );
    }

    #[test]
    fn update_config_dto_round_trips_through_core() {
        // The settings screen edits these and `save_update_config` persists them; the
        // round-trip must be lossless (tech-gui.md §4.3 test obligation).
        let core = UpdateConfig {
            check_on_startup: false,
            skip_version: "1.2.3".to_string(),
        };
        let dto = UpdateConfigDto::from(&core);
        assert!(!dto.check_on_startup);
        assert_eq!(dto.skip_version, "1.2.3");
        let json = serde_json::to_string(&dto).expect("serialise UpdateConfigDto");
        assert_eq!(json, r#"{"checkOnStartup":false,"skipVersion":"1.2.3"}"#);

        let back: UpdateConfig = dto.into();
        assert!(!back.check_on_startup);
        assert_eq!(back.skip_version, "1.2.3");
    }

    #[test]
    fn key_setup_step_dto_maps_index_total_and_label() {
        // The progress view reads a 1-based `index` out of `total` plus the core's
        // label (tech-gui.md §4.2). The first/last steps pin the discriminant range.
        let dto = KeySetupStepDto::from(KeySetupStep::VerifyKeyAuth);
        assert_eq!(dto.index, 3);
        assert_eq!(dto.total, 6);
        assert_eq!(dto.description, "Verifying key authentication");
        assert_eq!(KeySetupStepDto::from(KeySetupStep::GenerateKey).index, 1);
        assert_eq!(KeySetupStepDto::from(KeySetupStep::FinalCheck).index, 6);
    }

    #[test]
    fn key_setup_step_dto_uses_camel_case_wire_names() {
        // The frontend reads `index`/`total`/`description` (tech-gui.md §4.2).
        let json = serde_json::to_string(&KeySetupStepDto::from(KeySetupStep::CopyPublicKey))
            .expect("serialise KeySetupStepDto");
        assert_eq!(
            json,
            r#"{"index":2,"total":6,"description":"Copying public key to server"}"#
        );
    }

    #[test]
    fn transfer_progress_dto_carries_session_transfer_and_byte_counts() {
        let json = serde_json::to_string(&TransferProgressDto {
            session_id: 3,
            transfer_id: 7,
            done: 512,
            total: 2048,
        })
        .expect("serialise TransferProgressDto");
        assert_eq!(
            json,
            r#"{"sessionId":3,"transferId":7,"done":512,"total":2048}"#
        );
    }

    fn rule(bind: Option<&str>, port: u16, host: &str, hostport: u16) -> LocalForwardDto {
        LocalForwardDto {
            bind_address: bind.map(str::to_string),
            bind_port: port,
            remote_host: host.to_string(),
            remote_port: hostport,
        }
    }

    #[test]
    fn host_dto_carries_forwards_and_autostart_but_still_no_secret() {
        let mut host = host_with_secret();
        host.local_forwards = vec![
            "9443:127.0.0.1:9443".parse().expect("rule"),
            "[::1]:8080:db:5432".parse().expect("rule"),
        ];
        host.tunnel_autostart = true;
        let json = serde_json::to_value(HostDto::from(&host)).expect("serialise HostDto");
        assert_eq!(
            json["localForwards"],
            serde_json::json!([
                {"bindPort": 9443, "remoteHost": "127.0.0.1", "remotePort": 9443},
                {"bindAddress": "::1", "bindPort": 8080, "remoteHost": "db", "remotePort": 5432},
            ])
        );
        assert_eq!(json["tunnelAutostart"], true);
        let text = json.to_string();
        assert!(
            !text.contains("s3cr3t") && !text.contains("id_ed25519"),
            "{text}"
        );
    }

    #[test]
    fn host_input_forwards_reach_the_saved_host() {
        let mut input = full_input();
        input.local_forwards = vec![rule(None, 5432, "localhost", 5432)];
        input.tunnel_autostart = true;
        let host = Host::from(input);
        assert_eq!(host.local_forwards[0].to_string(), "5432:localhost:5432");
        assert!(host.tunnel_autostart);
    }

    #[test]
    fn forward_agent_crosses_both_ways() {
        let mut input = full_input();
        input.forward_agent = true;
        let host = Host::from(input);
        assert!(host.forward_agent);
        let json = serde_json::to_value(HostDto::from(&host)).expect("serialise HostDto");
        assert_eq!(json["forwardAgent"], true);
    }

    #[test]
    fn check_forwards_keeps_only_rules_hosts_toml_reads_back() {
        assert!(check_forwards(&[
            rule(None, 9443, "127.0.0.1", 9443),
            rule(Some("::1"), 8080, "fe80::1", 80),
            rule(Some("*"), 8080, "web", 80),
            rule(Some("0.0.0.0"), 8080, "web", 80),
        ])
        .is_ok());
        for bad in [
            rule(None, 0, "web", 80),
            rule(None, 8080, "web", 0),
            rule(None, 8080, "", 80),
            rule(None, 8080, "[web", 80),
        ] {
            assert!(
                check_forwards(std::slice::from_ref(&bad)).is_err(),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn tunnel_status_is_tagged_on_kind() {
        let wire = |status: TunnelStatus| {
            serde_json::to_value(TunnelStatusDto::from(&status)).expect("serialise")
        };
        assert_eq!(wire(TunnelStatus::Up), serde_json::json!({"kind": "up"}));
        assert_eq!(
            wire(TunnelStatus::Connecting),
            serde_json::json!({"kind": "connecting"})
        );
        assert_eq!(
            wire(TunnelStatus::Stopped),
            serde_json::json!({"kind": "stopped"})
        );
        assert_eq!(
            wire(TunnelStatus::Retrying(String::from("connection lost"))),
            serde_json::json!({"kind": "retrying", "message": "connection lost"})
        );
        assert_eq!(
            wire(TunnelStatus::Failed(String::from("port 80 in use"))),
            serde_json::json!({"kind": "failed", "message": "port 80 in use"})
        );
    }

    #[test]
    fn sql_connection_dto_never_carries_the_password() {
        let conn = crate::db::SqlConnection {
            id: 3,
            name: "local".into(),
            kind: crate::db::SqlKind::MySql,
            host: "127.0.0.1".into(),
            port: 3306,
            username: "root".into(),
            password: "s3cret".into(),
            default_db: Some("shop".into()),
            api_server: None,
            tags: vec!["prod".into()],
        };
        let json = serde_json::to_value(SqlConnectionDto::from(conn)).expect("serialise");
        let text = json.to_string();
        assert!(!text.contains("s3cret"), "password leaked: {text}");
        assert_eq!(json["kind"], "mySql");
        assert_eq!(json["defaultDb"], "shop");
        // Tags ride along for the dashboard's grouping, empty or not.
        assert_eq!(json["tags"], serde_json::json!(["prod"]));
    }

    #[test]
    fn sql_result_dto_marks_command_results_by_empty_columns() {
        let dto = SqlResultDto {
            columns: Vec::new(),
            rows: Vec::new(),
            rows_affected: Some(3),
            duration_ms: 12,
            truncated: false,
        };
        let json = serde_json::to_value(&dto).expect("serialise");
        assert_eq!(json["rowsAffected"], 3);
        assert_eq!(json["durationMs"], 12);
    }
}
