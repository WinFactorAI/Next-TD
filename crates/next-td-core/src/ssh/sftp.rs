//! SFTP file manager operations.
//!
//! Provides [`SftpManager`] — a persistent background task that owns an SSH+SFTP
//! session and processes [`SftpCommand`] messages sent from the UI thread.
//!
//! All operations are non-blocking from the UI perspective.
//! Progress is reported via [`CoreEvent::FileTransferProgress`].

use std::future::Future;
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use anyhow::Context;
use russh_sftp::protocol::{FileAttributes, FileType, OpenFlags};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, Notify};
use tokio::time;

use crate::diff::{
    compute, looks_binary, read_local_whole, DiffOutcome, DiffSideSpec, DiffSides, WholeRead,
    DIFF_MAX_BYTES,
};
use crate::event::{CoreEvent, TransferId};
use crate::ssh::client::Host;
use crate::ssh::password::Prompter;
use crate::ssh::session::{passphrase_required, Passwords, SshSession};

/// How long the SFTP channel and subsystem may take once logged in.
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);

/// What a server that accepts the SFTP subsystem but never speaks the protocol
/// almost always is: something printed into the session before the protocol —
/// `ssh user@host sftp`-style tools die on the same output ("Received message
/// too long … the remote shell produces no output for non-interactive
/// sessions" is OpenSSH's wording).
const SFTP_SILENT_SERVER: &str = "the server accepted the SFTP subsystem but the \
     protocol never started; something the server prints at session start (a shell rc \
     or a hook writing to non-interactive sessions) breaks SFTP for every client — \
     `sftp user@host` fails on it too";

// ---------------------------------------------------------------------------
// Preamble skipping — surviving a server that talks before the protocol
// ---------------------------------------------------------------------------

/// How many leading bytes [`PreambleSkipped`] will scan before giving up and
/// passing the stream through as it came.
const MAX_PREAMBLE: usize = 8 * 1024;

/// The ceiling accepted for a first packet's length while resyncing. Four
/// printable-ASCII bytes always decode to ≥ 0x20202020 (~538 MiB), far above
/// it, so no printed text can be mistaken for an SFTP header.
const RESYNC_MAX_PACKET: u32 = 1 << 20;

/// Whether `buf` starts like the server's first SFTP packet: a big-endian
/// length of 9..=[`RESYNC_MAX_PACKET`] (header + type + version) followed by
/// SSH_FXP_VERSION (2).
fn sftp_header_at(buf: &[u8]) -> bool {
    buf.len() >= 5
        && (9..=RESYNC_MAX_PACKET).contains(&u32::from_be_bytes([buf[0], buf[1], buf[2], buf[3]]))
        && buf[4] == 2
}

/// Drop whatever a polluted session prints ahead of the SFTP protocol.
///
/// Some hosts write into every session — a shell rc, or (seen in the wild) a
/// security hook printing `cannot read config: …` right after auth — and those
/// bytes land in the SFTP channel before the server's version packet.
/// OpenSSH's own client dies on them ("Received message too long"), which is a
/// fair way to tell an admin their host is misconfigured; Next-TD would rather
/// connect. The wrapper scans the stream's start for a plausible SFTP header
/// and serves everything from there, so a clean server's first byte is passed
/// through untouched. Writes go straight to the inner stream: the client
/// speaks first, and nothing the server printed delays it.
struct PreambleSkipped<S> {
    inner: S,
    /// Bytes read while scanning (or serving, once the scan ended) that the
    /// caller has not consumed yet. The garbage prefix is drained from it.
    pending: Vec<u8>,
    /// Still looking for the header.
    scanning: bool,
}

impl<S> PreambleSkipped<S> {
    fn new(inner: S) -> Self {
        Self {
            inner,
            pending: Vec::new(),
            scanning: true,
        }
    }
}

impl<S: AsyncRead + Unpin> PreambleSkipped<S> {
    /// Move buffered bytes into `out`, returning how many were served.
    fn serve_pending(&mut self, out: &mut tokio::io::ReadBuf<'_>) -> usize {
        let n = out.remaining().min(self.pending.len());
        let served = self.pending.drain(..n);
        out.put_slice(served.as_slice());
        n
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PreambleSkipped<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        // Serve what the scan already accepted before touching the stream again.
        if !self.pending.is_empty() {
            self.serve_pending(buf);
            return Poll::Ready(Ok(()));
        }

        while self.scanning {
            // The header can sit anywhere the printed line left it, so slide
            // over everything buffered, not just the front.
            if let Some(at) = self.pending.windows(5).position(sftp_header_at) {
                self.pending.drain(..at);
                self.scanning = false;
                break;
            }
            if self.pending.len() >= MAX_PREAMBLE {
                // More junk than any plausible preamble: pass the rest through
                // as it came, and let the handshake fail as it would have.
                self.scanning = false;
                break;
            }
            let mut chunk = [0u8; 1024];
            let mut chunk = tokio::io::ReadBuf::new(&mut chunk);
            match Pin::new(&mut self.inner).poll_read(cx, &mut chunk) {
                Poll::Ready(Ok(())) => {
                    let filled = chunk.filled().to_vec();
                    if filled.is_empty() {
                        // EOF before any protocol: deliver what came as-is.
                        self.scanning = false;
                        break;
                    }
                    self.pending.extend_from_slice(&filled);
                }
                Poll::Ready(Err(e)) => return Poll::Ready(Err(e)),
                Poll::Pending => return Poll::Pending,
            }
        }

        if self.pending.is_empty() {
            // Scanning ended with nothing buffered: plain pass-through.
            Pin::new(&mut self.inner).poll_read(cx, buf)
        } else {
            self.serve_pending(buf);
            Poll::Ready(Ok(()))
        }
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PreambleSkipped<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::result::Result<usize, std::io::Error>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::result::Result<(), std::io::Error>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::result::Result<(), std::io::Error>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

// ---------------------------------------------------------------------------
// FileEntry — represents one file or directory in a panel listing
// ---------------------------------------------------------------------------

/// Metadata for a single file or directory in a file panel.
#[derive(Debug, Clone)]
pub struct FileEntry {
    /// Base file name (not the full path).
    pub name: String,
    /// Absolute path string (used as the stable identifier for marked sets).
    pub path: String,
    /// File size in bytes (`0` for directories).
    pub size: u64,
    /// `true` when this entry is a directory.
    pub is_dir: bool,
    /// Last modification time, in seconds since the Unix epoch, when known.
    pub modified: Option<i64>,
}

impl FileEntry {
    /// The synthetic `..` entry pointing at `parent`.
    fn parent(parent: &str) -> Self {
        Self {
            name: "..".to_string(),
            path: parent.to_string(),
            size: 0,
            is_dir: true,
            modified: None,
        }
    }
}

/// Seconds since the Unix epoch for a file time, or `None` if it is unavailable.
pub(crate) fn unix_secs(time: std::io::Result<std::time::SystemTime>) -> Option<i64> {
    let time = time.ok()?;
    match time.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_secs()).ok(),
        Err(e) => i64::try_from(e.duration().as_secs()).ok().map(|s| -s),
    }
}

// ---------------------------------------------------------------------------
// SftpCommand — sent from UI thread → SftpManager background task
// ---------------------------------------------------------------------------

/// Commands processed by the [`SftpManager`] background task.
pub enum SftpCommand {
    /// List the entries in a remote directory.
    ListDir(String),
    /// Download a remote file, or a remote folder with everything in it, to a local
    /// path. An existing folder is merged into and an existing file replaced; new
    /// files and folders get the source's permission bits. Inside a folder, symlinks,
    /// special files and names this system cannot create are skipped; the transfer
    /// goes on past them and past failed files, and its [`CoreEvent::SftpOpDone`]
    /// error counts them. [`SftpManager::cancel`] stops it.
    Download {
        remote: String,
        local: String,
        transfer_id: TransferId,
    },
    /// Upload a local file or folder to a remote path, by the rules of `Download`.
    Upload {
        local: String,
        remote: String,
        transfer_id: TransferId,
    },
    /// Copy a remote file, or a remote folder with everything in it, from this
    /// session's host into `dst_dir` on `dst_host`, streaming the bytes through
    /// this process without landing them on local disk. By the rules of
    /// `Download`: an existing folder is merged into and an existing file
    /// replaced; new files and folders get the source's permission bits; inside
    /// a folder, symlinks, special files and names the destination would not
    /// take are skipped and counted in this command's
    /// [`CoreEvent::SftpOpDone`] error. The destination login asks its password
    /// and passphrase through `prompt_tx` — the engine channel, not this
    /// session's own, which carries `sftp-*` events only. [`SftpManager::cancel`]
    /// stops it.
    Relay {
        remote: String,
        dst_host: Box<Host>,
        dst_dir: String,
        transfer_id: TransferId,
        prompt_tx: mpsc::Sender<CoreEvent>,
    },
    /// Delete a remote file (falls back to removing an empty directory).
    Delete(String),
    /// Create a remote directory.
    MkDir(String),
    /// Rename / move a remote path.
    Rename { from: String, to: String },
    /// Read the first 4 096 bytes of a remote file for preview.
    ReadPreview(String),
    /// Read `len` bytes of a remote file at `offset` for the viewer; the page
    /// arrives as [`CoreEvent::FileRangeReady`], or
    /// [`CoreEvent::FileRangeFailed`] — unlike the preview, a failed read is
    /// reported, not swallowed.
    ReadRange { path: String, offset: u64, len: u32 },
    /// Replace a remote file's whole content with `content`, by the rules of
    /// [`Upload`](SftpCommand::Upload) (an existing file's mode kept, owner write
    /// added); progress arrives as `FileTransferProgress` and the result as
    /// `SftpOpDone`.
    WriteWhole {
        remote: String,
        content: String,
        transfer_id: TransferId,
    },
    /// Compare two files, the sides as the TUI states them: `left` the base,
    /// `right` the target. A `RemoteHost` side — another host than this
    /// session's — is logged into inside the compare, asking for its password
    /// through `prompt_tx`, the engine channel, the relay way, and closes with
    /// the compare. The verdict arrives as [`CoreEvent::DiffReady`] with the
    /// sides carried back, or [`CoreEvent::DiffFailed`]: this is a read, not a
    /// queue-counted op, so no `SftpOpDone` comes for it (the caller gates it
    /// on an idle queue, the way pastes are gated).
    DiffCompare {
        left: DiffSideSpec,
        right: DiffSideSpec,
        prompt_tx: mpsc::Sender<CoreEvent>,
    },
    /// Write a compare merge's whole content to `path` on `host` — a host
    /// other than this session's own, logged into inside the write the relay
    /// way. A write on this session's host goes through
    /// [`SftpCommand::WriteWhole`] instead. Progress arrives as
    /// `FileTransferProgress` and the result as `SftpOpDone`, like any queued
    /// op.
    DiffWriteRemote {
        host: Box<Host>,
        path: String,
        content: String,
        transfer_id: TransferId,
        prompt_tx: mpsc::Sender<CoreEvent>,
    },
    /// Shut down the task gracefully.
    Disconnect,
}

/// A command and the cancel count it was sent under (see [`SftpManager::cancel`]).
type Queued = (u64, SftpCommand);

/// Logs into `host` and opens its SFTP subsystem: the SSH session, kept by the
/// caller to hold the connection open, and the SFTP session riding one of its
/// channels. A login the keys do not get into asks for the password through
/// `prompter`.
async fn connect_sftp_channel(
    host: &Host,
    prompter: &mut Prompter,
) -> anyhow::Result<(SshSession, russh_sftp::client::SftpSession)> {
    let session = SshSession::connect_with(host, Passwords::Ask(prompter))
        .await
        .context("SFTP SSH connect")?;
    // The login is bounded step by step; the channel must not hang either.
    let sftp = sftp_channel_on(&session).await?;
    Ok((session, sftp))
}

/// Opens `ssh`'s SFTP subsystem on its own channel and speaks the protocol
/// handshake. Bounded, and hardened with the preamble skip: a channel that
/// opens but never speaks the protocol is almost always the server's session
/// start printing ahead of it (a shell rc or a security hook writing to
/// non-interactive sessions) — OpenSSH's own client dies on the same bytes
/// with "Received message too long", so say so.
async fn sftp_channel_on(ssh: &SshSession) -> anyhow::Result<russh_sftp::client::SftpSession> {
    time::timeout(OPEN_TIMEOUT, async {
        let stream = ssh.open_sftp_channel().await.context("open SFTP channel")?;
        russh_sftp::client::SftpSession::new(PreambleSkipped::new(stream))
            .await
            .context("create SFTP session")
            .context(SFTP_SILENT_SERVER)
    })
    .await
    .map_err(|_| {
        anyhow::anyhow!("SFTP did not start within {}s", OPEN_TIMEOUT.as_secs())
            .context(SFTP_SILENT_SERVER)
    })?
}

// ---------------------------------------------------------------------------
// SftpManager — handle held by App to communicate with the background task
// ---------------------------------------------------------------------------

/// Manages a persistent SSH+SFTP background task.
///
/// Use [`SftpManager::connect`] to create, [`SftpManager::send`] to enqueue
/// commands, and [`SftpManager::disconnect`] for a clean shutdown. Clone is a
/// handle copy: the task behind it is shared, not duplicated.
#[derive(Clone)]
pub struct SftpManager {
    cmd_tx: mpsc::Sender<Queued>,
    /// Shared with the task rather than queued: the transfer to stop holds the queue
    /// until it ends.
    cancels: Arc<Cancels>,
    /// The same login the SFTP task runs on: deep search runs `find` over its
    /// own exec channel, beside the transfer queue instead of behind it.
    /// `None` only in unit tests that build a shell of the manager.
    ssh: Option<SshSession>,
}

