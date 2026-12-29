<script lang="ts">
  // A live terminal tab (tech-gui.md §3.1). One instance per terminal session, kept
  // mounted for the session's whole life — hidden, not destroyed, when another entity
  // is active — so scrollback and the byte stream survive tab switches. Raw output
  // arrives on a per-session channel (§3.3/§3.6); keystrokes/resizes go back over the
  // terminal commands. Subscribes to the theme store and re-themes live (§5.1).
  import '@xterm/xterm/css/xterm.css';
  import { onMount, onDestroy } from 'svelte';
  import { get } from 'svelte/store';
  import type { Terminal } from '@xterm/xterm';
  import type { FitAddon } from '@xterm/addon-fit';
  import type { SearchAddon } from '@xterm/addon-search';
  import { Channel } from '@tauri-apps/api/core';
  import { homeDir } from '@tauri-apps/api/path';
  import { getCurrentWebview } from '@tauri-apps/api/webview';
  import { theme } from '$lib/stores/theme';
  import { xtermThemeFor } from '$lib/theme/terminalTheme';
  import { Button, Icon } from '$lib/theme';
  import Modal from '$lib/components/Modal.svelte';
  import {
    terminalPrefs,
    xtermFontFamily,
    resolvePrefs,
    MIN_FONT_SIZE,
    MAX_FONT_SIZE,
    FONT_PRESETS,
    SCHEME_IDS,
    type TerminalScheme,
    type TerminalOverride
  } from '$lib/stores/terminalPrefs';
  import { terminalOverrides, terminalTune } from '$lib/stores/terminalOverrides';
  import Select from '$lib/components/Select.svelte';
  import { hosts } from '$lib/stores/hosts';
  import { metrics } from '$lib/stores/metrics';
  import { streamerMode, displayHostname, maskText } from '$lib/stores/streamer';
  import { sessions, type Session } from '$lib/stores/sessions';
  import { closeSession, spawnSession } from '$lib/stores/navigation';
  import { terminalDidExit } from '$lib/ipc/router';
  import { lastError } from '$lib/stores/notifications';
  import { dialogs } from '$lib/stores/dialogs';
  import { palette } from '$lib/stores/palette';
  import { translate, t, type MessageKey } from '$lib/i18n';
  import { isStreamerChord } from '$lib/stores/ui';
  import { activeEntity } from '$lib/stores/activeEntity';
  import {
    terminalOpen,
    terminalWrite,
    terminalResize,
    terminalClose,
    terminalPaste,
    readClipboard,
    sftpList,
    sftpUpload,
    sftpDownload,
    sftpCancel,
    sftpClose
  } from '$lib/ipc/commands';
  import {
    sftp,
    baseName,
    clashCount,
    repeatedName,
    isPlainName,
    joinRemote,
    joinLocal,
    formatBytes,
    transferState,
    CANCELLED
  } from '$lib/stores/sftp';
  import { pickUploadFiles, pickFolder } from '$lib/filePicker';
  import { contextMenu, type ContextMenuItem } from '$lib/stores/contextMenu';
  import { monitorPanel } from '$lib/stores/monitorPanel';
  import { terminalFiles } from '$lib/stores/terminalFiles';
  import { filePanel } from '$lib/stores/filePanel';
  import { shouldFadeTop } from './terminalFade';
  import {
    chunkBytes,
    closesEndedTab,
    isCopyShortcut,
    isFindChord,
    isZoomChord,
    layoutFallback,
    FIND_OPTIONS
  } from './terminalInput';
  import { isMac, isWindows, dropPoint } from '$lib/platform';
  import type { TerminalBytes } from '$lib/bindings';

  let { session, active }: { session: Session; active: boolean } = $props();

  // One encoder for the keystroke hot path instead of one per input event.
  const ENCODER = new TextEncoder();

  // A large paste arrives as one onData; sending it as a single number[] would freeze
  // the UI thread (§9). Split into bounded chunks and await each so paint yields between
  // them; a serialization chain keeps all input strictly in order across events.
  let writeChain: Promise<void> = Promise.resolve();
  function sendInput(bytes: Uint8Array): void {
    if (termId == null || bytes.length === 0 || ended()) return;
    writeChain = writeChain.then(async () => {
      for (const chunk of chunkBytes(bytes)) {
        if (destroyed || termId == null) return;
        try {
          await terminalWrite(termId, Array.from(chunk));
        } catch {
          // Stop this input on a write failure rather than sending a gapped stream.
          return;
        }
      }
    });
  }

  /** No dialog or palette holds the keyboard: keystrokes meant for a key passphrase
   *  must never reach the shell. */
  function keyboardFree(): boolean {
    return get(dialogs).length === 0 && !get(palette).open;
  }

  /** The remote side ended the session: the tab stays for its last output, and the
   *  backend has nothing left to write or resize. Read from the store, which a late
   *  channel message can follow the exit into. */
  function ended(): boolean {
    return get(sessions).some((s) => s.id === session.id && s.status === 'closed');
  }

  let container: HTMLDivElement;
  let term: Terminal | undefined;
  let fitAddon: FitAddon | undefined;
  let searchAddon: SearchAddon | undefined;
  let termId: number | undefined;
  let destroyed = false;
  let connected = false;
  let ready = $state(false);
  let themeUnsub: (() => void) | undefined;
  let prefsUnsub: (() => void) | undefined;
  let overridesUnsub: (() => void) | undefined;
  let resizeObserver: ResizeObserver | undefined;

  // --- Find-in-scrollback (⌘F) ------------------------------------------------
  let findOpen = $state(false);
  let findQuery = $state('');
  let findResult = $state<{ index: number; count: number } | null>(null);
  let findInput = $state<HTMLInputElement>();

  function openFind(): void {
    findOpen = true;
    requestAnimationFrame(() => findInput?.focus());
  }

  function closeFind(): void {
    findOpen = false;
    findQuery = '';
    findResult = null;
    searchAddon?.clearDecorations();
    if (active && keyboardFree()) term?.focus();
  }

  function runFind(backwards = false): void {
    if (!searchAddon || !findQuery.trim()) return;
    if (backwards) searchAddon.findPrevious(findQuery, FIND_OPTIONS);
    else searchAddon.findNext(findQuery, FIND_OPTIONS);
  }

  // --- Host info strip --------------------------------------------------------
  // The strip is fed by the same metrics store the dashboard reads, keyed by
  // host name; a host without monitoring (or offline) simply shows no chips.
  const host = $derived($hosts.find((h) => h.name === session.hostName));
  const stripMetrics = $derived($metrics.get(session.hostName));
  const loadOne = (loadAvg: string): string => loadAvg.trim().split(/\s+/)[0] ?? '';
  // The strip's details affordances pin the shared right-side monitor dock.

  // This host's look: the global prefs with the host's own override on top —
  // remembered across restarts, so reopening a terminal keeps its tuning.
  const override = $derived($terminalOverrides[session.hostName]);
  const effective = $derived(resolvePrefs($terminalPrefs, override));

  // Zoom chords tune THIS tab (an override), never the global setting; ⌘0
  // drops the override and falls back to whatever Settings says.
  function zoom(direction: 'in' | 'out' | 'reset'): void {
    if (direction === 'reset') {
      terminalTune.clear(session.hostName);
      return;
    }
    const size = effective.fontSize + (direction === 'in' ? 1 : -1);
    terminalTune.set(session.hostName, {
      fontSize: Math.min(MAX_FONT_SIZE, Math.max(MIN_FONT_SIZE, size))
    });
  }

  // --- Per-tab tune popover ---------------------------------------------------
  let tuneOpen = $state(false);

  function closeTune(): void {
    tuneOpen = false;
    if (active && keyboardFree()) term?.focus();
  }

  // Typed key map: template-literal scheme ids lose the MessageKey typing.
  const SCHEME_LABELS: Record<Exclude<TerminalScheme, 'follow'>, MessageKey> = {
    dark: 'terminal.scheme.dark',
    light: 'terminal.scheme.light',
    'solarized-dark': 'terminal.scheme.solarizedDark',
    'solarized-light': 'terminal.scheme.solarizedLight',
    'gruvbox-dark': 'terminal.scheme.gruvboxDark',
    dracula: 'terminal.scheme.dracula',
    nord: 'terminal.scheme.nord',
    'tokyo-night': 'terminal.scheme.tokyoNight'
  };
  const schemeLabel = (id: TerminalScheme): string =>
    id === 'follow' ? '' : $t(SCHEME_LABELS[id]);

  /** The override Selects need a sentinel for "no override on this field". */
  const FOLLOW = '\u0000follow';
  const followValue = (v: string | undefined): string => v ?? FOLLOW;
  const setFollow = (field: 'fontFamily', value: string): void =>
    terminalTune.set(session.hostName, { [field]: value === FOLLOW ? undefined : value });

  // --- File transfers (upload/download on this tab's host) ----------------------
  // A hidden SFTP session carries the bytes, opened lazily on the first transfer
  // so an untouched tab costs no second connection. The queue mirrors SftpView's
  // outbox: the core's SFTP channel is bounded, so one command is outstanding at
  // a time, gated on the sftp store's pending FIFO (fed by the `sftp-*` events,
  // which the router attributes by session id).
  let transferSession = $state<number | undefined>(undefined);
  const transferView = $derived(transferSession != null ? $sftp.get(transferSession) : undefined);
  const transfer = $derived(transferView ? transferState(transferView) : undefined);
  let outbox = $state<Array<{ transfer: boolean; run: () => void }>>([]);
  // The remote directory uploads land in: the SFTP channel's cwd (the host's home)
  // until the user points somewhere else, remembered for the next drop or dialog.
  let destDir = $state('.');
  const dirLabel = (dir: string): string => (dir === '.' ? '~' : dir);

  // The running batch's tally and, once it drains, its result — a transfer must
  // not vanish silently: while it runs the strip says "2/3", when it ends it
  // says what landed. Fed from the sftp store's op history, where every
  // dispatched item arrives as an ok/failed result.
  interface TransferBatch {
    kind: 'upload' | 'download';
    total: number;
    ok: number;
    failed: Array<{ name: string; reason: string }>;
    cancelled: boolean;
  }
  let batch = $state<TransferBatch | null>(null);
  let summary = $state<TransferBatch | null>(null);
  let summaryTimer: ReturnType<typeof setTimeout> | undefined;
  let seenHistory = 0;

  function beginBatch(kind: 'upload' | 'download', total: number): void {
    clearTimeout(summaryTimer);
    summary = null;
    seenHistory = transferView?.history.length ?? 0;
    batch = { kind, total, ok: 0, failed: [], cancelled: false };
  }

  const isTransferKind = (kind: string): boolean => kind === 'upload' || kind === 'download';

  $effect(() => {
    const view = transferView;
    const history = view?.history ?? [];
    // A new session (or none): nothing to attribute yet.
    if (history.length < seenHistory) seenHistory = history.length;
    const active = batch;
    if (!active) {
      seenHistory = history.length;
      return;
    }
    for (const r of history.slice(seenHistory)) {
      if (!isTransferKind(r.kind)) continue;
      if (r.ok) active.ok += 1;
      else if (r.error === CANCELLED) active.cancelled = true;
      else active.failed.push({ name: r.name ?? '', reason: r.error ?? '' });
    }
    seenHistory = history.length;
    // The batch drains when nothing is running (pending) and nothing waits
    // (outbox) — every dispatched item has reported.
    const running = view != null && view.pending.some((op) => isTransferKind(op.kind));
    const queued = outbox.some((op) => op.transfer);
    if (!running && !queued && (active.ok > 0 || active.failed.length > 0 || active.cancelled)) {
      batch = null;
      summary = active;
      // The result lingers, then makes room for the terminal again.
      clearTimeout(summaryTimer);
      summaryTimer = setTimeout(() => (summary = null), 8000);
    } else {
      batch = active;
    }
  });

  function errMsg(err: unknown): string {
    return err instanceof Error ? err.message : String(err);
  }

  /** Open the hidden SFTP session once and list `.` — the listing both proves the
   *  connection and feeds the clash check for uploads into the home directory.
   *  The registry owns the memoization (and hands the same session to the docked
   *  file panel); this tab just mirrors the id for its deriveds. */
  function ensureSession(): Promise<number | undefined> {
    return terminalFiles.ensure(session.id, session.hostName).then((id) => {
      if (id != null && !destroyed) transferSession = id;
      return id;
    });
  }

  // The panel (or anything else) may have opened this tab's session first; the
  // transfer machinery follows the registry, not just its own opens.
  $effect(() => {
    const id = $terminalFiles.get(session.id);
    if (id != null && transferSession !== id) transferSession = id;
  });

  // Dispatch the next queued transfer once the previous one is acked (pending
  // empty), so at most one command is outstanding (see SftpView's pump).
  $effect(() => {
    if (!transferView || transferView.pending.length > 0 || outbox.length === 0) return;
    const [next, ...rest] = outbox;
    outbox = rest;
    next.run();
  });

  function onDispatchError(id: number): (err: unknown) => void {
    return (err) => {
      lastError.set(errMsg(err));
      sftp.opDone(id, false, errMsg(err));
    };
  }

  function enqueue(actions: Array<() => void>): void {
    if (!actions.length) return;
    // Clear the prior batch's error only when starting from idle, so piling onto
    // a draining batch never wipes a failure it already recorded (applyOpDone).
    const draining = outbox.length > 0 || (transferView?.pending.length ?? 0) > 0;
    if (transferSession != null && !draining) sftp.clearError(transferSession);
    outbox = [...outbox, ...actions.map((run) => ({ transfer: true, run }))];
  }

  /** Stop the running transfer and drop the queued ones; a transfer started after
   *  this still runs (the core cancels only what was sent before). */
  function cancelTransfers(): void {
    const id = transferSession;
    if (id == null) return;
    outbox = outbox.filter((op) => !op.transfer);
    void sftpCancel(id).catch((err) => lastError.set(errMsg(err)));
  }

  // A transfer held back until the user agrees to replace what is there.
  let overwrite = $state<{ count: number; dir: string; run: () => void } | null>(null);

  /** Run `run`, asking first when the cached home listing already holds some of
   *  `names`. A directory the user typed has no listing to check; its errors
   *  surface per transfer instead. Two items bound for one name never go. */
  function unlessClashing(names: string[], dir: string, run: () => void): void {
    const twice = repeatedName(names, false);
    if (twice) {
      lastError.set(translate('sftp.err.twice', { name: twice, dir: dirLabel(dir) }));
      return;
    }
    const pane = transferView?.remote;
    const count = pane?.path === dir ? clashCount(names, pane.entries, false) : 0;
    if (count > 0) overwrite = { count, dir, run };
    else run();
  }

  function runUpload(items: Array<{ name: string; path: string }>, dir: string): void {
    const id = transferSession;
    if (id == null || !items.length) return;
    destDir = dir;
    unlessClashing(
      items.map((item) => item.name),
      dir,
      () => {
        beginBatch('upload', items.length);
        enqueue(
          items.map((item) => () => {
            sftp.pushOp(id, { kind: 'upload', name: item.name, refresh: 'remote' });
            void sftpUpload(id, item.path, joinRemote(dir, item.name)).catch(onDispatchError(id));
          })
        );
      }
    );
  }

  // --- The upload dialog --------------------------------------------------------
  let upload = $state<{ dir: string; items: Array<{ name: string; path: string }> } | null>(null);

  async function openUpload(): Promise<void> {
    if (!(await ensureSession())) return;
    upload = { dir: destDir, items: [] };
  }

  /** The folder entry: open the dialog with a folder already picked. */
  async function openUploadFolder(): Promise<void> {
    if (!(await ensureSession())) return;
    upload = { dir: destDir, items: [] };
    await addPickedFolder();
  }

  function addUploadItems(paths: string[]): void {
    const items = paths.map((path) => ({ path, name: baseName(path) })).filter((i) => i.name);
    if (paths.some((path) => !baseName(path))) lastError.set(translate('sftp.err.drive'));
    if (items.length && upload) upload = { ...upload, items: [...upload.items, ...items] };
  }

  async function addPickedFiles(): Promise<void> {
    const paths = await pickUploadFiles();
    if (paths) addUploadItems(paths);
  }

  async function addPickedFolder(): Promise<void> {
    const path = await pickFolder();
    if (path) addUploadItems([path]);
  }

  function submitUpload(): void {
    const state = upload;
    upload = null;
    if (state && state.items.length) runUpload(state.items, state.dir.trim() || '.');
  }

  // --- The remote picker (upload's and download's 浏览) --------------------------
  // Walks the hidden session's remote pane — the same listing the clash check
  // reads — so what the picker shows is exactly what a transfer will meet.
  // 'dir' picks the upload destination (folders only); 'pick' chooses what to
  // download: files from their rows, the viewed directory from the footer.
  let browse = $state<'dir' | 'pick' | null>(null);
  // 'pick' mode's chosen remote paths, kept across navigation until applied.
  let browsePicked = $state<string[]>([]);
  const remotePane = $derived(transferView?.remote);
  const parentEntry = $derived(remotePane?.entries.find((e) => e.name === '..'));
  const remoteFolders = $derived(
    (remotePane?.entries ?? []).filter((e) => e.isDir && e.name !== '..')
  );
  const remoteFiles = $derived((remotePane?.entries ?? []).filter((e) => !e.isDir));

  function browseEnter(path: string): void {
    const id = transferSession;
    if (id == null) return;
    sftp.beginLoading(id, 'remote');
    void sftpList(id, path).catch((err) => {
      if (transferSession != null) sftp.paneError(transferSession, 'remote', errMsg(err));
    });
  }

  function chooseBrowseDir(): void {
    const path = remotePane?.path;
    if (path && upload) upload = { ...upload, dir: path };
    browse = null;
  }

  /** 'pick' mode: the directory being viewed joins the chosen paths. */
  function pickBrowseDir(): void {
    const path = remotePane?.path;
    if (path && !browsePicked.includes(path)) browsePicked = [...browsePicked, path];
  }

  function toggleBrowsePick(path: string): void {
    browsePicked = browsePicked.includes(path)
      ? browsePicked.filter((p) => p !== path)
      : [...browsePicked, path];
  }

  /** 'pick' mode's apply: the chosen paths join the download list, keeping
   *  whatever was already typed (a terminal selection, say). */
  function applyBrowsePicks(): void {
    if (download && browsePicked.length) {
      const typed = download.paths
        .split('\n')
        .map((line) => line.trim())
        .filter(Boolean);
      download = {
        ...download,
        paths: [...typed, ...browsePicked.filter((p) => !typed.includes(p))].join('\n')
      };
    }
    browse = null;
  }

  // --- The download dialog ------------------------------------------------------
  let download = $state<{ paths: string; local: string } | null>(null);

  async function openDownload(): Promise<void> {
    if (!(await ensureSession())) return;
    let local = '/';
    try {
      local = await homeDir();
    } catch {
      // Off the Tauri runtime there is no home to prefill.
    }
    // What the user just selected in the terminal is usually the path they mean.
    const selection = term?.hasSelection() ? term.getSelection().trim() : '';
    download = { paths: selection, local };
  }

  async function chooseLocal(): Promise<void> {
    const path = await pickFolder();
    if (path && download) download = { ...download, local: path };
  }

  function submitDownload(): void {
    const state = download;
    download = null;
    const id = transferSession;
    if (!state || id == null) return;
    const items = state.paths
      .split('\n')
      .map((line) => line.trim())
      .filter(Boolean)
      .map((path) => ({ path, name: baseName(path) }))
      .filter((item) => isPlainName(item.name, isWindows));
    const odd = state.paths
      .split('\n')
      .map((line) => line.trim())
      .find((line) => line && !isPlainName(baseName(line), isWindows));
    if (odd) lastError.set(translate('sftp.err.notPlain', { name: baseName(odd) }));
    // The local folder is the download's `dir`: two files of one name cannot both
    // land there, and the local file system's case rules decide.
    const twice = repeatedName(
      items.map((item) => item.name),
      isWindows || isMac
    );
    if (twice) {
      lastError.set(translate('sftp.err.twice', { name: twice, dir: state.local }));
      return;
    }
    beginBatch('download', items.length);
    enqueue(
      items.map((item) => () => {
        sftp.pushOp(id, { kind: 'download', name: item.name, refresh: 'local' });
        void sftpDownload(id, joinLocal(state.local, item.name), item.path).catch(
          onDispatchError(id)
        );
      })
    );
  }

  function transferPercent(done: number, total: number): number {
    return total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0;
  }

  // --- Drops from the OS file manager upload ------------------------------------
  // Tauri's native file-drop handler owns drag events, so drops arrive here with
  // absolute paths and a webview-pixel position (see SftpView). Every terminal
  // stays mounted, so only this tab reacts: the drop must land on this tab's own
  // container while it is the active one.
  let dropHover = $state(false);
  onMount(() => {
    let unlisten: (() => void) | undefined;
    let webview: ReturnType<typeof getCurrentWebview>;
    try {
      webview = getCurrentWebview();
    } catch {
      // Off the Tauri runtime there is nothing to drop from; dialogs still work.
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
        if (!active) return;
        const p = event.payload;
        if (p.type === 'leave') {
          dropHover = false;
          return;
        }
        if (p.type === 'enter') readScale();
        const at = dropPoint(p.position, scale);
        const hit = document
          .elementFromPoint(at.x, at.y)
          ?.closest('[data-terminal-session]');
        const mine = hit?.getAttribute('data-terminal-session') === String(session.id);
        if (p.type === 'drop') {
          dropHover = false;
          if (mine) void dropUpload(p.paths);
        } else {
          dropHover = mine;
        }
      })
      .then((fn) => {
        if (destroyed) fn();
        else unlisten = fn;
      })
      .catch(() => {});
    return () => unlisten?.();
  });

  /** Dropped paths upload as they are: the core tells files from folders and
   *  walks the folders. */
  async function dropUpload(paths: string[]): Promise<void> {
    if (!(await ensureSession())) return;
    runUpload(
      paths.map((path) => ({ path, name: baseName(path) })).filter((item) => item.name),
      destDir
    );
  }
  // Detached on destroy; assigned in onMount once the terminal exists.
  let contextMenuHandler: ((e: MouseEvent) => void) | undefined;
  let fitScheduled = false;
  // The top-edge fade dissolves scrolled output into the top edge, but never the live
  // prompt: after `clear`/Ctrl+L the cursor homes to the top, so the fade must lift
  // there (see terminalFade). Recomputed after every write too, since those resets
  // move the viewport without firing onScroll.
  let scrolled = $state(false);
  function syncScrolled(): void {
    const buf = term?.buffer.active;
    scrolled = !!buf && shouldFadeTop(buf.viewportY, buf.baseY, buf.cursorY);
  }

  // The last dims told to the backend. An unchanged resize still delivers a
  // SIGWINCH — zsh redraws its prompt (and re-runs its precmd hooks) on every
  // one, stacking duplicate prompt lines without any input. Several things
  // refit at startup, so only the first of them may speak.
  let lastSent: { cols: number; rows: number } | undefined;

  /** Fit the terminal to its container and tell the backend, but only while visible —
   *  a hidden (display:none) container measures 0, so it refits when shown instead. */
  function safeFit(): void {
    if (!term || !fitAddon || !active) return;
    try {
      fitAddon.fit();
    } catch {
      return;
    }
    if (
      termId != null &&
      !ended() &&
      (lastSent?.cols !== term.cols || lastSent?.rows !== term.rows)
    ) {
      lastSent = { cols: term.cols, rows: term.rows };
      void terminalResize(termId, term.cols, term.rows).catch(() => {});
    }
  }

  function scheduleFit(): void {
    if (fitScheduled) return;
    fitScheduled = true;
    requestAnimationFrame(() => {
      fitScheduled = false;
      safeFit();
    });
  }

  onMount(() => {
    void (async () => {
      const [{ Terminal }, { FitAddon }, { SearchAddon: SearchAddonCtor }] = await Promise.all([
        import('@xterm/xterm'),
        import('@xterm/addon-fit'),
        import('@xterm/addon-search')
      ]);
      if (destroyed) return;

      const initialPrefs = resolvePrefs(
        get(terminalPrefs),
        get(terminalOverrides)[session.hostName]
      );
      term = new Terminal({
        fontFamily: xtermFontFamily(initialPrefs),
        fontSize: initialPrefs.fontSize,
        cursorBlink: true,
        scrollback: 5000,
        // The search addon's match highlights go through registerDecoration, a
        // proposed API — without this flag its findNext throws and ⌘F dies silently.
        allowProposedApi: true
      });
      fitAddon = new FitAddon();
      term.loadAddon(fitAddon);
      searchAddon = new SearchAddonCtor();
      term.loadAddon(searchAddon);
      searchAddon.onDidChangeResults((result) => {
        findResult =
          result == null || result.resultCount === 0
            ? null
            : { index: result.resultIndex + 1, count: result.resultCount };
      });
      term.open(container);
      term.onScroll(syncScrolled);

      // The #1 theme-regression guard (§5.1): push the matching xterm theme to this
      // terminal — including already-open ones — whenever the store flips. Its
      // synchronous first call (pre-paint) also sets the initial theme. The
      // scheme resolves through this tab's effective prefs: its own override,
      // else the global pref, where 'follow' tracks the app theme.
      const applyPrefs = (): void => {
        if (!term) return;
        const prefs = resolvePrefs(get(terminalPrefs), get(terminalOverrides)[session.hostName]);
        term.options.fontFamily = xtermFontFamily(prefs);
        term.options.fontSize = prefs.fontSize;
        term.options.theme = xtermThemeFor(prefs.colorScheme, get(theme));
        scheduleFit();
      };
      themeUnsub = theme.subscribe(applyPrefs);
      prefsUnsub = terminalPrefs.subscribe(applyPrefs);
      // A tune on another tab re-fires this too — harmless, the resolver is
      // per-session and nothing changes for this one.
      overridesUnsub = terminalOverrides.subscribe(applyPrefs);

      // Route raw output into xterm. The channel is typed `number[]`, but the raw path
      // actually delivers an `ArrayBuffer` (§3.3); `Uint8Array` wraps either.
      const channel = new Channel<TerminalBytes>();
      channel.onmessage = (msg) => {
        if (!term) return;
        if (!connected) {
          connected = true;
          // A large first chunk travels asynchronously and can land after the exit.
          if (!ended()) sessions.setStatus(session.id, 'connected');
        }
        term.write(new Uint8Array(msg as unknown as ArrayBuffer), syncScrolled);
      };

      // Fit before opening so the remote PTY starts at the visible size.
      safeFit();
      const id = await terminalOpen(session.hostName, term.cols || 80, term.rows || 24, channel);
      if (destroyed) {
        void terminalClose(id).catch(() => {});
        return;
      }
      termId = id;
      sessions.setTermId(session.id, id);
      // The remote may have already exited before this id was recorded (fast-fail
      // connect race): terminal-exited couldn't match the tab, so settle it now.
      const exited = terminalDidExit(id);
      if (exited === false) {
        closeSession(session.id);
        return;
      }
      if (exited) sessions.setStatus(session.id, 'closed');

      // Copy takes Ctrl+Shift+C whether or not anything is selected, so the chord never
      // reaches the shell. Returning false only keeps xterm out of it; the default is
      // ours to stop. The write happens inside the keydown, which WebKit requires.
      term.attachCustomKeyEventHandler((e) => {
        // The streamer chord belongs to the window (AppShell), never to the shell, where
        // a ^S would stop its output.
        if (isStreamerChord(e)) return false;
        if (isCopyShortcut(e, isMac)) {
          e.preventDefault();
          if (term?.hasSelection()) {
            navigator.clipboard.writeText(term.getSelection()).catch((err) => {
              lastError.set(
                translate('terminal.copyFailed', {
                  reason: err instanceof Error ? err.message : String(err)
                })
              );
            });
          }
          return false;
        }
        // Find and zoom are the app's, not the shell's — and find works on an
        // ended tab too, where the scrollback is all that's left to search.
        if (isFindChord(e)) {
          e.preventDefault();
          if (!findOpen) openFind();
          else findInput?.focus();
          return false;
        }
        const zoomDirection = isZoomChord(e);
        if (zoomDirection) {
          e.preventDefault();
          zoom(zoomDirection);
          return false;
        }
        // An ended session takes no input: Enter or Esc closes the tab, and xterm gets
        // no other key (`sendInput` drops anything that still gets through).
        if (ended()) {
          if (closesEndedTab(e)) {
            e.preventDefault();
            closeSession(session.id);
          } else if (e.type === 'keydown' && e.key === 'Tab') {
            // xterm no longer takes Tab here, and moving focus off the terminal
            // would hand the Enter that closes the tab to a button.
            e.preventDefault();
          }
          return false;
        }
        // Under a non-Latin layout WebKitGTK names no key; the physical one stands in.
        const fallback = layoutFallback(e);
        if (!fallback) return true;
        // As xterm does with a key it handles: nothing else acts on it.
        e.preventDefault();
        e.stopPropagation();
        if (fallback.kind === 'control') {
          term?.input(fallback.data);
        } else {
          terminalPaste().catch((err) => {
            lastError.set(
              translate('terminal.pasteFailed', {
                reason: err instanceof Error ? err.message : String(err)
              })
            );
          });
        }
        return false;
      });
      // Text keystrokes/paste are UTF-8; onBinary carries raw 8-bit sequences
      // (e.g. legacy mouse reporting) that must go byte-for-byte, not re-encoded.
      term.onData((data) => sendInput(ENCODER.encode(data)));
      term.onBinary((data) => sendInput(Uint8Array.from(data, (ch) => ch.charCodeAt(0) & 0xff)));

      // The terminal's own right-click menu. AppShell never sees the event:
      // propagation stops here. Copy takes xterm's selection; paste reads the
      // clipboard backend-side (the webview denies a JS read) and hands it to
      // `term.paste`, which honors bracketed paste like a keyboard paste.
      contextMenuHandler = (e: MouseEvent) => {
        e.preventDefault();
        e.stopPropagation();
        const items: ContextMenuItem[] = [
          {
            kind: 'item',
            label: translate('context.copy'),
            disabled: !term?.hasSelection(),
            run: () => {
              const selection = term?.getSelection();
              term?.clearSelection();
              if (selection) {
                void navigator.clipboard.writeText(selection).catch((err) =>
                  lastError.set(
                    translate('terminal.copyFailed', {
                      reason: err instanceof Error ? err.message : String(err)
                    })
                  )
                );
              }
            }
          },
          {
            kind: 'item',
            label: translate('context.paste'),
            disabled: ended(),
            run: () => {
              void (async () => {
                try {
                  const text = await readClipboard();
                  if (text) term?.paste(text);
                } catch (err) {
                  lastError.set(
                    translate('terminal.pasteFailed', {
                      reason: err instanceof Error ? err.message : String(err)
                    })
                  );
                }
              })();
            }
          },
          { kind: 'separator' },
          {
            kind: 'item',
            label: translate('context.selectAll'),
            run: () => {
              term?.focus();
              term?.selectAll();
            }
          },
          { kind: 'separator' },
          {
            kind: 'item',
            label: translate('terminal.transfer.upload'),
            run: () => void openUpload()
          },
          {
            kind: 'item',
            label: translate('terminal.transfer.uploadFolder'),
            run: () => void openUploadFolder()
          },
          {
            kind: 'item',
            label: translate('terminal.transfer.download'),
            run: () => void openDownload()
          }
        ];
        contextMenu.open(e.clientX, e.clientY, items);
      };
      container.addEventListener('contextmenu', contextMenuHandler);

      resizeObserver = new ResizeObserver(() => scheduleFit());
      resizeObserver.observe(container);
      // A late-loading webfont changes the cell metrics after the first fit,
      // clipping the bottom row; refit when the fonts are ready.
      document.fonts?.ready.then(() => {
        if (!destroyed) scheduleFit();
      });

      ready = true;
      if (active && keyboardFree()) term.focus();
    })().catch((err) => {
      // `terminal_open` itself failed (e.g. the session could not be spawned): no
      // PtyExited follows, so mark the tab failed here instead of leaving it hung.
      lastError.set(err instanceof Error ? err.message : String(err));
      sessions.setStatus(session.id, 'failed');
    });
  });

  onDestroy(() => {
    destroyed = true;
    clearTimeout(summaryTimer);
    themeUnsub?.();
    prefsUnsub?.();
    overridesUnsub?.();
    resizeObserver?.disconnect();
    if (contextMenuHandler) container.removeEventListener('contextmenu', contextMenuHandler);
    // Idempotent: a remote-exit teardown already dropped this id backend-side (§3.4).
    if (termId != null) void terminalClose(termId).catch(() => {});
    // The hidden SFTP session (and any running transfer) goes with the tab. The
    // registry hands the id back — it may have been opened through the panel —
    // and a connect still in flight is closed when it lands (terminalFiles).
    const filesId = terminalFiles.unregister(session.id);
    if (filesId != null) {
      void sftpClose(filesId).catch(() => {});
      sftp.remove(filesId);
    }
    term?.dispose();
    // Null it so a byte still in flight (destroyed-before-open race) can't write to
    // a disposed terminal — the channel callback's `if (!term)` guard then bails.
    term = undefined;
  });

  // Becoming visible: a hidden container measured 0, so refit and take focus. Also
  // when a dialog or the palette closes, and when the active tab is clicked again,
  // which moves focus to the tab without changing `active`. The keyboard check runs
  // in the frame, since a dialog can open before it.
  $effect(() => {
    if (active && ready) {
      void [$dialogs, $palette, $activeEntity];
      requestAnimationFrame(() => {
        safeFit();
        if (keyboardFree()) term?.focus();
        syncScrolled();
      });
    }
  });
