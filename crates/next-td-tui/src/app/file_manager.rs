//! File Manager screen state and the `App` methods that drive local/remote
//! directory navigation and SFTP transfers.

use std::collections::HashSet;

use super::*;
use next_td_core::diff::{
    self, AlignedRow, BlockDecision, DiffKind, DiffOutcome, DiffSideSpec, DiffSides,
};
use next_td_core::ssh::identity;
use next_td_core::ssh::password::Prompter;
use next_td_core::ssh::sftp::{self, FileEntry, SftpCommand, SftpManager};

// ---------------------------------------------------------------------------
// File Manager state (ViewState-only)
// ---------------------------------------------------------------------------

/// Which of the two file panels is currently focused.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FmPanel {
    /// Left panel — local filesystem.
    #[default]
    Local,
    /// Right panel — remote filesystem (SFTP).
    Remote,
}

/// Items held in the copy clipboard.
#[derive(Debug, Clone)]
pub struct FmClipboard {
    /// Absolute paths of the copied items.
    pub paths: Vec<String>,
    /// Which panel the items were copied from.
    pub source_panel: FmPanel,
}

/// UI state for a single file panel (local or remote).
#[derive(Debug, Default)]
pub struct FilePanelView {
    /// Current working directory being displayed.
    pub cwd: String,
    /// Unfiltered entries as returned by the last listing. Used to re-derive
    /// `entries` when the user toggles hidden-file visibility, without
    /// re-fetching from the filesystem or SFTP server.
    pub raw_entries: Vec<FileEntry>,
    /// Visible entries after applying the hidden-files filter. The render
    /// code, cursor, and scroll all operate on this list.
    pub entries: Vec<FileEntry>,
    /// Absolute cursor index into `entries`.
    pub cursor: usize,
    /// Index of the first visible row (for scrolling).
    /// Uses [`std::cell::Cell`] so the render function can persist the computed
    /// scroll position through a shared `&FilePanelView` reference.
    pub scroll: std::cell::Cell<usize>,
    /// Set of `entry.path` values that are Space-marked.
    pub marked: HashSet<String>,
    /// When set, the next listing for this panel will position the cursor on
    /// the entry whose `path` matches this value, then clear it. Used to
    /// remember the directory the user just left so navigating back places
    /// the cursor on the child entry (matching the behaviour of `ranger`,
    /// `lf`, `nnn`, `vifm`).
    pub pending_focus_path: Option<String>,
    /// When `false` (the default), entries whose name starts with `.` are
    /// hidden. The synthetic `..` parent entry is always shown. Toggled with
    /// the `.` key on the file panel.
    pub show_hidden: bool,
}

impl FilePanelView {
    /// Returns a reference to the entry under the cursor, if any.
    pub fn cursor_entry(&self) -> Option<&FileEntry> {
        self.entries.get(self.cursor)
    }

    /// Returns the paths to operate on: all marked entries, or the cursor entry
    /// if nothing is marked.
    pub fn marked_or_cursor_paths(&self) -> Vec<String> {
        if !self.marked.is_empty() {
            self.marked.iter().cloned().collect()
        } else if let Some(e) = self.cursor_entry() {
            if e.name != ".." {
                vec![e.path.clone()]
            } else {
                vec![]
            }
        } else {
            vec![]
        }
    }

    /// Move cursor down by one row, staying in bounds.
    pub fn select_next(&mut self) {
        if !self.entries.is_empty() {
            self.cursor = (self.cursor + 1).min(self.entries.len() - 1);
        }
    }

    /// Move cursor up by one row, staying in bounds.
    pub fn select_prev(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    /// Rebuilds `entries` from `raw_entries` according to `show_hidden`.
    /// The cursor is preserved by path — if the entry under the cursor is
    /// still visible it stays put, otherwise the cursor falls back to 0.
    /// `..` is always considered visible (it is the parent entry, not a
    /// user-visible hidden file).
    pub fn apply_hidden_filter(&mut self) {
        let prev_path = self.entries.get(self.cursor).map(|e| e.path.clone());
        self.entries = self
            .raw_entries
            .iter()
            .filter(|e| self.show_hidden || e.name == ".." || !e.name.starts_with('.'))
            .cloned()
            .collect();
        self.cursor = prev_path
            .and_then(|p| self.entries.iter().position(|e| e.path == p))
            .unwrap_or(0);
        // Drop marks on entries that are no longer visible so a hidden file
        // can't be silently included in a later delete/copy.
        let visible = &self.entries;
        self.marked.retain(|p| visible.iter().any(|e| &e.path == p));
    }

    /// Applies a fresh directory listing: stores `raw`, derives the visible
    /// `entries` via the hidden-files filter, then positions the cursor on
    /// `pending_focus_path` (the entry just left) if it is still visible.
    /// Scroll and marks are reset. The cursor is set *after* filtering so the
    /// filter cannot reset it. Both the core-event handlers and the tests go
    /// through this method, so they exercise the same code path.
    pub fn apply_listing(&mut self, raw: Vec<FileEntry>) {
        self.raw_entries = raw;
        self.apply_hidden_filter();
        self.cursor = self
            .pending_focus_path
            .take()
            .and_then(|target| self.entries.iter().position(|e| e.path == target))
            .unwrap_or(0);
        self.scroll.set(0);
        self.marked.clear();
    }
}

/// Active popup on the File Manager screen.
#[derive(Debug)]
pub enum FileManagerPopup {
    /// Pick which host to connect the remote panel to.
    HostPicker { cursor: usize },
    /// Confirm deletion of one or more items.
    DeleteConfirm { paths: Vec<String> },
    /// Creating a new remote or local directory.
    MkDir(FormField),
    /// Renaming the item under the cursor.
    Rename {
        original_name: String,
        field: FormField,
    },
    /// Live file-transfer progress.
    TransferProgress {
        transfer_id: TransferId,
        filename: String,
        done: u64,
        total: u64,
    },
    /// The compare-target picker: the file under the active panel's cursor is
    /// the compare's base (left); this picks what it is compared with (the
    /// target, right).
    DiffTarget(DiffTargetState),
    /// The side-by-side compare view.
    DiffView(DiffViewState),
}

/// The compare-target picker's stage: the menu of three options, a typed
/// path on the other pane's side, another host's picker, or that host's
/// typed path.
#[derive(Debug)]
pub enum DiffTargetStage {
    /// Choosing between the three options; `cursor` is the highlighted one.
    Menu { cursor: usize },
    /// Typing a path on the other pane's side (prefilled with the
    /// same-named file there).
    Path { field: FormField },
    /// Choosing another host.
    HostMenu { cursor: usize },
    /// Typing the path on the chosen other host.
    HostPath { host_name: String, field: FormField },
}

/// The compare-target picker's state.
#[derive(Debug)]
pub struct DiffTargetState {
    /// Which stage of the pick the flow is at.
    pub stage: DiffTargetStage,
}

/// The compare view's state: the outcome, the per-block decisions — keep,
/// splice that block's **left** lines over its **right** ones, or the
/// reverse — the cursor over the aligned rows, and the sides it ran on, for
/// the write-back and the swap.
#[derive(Debug)]
pub struct DiffViewState {
    /// What the compare found, plus each side's facts.
    pub outcome: Box<DiffOutcome>,
    /// The side-by-side rows, in file order.
    pub rows: Vec<AlignedRow>,
    /// One decision per block; [`BlockDecision::Keep`] (the default) leaves
    /// both sides as the diff shows them.
    pub decisions: Vec<BlockDecision>,
    /// The highlighted row.
    pub cursor: usize,
    /// First visible row; a [`std::cell::Cell`] so the render can persist the
    /// computed scroll through a shared reference, the panels' own scroll.
    pub scroll: std::cell::Cell<usize>,
    /// The sides the compare ran on — a decision toward either side writes
    /// that side, and a swap re-runs through them the other way round.
    pub sides: Box<DiffSides>,
    /// The write-back confirm overlay is up.
    pub confirming: bool,
}

impl DiffViewState {
    /// Fresh decisions for a compare's blocks: every block kept, nothing
    /// applied either way. (On the outcome's text; a metadata-only compare
    /// has none.)
    pub fn fresh_decisions(outcome: &DiffOutcome) -> Vec<BlockDecision> {
        match &outcome.kind {
            DiffKind::Text(diff) => vec![BlockDecision::Keep; diff.blocks.len()],
            _ => Vec::new(),
        }
    }
}

/// All UI state for the File Manager screen.
#[derive(Debug, Default)]
pub struct FileManagerView {
    /// Which panel has keyboard focus.
    pub active_panel: FmPanel,
    /// State of the local (left) panel.
    pub local: FilePanelView,
    /// State of the remote (right) panel.
    pub remote: FilePanelView,
    /// Name of the currently connected remote host, if any.
    pub connected_host: Option<String>,
    /// SFTP connection in progress (shows "Connecting..." indicator).
    pub sftp_connecting: bool,
    /// A file compare in flight (its picker or view shows nothing yet); the
    /// verdict arrives as `DiffReady`/`DiffFailed`. Cleared on any outcome.
    pub diff_comparing: bool,
    /// The sides of a compare whose write-back has been dispatched and that
    /// want a re-compare once the op queue drains — the view stays open on
    /// its old outcome until the fresh one replaces it. Set by the write,
    /// taken by the drain (`SftpOpDone`).
    pub diff_refresh_sides: Option<Box<DiffSides>>,
    /// Copy clipboard.
    pub clipboard: Option<FmClipboard>,
    /// Active popup, if any.
    pub popup: Option<FileManagerPopup>,
    /// Text content shown in the preview zone.
    pub preview_content: Option<String>,
    /// Path whose preview is currently shown (avoids redundant re-fetches).
    pub preview_path: Option<String>,
    /// Transfer id of an in-progress transfer (for the progress popup).
    pub active_transfer: Option<TransferId>,
    /// Queued operations sent and not yet reported in: at most one.
    pub pending_ops: usize,
    /// The first failure among them, reported once they are all done.
    pub op_error: Option<String>,
    /// How many of them failed.
    pub op_failures: usize,
    /// Esc asked the running transfer to stop, and it has not reported in yet.
    pub cancelling: bool,
}

/// The core's error for a transfer that was cancelled.
pub(crate) const CANCELLED: &str = "Transfer cancelled";

impl App {
    // -----------------------------------------------------------------------
    // File Manager private helper methods
    // -----------------------------------------------------------------------