impl std::fmt::Debug for SftpManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SftpManager").finish_non_exhaustive()
    }
}

impl SftpManager {
    /// Connects to `host` via SSH + SFTP subsystem and spawns the background task.
    /// A login the keys do not get into asks for the password through `prompter`.
    ///
    /// On success sends [`CoreEvent::SftpConnected`] through `event_tx`.
    /// On failure the task sends [`CoreEvent::SftpDisconnected`].
    ///
    /// # Errors
    /// Returns an error if the SSH connection fails before the task is spawned,
    /// including a cancelled password prompt.
    pub async fn connect(
        host: &Host,
        event_tx: mpsc::Sender<CoreEvent>,
        mut prompter: Prompter,
    ) -> anyhow::Result<Self> {
        let (session, sftp) = connect_sftp_channel(host, &mut prompter).await?;

        let (cmd_tx, cmd_rx) = mpsc::channel::<Queued>(64);
        let cancels = Arc::new(Cancels::default());
        let host_name = host.name.clone();
        let ssh = session.clone();

        // `session` and `sftp` are owned by this async block.  If the task
        // panics, Rust's unwind machinery calls their Drop impls before the
        // panic propagates to tokio — the TCP connection is therefore always
        // released even in the panic path.  No explicit catch_unwind needed.
        let task_cancels = Arc::clone(&cancels);
        tokio::spawn(async move {
            let _ = event_tx
                .send(CoreEvent::SftpConnected {
                    host_name: host_name.clone(),
                })
                .await;
            sftp_task_loop(session, sftp, cmd_rx, event_tx.clone(), task_cancels).await;
            tracing::info!("SFTP task for '{}' exited", host_name);
        });

        Ok(Self {
            cmd_tx,
            cancels,
            ssh: Some(ssh),
        })
    }

    /// Enqueues a command (fire-and-forget). Silently drops if the task exited.
    pub fn send(&self, cmd: SftpCommand) {
        let _ = self.cmd_tx.try_send((self.cancels.count(), cmd));
    }

    /// Cancels every transfer sent so far. The running one stops at its next step and
    /// removes the file it was part way through; files it finished stay. Queued ones
    /// stop before they start. Each still ends with its [`CoreEvent::SftpOpDone`],
    /// whose error says it was cancelled.
    pub fn cancel(&self) {
        self.cancels.bump();
    }

    /// Cancels the transfers, sends [`SftpCommand::Disconnect`] and drops the sender.
    pub fn disconnect(self) {
        self.send(SftpCommand::Disconnect);
    }
}

/// One deep-search hit: a path under the searched root, and whether it is a
/// directory (for the icon and the click action).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
}

impl SftpManager {
    /// Fuzzy search by name under `root`, recursively, one `find` round trip.
    /// The fragment is matched case-insensitively as a substring server-side;
    /// the client ranks the hits fuzzily (see the frontend's scorer).
    ///
    /// # Errors
    /// When the command cannot run or the login's 30 s command budget runs out.
    pub async fn search(
        &self,
        root: &str,
        fragment: &str,
        limit: usize,
    ) -> anyhow::Result<Vec<SearchHit>> {
        if fragment.trim().is_empty() {
            return Ok(Vec::new());
        }
        let ssh = self
            .ssh
            .as_ref()
            .context("the search channel needs a live session")?;
        let out = ssh
            .run_command(&find_command(root, fragment, limit))
            .await?;
        Ok(parse_find(&out, root))
    }

    /// Reads a whole remote file for a compare — directly, on a side SFTP
    /// channel of the same login, beside the transfer queue the way `search`
    /// runs, so a compare never waits behind one. The bytes are bounded by
    /// [`DIFF_MAX_BYTES`]; past it the read says `too_large` and holds none.
    ///
    /// # Errors
    /// When the channel cannot open, or the path is not a readable regular
    /// file.
    pub async fn read_whole(&self, path: &str) -> anyhow::Result<WholeRead> {
        let ssh = self
            .ssh
            .as_ref()
            .context("the compare channel needs a live session")?;
        let sftp = sftp_channel_on(ssh).await?;
        read_whole_from(&sftp, path).await
    }
}

/// Single-quotes `value` for a POSIX shell word, the one quoting form no
/// character escapes: what is inside is literal, `'` included.
fn sh_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// The `find` pipeline that answers a deep search. The user's root and
/// fragment ride as positional arguments (`$1`/`$2`), never inside the script
/// text, so neither quoting nor content can break out. Heavy directories
/// (`node_modules`, `.git`) are pruned, `-xdev` keeps the walk on one
/// filesystem (an NFS mount behind a project must not decide the budget), and
/// `head` ends the walk the moment the cap is reached.
pub(crate) fn find_command(root: &str, fragment: &str, limit: usize) -> String {
    let script = concat!(
        "cd \"$1\" 2>/dev/null || exit 0; ",
        "find . -xdev \\( -name node_modules -o -name .git \\) -prune -o -iname \"*$2*\" -print 2>/dev/null ",
        "| head -n \"$3\" ",
        "| while IFS= read -r p; do if [ -d \"$p\" ]; then printf 'd %s\\n' \"$p\"; else printf 'f %s\\n' \"$p\"; fi; done"
    );
    format!(
        "sh -c '{script}' sh {} {} {}",
        sh_quote(root),
        sh_quote(fragment),
        limit.max(1)
    )
}

/// Parses the pipeline's `d path` / `f path` lines into hits under `root`.
pub(crate) fn parse_find(out: &str, root: &str) -> Vec<SearchHit> {
    let root = root.trim_end_matches('/');
    out.lines()
        .filter_map(|line| {
            let (kind, rel) = line.split_at(line.find(' ')? + 1);
            let is_dir = kind.starts_with('d');
            let rel = rel.strip_prefix("./").unwrap_or(rel).trim();
            // `.` is the searched root itself, not a hit inside it.
            if rel.is_empty() || rel == "." {
                return None;
            }
            let name = rel.rsplit('/').next().unwrap_or(rel).to_owned();
            Some(SearchHit {
                name,
                path: format!("{root}/{rel}"),
                is_dir,
            })
        })
        .collect()
}

impl Drop for SftpManager {
    // Nothing can follow a transfer's progress once its manager is gone.
    fn drop(&mut self) {
        self.cancel();
    }
}

// ---------------------------------------------------------------------------
// Background task loop
// ---------------------------------------------------------------------------

async fn sftp_task_loop(
    _ssh: SshSession, // kept alive to hold the SSH connection open
    sftp: russh_sftp::client::SftpSession,
    mut cmd_rx: mpsc::Receiver<Queued>,
    event_tx: mpsc::Sender<CoreEvent>,
    cancels: Arc<Cancels>,
) {
    while let Some((sent, cmd)) = cmd_rx.recv().await {
        let cancel = Cancel {
            cancels: &cancels,
            sent,
        };
        match cmd {
            SftpCommand::ListDir(path) => match do_list_dir(&sftp, &path).await {
                Ok(entries) => {
                    let _ = event_tx
                        .send(CoreEvent::FileDirListed { path, entries })
                        .await;
                }
                Err(e) => {
                    let _ = event_tx
                        .send(CoreEvent::SftpDisconnected {
                            reason: format!("ListDir failed: {e:#}"),
                        })
                        .await;
                }
            },

            SftpCommand::Download {
                remote,
                local,
                transfer_id,
            } => {
                let result = do_download(&sftp, &remote, &local, transfer_id, &event_tx, &cancel)
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = event_tx.send(CoreEvent::SftpOpDone { result }).await;
            }

            SftpCommand::Upload {
                local,
                remote,
                transfer_id,
            } => {
                let result = do_upload(&local, &sftp, &remote, transfer_id, &event_tx, &cancel)
                    .await
                    .map_err(|e| format!("{e:#}"));
                let _ = event_tx.send(CoreEvent::SftpOpDone { result }).await;
            }

            SftpCommand::Relay {
                remote,
                dst_host,
                dst_dir,
                transfer_id,
                prompt_tx,
            } => {
                let result = do_relay(
                    &sftp,
                    &remote,
                    &dst_host,
                    &dst_dir,
                    transfer_id,
                    &event_tx,
                    &prompt_tx,
                    &cancel,
                )
                .await
                .map_err(|e| format!("{e:#}"));
                let _ = event_tx.send(CoreEvent::SftpOpDone { result }).await;
            }

            SftpCommand::Delete(path) => {
                // Try remove_file first; on failure try remove_dir (empty dirs only).
                let result = match sftp.remove_file(&path).await {
                    Ok(()) => Ok(()),
                    Err(_) => sftp.remove_dir(&path).await.map_err(|e| e.to_string()),
                };
                let _ = event_tx.send(CoreEvent::SftpOpDone { result }).await;
            }

            SftpCommand::MkDir(path) => {
                let result = sftp.create_dir(&path).await.map_err(|e| e.to_string());
                let _ = event_tx.send(CoreEvent::SftpOpDone { result }).await;
            }

            SftpCommand::Rename { from, to } => {
                let result = sftp.rename(&from, &to).await.map_err(|e| e.to_string());
                let _ = event_tx.send(CoreEvent::SftpOpDone { result }).await;
            }

            SftpCommand::ReadPreview(path) => {
                if let Ok(content) = do_read_preview(&sftp, &path).await {
                    let _ = event_tx
                        .send(CoreEvent::FilePreviewReady { path, content })
                        .await;
                }
            }

            SftpCommand::ReadRange { path, offset, len } => {
                let event = match do_read_range(&sftp, &path, offset, len).await {
                    Ok(page) => CoreEvent::FileRangeReady {
                        path,
                        offset,
                        size: page.size,
                        eof: page.eof,
                        binary: page.binary,
                        data: page.data,
                    },
                    // The viewer waits on this page; silence would read as a hang.
                    Err(e) => CoreEvent::FileRangeFailed {
                        path,
                        reason: format!("{e:#}"),
                    },
                };
                let _ = event_tx.send(event).await;
            }

            SftpCommand::WriteWhole {
                remote,
                content,
                transfer_id,
            } => {
                let result =
                    do_write_whole(&remote, content, &sftp, transfer_id, &event_tx, &cancel)
                        .await
                        .map_err(|e| format!("{e:#}"));
                let _ = event_tx.send(CoreEvent::SftpOpDone { result }).await;
            }

            SftpCommand::DiffCompare {
                left,
                right,
                prompt_tx,
            } => {
                // A read, not a queue op: the verdict below is its whole
                // report, and nothing waits on an SftpOpDone for it.
                match do_diff_compare(&sftp, &left, &right, &prompt_tx).await {
                    Ok(outcome) => {
                        let _ = event_tx
                            .send(CoreEvent::DiffReady {
                                outcome: Box::new(outcome),
                                sides: Box::new(DiffSides { left, right }),
                            })
                            .await;
                    }
                    Err(e) => {
                        let _ = event_tx
                            .send(CoreEvent::DiffFailed {
                                reason: format!("{e:#}"),
                            })
                            .await;
                    }
                }
            }

            SftpCommand::DiffWriteRemote {
                host,
                path,
                content,
                transfer_id,
                prompt_tx,
            } => {
                let result = do_diff_write_remote(
                    &host,
                    &path,
                    content,
                    transfer_id,
                    &event_tx,
                    &prompt_tx,
                    &cancel,
                )
                .await
                .map_err(|e| format!("{e:#}"));
                let _ = event_tx.send(CoreEvent::SftpOpDone { result }).await;
            }

            SftpCommand::Disconnect => break,
        }
    }
}

// ---------------------------------------------------------------------------
// SFTP helpers
// ---------------------------------------------------------------------------

async fn do_list_dir(
    sftp: &russh_sftp::client::SftpSession,
    path: &str,
) -> anyhow::Result<Vec<FileEntry>> {
    let read_dir = sftp
        .read_dir(path)
        .await
        .with_context(|| format!("read remote dir '{path}'"))?;

    let mut entries: Vec<FileEntry> = Vec::new();

    // ".." parent entry (omit at root "/")
    if let Some(parent) = std::path::Path::new(path).parent() {
        let parent_str = parent.to_string_lossy();
        let parent_str = if parent_str.is_empty() {
            "/"
        } else {
            &parent_str
        };
        entries.push(FileEntry::parent(parent_str));
    }

    for entry in read_dir {
        let name = entry.file_name();
        let ft = entry.file_type();
        let meta = entry.metadata();

        let full_path = join_remote(path, &name);

        entries.push(FileEntry {
            name,
            path: full_path,
            size: meta.size.unwrap_or(0),
            is_dir: ft.is_dir(),
            modified: meta.mtime.map(i64::from),
        });
    }

    // Sort: ".." first, then dirs, then files — all alphabetically.
    entries.sort_by(|a, b| {
        if a.name == ".." {
            return std::cmp::Ordering::Less;
        }
        if b.name == ".." {
            return std::cmp::Ordering::Greater;
        }
        match (a.is_dir, b.is_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        }
    });

    Ok(entries)
}

/// `name` joined onto the remote directory `dir`.
fn join_remote(dir: &str, name: &str) -> String {
    if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// Whether a name the server gave can be created locally as itself: one plain path
/// component, so it neither climbs out of the destination nor, as Windows' `C:x` does,
/// replaces it.
fn is_safe_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    let single = matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(part)), None) if part == name
    );
    single && !name.contains('\0') && (!cfg!(windows) || is_windows_name(name))
}