</script>

<svelte:window onpointerdown={() => { if (tuneOpen) closeTune(); }} />

<!-- bg-surface fills behind the macOS traffic lights (no seam). Text selection stays
     disabled app-wide (app.css); the terminal is the one selectable surface, handled
     by xterm's own selection (not CSS). -->
<div
  class="absolute inset-0 flex flex-col overflow-hidden bg-surface {active ? '' : 'hidden'}"
  data-terminal-session={session.id}
>
  <!-- Host info strip: who this tab talks to, live from the metrics store, and a
       click away from the full host details. Its own top padding clears the macOS
       traffic-light strip. -->
  <header
    class="flex shrink-0 select-none items-center gap-3 px-3 pb-1.5 text-xs"
    style="padding-top: max(var(--titlebar-h), 0.625rem)"
  >
    <button
      type="button"
      class="min-w-0 truncate font-mono text-muted transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus rounded"
      title={$t('terminal.strip.details')}
      aria-label={$t('terminal.strip.details')}
      onclick={() => void monitorPanel.toggle()}
    >
      {host ? `${host.user}@${displayHostname(host.hostname, $streamerMode)}` : session.hostName}
    </button>
    {#if stripMetrics}
      <div class="ml-auto flex shrink-0 items-center gap-3 font-mono tabular-nums text-faint">
        {#if stripMetrics.cpuPercent != null}<span>CPU {Math.round(stripMetrics.cpuPercent)}%</span>{/if}
        {#if stripMetrics.ramPercent != null}<span>{$t('dashboard.metric.ram')} {Math.round(stripMetrics.ramPercent)}%</span>{/if}
        {#if stripMetrics.diskPercent != null}<span>{$t('dashboard.metric.disk')} {Math.round(stripMetrics.diskPercent)}%</span>{/if}
        {#if stripMetrics.loadAvg}<span>load {loadOne(stripMetrics.loadAvg)}</span>{/if}
      </div>
    {/if}

    <!-- Full server monitor for this host — same panel the dashboard card's
         info button opens. -->
    <button
      type="button"
      class="shrink-0 rounded p-1 text-faint transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
      title={$t('terminal.strip.open')}
      aria-label={$t('terminal.strip.open')}
      aria-pressed={$monitorPanel}
      onclick={() => void monitorPanel.toggle()}
    >
      <Icon name="info" size={13} />
    </button>

    <!-- The host's full dual-pane file browser, this host pre-chosen. -->
    <button
      type="button"
      class="shrink-0 rounded p-1 text-faint transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
      title={$t('terminal.transfer.files')}
      aria-label={$t('terminal.transfer.files')}
      onclick={() => spawnSession('sftp', session.hostName)}
    >
      <Icon name="folder" size={13} />
    </button>

    <!-- The docked file panel: browse and edit this host's files right here,
         without leaving the terminal for the dual-pane tab. -->
    <button
      type="button"
      class="shrink-0 rounded p-1 transition focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus
        {$filePanel.open ? 'text-fg' : 'text-faint hover:text-fg'}"
      title={$t('terminal.files.open')}
      aria-label={$t('terminal.files.open')}
      aria-pressed={$filePanel.open}
      onclick={() => filePanel.toggle()}
    >
      <Icon name="file" size={13} />
    </button>

    <!-- Upload and download over the hidden SFTP session (files, folders,
         batches — the dialogs explain). -->
    <button
      type="button"
      class="shrink-0 rounded p-1 text-faint transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
      title={$t('terminal.transfer.upload')}
      aria-label={$t('terminal.transfer.upload')}
      onclick={() => void openUpload()}
    >
      <Icon name="upload" size={13} />
    </button>
    <button
      type="button"
      class="shrink-0 rounded p-1 text-faint transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
      title={$t('terminal.transfer.download')}
      aria-label={$t('terminal.transfer.download')}
      onclick={() => void openDownload()}
    >
      <Icon name="download" size={13} />
    </button>

    <!-- This tab's appearance: font, size, scheme — an override on the global
         Settings → Terminal prefs, alive only as long as the tab. -->
    <!-- svelte-ignore a11y_no_static_element_interactions -->
    <div class="relative shrink-0" onpointerdown={(e) => e.stopPropagation()}>
      <button
        type="button"
        class="relative rounded p-1 text-faint transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
        title={$t('terminal.tune')}
        aria-label={$t('terminal.tune')}
        aria-expanded={tuneOpen}
        onclick={() => (tuneOpen ? closeTune() : (tuneOpen = true))}
      >
        <Icon name="tune" size={13} />
        {#if override}
          <span class="absolute right-0 top-0 h-1.5 w-1.5 rounded-full bg-accent ring-2 ring-bg" title={$t('terminal.tune.custom')}></span>
        {/if}
      </button>

      {#if tuneOpen}
        <!-- svelte-ignore a11y_no_static_element_interactions -->
        <div
          class="absolute right-0 top-9 z-20 w-64 space-y-3 rounded-2xl border border-default bg-surface-raised p-4 text-xs shadow-soft"
          role="dialog"
          tabindex="-1"
          aria-label={$t('terminal.tune')}
          onpointerdown={(e) => e.stopPropagation()}
        >
          <div class="flex items-center justify-between gap-3">
            <span class="text-muted">{$t('settings.terminal.fontSize')}</span>
            <div class="flex items-center gap-1.5">
              <button
                type="button"
                class="h-6 w-6 rounded-lg bg-surface-inset text-fg transition hover:bg-surface disabled:opacity-40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                aria-label={$t('terminal.tune.smaller')}
                disabled={effective.fontSize <= MIN_FONT_SIZE}
                onclick={() => zoom('out')}
              >−</button>
              <span class="w-7 text-center font-mono tabular-nums text-fg">{effective.fontSize}</span>
              <button
                type="button"
                class="h-6 w-6 rounded-lg bg-surface-inset text-fg transition hover:bg-surface disabled:opacity-40 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                aria-label={$t('terminal.tune.bigger')}
                disabled={effective.fontSize >= MAX_FONT_SIZE}
                onclick={() => zoom('in')}
              >+</button>
            </div>
          </div>

          <label class="flex items-center justify-between gap-3">
            <span class="text-muted">{$t('settings.terminal.font')}</span>
            <Select
              class="max-w-[9.5rem] rounded-lg bg-surface-inset px-2 py-1 text-fg outline-none focus-visible:ring-2 focus-visible:ring-focus"
              aria-label={$t('settings.terminal.font')}
              value={followValue(override?.fontFamily)}
              onchange={(e) => setFollow('fontFamily', e.currentTarget.value)}
            >
              <option value={FOLLOW}>{$t('terminal.tune.follow')}</option>
              {#each FONT_PRESETS as preset (preset.value)}
                <option value={preset.value}>
                  {preset.value === '' ? $t('settings.terminal.fontSystem') : preset.value}
                </option>
              {/each}
            </Select>
          </label>

          <label class="flex items-center justify-between gap-3">
            <span class="text-muted">{$t('settings.terminal.colorScheme')}</span>
            <Select
              class="max-w-[9.5rem] rounded-lg bg-surface-inset px-2 py-1 text-fg outline-none focus-visible:ring-2 focus-visible:ring-focus"
              aria-label={$t('settings.terminal.colorScheme')}
              value={override?.colorScheme ?? FOLLOW}
              onchange={(e) =>
                terminalTune.set(session.hostName, {
                  colorScheme: (e.currentTarget.value === FOLLOW
                    ? undefined
                    : e.currentTarget.value) as TerminalScheme | undefined
                })}
            >
              <option value={FOLLOW}>{$t('terminal.tune.follow')}</option>
              {#each SCHEME_IDS.filter((id) => id !== 'follow') as id (id)}
                <option value={id}>{schemeLabel(id)}</option>
              {/each}
            </Select>
          </label>

          <div class="flex items-center justify-between gap-3 border-t border-default pt-2.5">
            <span class="text-faint">{override ? $t('terminal.tune.custom') : ''}</span>
            <button
              type="button"
              class="rounded text-muted transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              disabled={!override}
              onclick={() => terminalTune.clear(session.hostName)}
            >
              {$t('terminal.tune.reset')}
            </button>
          </div>
        </div>
      {/if}
    </div>
  </header>

  <!-- The terminal itself. Inset via this wrapper, not the xterm host: padding on the
       element xterm mounts into makes FitAddon over-size, sliding the last row under
       the status bar. The inset is even on every side — the bottom matches the
       flanks, no extra gap above the status bar. -->
  <div class="relative min-h-0 flex-1">
    <div class="h-full w-full" style="padding: 0 0.5rem 0.5rem;">
      <div bind:this={container} class="h-full w-full" class:term-fade={scrolled}></div>
    </div>

    <!-- Find bar (⌘F): floats over the terminal's top-right. Keydown stops here so
         neither xterm nor the window chords see it. -->
    {#if findOpen}
      <div
        class="absolute right-4 top-1 z-10 flex items-center gap-1 rounded-lg border border-default bg-surface-raised px-2 py-1 shadow-soft"
        role="search"
      >
        <input
          bind:this={findInput}
          bind:value={findQuery}
          type="text"
          class="w-44 bg-transparent text-sm text-fg outline-none placeholder:text-faint"
          placeholder={$t('terminal.find.placeholder')}
          aria-label={$t('terminal.find.aria')}
          oninput={() => runFind(false)}
          onkeydown={(e) => {
            e.stopPropagation();
            if (e.key === 'Escape') {
              e.preventDefault();
              closeFind();
            } else if (e.key === 'Enter') {
              e.preventDefault();
              runFind(e.shiftKey);
            }
          }}
        />
        {#if findResult}
          <span class="shrink-0 px-1 text-xs tabular-nums text-faint">{findResult.index}/{findResult.count}</span>
        {:else if findQuery}
          <span class="shrink-0 px-1 text-xs text-faint">0/0</span>
        {/if}
        <button
          type="button"
          class="rounded p-1 text-muted transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
          aria-label={$t('terminal.find.previous')}
          onclick={() => runFind(true)}
        >
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M18 15l-6-6-6 6" /></svg>
        </button>
        <button
          type="button"
          class="rounded p-1 text-muted transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
          aria-label={$t('terminal.find.next')}
          onclick={() => runFind(false)}
        >
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round" stroke-linejoin="round"><path d="M6 9l6 6 6-6" /></svg>
        </button>
        <button
          type="button"
          class="rounded p-1 text-muted transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
          aria-label={$t('terminal.find.close')}
          onclick={closeFind}
        >
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.5" stroke-linecap="round"><path d="M18 6L6 18M6 6l12 12" /></svg>
        </button>
      </div>
    {/if}

    <!-- A drag from the file manager hovers here; letting go uploads to destDir. -->
    {#if dropHover}
      <div class="pointer-events-none absolute inset-0 z-10 flex items-center justify-center bg-overlay">
        <div class="rounded-xl border border-dashed border-accent bg-surface-raised px-6 py-4 text-sm text-fg shadow-soft">
          {$t('terminal.transfer.drop', { dir: dirLabel(destDir) })}
        </div>
      </div>
    {/if}
  </div>

  <!-- The transfer strip: the one running transfer (the core is sequential) with
       its cancel, or the batch's last error. Appears only while there is news, so
       the terminal refits through its ResizeObserver as it comes and goes. -->
  {#if transfer}
    <div class="shrink-0 border-t border-default px-3 py-2" aria-label={$t('sftp.transferProgress')}>
      <div class="flex items-center justify-between gap-3 text-xs text-muted">
        <span class="min-w-0 truncate">
          {transfer.preparing
            ? $t('sftp.preparing')
            : transfer.kind === 'upload'
              ? $t('sftp.uploading')
              : transfer.kind === 'write'
                ? $t('sftp.writing')
                : $t('sftp.downloading')}
          <span class="font-mono text-fg">{transfer.name}</span>{transfer.preparing ? '…' : ''}
          {#if batch}
            <span class="text-faint">· {batch.ok + batch.failed.length + 1}/{batch.total}</span>
          {/if}
        </span>
        <span class="flex shrink-0 items-center gap-3">
          {#if !transfer.preparing}
            <span class="tabular-nums">
              {formatBytes(transfer.done)}{transfer.total > 0 ? ` / ${formatBytes(transfer.total)}` : ''}
            </span>
          {/if}
          <button
            type="button"
            class="inline-flex items-center gap-1 rounded-full border border-default px-2 py-1 text-xs font-medium text-muted transition hover:border-strong hover:bg-accent hover:text-accent-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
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
  {:else if summary}
    <!-- The batch's result: what landed (and what did not) before the strip
         gives the terminal its rows back. Ahead of the raw error line while it
         lasts — it carries the same news, with the counts and names. -->
    <div
      class="flex shrink-0 items-center gap-2 border-t border-default px-3 py-1.5 text-xs
        {summary.failed.length || summary.cancelled ? 'text-status-crit' : 'text-status-ok'}"
      role="status"
    >
      <Icon name={summary.failed.length || summary.cancelled ? 'close' : 'check'} size={12} />
      <span class="min-w-0 truncate">
        {$t(
          summary.kind === 'upload'
            ? 'terminal.transfer.done.upload'
            : 'terminal.transfer.done.download',
          { count: summary.ok }
        )}
        {#if summary.cancelled}
          <span class="text-muted">· {$t('terminal.transfer.done.cancelled')}</span>
        {/if}
        {#if summary.failed.length}
          <span> · {$t('terminal.transfer.done.failed', { count: summary.failed.length })}</span>
        {/if}
      </span>
      {#if summary.failed.length}
        <span
          class="min-w-0 flex-1 truncate text-right font-mono text-faint"
          title={summary.failed.map((f) => `${f.name}: ${f.reason}`).join('\n')}
        >
          {summary.failed[0].name}
        </span>
      {/if}
    </div>
  {:else if transferView?.error}
    <!-- A cancel the user asked for is news, not a failure. -->
    <div
      class="shrink-0 border-t border-default px-3 py-1.5 text-xs
        {transferView.error === CANCELLED ? 'text-muted' : 'text-status-crit'}"
    >
      {$maskText(transferView.error)}
    </div>
  {/if}
</div>

{#if active && upload}
  <Modal label={$t('terminal.transfer.uploadTitle')} onClose={() => (upload = null)}>
    <form
      onsubmit={(e) => {
        e.preventDefault();
        submitUpload();
      }}
    >
      <header class="border-b border-default px-5 py-3.5">
        <h2 class="text-sm font-semibold">{$t('terminal.transfer.uploadTitle')}</h2>
      </header>
      <div class="space-y-3 px-5 py-4">
        <div class="space-y-1.5">
          <span class="text-xs text-muted">{$t('terminal.transfer.dest')}</span>
          <div class="flex items-center gap-2">
            <input
              bind:value={upload.dir}
              class="min-w-0 flex-1 rounded-lg bg-surface-inset px-3 py-2 font-mono text-xs text-fg outline-none focus-visible:ring-2 focus-visible:ring-focus"
              aria-label={$t('terminal.transfer.dest')}
            />
            <!-- Browse the server's directories over the hidden session rather
                 than typing a path; the picked listing also feeds the clash
                 check for what lands there. -->
            <Button variant="ghost" onclick={() => (browse = 'dir')}>
              <Icon name="folder" size={13} />
              {$t('terminal.transfer.browse')}
            </Button>
          </div>
          <span class="block text-[11px] text-faint">{$t('terminal.transfer.destHint')}</span>
        </div>
        <div class="space-y-1.5">
          <div class="flex items-center justify-between gap-3">
            <span class="text-xs text-muted">{$t('terminal.transfer.items', { count: upload.items.length })}</span>
            <div class="flex gap-2">
              <Button variant="ghost" onclick={() => void addPickedFiles()}>
                {$t('terminal.transfer.pickFiles')}
              </Button>
              <Button variant="ghost" onclick={() => void addPickedFolder()}>
                {$t('terminal.transfer.pickFolder')}
              </Button>
            </div>
          </div>
          {#if upload.items.length}
            <ul class="max-h-40 space-y-1 overflow-y-auto rounded-lg bg-surface-inset p-2">
              {#each upload.items as item, i (item.path)}
                <li class="flex items-center justify-between gap-3 text-xs">
                  <span class="min-w-0 truncate font-mono text-muted" title={item.path}>{item.name}</span>
                  <button
                    type="button"
                    class="shrink-0 rounded p-0.5 text-faint transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
                    aria-label={$t('terminal.transfer.remove', { name: item.name })}
                    onclick={() => {
                      if (!upload) return;
                      upload = { ...upload, items: upload.items.filter((_, j) => j !== i) };
                    }}
                  >
                    <Icon name="close" size={11} />
                  </button>
                </li>
              {/each}
            </ul>
          {/if}
        </div>
      </div>
      <footer class="flex justify-end gap-2 border-t border-default px-5 py-3">
        <Button variant="ghost" onclick={() => (upload = null)}>{$t('common.cancel')}</Button>
        <Button variant="primary" type="submit" disabled={!upload.items.length}>
          {$t('terminal.transfer.startUpload')}
        </Button>
      </footer>
    </form>
  </Modal>
{/if}

{#if active && browse && (upload || download)}
  {@const picking = browse === 'pick'}
  <!-- The remote picker: walks the hidden session's remote pane, so what it
       shows is exactly the listing a transfer would meet. -->
  <Modal
    label={$t(picking ? 'terminal.transfer.browsePickTitle' : 'terminal.transfer.browseTitle')}
    onClose={() => (browse = null)}
  >
    <header class="border-b border-default px-5 py-3.5">
      <h2 class="text-sm font-semibold">
        {$t(picking ? 'terminal.transfer.browsePickTitle' : 'terminal.transfer.browseTitle')}
      </h2>
      <p class="mt-0.5 truncate font-mono text-xs text-muted" title={remotePane?.path}>
        {dirLabel(remotePane?.path ?? '')}
      </p>
    </header>
    <div class="max-h-72 overflow-y-auto px-2 py-2">
      {#if remotePane?.loading}
        <p class="px-3 py-6 text-center text-xs text-muted">
          {$t('terminal.transfer.browseLoading')}
        </p>
      {:else if remotePane?.error}
        <p class="px-3 py-6 text-center text-xs text-status-crit">{$maskText(remotePane.error)}</p>
      {:else if !parentEntry && !remoteFolders.length && !(picking && remoteFiles.length)}
        <p class="px-3 py-6 text-center text-xs text-muted">{$t('terminal.transfer.noFolders')}</p>
      {:else}
        {#if parentEntry}
          <button
            type="button"
            class="flex w-full items-center gap-2 rounded-lg px-3 py-1.5 text-left text-xs transition hover:bg-surface-inset focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
            onclick={() => browseEnter(parentEntry.path)}
          >
            <Icon name="folder" size={13} />
            <span class="font-mono text-muted">..</span>
          </button>
        {/if}
        {#each remoteFolders as folder (folder.path)}
          <button
            type="button"
            class="flex w-full items-center gap-2 rounded-lg px-3 py-1.5 text-left text-xs transition hover:bg-surface-inset focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
            onclick={() => browseEnter(folder.path)}
          >
            <Icon name="folder" size={13} />
            <span class="truncate font-mono" title={folder.name}>{folder.name}</span>
          </button>
        {/each}
        {#if picking}
          <!-- Files pick straight from their row; folders navigate into
               themselves, and the viewed directory joins via the footer. -->
          {#each remoteFiles as file (file.path)}
            {@const picked = browsePicked.includes(file.path)}
            <button
              type="button"
              aria-pressed={picked}
              class="flex w-full items-center gap-2 rounded-lg px-3 py-1.5 text-left text-xs transition hover:bg-surface-inset focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus {picked
                ? 'bg-surface-inset'
                : ''}"
              onclick={() => toggleBrowsePick(file.path)}
            >
              <Icon name={picked ? 'check' : 'file'} size={13} />
              <span class="truncate font-mono" title={file.name}>{file.name}</span>
            </button>
          {/each}
        {/if}
      {/if}
    </div>
    {#if picking && browsePicked.length}
      <!-- What is chosen so far, removable before it is applied. -->
      <div class="flex flex-wrap gap-1.5 border-t border-default px-5 py-2.5">
        {#each browsePicked as path (path)}
          <span
            class="flex items-center gap-1 rounded-full bg-surface-inset px-2 py-0.5 font-mono text-[11px] text-muted"
          >
            <span class="max-w-56 truncate" title={path}>{path}</span>
            <button
              type="button"
              class="rounded-full p-0.5 text-faint transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
              aria-label={$t('terminal.transfer.remove', { name: path })}
              onclick={() => toggleBrowsePick(path)}
            >
              <Icon name="close" size={10} />
            </button>
          </span>
        {/each}
      </div>
    {/if}
    <footer class="flex items-center justify-between gap-2 border-t border-default px-5 py-3">
      <!-- The dialog behind this picker still takes typed paths, so a
           detour here never blocks choosing directly. -->
      <span class="min-w-0 truncate font-mono text-xs text-faint" title={remotePane?.path}>
        {dirLabel(remotePane?.path ?? '')}
      </span>
      <div class="flex shrink-0 gap-2">
        <Button variant="ghost" onclick={() => (browse = null)}>{$t('common.cancel')}</Button>
        {#if picking}
          <Button
            variant="ghost"
            onclick={pickBrowseDir}
            disabled={!remotePane?.path || (remotePane?.loading ?? false)}
          >
            {$t('terminal.transfer.useDir')}
          </Button>
          <Button variant="primary" onclick={applyBrowsePicks} disabled={!browsePicked.length}>
            {$t('terminal.transfer.addPicked', { count: browsePicked.length })}
          </Button>
        {:else}
          <Button
            variant="primary"
            onclick={chooseBrowseDir}
            disabled={!remotePane?.path || (remotePane?.loading ?? false)}
          >
            {$t('terminal.transfer.useDir')}
          </Button>
        {/if}
      </div>
    </footer>
  </Modal>
{/if}

{#if active && download}
  <Modal label={$t('terminal.transfer.downloadTitle')} onClose={() => (download = null)}>
    <form
      onsubmit={(e) => {
        e.preventDefault();
        submitDownload();
      }}
    >
      <header class="border-b border-default px-5 py-3.5">
        <h2 class="text-sm font-semibold">{$t('terminal.transfer.downloadTitle')}</h2>
      </header>
      <div class="space-y-3 px-5 py-4">
        <div class="space-y-1.5">
          <div class="flex items-center justify-between gap-3">
            <span class="text-xs text-muted">{$t('terminal.transfer.paths')}</span>
            <!-- Pick the paths off the server rather than typing them; the
                 chosen files and folders append to whatever is typed. -->
            <Button
              variant="ghost"
              onclick={() => {
                browsePicked = [];
                browse = 'pick';
              }}
            >
              <Icon name="folder" size={13} />
              {$t('terminal.transfer.browse')}
            </Button>
          </div>
          <textarea
            bind:value={download.paths}
            rows="4"
            class="w-full resize-y rounded-lg bg-surface-inset px-3 py-2 font-mono text-xs text-fg outline-none focus-visible:ring-2 focus-visible:ring-focus"
            aria-label={$t('terminal.transfer.paths')}
          ></textarea>
          <span class="block text-[11px] text-faint">{$t('terminal.transfer.pathsHint')}</span>
        </div>
        <div class="flex items-center justify-between gap-3">
          <span class="min-w-0 truncate text-xs text-muted">
            {$t('terminal.transfer.local')}
            <span class="font-mono text-fg">{download.local}</span>
          </span>
          <Button variant="ghost" onclick={() => void chooseLocal()}>
            {$t('terminal.transfer.choose')}
          </Button>
        </div>
      </div>
      <footer class="flex justify-end gap-2 border-t border-default px-5 py-3">
        <Button variant="ghost" onclick={() => (download = null)}>{$t('common.cancel')}</Button>
        <Button variant="primary" type="submit" disabled={!download.paths.trim()}>
          {$t('terminal.transfer.startDownload')}
        </Button>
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
        <span class="font-mono">{dirLabel(overwrite.dir)}</span>{$t('sftp.replace.post')}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (overwrite = null)}>{$t('common.cancel')}</Button>
        <Button
          variant="primary"
          onclick={() => {
            const run = overwrite?.run;
            overwrite = null;
            run?.();
          }}
        >
          {$t('sftp.replace')}
        </Button>
      </div>
    </div>
  </Modal>
{/if}



<style>
  /* Scrolled output dissolves into the top edge instead of hard-clipping (on only while
     scrolled, so the first line stays crisp). black/transparent are mask alphas. */
  .term-fade {
    -webkit-mask-image: linear-gradient(to bottom, transparent, black 2.25rem);
    mask-image: linear-gradient(to bottom, transparent, black 2.25rem);
  }
</style>