    /// Returns a mutable reference to the active file panel view.
    pub(crate) fn active_fm_panel_mut(&mut self) -> &mut FilePanelView {
        match self.view.file_manager.active_panel {
            FmPanel::Local => &mut self.view.file_manager.local,
            FmPanel::Remote => &mut self.view.file_manager.remote,
        }
    }

    /// Returns a shared reference to the active file panel view.
    pub(crate) fn active_fm_panel_ref(&self) -> &FilePanelView {
        match self.view.file_manager.active_panel {
            FmPanel::Local => &self.view.file_manager.local,
            FmPanel::Remote => &self.view.file_manager.remote,
        }
    }

    /// Initialises the file manager when the user first switches to it.
    ///
    /// - Loads the local panel from `home_dir` (or `/`) if it is empty.
    /// - Opens the host-picker popup if no remote session is active.
    pub(crate) async fn bootstrap_file_manager(&mut self) {
        // Load local panel if not yet populated.
        if self.view.file_manager.local.cwd.is_empty() {
            let start = dirs::home_dir()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|| "/".to_string());
            let tx = self.core_tx.clone();
            let path = start.clone();
            tokio::spawn(async move {
                match sftp::list_local_dir(&path).await {
                    Ok(entries) => {
                        let _ = tx.send(CoreEvent::LocalDirListed { path, entries }).await;
                    }
                    Err(e) => tracing::warn!("Local bootstrap failed: {e}"),
                }
            });
        }

        // Open the host-picker if no remote connection exists.
        if self.sftp_manager.is_none() && self.view.file_manager.connected_host.is_none() {
            self.view.file_manager.popup = Some(FileManagerPopup::HostPicker { cursor: 0 });
        }
    }

    /// Requests a preview for the entry under the cursor in the active panel.
    ///
    /// Skips the request when the same path is already previewed.
    pub(crate) fn request_preview_for_active(&mut self) {
        let is_remote = self.view.file_manager.active_panel == FmPanel::Remote;

        let (path, already_shown) = {
            let panel = self.active_fm_panel_ref();
            let Some(entry) = panel.cursor_entry() else {
                return;
            };
            if entry.is_dir {
                return;
            }
            let path = entry.path.clone();
            let shown = self.view.file_manager.preview_path.as_deref() == Some(&path);
            (path, shown)
        };

        if already_shown {
            return;
        }

        if is_remote {
            if let Some(mgr) = &self.sftp_manager {
                mgr.send(SftpCommand::ReadPreview(path));
            }
        } else {
            let tx = self.core_tx.clone();
            tokio::spawn(async move {
                if let Ok(content) = sftp::preview_local_file(&path).await {
                    let _ = tx.send(CoreEvent::FilePreviewReady { path, content }).await;
                }
            });
        }
    }

    /// Re-lists both panels after a mutating operation completes.
    pub(crate) async fn refresh_active_panels(&mut self) {
        let local_path = self.view.file_manager.local.cwd.clone();
        if !local_path.is_empty() {
            let tx = self.core_tx.clone();
            tokio::spawn(async move {
                match sftp::list_local_dir(&local_path).await {
                    Ok(entries) => {
                        let _ = tx
                            .send(CoreEvent::LocalDirListed {
                                path: local_path,
                                entries,
                            })
                            .await;
                    }
                    Err(e) => tracing::warn!("Local refresh failed: {e}"),
                }
            });
        }

        let remote_path = self.view.file_manager.remote.cwd.clone();
        if !remote_path.is_empty() {
            if let Some(mgr) = &self.sftp_manager {
                mgr.send(SftpCommand::ListDir(remote_path));
            }
        }
    }

    /// Initiates an SFTP connection to the host at `idx` in `AppState.hosts`.
    pub(crate) async fn fm_connect_host(&mut self, idx: usize) {
        let host = {
            let state = self.state.read().await;
            state.hosts.get(idx).cloned()
        };
        let Some(host) = host else {
            self.view.status_message = Some("Host not found.".to_string());
            return;
        };

        // Disconnect any existing session.
        if let Some(old) = self.sftp_manager.take() {
            old.disconnect();
        }
        // What the old session still had to send or report is moot now.
        self.sftp_queue.clear();
        self.view.file_manager.pending_ops = 0;
        self.view.file_manager.connected_host = None;
        self.view.file_manager.remote = FilePanelView::default();

        self.view.status_message = Some(format!("Connecting to '{}'…", host.name));
        self.view.file_manager.sftp_connecting = true;

        // In the background: the login may wait on a password prompt. Every
        // step of the connect has a bound of its own.
        let tx = self.core_tx.clone();
        let host_clone = host.clone();
        tokio::spawn(async move {
            let prompter = Prompter::new(tx.clone(), &host_clone.name);
            match SftpManager::connect(&host_clone, tx.clone(), prompter).await {
                Ok(mgr) => {
                    // Send the manager through a new event type
                    let _ = tx
                        .send(CoreEvent::SftpManagerReady {
                            host_name: host_clone.name.clone(),
                            manager: Box::new(mgr),
                        })
                        .await;
                }
                Err(e) => {
                    if let Some(path) = next_td_core::ssh::session::passphrase_required(&e) {
                        identity::ask_passphrase(&tx, &host_clone.name, path).await;
                    }
                    let _ = tx
                        .send(CoreEvent::SftpDisconnected {
                            reason: format!("{e:#}"),
                        })
                        .await;
                }
            }
        });
    }

    // -----------------------------------------------------------------------
    // File compare
    // -----------------------------------------------------------------------

    /// A pane's child path: `dir/name`, without doubling the separator at
    /// root — the same join the core makes of a remote listing.
    fn fm_diff_join(dir: &str, name: &str) -> String {
        if dir.ends_with('/') {
            format!("{dir}{name}")
        } else {
            format!("{dir}/{name}")
        }
    }

    /// The compare's base (left) side: the file under the active panel's
    /// cursor. `None` when the cursor is not on a plain file.
    fn fm_diff_base(&self) -> Option<DiffSideSpec> {
        let active_local = self.view.file_manager.active_panel == FmPanel::Local;
        let entry = self.active_fm_panel_ref().cursor_entry()?;
        (!entry.is_dir && entry.name != "..").then(|| {
            let path = entry.path.clone();
            if active_local {
                DiffSideSpec::Local { path }
            } else {
                DiffSideSpec::Remote { path }
            }
        })
    }

    /// A target path on the side the base did not come from — the pane it
    /// should be read through.
    fn fm_diff_other_side(&self, path: String) -> DiffSideSpec {
        let active_local = self.view.file_manager.active_panel == FmPanel::Local;
        if active_local {
            DiffSideSpec::Remote { path }
        } else {
            DiffSideSpec::Local { path }
        }
    }

    /// Opens the compare-target picker for the file under the active panel's
    /// cursor (y). A directory or the `..` row has nothing to compare.
    pub(crate) fn fm_open_diff_target(&mut self) {
        if self.fm_diff_base().is_none() {
            return;
        }
        self.view.file_manager.popup = Some(FileManagerPopup::DiffTarget(DiffTargetState {
            stage: DiffTargetStage::Menu { cursor: 0 },
        }));
    }