/// Windows' own rules: no `:` (drives, alternate streams) or other reserved character,
/// no trailing dot or space (Win32 drops them, so `a.` would overwrite `a`), and no
/// device name, with or without an extension (`aux.c` opens the AUX device).
fn is_windows_name(name: &str) -> bool {
    if name.chars().any(|c| c < ' ' || "<>:\"/\\|?*".contains(c)) || name.ends_with(['.', ' ']) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ');
    let upper = stem.to_ascii_uppercase();
    let device = match upper.get(..3) {
        Some("CON" | "PRN" | "AUX" | "NUL") => upper.len() == 3,
        Some("COM" | "LPT") => {
            let port = &upper[3..];
            port.chars().count() == 1 && "0123456789\u{b9}\u{b2}\u{b3}".contains(port)
        }
        _ => false,
    };
    !device
}

/// `name` from the server joined onto the local folder `dir`, unless it would be
/// anything but a direct child of `dir`.
fn join_local(dir: &Path, name: &str) -> Option<PathBuf> {
    let path = dir.join(name);
    (is_safe_name(name) && path.parent() == Some(dir)).then_some(path)
}

/// Rejects a download whose own name, as the server lists it or as it ends `local`,
/// could not be created here as itself: the frontends build `local` from that name, and
/// on Windows `a\b` would turn into a folder and a file.
fn check_download_name(remote: &str, local: &str) -> anyhow::Result<()> {
    let local_name = Path::new(local).file_name().and_then(|n| n.to_str());
    for name in [remote.rsplit('/').next(), local_name] {
        let name = name.unwrap_or_default();
        if !is_safe_name(name) {
            anyhow::bail!("'{name}' is not a name that can be created here");
        }
    }
    Ok(())
}

/// Rejects a transfer whose local path climbs out with `..` or either path holds a
/// null byte.
fn check_paths(local: &str, remote: &str) -> anyhow::Result<()> {
    if Path::new(local)
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        anyhow::bail!("Local path contains '..': {local}");
    }
    if local.contains('\0') || remote.contains('\0') {
        anyhow::bail!("Path contains null bytes");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Transfers
// ---------------------------------------------------------------------------

/// How deep a folder transfer goes: past any real tree, short of one a server makes
/// up to never end.
const MAX_DEPTH: usize = 64;

/// How many times a manager's transfers were cancelled, and a wake-up for a step
/// waiting on that.
#[derive(Debug, Default)]
struct Cancels {
    count: AtomicU64,
    changed: Notify,
}

impl Cancels {
    fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    fn bump(&self) {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.changed.notify_waiters();
    }
}

/// Whether the transfer at hand was cancelled: the manager's cancel count has moved
/// on from the one its command was sent under.
struct Cancel<'a> {
    cancels: &'a Cancels,
    sent: u64,
}

impl Cancel<'_> {
    fn check(&self) -> anyhow::Result<()> {
        if self.cancels.count() == self.sent {
            Ok(())
        } else {
            Err(Cancelled.into())
        }
    }

    /// Resolves once the transfer is cancelled, for a step a server can keep going.
    async fn cancelled(&self) {
        loop {
            // Made before the check, so a cancel in between still wakes it.
            let changed = self.cancels.changed.notified();
            if self.check().is_err() {
                return;
            }
            changed.await;
        }
    }
}

/// The error a cancelled transfer ends with.
#[derive(Debug, thiserror::Error)]
#[error("Transfer cancelled")]
struct Cancelled;

/// What a folder transfer left out. It goes on past every skip and failure and
/// reports them in its one result.
#[derive(Debug, Default)]
struct Skipped {
    count: usize,
    first: Option<String>,
}

impl Skipped {
    fn add(&mut self, path: &str, reason: impl std::fmt::Display) {
        self.count += 1;
        self.first
            .get_or_insert_with(|| format!("'{path}': {reason}"));
    }

    fn into_result(self) -> anyhow::Result<()> {
        let Some(first) = self.first else {
            return Ok(());
        };
        let items = if self.count == 1 { "item" } else { "items" };
        anyhow::bail!("{} {items} skipped or failed, first {first}", self.count)
    }
}

/// One folder or file of a folder transfer.
#[derive(Debug, PartialEq)]
struct Planned {
    src: String,
    dst: String,
    size: u64,
    /// The source's permission bits, when known.
    mode: Option<u32>,
}

/// Everything a folder transfer creates, worked out before the first byte moves so
/// the progress bar covers the whole folder. `dirs` lists parents before children.
#[derive(Debug, Default)]
struct TreePlan {
    dirs: Vec<Planned>,
    files: Vec<Planned>,
}

impl TreePlan {
    /// Sizes come from the server, which may claim anything.
    fn total(&self) -> u64 {
        self.files
            .iter()
            .fold(0, |total, f| total.saturating_add(f.size))
    }
}

/// Byte progress across every file of one transfer.
struct Progress<'a> {
    transfer_id: TransferId,
    done: u64,
    total: u64,
    event_tx: &'a mpsc::Sender<CoreEvent>,
}

impl<'a> Progress<'a> {
    /// Starts the count. Its first tick tells the frontends that planning is over.
    async fn start(
        transfer_id: TransferId,
        total: u64,
        event_tx: &'a mpsc::Sender<CoreEvent>,
    ) -> Self {
        let mut progress = Self {
            transfer_id,
            done: 0,
            total,
            event_tx,
        };
        progress.advance(0).await;
        progress
    }

    async fn advance(&mut self, n: usize) {
        self.done += n as u64;
        let _ = self
            .event_tx
            .send(CoreEvent::FileTransferProgress(
                self.transfer_id,
                self.done,
                self.total,
            ))
            .await;
    }
}

/// A local file's permission bits; Windows has none to give.
fn local_mode(meta: &std::fs::Metadata) -> Option<u32> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        Some(meta.permissions().mode() & 0o777)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

/// A remote entry's permission bits, when the server sent them.
fn remote_mode(attrs: &FileAttributes) -> Option<u32> {
    attrs.permissions.map(|p| p & 0o777)
}

/// Walks the local folder `root`, whose permission bits are `mode`, mapping it onto
/// the remote folder `dst_root`. Nothing is followed: a symlink is skipped, as is
/// anything else that is not a plain file or folder.
async fn plan_local_tree(
    root: &str,
    mode: Option<u32>,
    dst_root: &str,
    cancel: &Cancel<'_>,
    skipped: &mut Skipped,
) -> anyhow::Result<TreePlan> {
    let mut plan = TreePlan::default();
    let mut stack = vec![(PathBuf::from(root), dst_root.to_string(), mode, 0)];
    while let Some((src, dst, mode, depth)) = stack.pop() {
        cancel.check()?;
        // Every name on the way is UTF-8, so the path converts losslessly.
        let src_str = src.to_string_lossy().into_owned();
        let mut read_dir = match tokio::fs::read_dir(&src).await {
            Ok(read_dir) => read_dir,
            Err(e) => {
                skipped.add(&src_str, format_args!("read local dir: {e}"));
                continue;
            }
        };
        plan.dirs.push(Planned {
            src: src_str.clone(),
            dst: dst.clone(),
            size: 0,
            mode,
        });
        loop {
            let entry = match read_dir.next_entry().await {
                Ok(Some(entry)) => entry,
                Ok(None) => break,
                Err(e) => {
                    skipped.add(&src_str, format_args!("read local dir: {e}"));
                    break;
                }
            };
            let path = entry.path();
            let shown = path.to_string_lossy();
            let Ok(name) = entry.file_name().into_string() else {
                skipped.add(&shown, "name is not valid UTF-8");
                continue;
            };
            // `DirEntry::metadata` does not follow symlinks.
            let meta = match entry.metadata().await {
                Ok(meta) => meta,
                Err(e) => {
                    skipped.add(&shown, e);
                    continue;
                }
            };
            let remote = join_remote(&dst, &name);
            let file_type = meta.file_type();
            if file_type.is_dir() && depth < MAX_DEPTH {
                stack.push((path.clone(), remote, local_mode(&meta), depth + 1));
            } else if file_type.is_dir() {
                skipped.add(&shown, "nested too deep");
            } else if file_type.is_file() {
                plan.files.push(Planned {
                    src: shown.into_owned(),
                    dst: remote,
                    size: meta.len(),
                    mode: local_mode(&meta),
                });
            } else if file_type.is_symlink() {
                skipped.add(&shown, "symbolic link, not followed");
            } else {
                skipped.add(&shown, "not a regular file or folder");
            }
        }
    }
    Ok(plan)
}

/// Walks the remote folder `root`, whose permission bits are `mode`, mapping it
/// onto the destination folder `dst_root` — a local one or another remote one;
/// `list` reads one remote folder, `join_dst` builds a destination child path
/// (None for a name it refuses). A symlink is skipped (servers report links, not
/// their targets), as is anything that is not a plain file or folder.
async fn plan_remote_tree<F, Fut, J>(
    mut list: F,
    root: &str,
    mode: Option<u32>,
    dst_root: &str,
    mut join_dst: J,
    cancel: &Cancel<'_>,
    skipped: &mut Skipped,
) -> anyhow::Result<TreePlan>
where
    F: FnMut(String) -> Fut,
    Fut: Future<Output = anyhow::Result<Vec<(String, FileAttributes)>>>,
    J: FnMut(&str, &str) -> Option<String>,
{
    let mut plan = TreePlan::default();
    let mut stack = vec![(root.to_string(), dst_root.to_string(), mode, 0)];
    while let Some((src, dst, mode, depth)) = stack.pop() {
        cancel.check()?;
        // A server can answer one listing for ever.
        let listing = tokio::select! {
            listing = list(src.clone()) => listing,
            () = cancel.cancelled() => return Err(Cancelled.into()),
        };
        let entries = match listing {
            Ok(entries) => entries,
            Err(e) => {
                skipped.add(&src, format_args!("read remote dir: {e:#}"));
                continue;
            }
        };
        plan.dirs.push(Planned {
            src: src.clone(),
            dst: dst.clone(),
            size: 0,
            mode,
        });
        for (name, attrs) in entries {
            let path = join_remote(&src, &name);
            let Some(child) = join_dst(&dst, &name) else {
                skipped.add(&path, "name not allowed on the destination");
                continue;
            };
            match attrs.file_type() {
                FileType::Dir if depth < MAX_DEPTH => {
                    stack.push((path, child, remote_mode(&attrs), depth + 1));
                }
                FileType::Dir => skipped.add(&path, "nested too deep"),
                FileType::File => plan.files.push(Planned {
                    src: path,
                    dst: child,
                    size: attrs.size.unwrap_or(0),
                    mode: remote_mode(&attrs),
                }),
                FileType::Symlink => skipped.add(&path, "symbolic link, not followed"),
                FileType::Other => skipped.add(&path, "not a regular file or folder"),
            }
        }
    }
    Ok(plan)
}

/// Downloads a remote file or, recursively, a remote folder to `local`.
async fn do_download(
    sftp: &russh_sftp::client::SftpSession,
    remote: &str,
    local: &str,
    transfer_id: TransferId,
    event_tx: &mpsc::Sender<CoreEvent>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    check_paths(local, remote)?;
    check_download_name(remote, local)?;
    cancel.check()?;

    // Size, mode and type best-effort: a failed stat downloads as a file, and the open
    // below reports why. Without permissions the type is unknown too.
    let meta = sftp.metadata(remote).await.ok();
    let mode = meta.as_ref().and_then(remote_mode);
    match meta
        .as_ref()
        .map(|m| (m.permissions.is_some(), m.file_type()))
    {
        Some((_, FileType::Dir)) => {}
        Some((true, FileType::Symlink | FileType::Other)) => {
            anyhow::bail!("'{remote}' is not a regular file or folder")
        }
        _ => {
            let total = meta.and_then(|m| m.size).unwrap_or(0);
            let mut progress = Progress::start(transfer_id, total, event_tx).await;
            return download_file(sftp, remote, local, mode, &mut progress, cancel).await;
        }
    }

    let mut skipped = Skipped::default();
    let list = |dir: String| async move {
        let entries = sftp.read_dir(dir).await?;
        anyhow::Ok(entries.map(|e| (e.file_name(), e.metadata())).collect())
    };
    let plan = plan_remote_tree(
        list,
        remote,
        mode,
        local,
        |dst, name| join_local(Path::new(dst), name).map(|p| p.to_string_lossy().into_owned()),
        cancel,
        &mut skipped,
    )
    .await?;
    let mut progress = Progress::start(transfer_id, plan.total(), event_tx).await;
    for dir in &plan.dirs {
        cancel.check()?;
        if let Err(e) = create_local_dir(&dir.dst, dir.mode).await {
            skipped.add(&dir.src, format_args!("create local dir: {e}"));
        }
    }
    for file in &plan.files {
        match download_file(sftp, &file.src, &file.dst, file.mode, &mut progress, cancel).await {
            Err(e) if e.is::<Cancelled>() => return Err(e),
            Err(e) => skipped.add(&file.src, format_args!("{e:#}")),
            Ok(()) => {}
        }
    }
    skipped.into_result()
}

async fn download_file(
    sftp: &russh_sftp::client::SftpSession,
    remote: &str,
    local: &str,
    mode: Option<u32>,
    progress: &mut Progress<'_>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    cancel.check()?;
    let remote_file = sftp
        .open(remote)
        .await
        .context("open remote file for download")?;
    write_local(remote_file, local, mode, progress, cancel).await
}

