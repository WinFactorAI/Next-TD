<script lang="ts">
  // A live SFTP tab (tech-gui.md §3.2). One instance per SFTP session, kept mounted for
  // the session's life — hidden, not destroyed, when another entity is active — so pane
  // state survives tab switches. Opens the session on mount, drives both panes via the
  // sftp_* commands, and reads its per-session state from the sftp store (fed by the
  // `sftp-*` events, §3.4). Local browsing uses list_local_dir (returns directly);
  // remote uses sftp_list (arrives as an event). Semantic tokens only (§5.1).
  import { onMount, onDestroy } from 'svelte';
  import { get } from 'svelte/store';
  import { homeDir } from '@tauri-apps/api/path';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { Button, Icon } from '$lib/theme';
  import Modal from '$lib/components/Modal.svelte';
  import FileViewer from '$lib/components/FileViewer.svelte';
  import DiffDialog from '$lib/components/DiffDialog.svelte';
  import DiffViewer from '$lib/components/DiffViewer.svelte';
  import RelayDialog from '$lib/components/RelayDialog.svelte';
  import Select from '$lib/components/Select.svelte';
  import SftpPane from './SftpPane.svelte';
  import type { DiffResultDto, FileEntryDto } from '$lib/bindings';
  import { sessions, type Session } from '$lib/stores/sessions';
  import {
    sftp,
    markedEntries,
    dragPayload,
    clashCount,
    repeatedName,
    formatBytes,
    rootOf,
    baseName,
    isPlainName,
    joinRemote,
    joinLocal,
    transferState,
    CANCELLED,
    type PaneSide
  } from '$lib/stores/sftp';
  import { lastError } from '$lib/stores/notifications';
  import { maskText } from '$lib/stores/streamer';
  import { t, translate } from '$lib/i18n';
  import { dropPoint, isMac, isWindows } from '$lib/platform';
  import {
    sftpOpen,
    sftpList,
    sftpClose,
    sftpUpload,
    sftpDownload,
    sftpMkdir,
    sftpRename,
    sftpDelete,
    sftpWrite,
    sftpCancel,
    sftpSearch,
    diffOpen,
    listLocalDir,
    listLocalRoots,
    previewLocalFile,
    writeLocalFile
  } from '$lib/ipc/commands';
  import { endpointDto, type DiffEndpoint } from '$lib/stores/diff';

  let { session, active }: { session: Session; active: boolean } = $props();

  let backendId = $state<number | undefined>(undefined);
  let openError = $state<string | undefined>(undefined);
  let destroyed = false;
  let mirrored: string | undefined;

  // Queued mutations, dispatched one at a time (see the pump effect). The core's SFTP
  // command channel is bounded and drops on overflow, so a large batch fired at once
  // would silently lose commands and wedge the op-done FIFO; gating on the previous
  // op's completion keeps at most one command outstanding. Transfers are flagged so a
  // cancel drops the queued ones too.
  let outbox = $state<Array<{ transfer: boolean; run: () => void }>>([]);

  // A pending mkdir/rename input. Rename carries the entry being renamed.
  let prompt = $state<{ kind: 'mkdir' | 'rename'; value: string; target?: FileEntryDto } | null>(
    null
  );

  // The marked entries being sent to another host (the relay dialog).
  let relay = $state<FileEntryDto[] | null>(null);

  // The remote file open in the viewer/editor; local files keep the quick
  // 4 KiB preview modal (v1 viewers are remote-only).
  let viewer = $state<FileEntryDto | null>(null);

  const view = $derived(backendId != null ? $sftp.get(backendId) : undefined);

  // Drive letters on Windows, where `..` stops at the drive the pane is on. A single
  // root elsewhere, and then there is nothing to switch.
  let roots = $state<string[]>([]);
  const drive = $derived(view ? rootOf(view.local.path, roots) : '');
  // What the selector shows: the drive the pane is on, back again after a drive that
  // failed to list (an empty card reader), so picking that one again still fires.
  let selectedDrive = $state('');
  $effect(() => {
    selectedDrive = drive;
  });

  async function switchDrive(root: string): Promise<void> {
    await refreshLocal(root);
    selectedDrive = drive;
  }
  const transfer = $derived(view ? transferState(view) : undefined);

  // Folders transfer whole, so the Upload/Download buttons take them like files.
  const localMarked = $derived(view ? markedEntries(view.local) : []);
  const remoteMarked = $derived(view ? markedEntries(view.remote) : []);
  const singleLocalMark = $derived(localMarked.length === 1 ? localMarked[0] : undefined);
  const singleRemoteMark = $derived(remoteMarked.length === 1 ? remoteMarked[0] : undefined);

  function errMsg(err: unknown): string {
    return err instanceof Error ? err.message : String(err);
  }

  // Only the latest local listing lands: a network drive left for another can take
  // a long time to fail, and must not then replace the pane the user is on.
  let localSeq = 0;

  async function refreshLocal(path: string): Promise<void> {
    const id = backendId;
    if (id == null) return;
    const seq = ++localSeq;
    sftp.beginLoading(id, 'local');
    try {
      const entries = await listLocalDir(path);
      if (seq === localSeq) sftp.listing(id, 'local', path, entries);
    } catch (err) {
      if (seq === localSeq) sftp.paneError(id, 'local', errMsg(err));
    }
  }

  async function loadRoots(): Promise<void> {
    try {
      roots = await listLocalRoots();
    } catch {
      roots = [];
    }
  }

  function refreshRemote(path: string): void {
    const id = backendId;
    if (id == null) return;
    sftp.beginLoading(id, 'remote');
    void sftpList(id, path).catch((err) => sftp.paneError(id, 'remote', errMsg(err)));
  }

  onMount(() => {
    void (async () => {
      let home = '/';
      try {
        home = await homeDir();
      } catch {
        home = '/';
      }
      let id: number;
      try {
        id = await sftpOpen(session.hostName);
      } catch (err) {
        sessions.setStatus(session.id, 'failed');
        openError = errMsg(err);
        lastError.set(errMsg(err));
        return;
      }
      if (destroyed) {
        void sftpClose(id).catch(() => {});
        return;
      }
      backendId = id;
      sftp.open(id, session.hostName);
      void loadRoots();
      void refreshLocal(home);
      refreshRemote('/');
    })();
  });

  onDestroy(() => {
    destroyed = true;
    if (backendId != null) {
      void sftpClose(backendId).catch(() => {});
      sftp.remove(backendId);
    }
  });

  // Mirror the store connection status to the sidebar dot (the sessions store is the
  // sidebar's source of truth); only on change, to avoid churning the sessions list.
  $effect(() => {
    if (view && view.status !== mirrored) {
      mirrored = view.status;
      sessions.setStatus(session.id, view.status);
    }
  });

  // Dispatch the next queued mutation once the previous one is acked (pending empty),
  // so at most one command is outstanding and the bounded core channel never overflows.
  $effect(() => {
    if (!view || view.pending.length > 0 || outbox.length === 0) return;
    const [next, ...rest] = outbox;
    outbox = rest;
    next.run();
  });

  // Re-list the affected pane once every queued mutation has drained — the FS changed
  // (§3.2). Gated on an empty outbox so a batch re-lists once at the end, not per op.
  $effect(() => {
    const id = backendId;
    if (id == null || !view || view.pending.length > 0 || outbox.length > 0 || !view.refresh) return;
    const target = view.refresh;
    sftp.clearRefresh(id);
    // A listing asked for meanwhile is where the user went; the old path again would
    // take the pane back. A remote one also waited in the core's queue behind the
    // transfer, so it shows the change.
    if ((target === 'local' || target === 'both') && !view.local.loading) {
      void refreshLocal(view.local.path);
    }
    if ((target === 'remote' || target === 'both') && !view.remote.loading) {
      refreshRemote(view.remote.path);
    }
  });
  // A new listing replaces whatever the last search held on screen. The
  // listing's identity is tracked in a plain variable: reading `search` here
  // would make the effect clear the very search it watches for.
  let seenListing: unknown;
  $effect(() => {
    if (!view) return;
    const listing = `${view.remote.path}\u0000${view.remote.entries.length}`;
    if (listing !== seenListing) {
      seenListing = listing;
      searchSeq++;
      search = { hits: null, searching: false, error: null };
    }
  });

  // --- Deep search over the remote root --------------------------------------------
  // One search at a time: a new one supersedes the old, whose late answer is
  // dropped by sequence. Navigating away clears the stage back to the listing.
  let search = $state<{ hits: FileEntryDto[] | null; searching: boolean; error: string | null }>({
    hits: null,
    searching: false,
    error: null
  });
  let searchSeq = 0;

  async function deepSearch(fragment: string): Promise<void> {
    const id = backendId;
    const root = view?.remote.path;
    if (id == null || root == null || !fragment) return;
    const seq = ++searchSeq;
    search = { hits: null, searching: true, error: null };
    try {
      const hits = await sftpSearch(id, root, fragment);
      if (seq !== searchSeq) return;
      search = {
        hits: hits.map((h) => ({ name: h.name, path: h.path, size: 0, isDir: h.isDir, modified: null })),
        searching: false,
        error: null
      };
    } catch (err) {
      if (seq !== searchSeq) return;
      search = { hits: [], searching: false, error: err instanceof Error ? err.message : String(err) };
    }
  }

  function navigate(side: PaneSide, entry: FileEntryDto): void {
    if (side === 'local') void refreshLocal(entry.path);
    else refreshRemote(entry.path);
  }

  function toggleMark(side: PaneSide, path: string): void {
    if (backendId != null) sftp.toggleMark(backendId, side, path);
  }

  async function preview(side: PaneSide, entry: FileEntryDto): Promise<void> {
    const id = backendId;
    if (id == null) return;
    if (side === 'local') {
      try {
        const content = await previewLocalFile(entry.path);
        sftp.setPreview(id, { path: entry.path, content });
      } catch (err) {
        lastError.set(errMsg(err));
      }
    } else {
      viewer = entry;
    }
  }

  // The viewer's save: the whole-file write takes the op queue like any other
  // mutation, so it serialises behind/in front of transfers, reports progress,
  // can be cancelled, and re-lists the remote pane when it lands.
  function saveFile(content: string): void {
    const id = backendId;
    const target = viewer;
    if (id == null || !target) return;
    enqueue(
      [
        () => {
          sftp.pushOp(id, { kind: 'write', name: target.name, refresh: 'remote' });
          void sftpWrite(id, target.path, content).catch(onDispatchError(id));
        }
      ],
      true
    );
  }

  // --- File compare ----------------------------------------------------------------
  // The marked file that starts a compare (its side and entry), and the
  // compare the viewer shows: the outcome plus both resolved sides — kept
  // here so a swap can re-run it and the write-back knows where the target
  // lives.
  let diffDialog = $state<{ side: PaneSide; entry: FileEntryDto } | null>(null);

  interface DiffStage {
    result: DiffResultDto;
    left: DiffEndpoint;
    right: DiffEndpoint;
  }
  let diffStage = $state<DiffStage | null>(null);
  let diffBusy = $state(false);

  function openDiff(side: PaneSide): void {
    const entry = side === 'local' ? singleLocalMark : singleRemoteMark;
    if (!entry) return;
    diffDialog = { side, entry };
  }

  // A compare in flight keeps the viewer on its old outcome until the new one
  // lands (a swap); `diffBusy` stands its controls down meanwhile.
  async function runDiff(left: DiffEndpoint, right: DiffEndpoint): Promise<void> {
    diffBusy = true;
    try {
      const result = await diffOpen(endpointDto(left), endpointDto(right));
      diffStage = { result, left, right };
    } catch (err) {
      lastError.set(errMsg(err));
    } finally {
      diffBusy = false;
    }
  }

  /** The dialog's compare landed: hand its outcome and sides to the viewer. */
  function onDiffCompare(result: DiffResultDto, left: DiffEndpoint, right: DiffEndpoint): void {
    diffDialog = null;
    diffStage = { result, left, right };
  }

  /** Exchange the sides and re-compare — the apply direction (left → right)
   *  is the only one there is, so the other way round is this way round. */
  function swapDiff(): void {
    const stage = diffStage;
    if (!stage || diffBusy) return;
    void runDiff(stage.right, stage.left);
  }

  // The compare's write-back: each side with an applied block gets its merge,
  // by its own write path — a local one directly, a remote one through the
  // owning session's op queue (the same as the viewer's save — progress,
  // cancellation, the pane re-listed). The view stays open; once both writes
  // have landed, the compare re-runs on the same sides and the fresh result
  // replaces the old one in place.
  async function saveDiff(leftMerged: string | null, rightMerged: string | null): Promise<void> {
    const stage = diffStage;
    if (!stage) return;
    for (const [side, merged] of [
      [stage.left, leftMerged],
      [stage.right, rightMerged]
    ] as const) {
      if (merged == null) continue;
      if (side.place === 'local') {
        await writeLocalFile(side.path, merged);
        // The pane's listing shows the new size and mtime.
        if (view) void refreshLocal(view.local.path);
      } else {
        const id = side.sessionId ?? backendId;
        if (id == null) throw new Error('no file session');
        // The op queue gives the write its progress and its place in line,
        // but the invoke only dispatches — the bytes land when the core's
        // op-done event pops the op. Await that pop, so the re-compare below
        // reads the file as it is after the write, and a failed write
        // surfaces here (the viewer keeps its old diff).
        const queued = get(sftp).get(id)?.pending.length ?? 0;
        sftp.pushOp(id, { kind: 'write', name: baseName(side.path), refresh: 'remote' });
        try {
          await sftpWrite(id, side.path, merged);
        } catch (err) {
          // A rejected dispatch would otherwise wedge the op-done FIFO.
          onDispatchError(id)(err);
          throw err;
        }
        await waitForPendingOps(id, queued);
      }
    }
    void runDiff(stage.left, stage.right);
  }

  /** Resolves when the session's pending ops drop back to `queued` — the op
   *  this caller pushed has had its op-done (FIFO, so every op ahead of it
   *  is done too). Rejects when that op failed. */
  function waitForPendingOps(id: number, queued: number): Promise<void> {
    return new Promise((resolve, reject) => {
      const unsubscribe = sftp.subscribe((sessions) => {
        const session = sessions.get(id);
        if ((session?.pending.length ?? 0) > queued) return;
        unsubscribe();
        // The just-popped op is the newest history entry; its outcome is ours.
        const done = session?.history.at(-1);
        if (done && !done.ok) {
          reject(new Error(done.error ?? translate('sftp.operationFailed')));
        } else {
          resolve();
        }
      });
    });
  }

  function closeDiff(): void {
    const stage = diffStage;
    diffStage = null;
    // The hidden sessions the compare opened for its other-host sides belong
    // to it; the tab's own session stays.
    const self = backendId;
    for (const side of [stage?.left, stage?.right]) {
      if (side?.place === 'otherHost' && side.sessionId != null && side.sessionId !== self) {
        sftp.remove(side.sessionId);
        void sftpClose(side.sessionId).catch(() => {});
      }
    }
  }

  // If a mutating invoke itself rejects (it never does for a normal enqueue, but an IPC
  // failure could), pop its pending op so the dispatch pump does not wedge.
  function onDispatchError(id: number): (err: unknown) => void {
    return (err) => {
      lastError.set(errMsg(err));
      sftp.opDone(id, false, errMsg(err));
    };
  }

  function enqueue(actions: Array<() => void>, transfer = false): void {
    if (!actions.length) return;
    // Clear the prior batch's lingering error only when starting from idle. Piling onto a
    // batch that is still draining must not wipe a failure it already recorded (that error
    // stays visible until the next fresh action — see applyOpDone).
    const draining = outbox.length > 0 || (view?.pending.length ?? 0) > 0;
    if (backendId != null && !draining) sftp.clearError(backendId);
    outbox = [...outbox, ...actions.map((run) => ({ transfer, run }))];
  }

  // Stops the running transfer and drops the queued ones; the core cancels what was
  // sent before this, so a transfer started afterwards runs.
  function cancelTransfers(): void {
    const id = backendId;
    if (id == null) return;
    outbox = outbox.filter((op) => !op.transfer);
    void sftpCancel(id).catch((err) => lastError.set(errMsg(err)));
  }

  // A transfer held back until the user agrees to replace what is there.
  let overwrite = $state<{ count: number; dir: string; run: () => void } | null>(null);

  // Runs a transfer of `names` into `dir`, asking first when the listing on show there
  // already has some of them. A folder row's listing is unknown, so a drop on one goes.
  // Two items bound for one name do not go: the second would replace the first unasked.
  function unlessClashing(side: PaneSide, names: string[], dir: string, run: () => void): void {
    const pane = view?.[side];
    const caseless = side === 'local' && (isWindows || isMac);
    const twice = repeatedName(names, caseless);
    if (twice) {
      lastError.set(translate('sftp.err.twice', { name: twice, dir }));
      return;
    }
    const count = pane?.path === dir ? clashCount(names, pane.entries, caseless) : 0;
    if (count > 0) overwrite = { count, dir, run };
    else run();
  }

  function replace(): void {
    const run = overwrite?.run;
    overwrite = null;
    run?.();
  }

  // `dir` defaults to the other pane's current directory; a drop onto a folder row
  // passes that folder instead.
  function upload(files: Array<Pick<FileEntryDto, 'name' | 'path'>>, dir = view?.remote.path): void {
    const id = backendId;
    if (id == null || !view || dir == null) return;
    unlessClashing('remote', files.map((file) => file.name), dir, () =>
      enqueue(
        files.map((file) => () => {
          sftp.pushOp(id, { kind: 'upload', name: file.name, refresh: 'remote' });
          void sftpUpload(id, file.path, joinRemote(dir, file.name)).catch(onDispatchError(id));
        }),
        true
      )
    );
  }

  // The local path is the listed name joined onto `dir`, so only a plain name goes.
  function download(files: FileEntryDto[], dir = view?.local.path): void {
    const id = backendId;
    if (id == null || !view || dir == null) return;
    const odd = files.find((file) => !isPlainName(file.name, isWindows));
    if (odd) lastError.set(translate('sftp.err.notPlain', { name: odd.name }));
    const plain = files.filter((file) => isPlainName(file.name, isWindows));
    unlessClashing('local', plain.map((file) => file.name), dir, () =>
      enqueue(
        plain.map((file) => () => {
          sftp.pushOp(id, { kind: 'download', name: file.name, refresh: 'local' });
          void sftpDownload(id, joinLocal(dir, file.name), file.path).catch(onDispatchError(id));
        }),
        true
      )
    );
  }

  // --- Drag and drop -----------------------------------------------------------------
  // Pane to pane uses pointer events, not HTML5 drag and drop: Tauri's native file-drop
  // handler (on by default, and needed for drops from the OS below) swallows HTML5 drag
  // events in WebView2. A press becomes a drag only past DRAG_THRESHOLD px, so a click
  // still navigates or previews.
  const DRAG_THRESHOLD = 5;

  interface DropTarget {
    side: PaneSide;
    /** The directory the drop lands in: a folder row under the pointer, else the
     *  pane's current directory. */
    dir: string;
    /** Set when `dir` is a folder row, for its highlight. */
    row?: string;
  }

  let root = $state<HTMLElement>();
  let press: { side: PaneSide; entry: FileEntryDto; x: number; y: number } | null = null;
  let drag = $state<{
    from: PaneSide;
    files: FileEntryDto[];
    x: number;
    y: number;
    target: DropTarget | null;
  } | null>(null);
  // The press went past the threshold, carrying something or not (`..`): the release
  // must not click the row it ends on, even after Escape.
  let moved = false;
  let swallowClick = false;
  // A drag from the OS hovering this view, for the remote pane's highlight.
  let osDrop = $state<DropTarget | null>(null);

  function endGesture(): void {
    press = null;
    drag = null;
    moved = false;
  }

  // A hidden view lets go of what it held (§2): no ghost over the entity now shown, no
  // transfer from a release there, and no Replace prompt to come back with a stale count.
  $effect(() => {
    if (!active) {
      endGesture();
      osDrop = null;
      overwrite = null;
    }
  });

  /** This view's pane (and folder row, if any) under a viewport point. Below the panes,
   *  on the transfer strip, a point goes to the pane above it. */
  function dropTargetAt(x: number, y: number): DropTarget | null {
    if (!view || !root) return null;
    const el = document.elementFromPoint(x, y);
    if (!el || !root.contains(el)) return null;
    const paneEl =
      el.closest<HTMLElement>('[data-pane]') ??
      [...root.querySelectorAll<HTMLElement>('[data-pane]')].find((pane) => {
        const r = pane.getBoundingClientRect();
        return x >= r.left && x < r.right;
      });
    const side = paneEl?.dataset.pane;
    if (side !== 'local' && side !== 'remote') return null;
    const row = el.closest<HTMLElement>('[data-dir-path]')?.dataset.dirPath;
    return { side, dir: row ?? view[side].path, row };
  }

  function startPress(side: PaneSide, entry: FileEntryDto, e: PointerEvent): void {
    if (e.button !== 0 || !view || !active) return;
    press = { side, entry, x: e.clientX, y: e.clientY };
    moved = false;
  }

  function onPointerMove(e: PointerEvent): void {
    if (!press && !drag) return;
    // The button came up where no pointerup reached this window.
    if ((e.buttons & 1) === 0) {
      endGesture();
      return;
    }
    if (drag) {
      const target = dropTargetAt(e.clientX, e.clientY);
      drag = {
        ...drag,
        x: e.clientX,
        y: e.clientY,
        target: target && target.side !== drag.from ? target : null
      };
      return;
    }
    if (!press || !view) return;
    if (Math.hypot(e.clientX - press.x, e.clientY - press.y) < DRAG_THRESHOLD) return;
    moved = true;
    const files = dragPayload(view[press.side], press.entry);
    const from = press.side;
    press = null;
    if (files.length === 0) return;
    drag = { from, files, x: e.clientX, y: e.clientY, target: null };
  }

  function onPointerUp(): void {
    const done = drag;
    if (moved) {
      swallowClick = true;
      setTimeout(() => (swallowClick = false), 0);
    }
    endGesture();
    if (!active || !done?.target) return;
    if (done.from === 'local') upload(done.files, done.target.dir);
    else download(done.files, done.target.dir);
  }

  function onKeyDown(e: KeyboardEvent): void {
    if (e.key === 'Escape' && drag) drag = null;
  }

  // Drops from the OS file manager, with absolute paths and a position in the webview's
  // own pixels. Only the remote pane accepts them; every SFTP view stays mounted, so
  // only the visible one reacts.
  onMount(() => {
    let unlisten: (() => void) | undefined;
    let webview: ReturnType<typeof getCurrentWebview>;
    try {
      webview = getCurrentWebview();
    } catch {
      // Off the Tauri runtime there is no webview to drop onto; pane to pane still works.
      return;
    }
    // Read again as each drag comes in: the window may have moved to a screen of
    // another scale.
    let scale: number | null = null;
    const readScale = () =>
      void webview.window
        .scaleFactor()
        .then((s) => (scale = s))
        .catch(() => {});
    readScale();
    void webview
      .onDragDropEvent((event) => {
        if (!active || !view) return;
        const p = event.payload;
        if (p.type === 'leave') {
          osDrop = null;
          return;
        }
        if (p.type === 'enter') readScale();
        const at = dropPoint(p.position, scale);
        const target = dropTargetAt(at.x, at.y);
        const remote = target?.side === 'remote' ? target : null;
        if (p.type === 'drop') {
          osDrop = null;
          if (remote) uploadDropped(p.paths, remote.dir);
        } else {
          osDrop = remote;
        }
      })
      .then((fn) => {
        if (destroyed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => unlisten?.();
  });

  // Dropped paths upload as they are: the core tells files from folders and walks the
  // folders.
  function uploadDropped(paths: string[], dir: string): void {
    const items = paths.map((path) => ({ path, name: baseName(path) }));
    if (items.some((item) => !item.name)) lastError.set(translate('sftp.err.drive'));
    upload(items.filter((item) => item.name), dir);
  }

  function guarded<T>(fn: (arg: T) => void): (arg: T) => void {
    return (arg) => {
      if (!swallowClick) fn(arg);
    };
  }

  function remove(): void {
    const id = backendId;
    if (id == null) return;
    enqueue(
      remoteMarked.map((entry) => () => {
        sftp.pushOp(id, { kind: 'delete', name: entry.name, refresh: 'remote' });
        void sftpDelete(id, entry.path).catch(onDispatchError(id));
      })
    );
  }

  function openPrompt(kind: 'mkdir' | 'rename'): void {
    if (kind === 'rename' && singleRemoteMark) {
      prompt = { kind, value: singleRemoteMark.name, target: singleRemoteMark };
    } else if (kind === 'mkdir') {
      prompt = { kind, value: '' };
    }
  }

  function submitPrompt(): void {
    const id = backendId;
    if (id == null || !view || !prompt) return;
    const value = prompt.value.trim();
    if (!value) return;
    const dir = view.remote.path;
    if (prompt.kind === 'mkdir') {
      enqueue([
        () => {
          sftp.pushOp(id, { kind: 'mkdir', refresh: 'remote' });
          void sftpMkdir(id, joinRemote(dir, value)).catch(onDispatchError(id));
        }
      ]);
    } else if (prompt.target) {
      const from = prompt.target.path;
      enqueue([
        () => {
          sftp.pushOp(id, { kind: 'rename', refresh: 'remote' });
          void sftpRename(id, from, joinRemote(dir, value)).catch(onDispatchError(id));
        }
      ]);
    }
    prompt = null;
  }

  function closePreview(): void {
    if (backendId != null) sftp.clearPreview(backendId);
  }

  function transferPercent(done: number, total: number): number {
    return total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0;
  }

  const toolBtn =
    'inline-flex items-center gap-1 rounded-full border border-default px-2 py-1 text-xs ' +
    'font-medium text-muted transition hover:border-strong hover:bg-accent hover:text-accent-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus ' +
    'disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent ' +
    'disabled:hover:text-muted disabled:hover:border-default';
  const driveSelect =
    'rounded-full border border-default bg-surface py-1 pl-2.5 text-xs font-medium text-muted ' +
    'transition hover:border-strong hover:text-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus';
  const field =
    'w-full rounded-lg bg-surface-inset px-3 py-2 text-sm text-fg outline-none ' +
    'focus-visible:ring-2 focus-visible:ring-focus placeholder:text-faint';
</script>

<svelte:window
  onpointermove={onPointerMove}
  onpointerup={onPointerUp}
  onpointercancel={endGesture}
  onkeydown={onKeyDown}
/>

{#if active && drag}
  <!-- Follows the pointer; pointer-events-none so the pane under it stays hit-testable. -->
  <div
    class="pointer-events-none fixed z-50 flex items-center gap-1.5 rounded-full border border-default
      bg-surface px-3 py-1.5 text-xs font-medium text-fg shadow-soft
      {drag.target ? '' : 'opacity-70'}"
    style="left: {drag.x + 14}px; top: {drag.y + 14}px"
    aria-hidden="true"
  >
    <Icon name={drag.from === 'local' ? 'upload' : 'download'} size={13} />
    {drag.files.length === 1 ? drag.files[0].name : $t('sftp.dragCount', { count: drag.files.length })}
  </div>
{/if}

<!-- bg-surface fills behind the macOS traffic lights (no seam); the pt insets the
     panes below them. The select-none while dragging keeps the drag from selecting text. -->
<div
  bind:this={root}
  class="absolute inset-0 flex flex-col bg-surface pt-[var(--titlebar-h)]
    {active ? '' : 'hidden'} {drag ? 'cursor-grabbing select-none' : ''}"
>
  {#if openError}
    <div class="flex flex-1 flex-col items-center justify-center gap-2 p-10 text-center">
      <p class="font-medium">{$t('sftp.openFailed', { host: session.hostName })}</p>
      <p class="max-w-md text-sm text-muted">{$maskText(openError)}</p>
    </div>
  {:else if !view}
    <div class="flex flex-1 items-center justify-center p-10 text-center">
      <p class="text-sm text-muted">{$t('sftp.connecting', { host: session.hostName })}</p>
    </div>
  {:else}
    <div class="grid min-h-0 flex-1 grid-cols-2 divide-x divide-default">
      <SftpPane
        title={$t('sftp.local')}
        side="local"
        pane={view.local}
        dropActive={drag?.target?.side === 'local'}
        dropDir={drag?.target?.side === 'local' ? drag.target.row : undefined}
        onNavigate={guarded((e) => navigate('local', e))}
        onToggleMark={(p) => toggleMark('local', p)}
        onPreview={guarded((e) => preview('local', e))}
        onDragStart={(entry, e) => startPress('local', entry, e)}
      >
        {#snippet toolbar()}
          {#if roots.length > 1}
            <Select
              bind:value={selectedDrive}
              class={driveSelect}
              aria-label={$t('sftp.localDrive')}
              title={$t('sftp.switchDrive')}
              onchange={(e) => switchDrive(e.currentTarget.value)}
            >
              {#if !drive}
                <option value="" disabled>{$t('sftp.drive')}</option>
              {/if}
              {#each roots as root (root)}
                <option value={root}>{root.replace(/[\\/]$/, '')}</option>
              {/each}
            </Select>
          {/if}
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.uploadTitle')}
            disabled={localMarked.length === 0}
            onclick={() => upload(localMarked)}
          >
            <Icon name="upload" size={13} />
            {$t('sftp.upload')}
          </button>
          <!-- Compares the marked file with another one — local, this host,
               or another host — block by block, applied left → right. -->
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.diff.compareTitle')}
            disabled={!singleLocalMark}
            onclick={() => openDiff('local')}
          >
            <Icon name="compare" size={13} />
            {$t('sftp.diff.compare')}
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.refresh')}
            aria-label={$t('sftp.refreshLocal')}
            onclick={() => {
              // A drive plugged in since shows up too.
              void loadRoots();
              void refreshLocal(view.local.path);
            }}
          >
            <Icon name="refresh" size={13} />
          </button>
        {/snippet}
      </SftpPane>

      <SftpPane
        title={session.hostName}
        side="remote"
        pane={view.remote}
        dropActive={drag?.target?.side === 'remote' || osDrop != null}
        dropDir={drag?.target?.side === 'remote' ? drag.target.row : osDrop?.row}
        onNavigate={guarded((e) => navigate('remote', e))}
        onToggleMark={(p) => toggleMark('remote', p)}
        onPreview={guarded((e) => preview('remote', e))}
        onDragStart={(entry, e) => startPress('remote', entry, e)}
        {search}
        onDeepSearch={(q) => void deepSearch(q)}
      >
        {#snippet toolbar()}
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.downloadTitle')}
            disabled={remoteMarked.length === 0}
            onclick={() => download(remoteMarked)}
          >
            <Icon name="download" size={13} />
            {$t('sftp.download')}
          </button>
          <!-- Compares the marked file with another one — the same-named
               local file by default, or any file on any host. -->
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.diff.compareTitle')}
            disabled={!singleRemoteMark}
            onclick={() => openDiff('remote')}
          >
            <Icon name="compare" size={13} />
            {$t('sftp.diff.compare')}
          </button>
          <!-- Relays the marked entries to another host, streaming through the
               app — no local landing. -->
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.relayTitle')}
            disabled={remoteMarked.length === 0}
            onclick={() => (relay = remoteMarked)}
          >
            <Icon name="sync" size={13} />
            {$t('sftp.relay')}
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.newFolder')}
            onclick={() => openPrompt('mkdir')}
          >
            <Icon name="plus" size={13} />
            {$t('sftp.folder')}
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.renameMarked')}
            disabled={!singleRemoteMark}
            onclick={() => openPrompt('rename')}
          >
            <Icon name="edit" size={13} />
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.deleteMarked')}
            aria-label={$t('sftp.deleteMarked')}
            disabled={remoteMarked.length === 0}
            onclick={remove}
          >
            <Icon name="trash" size={13} />
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.refresh')}
            aria-label={$t('sftp.refreshRemote')}
            onclick={() => refreshRemote(view.remote.path)}
          >
            <Icon name="refresh" size={13} />
          </button>
        {/snippet}
      </SftpPane>
    </div>

    {#if transfer}
      <div class="shrink-0 border-t border-default px-4 py-2.5" aria-label={$t('sftp.transferProgress')}>
        <div class="flex items-center justify-between gap-3 text-xs text-muted">
          <span class="min-w-0 truncate">
            {transfer.preparing
              ? $t('sftp.preparing')
              : transfer.kind === 'upload'
                ? $t('sftp.uploading')
                : transfer.kind === 'relay'
                  ? $t('sftp.relaying')
                  : transfer.kind === 'write'
                    ? $t('sftp.writing')
                    : $t('sftp.downloading')}
            <span class="font-mono text-fg">{transfer.name}</span>{transfer.preparing ? '…' : ''}
          </span>
          <span class="flex shrink-0 items-center gap-3">
            {#if !transfer.preparing}
              <span class="tabular-nums">
                {formatBytes(transfer.done)}{transfer.total > 0
                  ? ` / ${formatBytes(transfer.total)}`
                  : ''}
              </span>
            {/if}
            <button
              type="button"
              class={toolBtn}
              title={$t('sftp.cancelTransfer')}
              aria-label={$t('sftp.cancelTransfer')}
              onclick={cancelTransfers}
            >
              <Icon name="close" size={13} />
              {$t('common.cancel')}
            </button>
          </span>
        </div>
        <div class="mt-1.5 h-1.5 overflow-hidden rounded-full bg-surface-inset">
          {#if transfer.preparing}
            <!-- No size yet, so no fraction to show: a pulse says it is working. -->
            <div class="h-full w-1/3 rounded-full bg-accent motion-safe:animate-pulse"></div>
          {:else}
            <div
              class="h-full rounded-full bg-accent transition-[width]"
              style="width: {transferPercent(transfer.done, transfer.total)}%"
            ></div>
          {/if}
        </div>
      </div>
    {:else if view.error}
      <!-- A cancel the user asked for is news, not a failure. -->
      <div
        class="shrink-0 border-t border-default px-4 py-2 text-xs
          {view.error === CANCELLED ? 'text-muted' : 'text-status-crit'}"
      >
        {$maskText(view.error)}
      </div>
    {/if}

    <!-- Inside the (hidden-when-inactive) root on purpose: a viewer with unsaved
         edits survives a tab switch — it simply hides with its pane and comes
         back as it was, instead of silently discarding the changes. -->
    {#if viewer && backendId != null}
      <FileViewer
        sourceId={backendId}
        entry={viewer}
        onSave={saveFile}
        onClose={() => (viewer = null)}
      />
    {/if}

    {#if diffDialog && backendId != null && view}
      <DiffDialog
        sourceId={backendId}
        hostName={session.hostName}
        source={diffDialog}
        localPath={view.local.path}
        remotePath={view.remote.path}
        onCompare={onDiffCompare}
        onClose={() => (diffDialog = null)}
      />
    {/if}

    {#if diffStage}
      <DiffViewer
        result={diffStage.result}
        left={diffStage.left}
        right={diffStage.right}
        busy={diffBusy}
        onSwap={swapDiff}
        onSave={saveDiff}
        onClose={closeDiff}
      />
    {/if}
  {/if}
</div>

{#if active && relay && backendId != null}
  <RelayDialog
    sourceId={backendId}
    hostName={session.hostName}
    items={relay}
    onClose={() => (relay = null)}
  />
{/if}

{#if active && prompt}
  <Modal
    label={prompt.kind === 'mkdir' ? $t('sftp.newFolder') : $t('sftp.rename')}
    onClose={() => (prompt = null)}
  >
    <form
      onsubmit={(e) => {
        e.preventDefault();
        submitPrompt();
      }}
    >
      <header class="border-b border-default px-5 py-3.5">
        <h2 class="text-sm font-semibold">
          {prompt.kind === 'mkdir'
            ? $t('sftp.newFolder')
            : $t('sftp.renameEntry', { name: prompt.target?.name ?? '' })}
        </h2>
      </header>
      <div class="px-5 py-4">
        <!-- svelte-ignore a11y_autofocus -->
        <input
          autofocus
          bind:value={prompt.value}
          class={field}
          placeholder={prompt.kind === 'mkdir' ? $t('sftp.folderName') : $t('sftp.newName')}
          aria-label={prompt.kind === 'mkdir' ? $t('sftp.folderName') : $t('sftp.newName')}
        />
      </div>
      <footer class="flex justify-end gap-2 border-t border-default px-5 py-3">
        <button
          type="button"
          class="rounded-full px-4 py-2 text-sm text-muted transition hover:bg-surface-inset hover:text-fg"
          onclick={() => (prompt = null)}
        >
          {$t('common.cancel')}
        </button>
        <button
          type="submit"
          class="rounded-full bg-accent px-5 py-2 text-sm font-medium text-accent-fg transition hover:opacity-90 disabled:opacity-50"
          disabled={!prompt.value.trim()}
        >
          {prompt.kind === 'mkdir' ? $t('sftp.create') : $t('sftp.rename')}
        </button>
      </footer>
    </form>
  </Modal>
{/if}

{#if active && overwrite}
  <Modal label={$t('sftp.replaceTitle')} onClose={() => (overwrite = null)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('sftp.replaceTitle')}</h2>
      <p class="text-sm text-muted">
        {$t('sftp.replace.pre', { count: overwrite.count })}
        <span class="font-mono">{overwrite.dir}</span>{$t('sftp.replace.post')}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (overwrite = null)}>{$t('common.cancel')}</Button>
        <Button variant="primary" onclick={replace}>{$t('sftp.replace')}</Button>
      </div>
    </div>
  </Modal>
{/if}

{#if active && view?.preview}
  <Modal label={$t('sftp.preview')} onClose={closePreview}>
    <header class="border-b border-default px-5 py-3.5">
      <h2 class="truncate font-mono text-xs text-muted" title={view.preview.path}>
        {view.preview.path}
      </h2>
    </header>
    <div class="min-h-0 flex-1 overflow-auto px-5 py-4">
      {#if view.preview.content.length === 0}
        <p class="text-sm text-faint">{$t('sftp.emptyFile')}</p>
      {:else}
        <pre class="select-text whitespace-pre-wrap break-words font-mono text-xs text-fg">{view.preview
            .content}</pre>
      {/if}
    </div>
    <footer class="flex justify-end border-t border-default px-5 py-3">
      <button
        type="button"
        class="rounded-full px-4 py-2 text-sm text-muted transition hover:bg-surface-inset hover:text-fg"
        onclick={closePreview}
      >
        {$t('common.close')}
      </button>
    </footer>
  </Modal>
{/if}