    /// Confirms the highlighted compare-target option. `0` runs the compare
    /// against the other pane's same-named file — the usual "what does the
    /// other side's copy of this look like" ask; `1` moves to typing a path
    /// there; anything else moves to picking another host.
    pub(crate) fn fm_diff_target_select(&mut self, option: usize) {
        let Some(base) = self.fm_diff_base() else {
            return;
        };
        let fm = &self.view.file_manager;
        let active_local = fm.active_panel == FmPanel::Local;
        let entry_name = self
            .active_fm_panel_ref()
            .cursor_entry()
            .map(|e| e.name.clone())
            .unwrap_or_default();
        let other_dir = if active_local {
            fm.remote.cwd.clone()
        } else {
            fm.local.cwd.clone()
        };
        match option {
            // The other pane's same-named file — runs right away.
            0 => {
                let right = self.fm_diff_other_side(Self::fm_diff_join(&other_dir, &entry_name));
                if self.fm_diff_send(base, right) {
                    self.view.file_manager.popup = None;
                }
            }
            // A typed path on the other pane's side.
            1 => {
                let prefill = Self::fm_diff_join(&other_dir, &entry_name);
                self.view.file_manager.popup =
                    Some(FileManagerPopup::DiffTarget(DiffTargetState {
                        stage: DiffTargetStage::Path {
                            field: FormField::with_value(&prefill),
                        },
                    }));
            }
            // A file on another host.
            _ => {
                self.view.file_manager.popup =
                    Some(FileManagerPopup::DiffTarget(DiffTargetState {
                        stage: DiffTargetStage::HostMenu { cursor: 0 },
                    }));
            }
        }
    }

    /// Confirms a typed compare-target path. A host named with it means the
    /// path is on that host; without one, the path is on the side the base
    /// did not come from.
    pub(crate) async fn fm_diff_target_path(&mut self, host_name: Option<String>, path: String) {
        let Some(base) = self.fm_diff_base() else {
            self.view.file_manager.popup = None;
            return;
        };
        let right = match host_name.as_deref() {
            Some(name) => {
                let host = {
                    let state = self.state.read().await;
                    state.hosts.iter().find(|h| h.name == name).cloned()
                };
                let Some(host) = host else {
                    self.view.file_manager.popup = None;
                    self.view.status_message = Some(format!("Unknown host '{name}'."));
                    return;
                };
                DiffSideSpec::RemoteHost {
                    host: Box::new(host),
                    path,
                }
            }
            None => self.fm_diff_other_side(path),
        };
        if self.fm_diff_send(base, right) {
            self.view.file_manager.popup = None;
        }
    }

    /// Moves the host picker inside the compare-target flow. Bound by the
    /// host list, so the cursor stops at its end.
    pub(crate) async fn fm_diff_host_nav(&mut self, delta: i8) {
        let Some(FileManagerPopup::DiffTarget(state)) = &mut self.view.file_manager.popup else {
            return;
        };
        let DiffTargetStage::HostMenu { cursor } = &mut state.stage else {
            return;
        };
        let hosts_len = self.state.read().await.hosts.len();
        if hosts_len == 0 {
            return;
        }
        if delta > 0 {
            *cursor = (*cursor + 1).min(hosts_len - 1);
        } else {
            *cursor = cursor.saturating_sub(1);
        }
    }

    /// Confirms the highlighted host in the compare-target flow: moves to
    /// typing the path on it.
    pub(crate) async fn fm_diff_host_select(&mut self, idx: usize) {
        let host = {
            let state = self.state.read().await;
            state.hosts.get(idx).cloned()
        };
        let Some(FileManagerPopup::DiffTarget(state)) = &mut self.view.file_manager.popup else {
            return;
        };
        let DiffTargetStage::HostMenu { .. } = &state.stage else {
            return;
        };
        let Some(host) = host else {
            self.view.file_manager.popup = None;
            return;
        };
        state.stage = DiffTargetStage::HostPath {
            host_name: host.name,
            field: FormField::default(),
        };
    }

    /// Sends a compare out. Its verdict is the `DiffReady`/`DiffFailed` pair —
    /// a read, not a queue-counted op, so nothing waits on an `SftpOpDone`
    /// for it — but the queue must be idle, so the compare's own reads, and
    /// its second-host login when there is one, never interleave with a
    /// queued op. Returns whether it went.
    pub(crate) fn fm_diff_send(&mut self, left: DiffSideSpec, right: DiffSideSpec) -> bool {
        if self.sftp_busy() {
            return false;
        }
        let Some(mgr) = self.sftp_manager.clone() else {
            self.view.status_message = Some("Not connected to a host.".to_string());
            return false;
        };
        self.view.file_manager.diff_comparing = true;
        mgr.send(SftpCommand::DiffCompare {
            left,
            right,
            prompt_tx: self.core_tx.clone(),
        });
        true
    }

    /// Re-compares with the sides exchanged (x): the apply direction
    /// (left → right) is the only one there is, so the other way round is
    /// this way round. The view stays on its old outcome until the new one
    /// lands.
    pub(crate) fn fm_diff_swap(&mut self) {
        if self.view.file_manager.diff_comparing {
            // A swap is already in flight; the verdict replaces the view.
            return;
        }
        let Some(FileManagerPopup::DiffView(dv)) = &self.view.file_manager.popup else {
            return;
        };
        let left = dv.sides.right.clone();
        let right = dv.sides.left.clone();
        self.fm_diff_send(left, right);
    }

    /// A write-back's shared prelude: the queue must be idle, and a session
    /// must be open when any side of the merge travels the queue (a purely
    /// local pair writes straight to disk without one).
    fn fm_diff_write_ready(&mut self, any_remote: bool) -> bool {
        if self.sftp_busy() {
            return false;
        }
        if any_remote && self.sftp_manager.is_none() {
            self.view.status_message = Some("Not connected to a host.".to_string());
            return false;
        }
        true
    }

    /// Covers one queued remote write from its dispatch to its done: the
    /// transfer id to write under, the progress popup over the view, the
    /// active transfer set. Two queued writes show the last one's name, and
    /// only its byte progress — a known edge, the write itself is not lost.
    fn fm_diff_write_transfer_id(&mut self, filename: &str) -> TransferId {
        let transfer_id = self.next_transfer_id;
        self.next_transfer_id += 1;
        self.view.file_manager.active_transfer = Some(transfer_id);
        self.view.file_manager.popup = Some(FileManagerPopup::TransferProgress {
            transfer_id,
            filename: filename.to_string(),
            done: 0,
            total: 0,
        });
        transfer_id
    }