/// Writes everything `source` yields to the local file `local`. A cancel or a failure
/// removes the part written so far, which would otherwise pass for the whole file.
async fn write_local(
    mut source: impl AsyncRead + Unpin,
    local: &str,
    mode: Option<u32>,
    progress: &mut Progress<'_>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    // A cancel during the remote open leaves a file already there as it was.
    cancel.check()?;
    let mut local_file = create_local_file(local, mode)
        .await
        .context("create local file")?;

    let mut buf = vec![0u8; 65_536];
    let copied = async {
        loop {
            cancel.check()?;
            // A stalled server would otherwise hold a cancel until its request times out.
            let n = tokio::select! {
                n = source.read(&mut buf) => n.context("read remote file")?,
                () = cancel.cancelled() => return Err(Cancelled.into()),
            };
            if n == 0 {
                return Ok(());
            }
            local_file
                .write_all(&buf[..n])
                .await
                .context("write local file")?;
            progress.advance(n).await;
        }
    }
    .await;

    // The last write may still be in flight; this is where it fails, if it does.
    let flushed = local_file.flush().await.context("write local file");
    let result = copied.and(flushed);
    if result.is_err() {
        drop(local_file);
        let _ = tokio::fs::remove_file(local).await;
    }
    result
}

/// Creates or truncates the local file `path`. A new file gets the permission bits
/// `mode` less the umask, as sftp gives it, owner write included so the next transfer
/// can replace it; an existing one keeps its own.
async fn create_local_file(path: &str, mode: Option<u32>) -> std::io::Result<tokio::fs::File> {
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    if let Some(mode) = mode {
        options.mode(mode | 0o200);
    }
    #[cfg(not(unix))]
    let _ = mode;
    options.open(path).await
}

/// Creates the local folder `path`, or merges into the one there. A new folder gets
/// the permission bits `mode` less the umask, owner access added so it can be filled.
async fn create_local_dir(path: &str, mode: Option<u32>) -> std::io::Result<()> {
    let mut builder = tokio::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    if let Some(mode) = mode {
        builder.mode(mode | 0o700);
    }
    #[cfg(not(unix))]
    let _ = mode;
    builder.create(path).await
}

/// Uploads a local file or, recursively, a local folder to `remote`.
async fn do_upload(
    local: &str,
    sftp: &russh_sftp::client::SftpSession,
    remote: &str,
    transfer_id: TransferId,
    event_tx: &mpsc::Sender<CoreEvent>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    check_paths(local, remote)?;
    cancel.check()?;

    // Follows a symlink: a linked folder the user picked is uploaded as a folder.
    let meta = tokio::fs::metadata(local)
        .await
        .context("open local file for upload")?;
    let mode = local_mode(&meta);
    if meta.is_file() {
        let mut progress = Progress::start(transfer_id, meta.len(), event_tx).await;
        return upload_file(local, sftp, remote, mode, &mut progress, cancel).await;
    }
    if !meta.is_dir() {
        anyhow::bail!("'{local}' is not a regular file or folder");
    }

    let mut skipped = Skipped::default();
    let plan = plan_local_tree(local, mode, remote, cancel, &mut skipped).await?;
    let mut progress = Progress::start(transfer_id, plan.total(), event_tx).await;
    for dir in &plan.dirs {
        cancel.check()?;
        if let Err(e) = create_remote_dir(sftp, &dir.dst, dir.mode).await {
            skipped.add(&dir.src, format_args!("{e:#}"));
        }
    }
    for file in &plan.files {
        match upload_file(&file.src, sftp, &file.dst, file.mode, &mut progress, cancel).await {
            Err(e) if e.is::<Cancelled>() => return Err(e),
            Err(e) => skipped.add(&file.src, format_args!("{e:#}")),
            Ok(()) => {}
        }
    }
    skipped.into_result()
}

/// Creates the remote folder `path`, or merges into the one there. A new folder gets
/// the permission bits `mode`, owner access added so it can be filled.
async fn create_remote_dir(
    sftp: &russh_sftp::client::SftpSession,
    path: &str,
    mode: Option<u32>,
) -> anyhow::Result<()> {
    if let Err(e) = sftp.create_dir(path).await {
        if sftp
            .metadata(path)
            .await
            .is_ok_and(|m| m.file_type().is_dir())
        {
            return Ok(());
        }
        return Err(e).context("create remote dir");
    }
    // SFTP's mkdir takes a mode, but this client sends none. A server may refuse to set
    // one; the folder is there all the same.
    if let Some(mode) = mode {
        let attrs = FileAttributes {
            permissions: Some(mode | 0o700),
            ..FileAttributes::empty()
        };
        let _ = sftp.set_metadata(path, attrs).await;
    }
    Ok(())
}

async fn upload_file(
    local: &str,
    sftp: &russh_sftp::client::SftpSession,
    remote: &str,
    mode: Option<u32>,
    progress: &mut Progress<'_>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    cancel.check()?;
    let mut local_file = tokio::fs::File::open(local)
        .await
        .context("open local file for upload")?;
    // A new file gets the source's mode less the server's umask, owner write included
    // so the next upload can replace it; an existing one keeps its own.
    let attrs = FileAttributes {
        permissions: mode.map(|mode| mode | 0o200),
        ..FileAttributes::empty()
    };
    let flags = OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
    let mut remote_file = sftp
        .open_with_flags_and_attributes(remote, flags, attrs)
        .await
        .context("create remote file for upload")?;

    let mut buf = vec![0u8; 65_536];
    let copied = async {
        loop {
            cancel.check()?;
            let n = local_file.read(&mut buf).await.context("read local file")?;
            if n == 0 {
                return Ok(());
            }
            // A stalled server would otherwise hold a cancel until its request times out.
            tokio::select! {
                written = remote_file.write_all(&buf[..n]) => {
                    written.context("write remote file")?;
                }
                () = cancel.cancelled() => return Err(Cancelled.into()),
            }
            progress.advance(n).await;
        }
    }
    .await;

    if copied.is_err() {
        // Bounded: a server that stalled the copy may not answer these either.
        let _ = time::timeout(Duration::from_secs(5), async {
            // Closed first, or the handle would close only after the removal.
            let _ = remote_file.shutdown().await;
            let _ = sftp.remove_file(remote).await;
        })
        .await;
    }
    copied
}

/// Writes an edited file's whole new `content` back, by the rules of
/// [`SftpCommand::WriteWhole`]: an existing file's mode is kept (owner write
/// added), progress ticks per chunk, and a cancel or failure removes the part
/// written so far rather than leave a truncated file passing for the whole.
async fn do_write_whole(
    remote: &str,
    content: String,
    sftp: &russh_sftp::client::SftpSession,
    transfer_id: TransferId,
    event_tx: &mpsc::Sender<CoreEvent>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    cancel.check()?;
    let mode = sftp
        .metadata(remote)
        .await
        .ok()
        .and_then(|m| remote_mode(&m));
    let bytes = content.into_bytes();
    let mut progress = Progress::start(transfer_id, bytes.len() as u64, event_tx).await;
    write_whole(remote, &bytes, sftp, mode, &mut progress, cancel).await
}

/// The write itself, bytes already in memory — the same loop `upload_file`
/// runs, with the editor's buffer in place of a local file.
async fn write_whole(
    remote: &str,
    bytes: &[u8],
    sftp: &russh_sftp::client::SftpSession,
    mode: Option<u32>,
    progress: &mut Progress<'_>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    cancel.check()?;
    // A new file gets no mode to carry; an existing one keeps its own, owner
    // write included so the next save can replace it.
    let attrs = FileAttributes {
        permissions: mode.map(|mode| mode | 0o200),
        ..FileAttributes::empty()
    };
    let flags = OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
    let mut remote_file = sftp
        .open_with_flags_and_attributes(remote, flags, attrs)
        .await
        .context("create remote file to write")?;

    let mut written = 0usize;
    let copied = async {
        while written < bytes.len() {
            cancel.check()?;
            let end = (written + 65_536).min(bytes.len());
            // A stalled server would otherwise hold a cancel until its request times out.
            tokio::select! {
                w = remote_file.write_all(&bytes[written..end]) => {
                    w.context("write remote file")?;
                }
                () = cancel.cancelled() => return Err(Cancelled.into()),
            }
            progress.advance(end - written).await;
            written = end;
        }
        Ok(())
    }
    .await;

    if copied.is_err() {
        // Bounded: a server that stalled the write may not answer these either.
        let _ = time::timeout(Duration::from_secs(5), async {
            // Closed first, or the handle would close only after the removal.
            let _ = remote_file.shutdown().await;
            let _ = sftp.remove_file(remote).await;
        })
        .await;
    }
    copied
}

// ---------------------------------------------------------------------------
// Relay — one host's files copied to another through this process
// ---------------------------------------------------------------------------

/// Whether `name` can be created on a remote destination as itself: one plain
/// path component — the server's own rules do the rest.
fn is_remote_safe_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(
        (parts.next(), parts.next()),
        (Some(std::path::Component::Normal(part)), None) if part == name
    ) && !name.contains('\0')
}

/// Rejects a relay whose source's own name could not be created on the
/// destination as itself, or whose paths climb with `..` or hold a null byte.
fn check_relay_paths(remote: &str, dst_dir: &str) -> anyhow::Result<()> {
    let name = remote.rsplit('/').next().unwrap_or_default();
    if !is_remote_safe_name(name) {
        anyhow::bail!("'{name}' is not a name that can be created there");
    }
    if Path::new(dst_dir)
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        anyhow::bail!("Destination path contains '..': {dst_dir}");
    }
    if remote.contains('\0') || dst_dir.contains('\0') {
        anyhow::bail!("Path contains null bytes");
    }
    Ok(())
}

/// Copies `remote` on this session's host into `dst_dir` on `dst_host`,
/// streaming the bytes through this process without landing them on local
/// disk. A file lands as `dst_dir`'s child of the same name; a folder as a
/// merged child, by the rules of [`SftpCommand::Relay`]. The destination
/// connection is made here — asking for its password and passphrase through
/// `prompt_tx`, the engine channel — and closes when the copy ends.
// The prompt sender is the 8th: the copy's own event channel is not the one
// its destination login may prompt on.
#[allow(clippy::too_many_arguments)]
async fn do_relay(
    sftp: &russh_sftp::client::SftpSession,
    remote: &str,
    dst_host: &Host,
    dst_dir: &str,
    transfer_id: TransferId,
    event_tx: &mpsc::Sender<CoreEvent>,
    prompt_tx: &mpsc::Sender<CoreEvent>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    check_relay_paths(remote, dst_dir)?;
    cancel.check()?;

    let mut prompter = Prompter::new(prompt_tx.clone(), &dst_host.name);
    let (_dst_ssh, dst_sftp) = match connect_sftp_channel(dst_host, &mut prompter).await {
        Ok(pair) => pair,
        Err(e) => {
            // The destination's locked key gets one ask, the way a tab's own
            // connect gets one; the password was asked inside the attempt.
            if let Some(path) = passphrase_required(&e) {
                crate::ssh::identity::ask_passphrase(prompt_tx, &dst_host.name, path).await;
                let mut prompter = Prompter::new(prompt_tx.clone(), &dst_host.name);
                connect_sftp_channel(dst_host, &mut prompter).await?
            } else {
                return Err(e);
            }
        }
    };
    do_relay_copy(
        sftp,
        &dst_sftp,
        remote,
        dst_dir,
        transfer_id,
        event_tx,
        cancel,
    )
    .await
}

/// The relay's copy itself, the destination session already connected — the
/// part tests drive against two local servers.
async fn do_relay_copy(
    src_sftp: &russh_sftp::client::SftpSession,
    dst_sftp: &russh_sftp::client::SftpSession,
    remote: &str,
    dst_dir: &str,
    transfer_id: TransferId,
    event_tx: &mpsc::Sender<CoreEvent>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    // Size, mode and type best-effort: a failed stat relays as a file, and the
    // open below reports why. Without permissions the type is unknown too.
    let meta = src_sftp.metadata(remote).await.ok();
    let mode = meta.as_ref().and_then(remote_mode);
    match meta
        .as_ref()
        .map(|m| (m.permissions.is_some(), m.file_type()))
    {
        Some((_, FileType::Dir)) => {}
        Some((true, FileType::Symlink | FileType::Other)) => {
            anyhow::bail!("'{remote}' is not a regular file or folder")
        }
        _ => {
            let total = meta.and_then(|m| m.size).unwrap_or(0);
            let mut progress = Progress::start(transfer_id, total, event_tx).await;
            let name = remote.rsplit('/').next().unwrap_or_default();
            let dst = join_remote(dst_dir, name);
            return relay_file(
                src_sftp,
                dst_sftp,
                remote,
                &dst,
                mode,
                &mut progress,
                cancel,
            )
            .await;
        }
    }

    let mut skipped = Skipped::default();
    let list = |dir: String| async move {
        let entries = src_sftp.read_dir(dir).await?;
        anyhow::Ok(entries.map(|e| (e.file_name(), e.metadata())).collect())
    };
    let plan = plan_remote_tree(
        list,
        remote,
        mode,
        dst_dir,
        |dst, name| is_remote_safe_name(name).then(|| join_remote(dst, name)),
        cancel,
        &mut skipped,
    )
    .await?;
    let mut progress = Progress::start(transfer_id, plan.total(), event_tx).await;
    for dir in &plan.dirs {
        cancel.check()?;
        if let Err(e) = create_remote_dir(dst_sftp, &dir.dst, dir.mode).await {
            skipped.add(&dir.src, format_args!("{e:#}"));
        }
    }
    for file in &plan.files {
        match relay_file(
            src_sftp,
            dst_sftp,
            &file.src,
            &file.dst,
            file.mode,
            &mut progress,
            cancel,
        )
        .await
        {
            Err(e) if e.is::<Cancelled>() => return Err(e),
            Err(e) => skipped.add(&file.src, format_args!("{e:#}")),
            Ok(()) => {}
        }
    }
    skipped.into_result()
}

