//! Domain events and their payload types.
//!
//! Background tasks (metrics poller, SFTP, PTY sessions, discovery, the
//! update checker) report back to the frontend by sending [`CoreEvent`]
//! values over an `mpsc` channel. Frontends wrap these into their own event
//! type alongside input events.

use std::time::Instant;

use crate::config::snippets::Snippet;
use crate::ssh::client::{ConnectionStatus, Host};
use crate::ssh::key_setup::KeySetupStep;
use crate::ssh::sftp::FileEntry;
use crate::ssh::tunnel::TunnelStatus;

/// Placeholder type aliases for future stages.
/// `HostId` is the host's `name` field — stable, human-readable key.
pub type HostId = String;
pub type SessionId = u64;
pub type TransferId = u64;

/// A single process entry for the "top processes" panel.
#[derive(Debug, Clone)]
pub struct ProcessInfo {
    /// Process / command name.
    pub name: String,
    /// CPU usage percentage.
    pub cpu_percent: f64,
    /// Memory usage percentage.
    pub mem_percent: f64,
}

/// One filesystem mount as `df` saw it.
#[derive(Debug, Clone)]
pub struct DiskInfo {
    /// Mount point, e.g. `/` or `/data`.
    pub mount: String,
    /// Used percentage, 0–100.
    pub percent: f64,
    /// Used kilobytes.
    pub used_kb: u64,
    /// Total kilobytes.
    pub total_kb: u64,
}

/// RAM usage: the percentage plus the absolute bytes the platform reported.
#[derive(Debug, Clone, Copy)]
pub struct RamUsage {
    pub percent: f64,
    pub used_bytes: u64,
    pub total_bytes: u64,
}

/// Live metrics collected from a remote server.
#[derive(Debug, Clone)]
pub struct Metrics {
    pub cpu_percent: Option<f64>,
    pub ram_percent: Option<f64>,
    pub disk_percent: Option<f64>,
    pub uptime: Option<String>,
    pub load_avg: Option<String>,
    /// OS information (e.g., "Ubuntu 22.04 LTS", "Debian GNU/Linux 11").
    pub os_info: Option<String>,
    /// Top processes by CPU usage (at most 3).
    pub top_processes: Option<Vec<ProcessInfo>>,
    /// Every real filesystem mount, most-used first (at most 8). The headline
    /// `disk_percent` above stays the root mount's number.
    pub disks: Option<Vec<DiskInfo>>,
    /// RAM absolute values when the platform provided them.
    pub ram_used: Option<u64>,
    pub ram_total: Option<u64>,
    /// Network throughput in bytes per second, sampled over one second.
    pub net_in_bps: Option<f64>,
    pub net_out_bps: Option<f64>,
    /// When these metrics were last successfully collected.
    pub last_updated: Instant,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            cpu_percent: None,
            ram_percent: None,
            disk_percent: None,
            uptime: None,
            load_avg: None,
            os_info: None,
            top_processes: None,
            disks: None,
            ram_used: None,
            ram_total: None,
            net_in_bps: None,
            net_out_bps: None,
            last_updated: Instant::now(),
        }
    }
}

/// Domain events produced by the SSH engine, config loaders, and the update
/// checker. Background tasks send these over a dedicated channel; the
/// frontend wraps them into its own event stream.
#[derive(Debug)]
pub enum CoreEvent {
    /// SSH metrics received from a background task.
    MetricsUpdate(HostId, Metrics),
    /// Connection status changed for a host (reported by metrics poller).
    HostStatusChanged(HostId, ConnectionStatus),
    /// File transfer progress: (transfer_id, bytes_done, bytes_total).
    FileTransferProgress(TransferId, u64, u64),
    /// An error message surfaced to the user.
    Error(String),
    /// Host list loaded from disk / SSH config in a background task.
    HostsLoaded(Vec<Host>),
    /// Snippet list loaded from disk in a background task.
    SnippetsLoaded(Vec<Snippet>),
    /// Result of executing a snippet or quick-execute command on one host.
    /// `output` is `Ok(stdout)` or `Err(error_message)`.
    SnippetResult {
        host_name: String,
        snippet_name: String,
        output: Result<String, String>,
    },