    /// Writes the merge of the applied blocks back: a block decided **to the
    /// right** splices its left lines over the right side, **to the left**
    /// the reverse — one confirm writes every side that has an applied
    /// block, each by its own path (a local side inline with a listing
    /// refresh; a remote one through the op queue, this host's session as a
    /// whole-file write, another host's as a login of its own inside the
    /// write). The view stays open: once a queued write has drained, the
    /// compare re-runs on the same sides and the fresh outcome replaces the
    /// old one in place.
    pub(crate) async fn fm_diff_write(&mut self) {
        let (merge, sides) = {
            let Some(FileManagerPopup::DiffView(dv)) = &self.view.file_manager.popup else {
                return;
            };
            let DiffKind::Text(diff) = &dv.outcome.kind else {
                return;
            };
            if !dv.decisions.iter().any(|&d| d != BlockDecision::Keep) {
                // Nothing decided: nothing to write.
                return;
            }
            let merge = diff::apply_blocks(diff, &dv.decisions);
            (merge, dv.sides.as_ref().clone())
        };
        // The queue must be idle for the writes and the refresh that follows
        // them; a remote half additionally needs the session to travel on.
        let any_remote = [
            (&sides.left, merge.left.as_ref()),
            (&sides.right, merge.right.as_ref()),
        ]
        .into_iter()
        .any(|(spec, content)| {
            content.is_some()
                && matches!(
                    spec,
                    DiffSideSpec::Remote { .. } | DiffSideSpec::RemoteHost { .. }
                )
        });
        if !self.fm_diff_write_ready(any_remote) {
            return;
        }
        // The answer is being carried out; the view itself stays up until
        // the re-compare replaces it.
        if let Some(FileManagerPopup::DiffView(dv)) = &mut self.view.file_manager.popup {
            dv.confirming = false;
        }

        // The local halves go first, inline: while they run, nothing sits in
        // the op queue, so a queued remote write cannot drain ahead of them
        // and start the refresh compare against a half-written pair.
        let mut wrote_local = false;
        for (spec, content) in [
            (&sides.left, merge.left.as_ref()),
            (&sides.right, merge.right.as_ref()),
        ] {
            let Some(content) = content else {
                continue;
            };
            let DiffSideSpec::Local { path } = spec else {
                continue;
            };
            if let Err(e) = diff::write_local_file(path, content).await {
                let _ = self.core_tx.send(CoreEvent::Error(format!("{e:#}"))).await;
                continue;
            }
            wrote_local = true;
            // The local panel's listing shows the new size and mtime.
            let cwd = self.view.file_manager.local.cwd.clone();
            match sftp::list_local_dir(&cwd).await {
                Ok(entries) => {
                    let _ = self
                        .core_tx
                        .send(CoreEvent::LocalDirListed { path: cwd, entries })
                        .await;
                }
                Err(e) => tracing::warn!("Local refresh failed: {e}"),
            }
        }

        // The remote halves travel the op queue — this host's session as a
        // whole-file write, another host's as a login of its own inside the
        // write — so the progress popup and the queue's discipline cover
        // them. All of them queue before the first send, so the readiness
        // guard sees an idle queue for every side.
        let mut queued_remote = 0usize;
        for (spec, content) in [
            (&sides.left, merge.left.as_ref()),
            (&sides.right, merge.right.as_ref()),
        ] {
            let Some(content) = content else {
                continue;
            };
            // Local sides were written inline above; only remote halves
            // queue.
            if matches!(spec, DiffSideSpec::Local { .. }) {
                continue;
            }
            let transfer_id = self.fm_diff_write_transfer_id(&filename_of(spec.path()));
            match spec {
                DiffSideSpec::Local { .. } => unreachable!("filtered out above"),
                DiffSideSpec::Remote { path } => {
                    // This session's host — the editor's whole-file write.
                    self.sftp_queue.push_back(SftpCommand::WriteWhole {
                        remote: path.clone(),
                        content: content.clone(),
                        transfer_id,
                    });
                }
                DiffSideSpec::RemoteHost { host, path } => {
                    self.sftp_queue.push_back(SftpCommand::DiffWriteRemote {
                        host: host.clone(),
                        path: path.clone(),
                        content: content.clone(),
                        transfer_id,
                        prompt_tx: self.core_tx.clone(),
                    });
                }
            }
            queued_remote += 1;
        }

        if wrote_local || queued_remote > 0 {
            self.view.status_message = Some("Wrote the merge.".to_string());
        }
        if queued_remote == 0 {
            // Nothing queued: the writes are done, the compare can re-run at
            // once. Without a session there is nothing to compare through —
            // the view stays on its (now stale) outcome, the status says the
            // write landed.
            if wrote_local {
                let left = sides.left.clone();
                let right = sides.right.clone();
                if self.sftp_manager.is_some() {
                    self.fm_diff_send(left, right);
                }
            }
            return;
        }
        // A queued write reports done through the op queue; once it has
        // drained, that drain starts the re-compare (see `SftpOpDone`).
        self.send_next_op();
        self.view.file_manager.diff_refresh_sides = Some(Box::new(sides));
    }

    /// Enters the directory under the cursor in the active panel.
    pub(crate) async fn fm_enter_dir(&mut self) {
        let is_remote = self.view.file_manager.active_panel == FmPanel::Remote;
        let entry = self.active_fm_panel_ref().cursor_entry().cloned();
        let Some(entry) = entry else { return };
        if !entry.is_dir {
            return;
        }

        // Stash the directory we are leaving so the next listing positions
        // the cursor on the matching child entry. When the cursor is on a
        // regular child this is a no-op (the new listing won't contain the
        // old cwd); when the cursor is on `..` it lands us back on the
        // directory we just left.
        let prev_cwd = self.active_fm_panel_ref().cwd.clone();
        self.active_fm_panel_mut().pending_focus_path = Some(prev_cwd);

        if is_remote {
            if let Some(mgr) = &self.sftp_manager {
                mgr.send(SftpCommand::ListDir(entry.path.clone()));
            }
        } else {
            let path = entry.path.clone();
            let tx = self.core_tx.clone();
            tokio::spawn(async move {
                match sftp::list_local_dir(&path).await {
                    Ok(entries) => {
                        let _ = tx.send(CoreEvent::LocalDirListed { path, entries }).await;
                    }
                    Err(e) => {
                        let _ = tx.send(CoreEvent::Error(e.to_string())).await;
                    }
                }
            });
        }
    }

    /// Navigates to the parent of the current working directory.
    pub(crate) async fn fm_parent_dir(&mut self) {
        let is_remote = self.view.file_manager.active_panel == FmPanel::Remote;
        let cwd = self.active_fm_panel_ref().cwd.clone();

        let parent = std::path::Path::new(&cwd).parent().map(|p| {
            let s = p.to_string_lossy().into_owned();
            if s.is_empty() {
                "/".to_string()
            } else {
                s
            }
        });

        let Some(parent) = parent else { return };

        // Remember the directory we are leaving so the next listing lands the
        // cursor on its entry in the parent's listing.
        self.active_fm_panel_mut().pending_focus_path = Some(cwd);

        if is_remote {
            if let Some(mgr) = &self.sftp_manager {
                mgr.send(SftpCommand::ListDir(parent));
            }
        } else {
            let tx = self.core_tx.clone();
            tokio::spawn(async move {
                match sftp::list_local_dir(&parent).await {
                    Ok(entries) => {
                        let _ = tx
                            .send(CoreEvent::LocalDirListed {
                                path: parent,
                                entries,
                            })
                            .await;
                    }
                    Err(e) => tracing::warn!("Parent dir failed: {e}"),
                }
            });
        }
    }

    /// Moves the local panel to the next drive: on Windows `..` stops at the root
    /// of the drive it is on. A drive that does not list (an empty card reader)
    /// is passed over, so it cannot hide the ones after it.
    pub(crate) async fn fm_next_drive(&mut self) {
        let next = roots_after(&sftp::local_roots(), &self.view.file_manager.local.cwd);
        if next.is_empty() {
            self.view.status_message = Some("No other drives".to_string());
            return;
        }
        self.view.file_manager.active_panel = FmPanel::Local;
        let tx = self.core_tx.clone();
        tokio::spawn(async move {
            let mut failure = None;
            for path in next {
                match sftp::list_local_dir(&path).await {
                    Ok(entries) => {
                        let _ = tx.send(CoreEvent::LocalDirListed { path, entries }).await;
                        return;
                    }
                    Err(e) => failure = Some(format!("{e:#}")),
                }
            }
            if let Some(failure) = failure {
                let _ = tx.send(CoreEvent::Error(failure)).await;
            }
        });
    }

    /// Pastes all clipboard contents into the active panel (upload / download).
    ///
    /// Each item goes to the background task once the one before it is done.
    pub(crate) async fn fm_paste(&mut self) {
        let Some(clipboard) = self.view.file_manager.clipboard.clone() else {
            self.view.status_message = Some("Nothing in clipboard.".to_string());
            return;
        };

        let dst_panel = self.view.file_manager.active_panel.clone();

        if clipboard.source_panel == dst_panel {
            self.view.status_message = Some("Cannot paste to the same panel.".to_string());
            return;
        }

        if clipboard.paths.is_empty() {
            self.view.status_message = Some("Clipboard is empty.".to_string());
            return;
        }

        if self.sftp_busy() {
            return;
        }

        // Nothing would be sent, and the progress would wait for it for good.
        if self.sftp_manager.is_none() {
            self.view.status_message = Some("Not connected to a host.".to_string());
            return;
        }

        let dst_cwd = match &dst_panel {
            FmPanel::Local => self.view.file_manager.local.cwd.clone(),
            FmPanel::Remote => self.view.file_manager.remote.cwd.clone(),
        };

        let count = clipboard.paths.len();
        let first_tid = self.next_transfer_id;
        self.next_transfer_id += count as u64;
        self.view.file_manager.op_error = None;
        self.view.file_manager.op_failures = 0;
        self.view.file_manager.cancelling = false;

        // Show progress popup for the first file; subsequent files update it
        // via FileTransferProgress events.
        let first_name = filename_of(&clipboard.paths[0]);
        let popup_name = if count > 1 {
            format!("{first_name}  (+{} more)", count - 1)
        } else {
            first_name
        };
        self.view.file_manager.active_transfer = Some(first_tid);
        self.view.file_manager.popup = Some(FileManagerPopup::TransferProgress {
            transfer_id: first_tid,
            filename: popup_name,
            done: 0,
            total: 0,
        });

        for (i, src) in clipboard.paths.iter().enumerate() {
            let transfer_id = first_tid + i as u64;
            let dst = format!("{}/{}", dst_cwd.trim_end_matches('/'), filename_of(src));
            self.sftp_queue.push_back(match clipboard.source_panel {
                FmPanel::Local => SftpCommand::Upload {
                    local: src.clone(),
                    remote: dst,
                    transfer_id,
                },
                FmPanel::Remote => SftpCommand::Download {
                    remote: src.clone(),
                    local: dst,
                    transfer_id,
                },
            });
        }
        self.send_next_op();

        if count > 1 {
            self.view.status_message = Some(format!("Queued {count} items for transfer…"));
        }
    }