/// Streams one file from `src` on the source session to `dst` on the
/// destination session, without landing the bytes on local disk. A cancel or a
/// failure removes the part already written, which would otherwise pass for the
/// whole file.
async fn relay_file(
    src_sftp: &russh_sftp::client::SftpSession,
    dst_sftp: &russh_sftp::client::SftpSession,
    src: &str,
    dst: &str,
    mode: Option<u32>,
    progress: &mut Progress<'_>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    cancel.check()?;
    let mut source = src_sftp
        .open(src)
        .await
        .context("open remote file to send")?;
    // A new file gets the source's mode less the destination's umask, owner
    // write included so the next transfer can replace it; an existing one keeps
    // its own.
    let attrs = FileAttributes {
        permissions: mode.map(|mode| mode | 0o200),
        ..FileAttributes::empty()
    };
    let flags = OpenFlags::CREATE | OpenFlags::TRUNCATE | OpenFlags::WRITE;
    let mut sink = dst_sftp
        .open_with_flags_and_attributes(dst, flags, attrs)
        .await
        .context("create remote file to receive")?;

    let mut buf = vec![0u8; 65_536];
    let copied = async {
        loop {
            cancel.check()?;
            // A stalled server on either side would otherwise hold a cancel
            // until its request times out.
            let n = tokio::select! {
                n = source.read(&mut buf) => n.context("read remote file")?,
                () = cancel.cancelled() => return Err(Cancelled.into()),
            };
            if n == 0 {
                return Ok(());
            }
            tokio::select! {
                written = sink.write_all(&buf[..n]) => written.context("write remote file")?,
                () = cancel.cancelled() => return Err(Cancelled.into()),
            }
            progress.advance(n).await;
        }
    }
    .await;

    if copied.is_err() {
        // Bounded: a server that stalled the copy may not answer these either.
        let _ = time::timeout(Duration::from_secs(5), async {
            // Closed first, or the handle would close only after the removal.
            let _ = sink.shutdown().await;
            let _ = dst_sftp.remove_file(dst).await;
        })
        .await;
    }
    copied
}

// ---------------------------------------------------------------------------
// Diff — a file compared to another, on this session, locally, or on a login
// of another host
// ---------------------------------------------------------------------------