    // -----------------------------------------------------------------------
    // File Manager events
    // -----------------------------------------------------------------------
    /// Remote directory listing completed.
    FileDirListed {
        path: String,
        entries: Vec<FileEntry>,
    },
    /// Local directory listing completed.
    LocalDirListed {
        path: String,
        entries: Vec<FileEntry>,
    },
    /// SFTP session successfully established.
    SftpConnected { host_name: String },
    /// SFTP manager ready with established connection (contains SftpManager handle).
    SftpManagerReady {
        host_name: String,
        manager: Box<crate::ssh::sftp::SftpManager>,
    },
    /// SFTP session closed or failed.
    SftpDisconnected { reason: String },
    /// Preview bytes available for a file.
    FilePreviewReady { path: String, content: String },
    /// One page of a remote file, read at an offset for the viewer (GUI only).
    /// `binary` is set when the page held a NUL byte or was not valid UTF-8, so
    /// the frontend can refuse to edit what a lossy write-back would corrupt.
    FileRangeReady {
        path: String,
        offset: u64,
        size: u64,
        eof: bool,
        binary: bool,
        data: String,
    },
    /// A viewer page read failed. The preview path swallows its errors; the
    /// viewer must not.
    FileRangeFailed { path: String, reason: String },
    /// A file compare finished: the outcome, and the sides it ran on so the
    /// caller can write the right side back or swap them for a re-run. Sent
    /// by the TUI's `SftpCommand::DiffCompare`; the GUI compares through the
    /// direct `compare_sides` call instead and never sees this.
    DiffReady {
        outcome: Box<crate::diff::DiffOutcome>,
        sides: Box<crate::diff::DiffSides>,
    },
    /// A file compare failed — a side could not be read, or the second host's
    /// login did not go through.
    DiffFailed { reason: String },
    /// Mutating SFTP operation (delete, mkdir, rename, upload, download) finished.
    SftpOpDone { result: Result<(), String> },

    // -----------------------------------------------------------------------
    // PTY multi-session terminal events
    // -----------------------------------------------------------------------
    /// A PTY session produced output. The bytes are already parsed into the
    /// session's `Arc<Mutex<vt100::Parser>>`; this event is a lightweight
    /// render-nudge so the main loop can update `has_activity` state without
    /// copying bulk output data through the channel.
    PtyOutput(SessionId),
    /// The PTY child process exited (reader thread reached EOF or I/O error).
    PtyExited(SessionId),

    // -----------------------------------------------------------------------
    // Smart Server Context — Discovery events
    // -----------------------------------------------------------------------
    /// Quick scan completed for a host, services detected.
    DiscoveryQuickScanDone(HostId, Vec<DetectedService>),
    /// Discovery failed for a host with an error message.
    DiscoveryFailed(HostId, String),

    // -----------------------------------------------------------------------
    // Port forwarding
    // -----------------------------------------------------------------------
    /// A host's tunnel changed state.
    TunnelStatusChanged(HostId, TunnelStatus),

    // -----------------------------------------------------------------------
    // Auto SSH Key Setup events
    // -----------------------------------------------------------------------
    /// Progress update from key setup (host_id, current step, total steps).
    KeySetupProgress(HostId, KeySetupStep),
    /// Key setup completed successfully (host_id, private_key_path).
    KeySetupComplete(HostId, std::path::PathBuf),
    /// Key setup failed with an error (host_id, error_message).
    KeySetupFailed(HostId, String),
    /// Emergency rollback was triggered (host_id, rollback_result).
    KeySetupRollback(HostId, String),
    /// Key login works, but password login stayed on: changing the server's
    /// settings needs sudo without a password (host_id, private_key_path).
    KeySetupPartial(HostId, std::path::PathBuf),
    /// Key setup failed and the server's password login may be off: the
    /// rollback failed or the disable step never answered (host_id, error_message).
    KeySetupFailedUnsafe(HostId, String),

    /// A private key is encrypted and no passphrase is cached for it yet.
    /// Frontends prompt once per key path and call [`crate::ssh::identity::unlock`].
    KeyPassphraseRequired { host_name: HostId, key_path: String },
    /// A connection to `host_name` waits for the login password of `login`
    /// (`user@host`). Frontends answer with [`crate::ssh::password::answer`];
    /// `retry` says the previous one was refused, and `new_host_key` is the
    /// fingerprint of a host key first seen on this connection.
    PasswordRequired {
        request_id: u64,
        host_name: HostId,
        login: String,
        retry: bool,
        new_host_key: Option<String>,
    },

    // -----------------------------------------------------------------------
    // Update checker events
    // -----------------------------------------------------------------------
    /// A newer release was found on GitHub at startup.
    UpdateAvailable(crate::update::UpdateInfo),
    /// A self-update finished — `Ok` on success, `Err` with a message on failure.
    UpdateInstalled(Result<(), String>),
}

// ---------------------------------------------------------------------------
// Smart Server Context — Data structures
// ---------------------------------------------------------------------------

/// Describes a service detected on a remote server.
#[derive(Debug, Clone)]
pub struct DetectedService {
    pub kind: ServiceKind,
    pub metrics: Vec<ServiceMetric>,
}

/// Type of service detected on the server.
/// Only 5 core services are supported: Docker, Nginx, PostgreSQL, Redis, Node.js.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ServiceKind {
    Docker,
    Nginx,
    PostgreSQL,
    Redis,
    NodeJS,
}

/// A metric collected from a specific service.
#[derive(Debug, Clone)]
pub struct ServiceMetric {
    pub name: String,       // e.g., "containers_running"
    pub value: MetricValue, // Typed value
}

/// Typed metric value.
#[derive(Debug, Clone)]
pub enum MetricValue {
    Integer(i64),
}