    /// Sends the next queued operation, once the one before it is done.
    pub(crate) fn send_next_op(&mut self) {
        if self.view.file_manager.pending_ops > 0 {
            return;
        }
        let Some(cmd) = self.sftp_queue.pop_front() else {
            return;
        };
        self.view.file_manager.pending_ops = 1;
        if let Some(mgr) = &self.sftp_manager {
            mgr.send(cmd);
        }
    }

    /// Whether a batch is still running, saying so. A new one waits for it, or its
    /// results would be taken for the new batch's.
    fn sftp_busy(&mut self) -> bool {
        let busy = self.view.file_manager.pending_ops > 0 || !self.sftp_queue.is_empty();
        if busy {
            self.view.status_message =
                Some("Wait for the running operation to finish.".to_string());
        }
        busy
    }

    /// Deletes items listed in the `DeleteConfirm` popup.
    pub(crate) async fn fm_delete(&mut self) {
        let popup = self.view.file_manager.popup.take();
        let Some(FileManagerPopup::DeleteConfirm { paths }) = popup else {
            return;
        };

        let is_remote = self.view.file_manager.active_panel == FmPanel::Remote;

        if is_remote {
            if self.sftp_busy() {
                return;
            }
            self.view.file_manager.op_error = None;
            self.view.file_manager.op_failures = 0;
            self.view.file_manager.cancelling = false;
            self.sftp_queue
                .extend(paths.into_iter().map(SftpCommand::Delete));
            self.send_next_op();
        } else {
            let tx = self.core_tx.clone();
            tokio::spawn(async move {
                let mut errors: Vec<String> = Vec::new();
                for path in paths {
                    let result = match tokio::fs::remove_file(&path).await {
                        Ok(()) => Ok(()),
                        Err(_) => {
                            // Might be a directory — try remove_dir (empty only).
                            tokio::fs::remove_dir(&path).await
                        }
                    };
                    if let Err(e) = result {
                        errors.push(format!("{path}: {e}"));
                    }
                }
                let result = if errors.is_empty() {
                    Ok(())
                } else {
                    Err(errors.join("; "))
                };
                let _ = tx.send(CoreEvent::SftpOpDone { result }).await;
            });
        }
    }

    /// Creates a new directory in the active panel.
    pub(crate) async fn fm_mkdir(&mut self, name: String) {
        self.view.file_manager.popup = None;
        let is_remote = self.view.file_manager.active_panel == FmPanel::Remote;

        if is_remote {
            let cwd = self.view.file_manager.remote.cwd.clone();
            let new_path = format!("{}/{}", cwd.trim_end_matches('/'), name);
            if let Some(mgr) = &self.sftp_manager {
                mgr.send(SftpCommand::MkDir(new_path));
            }
        } else {
            let cwd = self.view.file_manager.local.cwd.clone();
            let new_path = format!("{}/{}", cwd.trim_end_matches('/'), name);
            let tx = self.core_tx.clone();
            tokio::spawn(async move {
                let result = tokio::fs::create_dir(&new_path)
                    .await
                    .map_err(|e| e.to_string());
                let _ = tx.send(CoreEvent::SftpOpDone { result }).await;
            });
        }
    }

    /// Renames the file or directory under the cursor.
    pub(crate) async fn fm_rename(&mut self, new_name: String) {
        let popup = self.view.file_manager.popup.take();
        let is_remote = self.view.file_manager.active_panel == FmPanel::Remote;

        let cwd = match is_remote {
            true => self.view.file_manager.remote.cwd.clone(),
            false => self.view.file_manager.local.cwd.clone(),
        };

        let old_name = match &popup {
            Some(FileManagerPopup::Rename { original_name, .. }) => original_name.clone(),
            _ => return,
        };

        let old_path = format!("{}/{}", cwd.trim_end_matches('/'), old_name);
        let new_path = format!("{}/{}", cwd.trim_end_matches('/'), new_name);

        if is_remote {
            if let Some(mgr) = &self.sftp_manager {
                mgr.send(SftpCommand::Rename {
                    from: old_path,
                    to: new_path,
                });
            }
        } else {
            let tx = self.core_tx.clone();
            tokio::spawn(async move {
                let result = tokio::fs::rename(&old_path, &new_path)
                    .await
                    .map_err(|e| e.to_string());
                let _ = tx.send(CoreEvent::SftpOpDone { result }).await;
            });
        }
    }
}