/// Reads a whole remote file for a compare on an established session: size
/// and mtime from the metadata, the bytes capped at [`DIFF_MAX_BYTES`] (past
/// it the read says `too_large` and holds none), binary by the viewer's rule.
/// A directory is refused, not read.
async fn read_whole_from(
    sftp: &russh_sftp::client::SftpSession,
    path: &str,
) -> anyhow::Result<WholeRead> {
    if path.contains('\0') {
        anyhow::bail!("Path contains null bytes");
    }
    let attrs = sftp
        .metadata(path)
        .await
        .with_context(|| format!("read remote file '{path}'"))?;
    let size = attrs.size.unwrap_or(0);
    let modified = attrs.mtime.map(i64::from);
    if attrs.file_type() == FileType::Dir {
        anyhow::bail!("'{path}' is a directory");
    }
    if size > DIFF_MAX_BYTES {
        return Ok(WholeRead {
            size,
            modified,
            too_large: true,
            binary: false,
            bytes: Vec::new(),
        });
    }
    let mut file = sftp.open(path).await.context("open file for compare")?;
    let mut buf = Vec::with_capacity(size as usize);
    // One read may come back short (the protocol caps a read's size), so fill
    // until the file ends — or the compare cap is past, for a size that lied.
    let cap = DIFF_MAX_BYTES as usize + 1;
    while buf.len() < cap {
        let want = 65_536.min(cap - buf.len());
        let mut chunk = vec![0u8; want];
        let n = file
            .read(&mut chunk)
            .await
            .context("read file for compare")?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    if buf.len() as u64 > DIFF_MAX_BYTES {
        return Ok(WholeRead {
            size,
            modified,
            too_large: true,
            binary: false,
            bytes: Vec::new(),
        });
    }
    let binary = looks_binary(&buf);
    Ok(WholeRead {
        size,
        modified,
        too_large: false,
        binary,
        bytes: buf,
    })
}

/// Reads the sides and compares them: local files directly, this host's
/// paths on the session's own channel, and another host's on a login made
/// for the read and closed with it — the relay's way of reaching a second
/// host, so none of its events ever mingle with this session's queue.
async fn do_diff_compare(
    sftp: &russh_sftp::client::SftpSession,
    left: &DiffSideSpec,
    right: &DiffSideSpec,
    prompt_tx: &mpsc::Sender<CoreEvent>,
) -> anyhow::Result<DiffOutcome> {
    let left_read = read_diff_side(sftp, left, prompt_tx).await?;
    let right_read = read_diff_side(sftp, right, prompt_tx).await?;
    Ok(compute(left.path(), &left_read, right.path(), &right_read))
}

/// One side of a compare, read whole.
async fn read_diff_side(
    sftp: &russh_sftp::client::SftpSession,
    side: &DiffSideSpec,
    prompt_tx: &mpsc::Sender<CoreEvent>,
) -> anyhow::Result<WholeRead> {
    match side {
        DiffSideSpec::Local { path } => read_local_whole(path).await,
        DiffSideSpec::Remote { path } => read_whole_from(sftp, path).await,
        DiffSideSpec::RemoteHost { host, path } => {
            let mut prompter = Prompter::new(prompt_tx.clone(), &host.name);
            let (_ssh, dst_sftp) = match connect_sftp_channel(host, &mut prompter).await {
                Ok(pair) => pair,
                Err(e) => {
                    // The other host's locked key gets one ask, the way a
                    // relay's destination does.
                    if let Some(path) = passphrase_required(&e) {
                        crate::ssh::identity::ask_passphrase(prompt_tx, &host.name, path).await;
                        let mut prompter = Prompter::new(prompt_tx.clone(), &host.name);
                        connect_sftp_channel(host, &mut prompter).await?
                    } else {
                        return Err(e);
                    }
                }
            };
            read_whole_from(&dst_sftp, path).await
        }
    }
}

/// Writes a compare merge's whole content to `path` on `host` — another host
/// than this session's own, logged into for the write the relay way, asking
/// for its password through `prompt_tx`. By [`SftpCommand::WriteWhole`]'s
/// rules: an existing file's mode kept (owner write added), progress ticks
/// per chunk.
#[allow(clippy::too_many_arguments)]
async fn do_diff_write_remote(
    host: &Host,
    path: &str,
    content: String,
    transfer_id: TransferId,
    event_tx: &mpsc::Sender<CoreEvent>,
    prompt_tx: &mpsc::Sender<CoreEvent>,
    cancel: &Cancel<'_>,
) -> anyhow::Result<()> {
    if path.contains('\0') {
        anyhow::bail!("Path contains null bytes");
    }
    if Path::new(path)
        .components()
        .any(|c| c == std::path::Component::ParentDir)
    {
        anyhow::bail!("Path contains '..': {path}");
    }
    cancel.check()?;
    let mut prompter = Prompter::new(prompt_tx.clone(), &host.name);
    let (_dst_ssh, dst_sftp) = match connect_sftp_channel(host, &mut prompter).await {
        Ok(pair) => pair,
        Err(e) => {
            if let Some(path) = passphrase_required(&e) {
                crate::ssh::identity::ask_passphrase(prompt_tx, &host.name, path).await;
                let mut prompter = Prompter::new(prompt_tx.clone(), &host.name);
                connect_sftp_channel(host, &mut prompter).await?
            } else {
                return Err(e);
            }
        }
    };
    // A compare only ever writes its merge of text sides, so the content is a
    // String carried whole; `do_write_whole`'s loop does the rest.
    do_write_whole(path, content, &dst_sftp, transfer_id, event_tx, cancel).await
}

async fn do_read_preview(
    sftp: &russh_sftp::client::SftpSession,
    path: &str,
) -> anyhow::Result<String> {
    let mut file = sftp.open(path).await.context("open for preview")?;
    let mut buf = vec![0u8; 4_096];
    let n = file.read(&mut buf).await.context("read preview bytes")?;
    buf.truncate(n);
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

/// One viewer page: `len` bytes of `path` read at `offset`, with the file's
/// size (0 for unknown), whether the page reaches the file's end, and whether
/// the bytes look binary — a NUL byte or invalid UTF-8, either of which makes
/// the page uneditable rather than lossily rewritable.
struct RangePage {
    size: u64,
    eof: bool,
    binary: bool,
    data: String,
}

async fn do_read_range(
    sftp: &russh_sftp::client::SftpSession,
    path: &str,
    offset: u64,
    len: u32,
) -> anyhow::Result<RangePage> {
    let size = sftp.metadata(path).await.ok().and_then(|m| m.size);
    let mut file = sftp.open(path).await.context("open for reading")?;
    if offset > 0 {
        file.seek(SeekFrom::Start(offset))
            .await
            .with_context(|| format!("seek to {offset}"))?;
    }
    // One read may come back short (the protocol caps a read's size), so fill
    // the page until it is full or the file ends.
    let mut buf = vec![0u8; len as usize];
    let mut filled = 0usize;
    while filled < buf.len() {
        let n = file
            .read(&mut buf[filled..])
            .await
            .context("read file page")?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    let eof = match size {
        Some(size) => offset + filled as u64 >= size,
        // Size unknown: the page is at the end exactly when the read came back short.
        None => filled < len as usize,
    };
    let binary = buf.contains(&0) || std::str::from_utf8(&buf).is_err();
    Ok(RangePage {
        size: size.unwrap_or(0),
        eof,
        binary,
        data: String::from_utf8_lossy(&buf).into_owned(),
    })
}

// ---------------------------------------------------------------------------
// Local filesystem helpers (called via inline tokio::spawn in App)
// ---------------------------------------------------------------------------

/// Lists the entries of a local directory, sorted dirs-first then alphabetically.
///
/// Prepends a `".."` entry for the parent directory (omitted at filesystem root).
///
/// # Errors
/// Returns an error if the directory cannot be read (e.g. permission denied).
pub async fn list_local_dir(path: &str) -> anyhow::Result<Vec<FileEntry>> {
    let mut read_dir = tokio::fs::read_dir(path)
        .await
        .with_context(|| format!("read local dir '{path}'"))?;

    let mut entries: Vec<FileEntry> = Vec::new();

    // ".." parent entry.
    if let Some(parent) = std::path::Path::new(path).parent() {
        let parent_str = parent.to_string_lossy();
        let parent_str = if parent_str.is_empty() {
            "/"
        } else {
            &parent_str
        };
        entries.push(FileEntry::parent(parent_str));
    }

    while let Some(entry) = read_dir
        .next_entry()
        .await
        .context("read local dir entry")?
    {
        let file_type = entry.file_type().await.ok();
        let is_dir = file_type.as_ref().map(|ft| ft.is_dir()).unwrap_or(false);
        let meta = entry.metadata().await.ok();
        let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);

        let name = entry.file_name().to_string_lossy().into_owned();
        let path_str = entry.path().to_string_lossy().into_owned();

        entries.push(FileEntry {
            name,
            path: path_str,
            size,
            is_dir,
            modified: meta.and_then(|m| unix_secs(m.modified())),
        });
    }

    // Sort: ".." first, then dirs, then files — case-insensitive alphabetically.
    entries.sort_by(|a, b| {
        if a.name == ".." {
            return std::cmp::Ordering::Less;
        }
        if b.name == ".." {
            return std::cmp::Ordering::Greater;
        }
        match (a.is_dir, b.is_dir) {
            (true, false) => std::cmp::Ordering::Less,
            (false, true) => std::cmp::Ordering::Greater,
            _ => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        }
    });

    Ok(entries)
}

/// The roots the local file system can be browsed from: every drive letter on
/// Windows, where `..` stops at the drive the pane is on, and `/` elsewhere.
pub fn local_roots() -> Vec<String> {
    #[cfg(windows)]
    {
        // SAFETY: GetLogicalDrives takes no arguments and only returns a bitmask.
        let mask = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
        drive_roots(mask)
    }
    #[cfg(not(windows))]
    {
        vec!["/".to_string()]
    }
}

/// `C:\`-style roots for the drives set in `mask` (bit 0 is `A:`).
#[cfg_attr(not(windows), allow(dead_code))]
fn drive_roots(mask: u32) -> Vec<String> {
    (b'A'..=b'Z')
        .enumerate()
        .filter(|(bit, _)| mask & (1 << bit) != 0)
        .map(|(_, letter)| format!("{}:\\", letter as char))
        .collect()
}

/// Reads up to 4 096 bytes from a local file and returns them as a UTF-8 string.
///
/// Non-UTF-8 bytes are replaced with the Unicode replacement character.
///
/// # Errors
/// Returns an error if the file cannot be opened or read.
pub async fn preview_local_file(path: &str) -> anyhow::Result<String> {
    let mut file = tokio::fs::File::open(path)
        .await
        .context("open local file for preview")?;
    let mut buf = vec![0u8; 4_096];
    let n = file
        .read(&mut buf)
        .await
        .context("read local preview bytes")?;
    buf.truncate(n);
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_search_command_carries_user_text_as_arguments_only() {
        let cmd = find_command("/data/proj'; rm -rf /", "na`me $HOME", 200);
        // The script body is fixed text; the user's values only ever appear
        // quoted as positional arguments.
        assert!(cmd.starts_with("sh -c '"), "{cmd}");
        assert!(cmd.contains("sh '/data/proj'\\''; rm -rf /'"), "{cmd}");
        assert!(cmd.contains("'na`me $HOME'"), "{cmd}");
        assert!(cmd.ends_with(" 200"), "{cmd}");
        // The script addresses them as $1/$2, never inline.
        assert!(cmd.contains("iname \"*$2*\""), "{cmd}");
    }

    #[test]
    fn find_output_parses_into_hits_under_the_root() {
        let hits = parse_find(
            "f ./logs/app.log\nd ./src/deep/nested dir\nd .\nf ./plain.txt\ngarbage\n",
            "/data",
        );
        assert_eq!(
            hits,
            vec![
                SearchHit {
                    name: "app.log".into(),
                    path: "/data/logs/app.log".into(),
                    is_dir: false
                },
                SearchHit {
                    name: "nested dir".into(),
                    path: "/data/src/deep/nested dir".into(),
                    is_dir: true
                },
                SearchHit {
                    name: "plain.txt".into(),
                    path: "/data/plain.txt".into(),
                    is_dir: false
                },
            ]
        );
        // A root with a trailing slash does not double it.
        assert_eq!(parse_find("f ./a", "/x/")[0].path, "/x/a");
    }

    use super::*;

    #[test]
    fn drive_roots_follow_the_mask() {
        assert_eq!(drive_roots(0b1100), ["C:\\", "D:\\"]);
        assert_eq!(drive_roots(1 | 1 << 25), ["A:\\", "Z:\\"]);
        assert!(drive_roots(0).is_empty());
    }

    mod preamble {
        use super::super::*;
        use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

        /// A server's version packet: length (9 = header 4 + type 1 + version 4),
        /// type SSH_FXP_VERSION (2), version 3.
        fn version_packet() -> Vec<u8> {
            let mut p = Vec::new();
            p.extend_from_slice(&9u32.to_be_bytes());
            p.push(2);
            p.extend_from_slice(&3u32.to_be_bytes());
            p
        }

        async fn read_all(mut s: PreambleSkipped<DuplexStream>) -> Vec<u8> {
            let mut out = Vec::new();
            s.read_to_end(&mut out).await.expect("read");
            out
        }

        #[tokio::test]
        async fn drops_a_printed_line_ahead_of_the_protocol() {
            // The exact line a security hook prints into every session on an
            // affected host, captured in the wild.
            let (mut server, client) = tokio::io::duplex(4096);
            server
                .write_all(b"cannot read config: no config set, run 'hh init'\r\n")
                .await
                .unwrap();
            server.write_all(&version_packet()).await.unwrap();
            drop(server);

            let out = read_all(PreambleSkipped::new(client)).await;
            assert_eq!(out, version_packet());
        }

        #[tokio::test]
        async fn clean_stream_passes_through_byte_for_byte() {
            let (mut server, client) = tokio::io::duplex(4096);
            server.write_all(&version_packet()).await.unwrap();
            drop(server);

            let out = read_all(PreambleSkipped::new(client)).await;
            assert_eq!(out, version_packet());
        }

        #[tokio::test]
        async fn a_header_split_across_reads_is_still_found() {
            let (mut server, client) = tokio::io::duplex(4096);
            server.write_all(b"noise: more noise\n").await.unwrap();
            let packet = version_packet();
            // Feed the packet one byte at a time, as a slow path might.
            for b in &packet {
                server.write_all(&[*b]).await.unwrap();
            }
            drop(server);

            let out = read_all(PreambleSkipped::new(client)).await;
            assert_eq!(out, packet);
        }

        #[tokio::test]
        async fn endless_junk_is_passed_through_unchanged() {
            // Beyond the scan cap the wrapper stops guessing: the handshake
            // then fails exactly as it would have, with the server's bytes.
            let (mut server, client) = tokio::io::duplex(16 * 1024);
            let junk = vec![b'x'; MAX_PREAMBLE + 100];
            server.write_all(&junk).await.unwrap();
            drop(server);

            let out = read_all(PreambleSkipped::new(client)).await;
            assert_eq!(out.len(), junk.len());
            assert!(out.iter().all(|&b| b == b'x'));
        }

        #[tokio::test]
        async fn writes_reach_the_server_verbatim() {
            let (mut server, client) = tokio::io::duplex(4096);
            let mut wrapped = PreambleSkipped::new(client);
            wrapped.write_all(b"client speaks first").await.unwrap();
            wrapped.flush().await.unwrap();
            drop(wrapped);

            let mut seen = Vec::new();
            server.read_to_end(&mut seen).await.unwrap();
            assert_eq!(seen, b"client speaks first");
        }
    }

    fn no_cancel(cancels: &Cancels) -> Cancel<'_> {
        Cancel { cancels, sent: 0 }
    }

    fn attrs(permissions: u32, size: u64) -> FileAttributes {
        FileAttributes {
            permissions: Some(permissions),
            size: Some(size),
            ..FileAttributes::empty()
        }
    }

    #[tokio::test]
    async fn local_listing_carries_modification_time() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::write(dir.path().join("a.txt"), b"hello").expect("write scratch file");

        let entries = list_local_dir(&dir.path().to_string_lossy())
            .await
            .expect("list scratch dir");
        let file = entries
            .iter()
            .find(|e| e.name == "a.txt")
            .expect("file listed");
        assert_eq!(file.size, 5);
        assert!(!file.is_dir);
        assert!(file.modified.is_some_and(|t| t > 0));
        let parent = entries.first().expect("parent entry");
        assert_eq!(parent.name, "..");
        assert!(parent.modified.is_none());
    }

    #[tokio::test]
    async fn the_local_plan_maps_files_and_folders_and_reports_the_rest() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path();
        std::fs::create_dir_all(dir.join("sub").join("deep")).expect("create scratch tree");
        std::fs::write(dir.join("a.txt"), b"abc").expect("write scratch file");
        std::fs::write(dir.join("sub").join("deep").join("b.bin"), b"hello")
            .expect("write scratch file");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir, dir.join("sub").join("loop")).expect("symlink");
            std::os::unix::net::UnixListener::bind(dir.join("sock")).expect("socket");
        }

        let cancels = Cancels::default();
        let mut skipped = Skipped::default();
        let root = dir.to_str().expect("utf-8 temp dir");
        let plan = plan_local_tree(
            root,
            Some(0o750),
            "/srv/up",
            &no_cancel(&cancels),
            &mut skipped,
        )
        .await
        .expect("plan tree");
        assert_eq!(plan.dirs[0].dst, "/srv/up");
        assert_eq!(plan.dirs[0].mode, Some(0o750));
        let mut dirs: Vec<_> = plan.dirs.iter().map(|d| d.dst.as_str()).collect();
        dirs.sort();
        assert_eq!(dirs, ["/srv/up", "/srv/up/sub", "/srv/up/sub/deep"]);
        // Parents come before their children, so creating in order never fails.
        let sub = plan.dirs.iter().position(|d| d.dst == "/srv/up/sub");
        let deep = plan.dirs.iter().position(|d| d.dst == "/srv/up/sub/deep");
        assert!(sub < deep);
        let mut files: Vec<_> = plan
            .files
            .iter()
            .map(|f| (f.dst.as_str(), f.size, f.mode.is_some()))
            .collect();
        files.sort();
        let moded = cfg!(unix);
        assert_eq!(
            files,
            [
                ("/srv/up/a.txt", 3, moded),
                ("/srv/up/sub/deep/b.bin", 5, moded)
            ]
        );
        assert_eq!(plan.total(), 8);
        // The link back up and the socket are left out, and said so.
        assert_eq!(skipped.count, if cfg!(unix) { 2 } else { 0 });
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_local_name_that_is_not_utf8_is_reported_not_fatal() {
        use std::os::unix::ffi::OsStrExt;
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("ok.txt"), b"ok").expect("write");
        let bad = std::ffi::OsStr::from_bytes(b"bad\xff.txt");
        std::fs::write(tmp.path().join(bad), b"bad").expect("write");

        let cancels = Cancels::default();
        let mut skipped = Skipped::default();
        let root = tmp.path().to_str().expect("utf-8 temp dir");
        let plan = plan_local_tree(root, None, "/up", &no_cancel(&cancels), &mut skipped)
            .await
            .expect("plan tree");
        assert_eq!(plan.files.len(), 1);
        assert_eq!(plan.files[0].dst, "/up/ok.txt");
        let err = skipped.into_result().expect_err("the bad name is reported");
        assert!(
            err.to_string().ends_with("': name is not valid UTF-8"),
            "{err}"
        );
    }

    /// A remote file system: folder -> listing. A folder not in it cannot be read.
    fn fake_server(
        tree: Vec<(&'static str, Vec<(&'static str, FileAttributes)>)>,
    ) -> impl FnMut(String) -> std::future::Ready<anyhow::Result<Vec<(String, FileAttributes)>>>
    {
        move |dir| {
            let listing = tree
                .iter()
                .find(|(path, _)| *path == dir)
                .map(|(_, entries)| {
                    entries
                        .iter()
                        .map(|(name, attrs)| (name.to_string(), attrs.clone()))
                        .collect()
                });
            std::future::ready(listing.ok_or_else(|| anyhow::anyhow!("Permission denied")))
        }
    }

    #[tokio::test]
    async fn the_remote_plan_maps_a_tree_and_reports_what_it_leaves_out() {
        let server = fake_server(vec![
            (
                "/srv/app",
                vec![
                    ("run.sh", attrs(0o100_755, 3)),
                    ("conf", attrs(0o40_700, 0)),
                    ("current", attrs(0o120_777, 0)),
                    ("fifo", attrs(0o10_644, 0)),
                    ("a/b", attrs(0o100_644, 1)),
                ],
            ),
            (
                "/srv/app/conf",
                vec![
                    ("app.toml", attrs(0o100_600, 5)),
                    ("locked", attrs(0o40_000, 0)),
                ],
            ),
        ]);
        let dst = Path::new("dl").join("app");
        let cancels = Cancels::default();
        let mut skipped = Skipped::default();
        let plan = plan_remote_tree(
            server,
            "/srv/app",
            Some(0o755),
            &dst.to_string_lossy(),
            |dst, name| join_local(Path::new(dst), name).map(|p| p.to_string_lossy().into_owned()),
            &no_cancel(&cancels),
            &mut skipped,
        )
        .await
        .expect("plan tree");

        let local = |rel: &[&str]| {
            rel.iter()
                .fold(dst.clone(), |p, part| p.join(part))
                .to_string_lossy()
                .into_owned()
        };
        let dirs: Vec<_> = plan.dirs.iter().map(|d| (d.dst.clone(), d.mode)).collect();
        assert_eq!(
            dirs,
            [(local(&[]), Some(0o755)), (local(&["conf"]), Some(0o700))]
        );
        assert_eq!(
            plan.files,
            [
                Planned {
                    src: "/srv/app/run.sh".into(),
                    dst: local(&["run.sh"]),
                    size: 3,
                    mode: Some(0o755),
                },
                Planned {
                    src: "/srv/app/conf/app.toml".into(),
                    dst: local(&["conf", "app.toml"]),
                    size: 5,
                    mode: Some(0o600),
                },
            ]
        );
        // The symlink, the FIFO, the name with a separator and the unreadable folder:
        // left out, counted, and the first one named.
        assert_eq!(skipped.count, 4);
        let err = skipped.into_result().expect_err("skips are reported");
        assert_eq!(
            err.to_string(),
            "4 items skipped or failed, first '/srv/app/current': symbolic link, not followed"
        );
    }

    #[test]
    fn sizes_a_server_makes_up_do_not_overflow_the_total() {
        let file = |size| Planned {
            src: String::new(),
            dst: String::new(),
            size,
            mode: None,
        };
        let plan = TreePlan {
            dirs: Vec::new(),
            files: vec![file(u64::MAX), file(2)],
        };
        assert_eq!(plan.total(), u64::MAX);
    }

    #[tokio::test]
    async fn the_remote_plan_stops_at_the_depth_cap() {
        // A server that makes up one more folder at every level.
        let server = |_dir: String| {
            std::future::ready(anyhow::Ok(vec![("d".to_string(), attrs(0o40_755, 0))]))
        };
        let cancels = Cancels::default();
        let mut skipped = Skipped::default();
        let plan = plan_remote_tree(
            server,
            "/x",
            None,
            "dl",
            |dst, name| join_local(Path::new(dst), name).map(|p| p.to_string_lossy().into_owned()),
            &no_cancel(&cancels),
            &mut skipped,
        )
        .await
        .expect("plan tree");
        assert_eq!(plan.dirs.len(), MAX_DEPTH + 1);
        let err = skipped.into_result().expect_err("the cut is reported");
        assert!(err
            .to_string()
            .starts_with("1 item skipped or failed, first '/x/d/d/"));
        assert!(err.to_string().ends_with("/d': nested too deep"), "{err}");
    }

    #[tokio::test]
    async fn planning_stops_at_the_next_folder_once_cancelled() {
        let cancels = Cancels::default();
        let server = |_dir: String| {
            cancels.bump();
            std::future::ready(anyhow::Ok(vec![("d".to_string(), attrs(0o40_755, 0))]))
        };
        let mut skipped = Skipped::default();
        let err = plan_remote_tree(
            server,
            "/x",
            None,
            "dl",
            |dst, name| join_local(Path::new(dst), name).map(|p| p.to_string_lossy().into_owned()),
            &no_cancel(&cancels),
            &mut skipped,
        )
        .await
        .expect_err("cancelled");
        assert!(err.is::<Cancelled>());
        assert_eq!(cancels.count(), 1, "one folder read, no more");
    }

    #[tokio::test]
    async fn a_cancel_stops_a_listing_that_never_ends() {
        let cancels = Cancels::default();
        // A server that keeps the first listing going.
        let server =
            |_dir: String| std::future::pending::<anyhow::Result<Vec<(String, FileAttributes)>>>();
        let cancel = no_cancel(&cancels);
        let mut skipped = Skipped::default();
        let plan = plan_remote_tree(
            server,
            "/x",
            None,
            "dl",
            |dst, name| Some(join_remote(dst, name)),
            &cancel,
            &mut skipped,
        );
        let press_cancel = async {
            cancels.bump();
            std::future::pending::<()>().await
        };
        let stopped = time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                biased;
                result = plan => result,
                () = press_cancel => unreachable!("never ends"),
            }
        })
        .await
        .expect("planning stopped");
        assert!(stopped.expect_err("cancelled").is::<Cancelled>());
    }

    #[test]
    fn skips_are_counted_and_the_first_reason_kept_whole() {
        assert!(Skipped::default().into_result().is_ok());

        let mut skipped = Skipped::default();
        let cause = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let err = anyhow::Error::from(cause).context("open remote file for download");
        skipped.add("/srv/a", format_args!("{err:#}"));
        let one = format!(
            "1 item skipped or failed, first '/srv/a': open remote file for download: {}",
            std::io::Error::from(std::io::ErrorKind::PermissionDenied)
        );
        let mut again = Skipped::default();
        again.add("/srv/a", format_args!("{err:#}"));
        assert_eq!(again.into_result().expect_err("one").to_string(), one);

        skipped.add("/srv/b", "symbolic link, not followed");
        assert_eq!(
            skipped.into_result().expect_err("two").to_string(),
            one.replacen("1 item", "2 items", 1)
        );
    }

    #[test]
    fn a_cancel_stops_what_was_sent_before_it_and_a_closed_manager_stops_all() {
        let (cmd_tx, mut cmd_rx) = mpsc::channel(8);
        let manager = SftpManager {
            cmd_tx,
            cancels: Arc::default(),
            ssh: None,
        };
        let cancels = Arc::clone(&manager.cancels);
        let cancelled = |sent| {
            Cancel {
                cancels: &cancels,
                sent,
            }
            .check()
            .is_err_and(|e| e.is::<Cancelled>())
        };

        manager.send(SftpCommand::ListDir("/before".into()));
        manager.cancel();
        manager.send(SftpCommand::ListDir("/after".into()));
        let (before, _) = cmd_rx.try_recv().expect("queued");
        let (after, _) = cmd_rx.try_recv().expect("queued");
        assert!(cancelled(before));
        assert!(!cancelled(after));

        manager.disconnect();
        assert!(cancelled(after));
        assert!(matches!(
            cmd_rx.try_recv(),
            Ok((_, SftpCommand::Disconnect))
        ));
    }

    /// Hands out `data` in one read and cancels the transfer as it does.
    struct CancellingReader<'a> {
        data: &'a [u8],
        cancels: &'a Cancels,
    }

    impl AsyncRead for CancellingReader<'_> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            let n = self.data.len().min(buf.remaining());
            buf.put_slice(&self.data[..n]);
            self.data = &self.data[n..];
            self.cancels.bump();
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn a_cancelled_download_removes_the_part_it_wrote() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let local = tmp.path().join("part.bin");
        let cancels = Cancels::default();
        let (tx, _rx) = mpsc::channel(8);
        let mut progress = Progress::start(1, 100, &tx).await;
        let source = CancellingReader {
            data: b"the first chunk of many",
            cancels: &cancels,
        };

        let local_str = local.to_str().expect("utf-8 temp dir");
        let err = write_local(source, local_str, None, &mut progress, &no_cancel(&cancels))
            .await
            .expect_err("cancelled");
        assert!(err.is::<Cancelled>());
        assert_eq!(progress.done, 23, "the chunk was written before the cancel");
        assert!(!local.exists(), "the partial file is gone");
    }

    #[tokio::test]
    async fn a_cancel_before_the_first_byte_leaves_the_local_file_alone() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let local = tmp.path().join("keep.txt");
        std::fs::write(&local, "the user's own").expect("write");
        let cancels = Cancels::default();
        let cancel = no_cancel(&cancels);
        cancels.bump();
        let (tx, _rx) = mpsc::channel(8);
        let mut progress = Progress::start(1, 100, &tx).await;

        let local_str = local.to_str().expect("utf-8 temp dir");
        let err = write_local(&b"new"[..], local_str, None, &mut progress, &cancel)
            .await
            .expect_err("cancelled");
        assert!(err.is::<Cancelled>());
        assert_eq!(
            std::fs::read(&local).expect("still there"),
            b"the user's own"
        );
    }

    /// Hands out `data` once, then stalls like a server that stopped answering, or
    /// fails like a dropped connection.
    struct StoppingReader<'a> {
        data: &'a [u8],
        fail: bool,
    }

    impl AsyncRead for StoppingReader<'_> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            buf: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            if self.data.is_empty() {
                return if self.fail {
                    std::task::Poll::Ready(Err(std::io::ErrorKind::ConnectionReset.into()))
                } else {
                    std::task::Poll::Pending
                };
            }
            let n = self.data.len().min(buf.remaining());
            buf.put_slice(&self.data[..n]);
            self.data = &self.data[n..];
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn a_cancel_stops_a_download_the_server_stalled() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let local = tmp.path().join("stalled.bin");
        let cancels = Cancels::default();
        let cancel = no_cancel(&cancels);
        let (tx, _rx) = mpsc::channel(8);
        let mut progress = Progress::start(1, 100, &tx).await;
        let source = StoppingReader {
            data: b"a first chunk",
            fail: false,
        };

        let local_str = local.to_str().expect("utf-8 temp dir");
        let copy = write_local(source, local_str, None, &mut progress, &cancel);
        let press_cancel = async {
            time::sleep(Duration::from_millis(50)).await;
            cancels.bump();
            std::future::pending::<()>().await
        };
        let err = time::timeout(Duration::from_secs(5), async {
            tokio::select! {
                biased;
                result = copy => result,
                () = press_cancel => unreachable!("never ends"),
            }
        })
        .await
        .expect("the cancel did not wait for the server")
        .expect_err("cancelled");
        assert!(err.is::<Cancelled>());
        assert!(!local.exists(), "the partial file is gone");
    }

    #[tokio::test]
    async fn a_download_that_breaks_off_leaves_no_partial_file() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let local = tmp.path().join("cut.bin");
        let cancels = Cancels::default();
        let (tx, _rx) = mpsc::channel(8);
        let mut progress = Progress::start(1, 100, &tx).await;
        let source = StoppingReader {
            data: b"a first chunk",
            fail: true,
        };

        let local_str = local.to_str().expect("utf-8 temp dir");
        let err = write_local(source, local_str, None, &mut progress, &no_cancel(&cancels))
            .await
            .expect_err("broke off");
        assert!(!err.is::<Cancelled>());
        assert!(!local.exists(), "no cut-off file passes for the whole one");
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).expect("stat").permissions().mode() & 0o777
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_download_keeps_the_source_mode() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let cancels = Cancels::default();
        let (tx, _rx) = mpsc::channel(8);
        let mut progress = Progress::start(1, 10, &tx).await;

        let script = tmp.path().join("run.sh");
        let script_str = script.to_str().expect("utf-8 temp dir");
        write_local(
            &b"#!/bin/sh\n"[..],
            script_str,
            Some(0o755),
            &mut progress,
            &no_cancel(&cancels),
        )
        .await
        .expect("written");
        assert_eq!(std::fs::read(&script).expect("read"), b"#!/bin/sh\n");
        // The umask may take group and other bits, never the owner's.
        assert_eq!(mode_of(&script) & 0o700, 0o700);

        // A read-only folder still gets the owner's access, to be filled.
        let dir = tmp.path().join("ro");
        create_local_dir(dir.to_str().expect("utf-8"), Some(0o500))
            .await
            .expect("created");
        assert_eq!(mode_of(&dir) & 0o700, 0o700);
        // An existing folder is merged into.
        create_local_dir(dir.to_str().expect("utf-8"), Some(0o755))
            .await
            .expect("merged");
    }

    /// An SFTP session on this machine's own files through OpenSSH's sftp-server, run
    /// with `args`, where one is installed.
    #[cfg(unix)]
    async fn local_sftp(args: &[&str]) -> Option<russh_sftp::client::SftpSession> {
        let server = [
            "/usr/lib/openssh/sftp-server",
            "/usr/libexec/openssh/sftp-server",
            "/usr/libexec/sftp-server",
        ]
        .into_iter()
        .find(|path| Path::new(path).exists())?;
        let mut child = tokio::process::Command::new(server)
            .args(args)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .ok()?;
        // The server exits once the session drops its end of the pipes.
        let pipes = tokio::io::join(child.stdout.take()?, child.stdin.take()?);
        russh_sftp::client::SftpSession::new(pipes).await.ok()
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_whole_read_carries_a_local_file_and_its_facts() {
        let Some(sftp) = local_sftp(&[]).await else {
            eprintln!("no sftp-server on this machine; skipped");
            return;
        };
        let tmp = tempfile::tempdir().expect("tempdir");
        let file = tmp.path().join("app.conf");
        std::fs::write(&file, "one\ntwo\n").expect("write");
        let file = file.to_str().expect("utf-8 temp dir");

        let read = read_whole_from(&sftp, file).await.expect("read");
        assert_eq!(read.bytes, b"one\ntwo\n");
        assert!(!read.binary);
        assert_eq!(read.size, 8);
        assert!(read.modified.is_some());

        // A directory is refused, not read.
        let dir = tmp.path().to_str().expect("utf-8 temp dir");
        assert!(read_whole_from(&sftp, dir).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_folder_round_trips_through_sftp_with_its_modes_and_skips_reported() {
        use std::os::unix::fs::PermissionsExt;
        let Some(sftp) = local_sftp(&[]).await else {
            eprintln!("no sftp-server on this machine; skipped");
            return;
        };
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = |rel: &str| tmp.path().join(rel);
        let str_of = |p: &Path| p.to_str().expect("utf-8 temp dir").to_string();
        let set_mode = |p: PathBuf, mode| {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).expect("chmod")
        };
        std::fs::create_dir_all(path("src/private")).expect("mkdir");
        std::fs::write(path("src/run.sh"), "#!/bin/sh\n").expect("write");
        set_mode(path("src/run.sh"), 0o755);
        std::fs::write(path("src/private/data.bin"), vec![7u8; 200_000]).expect("write");
        set_mode(path("src/private"), 0o700);
        std::os::unix::fs::symlink(path("src/run.sh"), path("src/link")).expect("symlink");

        let cancels = Cancels::default();
        let (tx, mut rx) = mpsc::channel(64);
        let err = do_upload(
            &str_of(&path("src")),
            &sftp,
            &str_of(&path("up")),
            1,
            &tx,
            &no_cancel(&cancels),
        )
        .await
        .expect_err("the link is reported");
        let link = str_of(&path("src/link"));
        assert_eq!(
            err.to_string(),
            format!("1 item skipped or failed, first '{link}': symbolic link, not followed")
        );
        assert_eq!(
            std::fs::read(path("up/private/data.bin"))
                .expect("read")
                .len(),
            200_000
        );
        assert!(!path("up/link").exists());
        assert_eq!(
            mode_of(&path("up/run.sh")) & 0o700,
            0o700,
            "still executable"
        );
        assert_eq!(mode_of(&path("up/private")), 0o700, "still private");
        // The first tick (nothing done yet) marks the end of planning.
        assert!(matches!(
            rx.try_recv(),
            Ok(CoreEvent::FileTransferProgress(1, 0, 200_010))
        ));

        // Back down, into a folder that already holds one of the files.
        std::fs::create_dir_all(path("down")).expect("mkdir");
        std::fs::write(path("down/run.sh"), "old").expect("write");
        do_download(
            &sftp,
            &str_of(&path("up")),
            &str_of(&path("down")),
            2,
            &tx,
            &no_cancel(&cancels),
        )
        .await
        .expect("downloaded");
        assert_eq!(
            std::fs::read(path("down/run.sh")).expect("read"),
            b"#!/bin/sh\n"
        );
        assert_eq!(
            std::fs::read(path("down/private/data.bin"))
                .expect("read")
                .len(),
            200_000
        );
        assert_eq!(mode_of(&path("down/private")), 0o700);

        // An unreadable folder is reported with the server's reason; the rest still
        // arrives. Root reads it anyway, so only a plain user can check this.
        set_mode(path("up/private"), 0o000);
        let readable = std::fs::read_dir(path("up/private")).is_ok();
        let result = do_download(
            &sftp,
            &str_of(&path("up")),
            &str_of(&path("again")),
            3,
            &tx,
            &no_cancel(&cancels),
        )
        .await;
        set_mode(path("up/private"), 0o700);
        if !readable {
            let err = result.expect_err("the folder is reported");
            let private = str_of(&path("up/private"));
            assert!(
                err.to_string().starts_with(&format!(
                    "1 item skipped or failed, first '{private}': read remote dir: Permission denied"
                )),
                "{err}"
            );
            assert!(path("again/run.sh").exists());
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_relay_copies_files_and_folders_between_two_servers() {
        use std::os::unix::fs::PermissionsExt;
        let (Some(src_sftp), Some(dst_sftp)) = (local_sftp(&[]).await, local_sftp(&[]).await)
        else {
            eprintln!("no sftp-server on this machine; skipped");
            return;
        };
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = |rel: &str| tmp.path().join(rel);
        let str_of = |p: &Path| p.to_str().expect("utf-8 temp dir").to_string();
        std::fs::create_dir_all(path("src/private")).expect("mkdir");
        std::fs::write(path("src/run.sh"), "#!/bin/sh\n").expect("write");
        std::fs::set_permissions(path("src/run.sh"), std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
        std::fs::write(path("src/private/data.bin"), vec![7u8; 200_000]).expect("write");
        std::os::unix::fs::symlink(path("src/run.sh"), path("src/link")).expect("symlink");

        let cancels = Cancels::default();
        let (tx, mut rx) = mpsc::channel(64);
        let err = do_relay_copy(
            &src_sftp,
            &dst_sftp,
            &str_of(&path("src")),
            &str_of(&path("sent")),
            1,
            &tx,
            &no_cancel(&cancels),
        )
        .await
        .expect_err("the link is reported");
        let link = str_of(&path("src/link"));
        assert_eq!(
            err.to_string(),
            format!("1 item skipped or failed, first '{link}': symbolic link, not followed")
        );
        assert_eq!(
            std::fs::read(path("sent/run.sh")).expect("read"),
            b"#!/bin/sh\n"
        );
        assert_eq!(
            std::fs::read(path("sent/private/data.bin"))
                .expect("read")
                .len(),
            200_000
        );
        assert!(!path("sent/link").exists());
        assert_eq!(
            mode_of(&path("sent/run.sh")) & 0o700,
            0o700,
            "still executable"
        );
        // The first tick (nothing done yet) marks the end of planning.
        assert!(matches!(
            rx.try_recv(),
            Ok(CoreEvent::FileTransferProgress(1, 0, 200_010))
        ));
        while rx.try_recv().is_ok() {}

        // A single file lands as the destination directory's own child, and an
        // existing file of that name is replaced.
        std::fs::write(path("sent/run.sh"), "old").expect("write");
        do_relay_copy(
            &src_sftp,
            &dst_sftp,
            &str_of(&path("src/run.sh")),
            &str_of(&path("sent")),
            2,
            &tx,
            &no_cancel(&cancels),
        )
        .await
        .expect("relayed");
        assert_eq!(
            std::fs::read(path("sent/run.sh")).expect("read"),
            b"#!/bin/sh\n"
        );
        assert!(matches!(
            rx.try_recv(),
            Ok(CoreEvent::FileTransferProgress(2, 0, 10))
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancelled_relay_leaves_nothing_behind() {
        let (Some(src_sftp), Some(dst_sftp)) = (local_sftp(&[]).await, local_sftp(&[]).await)
        else {
            eprintln!("no sftp-server on this machine; skipped");
            return;
        };
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("one.bin"), vec![1u8; 4_096]).expect("write");
        let cancels = Cancels::default();
        let cancel = no_cancel(&cancels);
        cancels.bump();
        let (tx, _rx) = mpsc::channel(8);
        let src = tmp.path().join("one.bin");
        let gone = tmp.path().join("gone");
        let err = do_relay_copy(
            &src_sftp,
            &dst_sftp,
            src.to_str().expect("utf-8 temp dir"),
            gone.to_str().expect("utf-8 temp dir"),
            1,
            &tx,
            &cancel,
        )
        .await
        .expect_err("cancelled before it began");
        assert!(err.is::<Cancelled>());
        assert!(!gone.exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_range_read_pages_a_file_and_flags_binary() {
        let Some(sftp) = local_sftp(&[]).await else {
            eprintln!("no sftp-server on this machine; skipped");
            return;
        };
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = |rel: &str| tmp.path().join(rel);
        let str_of = |p: &Path| p.to_str().expect("utf-8 temp dir").to_string();
        let text = "0123456789abcdef".repeat(64);
        std::fs::write(path("text.txt"), &text).expect("write");
        std::fs::write(path("bin.dat"), b"ab\0cd").expect("write");

        // A middle page: the bytes at the offset, size reported, not at the end.
        let page = do_read_range(&sftp, &str_of(&path("text.txt")), 256, 100)
            .await
            .expect("read");
        assert_eq!(page.size, 1024);
        assert!(!page.eof);
        assert!(!page.binary);
        assert_eq!(page.data, &text[256..356]);

        // The last page comes back short and flags the end.
        let last = do_read_range(&sftp, &str_of(&path("text.txt")), 1000, 100)
            .await
            .expect("read");
        assert!(last.eof);
        assert_eq!(last.data.len(), 24);

        // A NUL byte marks the page binary, however it decodes.
        let bin = do_read_range(&sftp, &str_of(&path("bin.dat")), 0, 5)
            .await
            .expect("read");
        assert_eq!(bin.size, 5);
        assert!(bin.eof);
        assert!(bin.binary);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_whole_write_replaces_content_and_keeps_the_mode() {
        use std::os::unix::fs::PermissionsExt;
        let Some(sftp) = local_sftp(&[]).await else {
            eprintln!("no sftp-server on this machine; skipped");
            return;
        };
        let tmp = tempfile::tempdir().expect("tempdir");
        let file = tmp.path().join("edit.conf");
        std::fs::write(&file, "line one\n").expect("write");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("chmod");

        let cancels = Cancels::default();
        let (tx, mut rx) = mpsc::channel(8);
        do_write_whole(
            file.to_str().expect("utf-8 temp dir"),
            "line two\nmore\n".to_string(),
            &sftp,
            7,
            &tx,
            &no_cancel(&cancels),
        )
        .await
        .expect("written");
        assert_eq!(std::fs::read(&file).expect("read"), b"line two\nmore\n");
        // An existing file keeps its mode, owner write still there.
        assert_eq!(mode_of(&file) & 0o700, 0o600);
        // The first tick (nothing done yet) marks the end of planning.
        assert!(matches!(
            rx.try_recv(),
            Ok(CoreEvent::FileTransferProgress(7, 0, 14))
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancelled_upload_removes_the_partial_remote_file() {
        let Some(sftp) = local_sftp(&[]).await else {
            eprintln!("no sftp-server on this machine; skipped");
            return;
        };
        let tmp = tempfile::tempdir().expect("tempdir");
        let src = tmp.path().join("big.bin");
        std::fs::write(&src, vec![1u8; 1_000_000]).expect("write");
        let dst = tmp.path().join("copy.bin");

        // One slot: the upload cannot run more than a chunk ahead of this watcher,
        // which cancels once the first chunk is out.
        let (tx, mut rx) = mpsc::channel(1);
        let cancels = Cancels::default();
        let cancel = no_cancel(&cancels);
        let upload = do_upload(
            src.to_str().expect("utf-8"),
            &sftp,
            dst.to_str().expect("utf-8"),
            1,
            &tx,
            &cancel,
        );
        let watch = async {
            while let Some(CoreEvent::FileTransferProgress(_, done, _)) = rx.recv().await {
                if done > 0 {
                    cancels.bump();
                }
            }
        };
        let result = tokio::select! {
            result = upload => result,
            () = watch => unreachable!("the channel outlives the upload"),
        };
        assert!(result.expect_err("cancelled").is::<Cancelled>());
        assert!(!dst.exists(), "the partial file is gone");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_folder_uploads_to_a_server_that_will_not_set_modes() {
        let Some(sftp) = local_sftp(&["-P", "setstat"]).await else {
            eprintln!("no sftp-server on this machine; skipped");
            return;
        };
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = |rel: &str| tmp.path().join(rel);
        let str_of = |rel: &str| path(rel).to_str().expect("utf-8 temp dir").to_string();
        std::fs::create_dir_all(path("src/a/b")).expect("mkdir");
        std::fs::write(path("src/a/b/f.txt"), "hello").expect("write");

        let cancels = Cancels::default();
        let cancel = no_cancel(&cancels);
        let (tx, _rx) = mpsc::channel(64);
        do_upload(&str_of("src"), &sftp, &str_of("up"), 1, &tx, &cancel)
            .await
            .expect("uploaded");
        assert_eq!(std::fs::read(path("up/a/b/f.txt")).expect("read"), b"hello");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_read_only_file_is_replaced_by_the_next_transfer() {
        use std::os::unix::fs::PermissionsExt;
        let Some(sftp) = local_sftp(&[]).await else {
            eprintln!("no sftp-server on this machine; skipped");
            return;
        };
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = |rel: &str| tmp.path().join(rel);
        let str_of = |rel: &str| path(rel).to_str().expect("utf-8 temp dir").to_string();
        std::fs::create_dir(path("src")).expect("mkdir");
        for (file, mode) in [("src/obj", 0o444), ("key", 0o400)] {
            std::fs::write(path(file), file).expect("write");
            std::fs::set_permissions(path(file), std::fs::Permissions::from_mode(mode))
                .expect("chmod");
        }

        let cancels = Cancels::default();
        let cancel = no_cancel(&cancels);
        let (tx, _rx) = mpsc::channel(64);
        for round in 0..2 {
            do_download(&sftp, &str_of("src"), &str_of("tree"), round, &tx, &cancel)
                .await
                .expect("folder downloaded");
            do_download(&sftp, &str_of("key"), &str_of("dl"), round, &tx, &cancel)
                .await
                .expect("file downloaded");
            do_upload(&str_of("key"), &sftp, &str_of("up"), round, &tx, &cancel)
                .await
                .expect("file uploaded");
        }
        // As sftp's get leaves it: the owner may write, nobody else gains anything.
        assert_eq!(mode_of(&path("dl")), 0o600);
        assert_eq!(std::fs::read(path("tree/obj")).expect("read"), b"src/obj");
    }

    #[test]
    fn a_server_name_must_be_one_plain_component() {
        for name in ["report.txt", "..hidden", "with space", "caf\u{e9}.txt"] {
            assert!(is_safe_name(name), "{name:?} should be safe");
        }
        for name in ["", ".", "..", "a/b", "/abs", "dir/", "a\0b"] {
            assert!(!is_safe_name(name), "{name:?} should not be safe");
        }
        assert_eq!(join_remote("/", "x"), "/x");
        assert_eq!(join_remote("/srv", "x"), "/srv/x");
    }

    #[test]
    fn windows_names_refuse_drives_devices_and_trimmed_endings() {
        for name in [
            "C:x",
            "D:",
            "a:b",
            "..\\x",
            "a\\b",
            "CON",
            "aux.c",
            "NUL.tar.gz",
            "Com1",
            "lpt9.txt",
            "COM\u{b9}",
            "CON .txt",
            "a.",
            "a ",
            "a<b",
            "a?b",
            "a\"b",
            "tab\tname",
        ] {
            assert!(
                !is_windows_name(name),
                "{name:?} should be refused on Windows"
            );
        }
        for name in [
            "report.txt",
            "CONFIG",
            "COM10",
            "lpt",
            "aux_c",
            ".hidden",
            "a.b",
            "a b",
        ] {
            assert!(
                is_windows_name(name),
                "{name:?} should be allowed on Windows"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn on_windows_a_server_name_never_leaves_the_destination() {
        let dst = Path::new(r"C:\Users\me\dl");
        for name in [
            "C:x", "D:", "a:b", r"..\x", r"\x", r"\\?\x", "CON", "aux.c", "a.",
        ] {
            assert!(
                join_local(dst, name).is_none(),
                "{name:?} should be refused"
            );
        }
        assert_eq!(join_local(dst, "x.txt"), Some(dst.join("x.txt")));
        // The item itself: the frontends join its listed name onto the destination.
        let download =
            |name: &str| check_download_name(&format!("/srv/{name}"), &format!(r"C:\dl\{name}"));
        for name in ["D:evil", "nul.txt", r"a\b", r"..\x"] {
            assert!(download(name).is_err(), "{name:?} should be refused");
        }
        assert!(download("notes.txt").is_ok());
        // As the terminal app builds it, from the path's last component.
        assert!(check_download_name(r"/srv/a\b", r"C:\dl\b").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn on_unix_backslashes_colons_and_device_names_are_plain() {
        let dst = Path::new("/home/me/dl");
        for name in ["a\\b", "..\\x", "C:x", "a:b", "CON", "a."] {
            assert_eq!(join_local(dst, name), Some(dst.join(name)), "{name:?}");
        }
        for name in ["..", "a/b", ""] {
            assert!(
                join_local(dst, name).is_none(),
                "{name:?} should be refused"
            );
        }
        assert!(check_download_name("/srv/a\\b", "/home/me/dl/a\\b").is_ok());
        assert!(check_download_name("/srv/C:x", "/home/me/dl/C:x").is_ok());
        assert!(check_download_name("/", "/home/me/dl/x").is_err());
        assert!(check_download_name("/srv/x", "/").is_err());
    }

    #[test]
    fn check_paths_rejects_parent_dirs_and_nulls() {
        assert!(check_paths("/tmp/a", "/srv/a").is_ok());
        assert!(check_paths("/tmp/../etc/a", "/srv/a").is_err());
        assert!(check_paths("/tmp/a", "/srv/a\0").is_err());
    }

    #[test]
    fn unix_secs_handles_times_before_the_epoch() {
        let before = std::time::UNIX_EPOCH - Duration::from_secs(10);
        assert_eq!(unix_secs(Ok(before)), Some(-10));
        assert_eq!(unix_secs(Ok(std::time::UNIX_EPOCH)), Some(0));
        assert_eq!(unix_secs(Err(std::io::Error::other("no"))), None);
    }

    #[cfg(windows)]
    #[test]
    fn the_system_drive_is_a_root() {
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        assert!(local_roots().contains(&format!("{}\\", system.to_uppercase())));
    }
}