/// Extracts the file name from an absolute path string.
fn filename_of(path: &str) -> String {
    std::path::Path::new(path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file")
        .to_string()
}

/// The other roots in the order `d` visits them: those after the one `cwd` is
/// on, then round to those before it; all of them when it is on none.
fn roots_after(roots: &[String], cwd: &str) -> Vec<String> {
    let cwd = cwd.to_lowercase();
    match roots
        .iter()
        .position(|root| cwd.starts_with(&root.to_lowercase()))
    {
        Some(at) => roots[at + 1..]
            .iter()
            .chain(&roots[..at])
            .cloned()
            .collect(),
        None if roots.len() > 1 => roots.to_vec(),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    #[test]
    fn the_next_drive_wraps_and_ignores_case() {
        let roots: Vec<String> = ["C:\\", "D:\\", "E:\\"].map(String::from).to_vec();
        assert_eq!(roots_after(&roots, "d:\\Media"), ["E:\\", "C:\\"]);
        assert_eq!(roots_after(&roots, "E:\\"), ["C:\\", "D:\\"]);
        // A network share is on no drive: every drive is next.
        assert_eq!(roots_after(&roots, "\\\\nas\\share"), roots);
        assert!(roots_after(&["/".to_string()], "/home").is_empty());
    }

    fn entry(name: &str, path: &str) -> FileEntry {
        FileEntry {
            name: name.to_string(),
            path: path.to_string(),
            size: 0,
            is_dir: false,
            modified: None,
        }
    }

    fn panel(entries: Vec<FileEntry>) -> FilePanelView {
        FilePanelView {
            entries,
            ..FilePanelView::default()
        }
    }

    // --- FilePanelView marked/cursor selection (P1.6) ---------------------

    #[test]
    fn marked_or_cursor_uses_marked_set() {
        let mut p = panel(vec![entry("a", "/a"), entry("b", "/b")]);
        p.marked.insert("/b".to_string());
        assert_eq!(p.marked_or_cursor_paths(), vec!["/b".to_string()]);
    }

    #[test]
    fn marked_or_cursor_uses_cursor_when_unmarked() {
        let p = panel(vec![entry("f", "/f")]);
        assert_eq!(p.marked_or_cursor_paths(), vec!["/f".to_string()]);
    }

    #[test]
    fn marked_or_cursor_excludes_dotdot_under_cursor() {
        let p = panel(vec![entry("..", "/parent")]);
        assert!(p.marked_or_cursor_paths().is_empty());
    }

    #[test]
    fn marked_or_cursor_empty_entries_returns_empty() {
        let p = panel(vec![]);
        assert!(p.marked_or_cursor_paths().is_empty());
    }

    #[test]
    fn marked_or_cursor_marked_dotdot_still_returned() {
        // The ".." guard applies only to the cursor path, not the marked set.
        let mut p = panel(vec![entry("..", "/parent")]);
        p.marked.insert("/parent".to_string());
        assert_eq!(p.marked_or_cursor_paths(), vec!["/parent".to_string()]);
    }

    #[test]
    fn cursor_entry_in_bounds() {
        let mut p = panel(vec![entry("a", "/a"), entry("b", "/b")]);
        p.cursor = 1;
        assert_eq!(p.cursor_entry().map(|e| e.name.as_str()), Some("b"));
    }

    #[test]
    fn cursor_entry_out_of_bounds_returns_none() {
        let mut p = panel(vec![entry("a", "/a")]);
        p.cursor = 5;
        assert!(p.cursor_entry().is_none());
    }

    #[test]
    fn fm_select_next_clamps_at_last() {
        let mut p = panel(vec![entry("a", "/a"), entry("b", "/b")]);
        p.select_next();
        p.select_next();
        p.select_next();
        assert_eq!(p.cursor, 1);
    }

    #[test]
    fn fm_select_next_noop_when_empty() {
        let mut p = panel(vec![]);
        p.select_next();
        assert_eq!(p.cursor, 0);
    }

    #[test]
    fn fm_select_prev_saturates_at_zero() {
        let mut p = panel(vec![entry("a", "/a")]);
        p.select_prev();
        assert_eq!(p.cursor, 0);
    }

    // --- pending_focus_path: cursor auto-positioning on parent navigation -

    #[test]
    fn pending_focus_positions_cursor_on_matching_entry() {
        let entries = vec![
            entry("..", "/"),
            entry("alpha", "/alpha"),
            entry("projects", "/projects"),
            entry("zeta", "/zeta"),
        ];
        let mut p = panel(entries.clone());
        // Simulate "we were in /projects and just went up".
        p.pending_focus_path = Some("/projects".to_string());
        p.apply_listing(entries);
        assert_eq!(p.cursor, 2, "cursor should land on the 'projects' entry");
        assert!(p.pending_focus_path.is_none(), "field must be consumed");
    }

    #[test]
    fn pending_focus_falls_back_to_zero_when_no_match() {
        // The remembered path no longer exists in the new listing (e.g. it
        // was renamed or deleted). Cursor must default to 0 and the field
        // must still be cleared.
        let entries = vec![entry("..", "/"), entry("alpha", "/alpha")];
        let mut p = panel(entries.clone());
        p.pending_focus_path = Some("/vanished".to_string());
        p.apply_listing(entries);
        assert_eq!(p.cursor, 0);
        assert!(p.pending_focus_path.is_none());
    }

    #[test]
    fn pending_focus_survives_hidden_filter() {
        // Regression: the listing must place the cursor on the focus target
        // *after* the hidden-files filter runs. With show_hidden = false the
        // dotfile is filtered out, but the visible target must still be found.
        let mut p = FilePanelView {
            pending_focus_path: Some("/home/projects".to_string()),
            ..Default::default()
        };
        p.apply_listing(vec![
            entry("..", "/home"),
            entry(".cache", "/home/.cache"),
            entry("projects", "/home/projects"),
        ]);
        assert_eq!(p.entries[p.cursor].name, "projects");
    }

    #[test]
    fn no_pending_focus_starts_cursor_at_zero() {
        // A first-time listing (app start, host connect) has no focus path.
        let mut p = panel(vec![]);
        p.apply_listing(vec![entry("..", "/"), entry("alpha", "/alpha")]);
        assert_eq!(p.cursor, 0);
    }

    // --- apply_hidden_filter: dotfile visibility toggle ------------------

    /// Convenience: build a panel with both raw and visible entries the
    /// same way the real listing handlers do.
    fn panel_with_raw(raw: Vec<FileEntry>) -> FilePanelView {
        let mut p = FilePanelView {
            raw_entries: raw,
            ..Default::default()
        };
        // The real listing handlers assign `raw_entries` then call
        // `apply_hidden_filter()` to derive the visible list. Tests should
        // see the same post-filter state, so we run the filter here too.
        p.apply_hidden_filter();
        p
    }

    fn visible_names(p: &FilePanelView) -> Vec<&str> {
        p.entries.iter().map(|e| e.name.as_str()).collect()
    }

    #[test]
    fn default_hides_dotfiles_but_keeps_dotdot() {
        let p = panel_with_raw(vec![
            entry("..", "/"),
            entry(".bashrc", "/.bashrc"),
            entry("alpha", "/alpha"),
            entry(".config", "/.config"),
            entry("zeta", "/zeta"),
        ]);
        // show_hidden defaults to false, so dotfiles must be filtered out
        // and `..` must always remain visible.
        assert_eq!(
            visible_names(&p),
            vec!["..", "alpha", "zeta"],
            "dotfiles hidden by default, .. always visible"
        );
        assert!(!p.show_hidden);
    }

    #[test]
    fn toggling_show_hidden_reveals_dotfiles() {
        let mut p = panel_with_raw(vec![
            entry("..", "/"),
            entry(".bashrc", "/.bashrc"),
            entry("alpha", "/alpha"),
            entry(".config", "/.config"),
        ]);
        // First toggle: reveal everything.
        p.show_hidden = true;
        p.apply_hidden_filter();
        assert_eq!(
            visible_names(&p),
            vec!["..", ".bashrc", "alpha", ".config"],
            "all entries visible when show_hidden = true"
        );
        // Second toggle: hide them again, restoring the original view.
        p.show_hidden = false;
        p.apply_hidden_filter();
        assert_eq!(visible_names(&p), vec!["..", "alpha"]);
    }

    #[test]
    fn cursor_preserved_by_path_when_toggling() {
        // Start in the "show all" state: set up the panel so both raw
        // and visible entries include the dotfile, with the cursor on
        // `zeta`.
        let raw = vec![
            entry("..", "/"),
            entry("alpha", "/alpha"),
            entry(".hidden", "/.hidden"),
            entry("zeta", "/zeta"),
        ];
        let mut p = FilePanelView {
            raw_entries: raw.clone(),
            entries: raw,
            cursor: 3,
            show_hidden: true,
            ..FilePanelView::default()
        };
        // Toggle to "hide dotfiles". `..` and `zeta` must remain visible;
        // the cursor must follow `zeta` (now at its new index, since
        // `.hidden` and `alpha` shifted positions).
        p.show_hidden = false;
        p.apply_hidden_filter();
        let zeta_idx = p
            .entries
            .iter()
            .position(|e| e.name == "zeta")
            .expect("zeta must still be in entries after toggle");
        assert_eq!(p.cursor, zeta_idx, "cursor stays on zeta after hide");
        // Toggle back to "show all" — cursor must still be on `zeta`.
        p.show_hidden = true;
        p.apply_hidden_filter();
        let zeta_idx = p.entries.iter().position(|e| e.name == "zeta").unwrap();
        assert_eq!(p.cursor, zeta_idx);
    }

    #[test]
    fn cursor_falls_back_to_zero_when_cursor_path_is_filtered_out() {
        // Cursor is on the dotfile entry; toggling to "hide" must move
        // the cursor to a still-visible entry (here, `..` at index 0).
        let raw = vec![
            entry("..", "/"),
            entry("alpha", "/alpha"),
            entry(".hidden", "/.hidden"),
            entry("zeta", "/zeta"),
        ];
        let mut p = FilePanelView {
            raw_entries: raw.clone(),
            entries: raw,
            cursor: 2, // on `.hidden`
            show_hidden: true,
            ..FilePanelView::default()
        };
        p.show_hidden = false;
        p.apply_hidden_filter();
        // `.hidden` is filtered out, so cursor must fall back to 0.
        assert_eq!(p.cursor, 0);
        assert_eq!(p.entries[0].name, "..");
    }

    #[test]
    fn dotdot_always_visible_regardless_of_toggle() {
        let mut p = panel_with_raw(vec![entry("..", "/parent"), entry(".bashrc", "/.bashrc")]);
        // show_hidden = false: .. must still be present (it's not a user
        // file, it's the parent marker).
        p.show_hidden = false;
        p.apply_hidden_filter();
        assert!(
            p.entries.iter().any(|e| e.name == ".."),
            ".. must remain visible when show_hidden = false"
        );
        // show_hidden = true: .. is still there.
        p.show_hidden = true;
        p.apply_hidden_filter();
        assert!(p.entries.iter().any(|e| e.name == ".."));
    }

    #[test]
    fn hiding_drops_marks_on_now_hidden_entries() {
        let mut p = FilePanelView {
            show_hidden: true,
            ..FilePanelView::default()
        };
        p.apply_listing(vec![
            entry("..", "/"),
            entry(".secret", "/.secret"),
            entry("visible", "/visible"),
        ]);
        p.marked.insert("/.secret".to_string());
        p.marked.insert("/visible".to_string());
        // Hiding dotfiles must drop the mark on the now-invisible .secret so
        // it can't be deleted/copied blind; the visible mark stays.
        p.show_hidden = false;
        p.apply_hidden_filter();
        assert!(!p.marked.contains("/.secret"));
        assert!(p.marked.contains("/visible"));
    }

    // --- Transfers ----------------------------------------------------------

    /// An app whose file manager is part way into a paste of three items.
    async fn transferring_three() -> App {
        let mut app = App::default();
        app.state.write().await.screen = Screen::FileManager;
        app.view.file_manager.pending_ops = 1;
        app.sftp_queue = ["b", "c"]
            .into_iter()
            .zip(1..)
            .map(|(name, transfer_id)| SftpCommand::Upload {
                local: format!("/l/{name}"),
                remote: format!("/srv/{name}"),
                transfer_id,
            })
            .collect();
        let fm = &mut app.view.file_manager;
        fm.popup = Some(FileManagerPopup::TransferProgress {
            transfer_id: 0,
            filename: "a  (+2 more)".to_string(),
            done: 0,
            total: 0,
        });
        app
    }

    async fn done(app: &mut App, result: Result<(), &str>) {
        let result = result.map_err(String::from);
        let event = CoreEvent::SftpOpDone { result };
        app.handle_core_event(event).await.unwrap();
    }

    fn progress_shown(app: &App) -> bool {
        matches!(
            app.view.file_manager.popup,
            Some(FileManagerPopup::TransferProgress { .. })
        )
    }

    #[tokio::test]
    async fn a_transfer_reports_its_first_failure_once_the_rest_is_done() {
        let mut app = transferring_three().await;
        let skipped = "1 item skipped or failed, first '/l/a/fifo': not a regular file or folder";
        done(&mut app, Err(skipped)).await;
        assert!(progress_shown(&app));
        assert_eq!(
            app.view.status_message.as_deref(),
            Some("2 item(s) remaining…")
        );
        done(&mut app, Ok(())).await;
        done(
            &mut app,
            Err("open local file for upload: Permission denied"),
        )
        .await;
        assert!(!progress_shown(&app));
        assert_eq!(
            app.view.status_message,
            Some(format!("Transfer failed: {skipped} (+1 more)"))
        );
    }

    #[tokio::test]
    async fn the_next_item_goes_once_the_one_before_is_done() {
        let mut app = transferring_three().await;
        done(&mut app, Ok(())).await;
        assert!(matches!(
            app.sftp_queue.front(),
            Some(SftpCommand::Upload { local, .. }) if local == "/l/c"
        ));
        assert_eq!(app.view.file_manager.pending_ops, 1);
        done(&mut app, Ok(())).await;
        assert!(app.sftp_queue.is_empty());
        assert!(progress_shown(&app));
        done(&mut app, Ok(())).await;
        assert!(!progress_shown(&app));
        assert_eq!(app.view.status_message, None);
    }

    #[tokio::test]
    async fn a_new_batch_waits_for_the_running_one() {
        let mut app = transferring_three().await;
        let fm = &mut app.view.file_manager;
        fm.active_panel = FmPanel::Remote;
        fm.clipboard = Some(FmClipboard {
            paths: vec!["/l/d".to_string()],
            source_panel: FmPanel::Local,
        });
        app.fm_paste().await;
        let busy = Some("Wait for the running operation to finish.");
        assert_eq!(app.view.status_message.as_deref(), busy);
        app.view.status_message = None;
        app.view.file_manager.popup = Some(FileManagerPopup::DeleteConfirm {
            paths: vec!["/srv/x".to_string()],
        });
        app.fm_delete().await;
        assert_eq!(app.view.status_message.as_deref(), busy);
        assert_eq!(app.sftp_queue.len(), 2);
    }

    async fn press_esc(app: &mut App) {
        let key = KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE);
        let action = app.handle_key(key).await.unwrap();
        assert!(matches!(action, Some(AppAction::FmCancelTransfer)));
        app.process_action(action).await.unwrap();
    }

    #[tokio::test]
    async fn esc_drops_what_is_queued_and_waits_for_the_running_item() {
        let mut app = transferring_three().await;
        press_esc(&mut app).await;
        assert!(app.sftp_queue.is_empty());
        assert!(progress_shown(&app));
        assert_eq!(app.view.status_message.as_deref(), Some("Cancelling…"));
        done(&mut app, Err(CANCELLED)).await;
        assert!(!progress_shown(&app));
        assert_eq!(app.view.status_message.as_deref(), Some(CANCELLED));
    }

    #[tokio::test]
    async fn items_left_unsent_count_as_cancelled() {
        let mut app = transferring_three().await;
        press_esc(&mut app).await;
        // The running item finished before the cancel reached it.
        done(&mut app, Ok(())).await;
        assert_eq!(app.view.status_message.as_deref(), Some(CANCELLED));
    }

    #[tokio::test]
    async fn a_cancel_too_late_for_the_last_item_says_so() {
        let mut app = transferring_three().await;
        done(&mut app, Ok(())).await;
        done(&mut app, Ok(())).await;
        press_esc(&mut app).await;
        done(&mut app, Ok(())).await;
        assert!(!progress_shown(&app));
        assert_eq!(
            app.view.status_message.as_deref(),
            Some("The transfer finished before it could be cancelled.")
        );
    }

    #[tokio::test]
    async fn a_real_failure_outranks_the_cancel() {
        let failure = "open local file for upload: Permission denied (os error 13)";
        // Before the cancel.
        let mut app = transferring_three().await;
        done(&mut app, Err(failure)).await;
        press_esc(&mut app).await;
        done(&mut app, Err(CANCELLED)).await;
        assert_eq!(
            app.view.status_message,
            Some(format!("Transfer failed: {failure}"))
        );
        // While stopping.
        let mut app = transferring_three().await;
        press_esc(&mut app).await;
        done(&mut app, Err(failure)).await;
        assert_eq!(
            app.view.status_message,
            Some(format!("Transfer failed: {failure}"))
        );
    }

    #[tokio::test]
    async fn a_second_esc_hides_a_transfer_slow_to_stop() {
        let mut app = transferring_three().await;
        press_esc(&mut app).await;
        press_esc(&mut app).await;
        assert!(!progress_shown(&app));
        // The panels are free again, but a new batch waits.
        app.view.file_manager.popup = Some(FileManagerPopup::MkDir(FormField::default()));
        done(&mut app, Err(CANCELLED)).await;
        assert!(matches!(
            app.view.file_manager.popup,
            Some(FileManagerPopup::MkDir(_))
        ));
        assert_eq!(app.view.status_message.as_deref(), Some(CANCELLED));
        assert!(!app.view.file_manager.cancelling);
    }

    #[tokio::test]
    async fn a_paste_needs_a_connected_host() {
        let mut app = App::default();
        let fm = &mut app.view.file_manager;
        fm.active_panel = FmPanel::Remote;
        fm.clipboard = Some(FmClipboard {
            paths: vec!["/l/a".to_string()],
            source_panel: FmPanel::Local,
        });
        app.fm_paste().await;
        assert_eq!(
            app.view.status_message.as_deref(),
            Some("Not connected to a host.")
        );
        assert!(!progress_shown(&app));
        assert_eq!(app.view.file_manager.pending_ops, 0);
    }

    // --- File compare -------------------------------------------------------

    use next_td_core::diff::{aligned_rows, DiffBlock, LineSpan, SideMeta, TextDiff};

    /// Two replaced lines, one per block: left `1 A 2 B` against right
    /// `1 X 2 Y`. Four aligned rows — the blocks sit under rows 1 and 3.
    fn two_block_diff() -> TextDiff {
        TextDiff {
            left_lines: ["1\n", "A\n", "2\n", "B\n"].map(String::from).to_vec(),
            right_lines: ["1\n", "X\n", "2\n", "Y\n"].map(String::from).to_vec(),
            blocks: vec![
                DiffBlock {
                    left: LineSpan { start: 1, len: 1 },
                    right: LineSpan { start: 1, len: 1 },
                },
                DiffBlock {
                    left: LineSpan { start: 3, len: 1 },
                    right: LineSpan { start: 3, len: 1 },
                },
            ],
        }
    }

    /// A compare view over [`two_block_diff`], cursor on the first block's
    /// row, nothing applied.
    fn diff_view_state() -> DiffViewState {
        let diff = two_block_diff();
        let rows = aligned_rows(&diff);
        DiffViewState {
            outcome: Box::new(DiffOutcome {
                kind: DiffKind::Text(Box::new(diff)),
                left: SideMeta {
                    path: "/l/app.conf".to_string(),
                    size: 8,
                    modified: None,
                    sha256: "aa".to_string(),
                },
                right: SideMeta {
                    path: "/srv/app.conf".to_string(),
                    size: 8,
                    modified: None,
                    sha256: "bb".to_string(),
                },
            }),
            rows,
            decisions: vec![BlockDecision::Keep, BlockDecision::Keep],
            cursor: 1,
            scroll: std::cell::Cell::new(0),
            sides: Box::new(DiffSides {
                left: DiffSideSpec::Local {
                    path: "/l/app.conf".to_string(),
                },
                right: DiffSideSpec::Remote {
                    path: "/srv/app.conf".to_string(),
                },
            }),
            confirming: false,
        }
    }

    fn decisions(app: &App) -> Vec<BlockDecision> {
        match &app.view.file_manager.popup {
            Some(FileManagerPopup::DiffView(dv)) => dv.decisions.clone(),
            _ => panic!("no compare view open"),
        }
    }

    #[tokio::test]
    async fn toggling_the_block_under_the_cursor_cycles_its_decision() {
        let mut app = App::default();
        app.view.file_manager.popup = Some(FileManagerPopup::DiffView(diff_view_state()));
        // The equal row above the block decides nothing.
        app.process_action(Some(AppAction::FmDiffCursor(-1)))
            .await
            .unwrap();
        app.process_action(Some(AppAction::FmDiffToggleBlock))
            .await
            .unwrap();
        assert_eq!(decisions(&app), [BlockDecision::Keep, BlockDecision::Keep]);
        // Back onto the first block's row: Space cycles that block only,
        // keep → to-right → to-left → keep.
        app.process_action(Some(AppAction::FmDiffCursor(1)))
            .await
            .unwrap();
        app.process_action(Some(AppAction::FmDiffToggleBlock))
            .await
            .unwrap();
        assert_eq!(
            decisions(&app),
            [BlockDecision::ToRight, BlockDecision::Keep]
        );
        app.process_action(Some(AppAction::FmDiffToggleBlock))
            .await
            .unwrap();
        assert_eq!(
            decisions(&app),
            [BlockDecision::ToLeft, BlockDecision::Keep]
        );
        app.process_action(Some(AppAction::FmDiffToggleBlock))
            .await
            .unwrap();
        assert_eq!(decisions(&app), [BlockDecision::Keep, BlockDecision::Keep]);
        // Apply-all points every block to the right; reset keeps every one.
        app.process_action(Some(AppAction::FmDiffSetAll(true)))
            .await
            .unwrap();
        assert_eq!(
            decisions(&app),
            [BlockDecision::ToRight, BlockDecision::ToRight]
        );
        app.process_action(Some(AppAction::FmDiffSetAll(false)))
            .await
            .unwrap();
        assert_eq!(decisions(&app), [BlockDecision::Keep, BlockDecision::Keep]);
    }

    #[tokio::test]
    async fn the_confirm_write_waits_for_the_queue_and_a_session() {
        let mut app = App::default();
        let mut dv = diff_view_state();
        dv.decisions = vec![BlockDecision::ToRight, BlockDecision::Keep];
        app.view.file_manager.popup = Some(FileManagerPopup::DiffView(dv));
        // A batch still running: the write waits, nothing is enqueued, the
        // view stays open behind the answer.
        app.view.file_manager.pending_ops = 1;
        app.process_action(Some(AppAction::FmDiffConfirmWrite))
            .await
            .unwrap();
        assert!(app.sftp_queue.is_empty());
        assert!(matches!(
            app.view.file_manager.popup,
            Some(FileManagerPopup::DiffView(_))
        ));
        assert_eq!(
            app.view.status_message.as_deref(),
            Some("Wait for the running operation to finish.")
        );
        // Queue idle but no session open: the remote write cannot go either.
        app.view.file_manager.pending_ops = 0;
        app.process_action(Some(AppAction::FmDiffConfirmWrite))
            .await
            .unwrap();
        assert!(app.sftp_queue.is_empty());
        assert_eq!(
            app.view.status_message.as_deref(),
            Some("Not connected to a host.")
        );
    }

    #[tokio::test]
    async fn a_confirm_write_merges_applied_blocks_into_a_local_target() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let path = tmp.path().join("app.conf");
        std::fs::write(&path, "1\nX\n2\nY\n").expect("seed");
        let mut app = App::default();
        let mut dv = diff_view_state();
        dv.decisions = vec![BlockDecision::ToRight, BlockDecision::Keep];
        dv.sides = Box::new(DiffSides {
            left: DiffSideSpec::Remote {
                path: "/srv/app.conf".to_string(),
            },
            right: DiffSideSpec::Local {
                path: path.to_string_lossy().into_owned(),
            },
        });
        app.view.file_manager.popup = Some(FileManagerPopup::DiffView(dv));
        app.process_action(Some(AppAction::FmDiffConfirmWrite))
            .await
            .unwrap();
        assert_eq!(app.view.status_message.as_deref(), Some("Wrote the merge."));
        // The write is inline: the view stays open on its (now stale)
        // outcome, and with no session there is no re-compare to run.
        assert!(matches!(
            app.view.file_manager.popup,
            Some(FileManagerPopup::DiffView(_))
        ));
        assert!(!app.view.file_manager.diff_comparing);
        assert!(app.view.file_manager.diff_refresh_sides.is_none());
        // The first block applied, the second kept.
        let written = std::fs::read_to_string(&path).expect("read written file");
        assert_eq!(written, "1\nA\n2\nY\n");
    }

    #[tokio::test]
    async fn a_confirm_write_writes_both_sides_of_a_local_pair() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let left_path = tmp.path().join("left.conf");
        let right_path = tmp.path().join("right.conf");
        std::fs::write(&left_path, "1\nA\n2\nB\n").expect("seed left");
        std::fs::write(&right_path, "1\nX\n2\nY\n").expect("seed right");
        let mut app = App::default();
        let mut dv = diff_view_state();
        // Block 0 to the right, block 1 to the left: each side gets one
        // block's other-side lines.
        dv.decisions = vec![BlockDecision::ToRight, BlockDecision::ToLeft];
        dv.sides = Box::new(DiffSides {
            left: DiffSideSpec::Local {
                path: left_path.to_string_lossy().into_owned(),
            },
            right: DiffSideSpec::Local {
                path: right_path.to_string_lossy().into_owned(),
            },
        });
        app.view.file_manager.popup = Some(FileManagerPopup::DiffView(dv));
        app.process_action(Some(AppAction::FmDiffConfirmWrite))
            .await
            .unwrap();
        assert_eq!(app.view.status_message.as_deref(), Some("Wrote the merge."));
        // The view stays open, waiting for the re-compare it cannot run
        // without a session.
        assert!(matches!(
            app.view.file_manager.popup,
            Some(FileManagerPopup::DiffView(_))
        ));
        assert!(!app.view.file_manager.diff_comparing);
        // Both files land at the merged content: the left took block 1's
        // `Y` (to the left), the right took block 0's `A` (to the right).
        let left = std::fs::read_to_string(&left_path).expect("read left");
        let right = std::fs::read_to_string(&right_path).expect("read right");
        assert_eq!(left, "1\nA\n2\nY\n");
        assert_eq!(right, "1\nA\n2\nY\n");
    }

    #[tokio::test]
    async fn a_drained_write_back_re_compared_or_closes_cleanly() {
        // The intent a compare write-back leaves behind: the sides to
        // re-compare once the queue drains, its progress popup covering the
        // view.
        let mut app = App::default();
        app.view.file_manager.pending_ops = 1;
        app.view.file_manager.diff_refresh_sides = Some(Box::new(DiffSides {
            left: DiffSideSpec::Local {
                path: "/l/app.conf".to_string(),
            },
            right: DiffSideSpec::Remote {
                path: "/srv/app.conf".to_string(),
            },
        }));
        app.view.file_manager.popup = Some(FileManagerPopup::TransferProgress {
            transfer_id: 0,
            filename: "app.conf".to_string(),
            done: 0,
            total: 0,
        });
        // Without a session the re-compare is refused: the intent is spent,
        // the progress closes cleanly, nothing is enqueued.
        done(&mut app, Ok(())).await;
        assert!(app.view.file_manager.diff_refresh_sides.is_none());
        assert!(!app.view.file_manager.diff_comparing);
        assert!(app.view.file_manager.popup.is_none());
        assert!(app.sftp_queue.is_empty());
    }

    #[tokio::test]
    async fn a_diff_ready_event_opens_the_compare_view() {
        let mut app = App::default();
        app.view.file_manager.diff_comparing = true;
        let outcome = DiffOutcome {
            kind: DiffKind::Text(Box::new(two_block_diff())),
            left: SideMeta {
                path: "/l/app.conf".to_string(),
                size: 8,
                modified: None,
                sha256: "aa".to_string(),
            },
            right: SideMeta {
                path: "/srv/app.conf".to_string(),
                size: 8,
                modified: None,
                sha256: "bb".to_string(),
            },
        };
        let sides = DiffSides {
            left: DiffSideSpec::Local {
                path: "/l/app.conf".to_string(),
            },
            right: DiffSideSpec::Remote {
                path: "/srv/app.conf".to_string(),
            },
        };
        app.handle_core_event(CoreEvent::DiffReady {
            outcome: Box::new(outcome),
            sides: Box::new(sides),
        })
        .await
        .unwrap();
        assert!(!app.view.file_manager.diff_comparing);
        let Some(FileManagerPopup::DiffView(dv)) = &app.view.file_manager.popup else {
            panic!("compare view did not open");
        };
        assert_eq!(dv.rows.len(), 4);
        assert_eq!(
            dv.decisions,
            [BlockDecision::Keep, BlockDecision::Keep],
            "fresh decisions, nothing applied"
        );
        assert_eq!(dv.cursor, 0);
    }

    #[tokio::test]
    async fn a_diff_failed_event_clears_the_wait_but_keeps_an_open_view() {
        let mut app = App::default();
        app.view.file_manager.diff_comparing = true;
        app.handle_core_event(CoreEvent::DiffFailed {
            reason: "no such file".to_string(),
        })
        .await
        .unwrap();
        assert!(!app.view.file_manager.diff_comparing);
        assert!(app.view.file_manager.popup.is_none());
        assert_eq!(
            app.view.status_message.as_deref(),
            Some("Compare failed: no such file")
        );
        // A view already open — a swap that failed — stands; only the wait
        // clears and the reason is reported.
        app.view.file_manager.popup = Some(FileManagerPopup::DiffView(diff_view_state()));
        app.view.file_manager.diff_comparing = true;
        app.handle_core_event(CoreEvent::DiffFailed {
            reason: "login refused".to_string(),
        })
        .await
        .unwrap();
        assert!(!app.view.file_manager.diff_comparing);
        assert!(matches!(
            app.view.file_manager.popup,
            Some(FileManagerPopup::DiffView(_))
        ));
        assert_eq!(
            app.view.status_message.as_deref(),
            Some("Compare failed: login refused")
        );
    }
}
