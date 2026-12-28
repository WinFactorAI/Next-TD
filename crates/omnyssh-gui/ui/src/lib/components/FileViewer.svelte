<script lang="ts">
  // The remote file viewer/editor (a wide Modal over the SFTP tab). Small files
  // (≤ EDIT_LIMIT, not binary) load whole into CodeMirror — language highlight,
  // search, and an Edit toggle whose save writes the file back through the tab's
  // op queue; anything larger opens windowed: 256 KiB pages on demand, logs at
  // the tail with line highlight, no editing. Reads go one outstanding at a
  // time (the core's command channel is narrow), so every request waits for
  // the previous page's `file-range` event.
  import { onMount } from 'svelte';
  import { Button, Icon } from '$lib/theme';
  import Modal from '$lib/components/Modal.svelte';
  import CodeEditor from '$lib/components/CodeEditor.svelte';
  import type { FileEntryDto } from '$lib/bindings';
  import { sftp, formatBytes, transferState } from '$lib/stores/sftp';
  import { sftpReadRange } from '$lib/ipc/commands';
  import { languageFor } from '$lib/editorLanguages';
  import { highlightLogLine, logTokenClass, looksLikeLog } from '$lib/highlight';
  import { PAGE, EDIT_LIMIT, tailStart } from '$lib/viewerPaging';
  import { viewerPrefs } from '$lib/stores/viewerPrefs';
  import { maskText } from '$lib/stores/streamer';
  import { t, translate } from '$lib/i18n';

  let {
    sourceId,
    entry,
    onSave,
    onClose
  }: {
    /** The tab's backend session id — reads and writes run on it. */
    sourceId: number;
    entry: FileEntryDto;
    /** Puts the whole-file write on the tab's op queue (`sftpWrite`). */
    onSave: (content: string) => void;
    onClose: () => void;
  } = $props();

  type Mode = 'loading' | 'code' | 'windowed' | 'binary' | 'error';
  type Want = 'probe' | 'code' | 'page' | null;
  let mode = $state<Mode>('loading');
  let error = $state<string>();
  let size = $state(0);
  // Code mode: the assembled file, the editor's live text, and its load state.
  let content = $state('');
  let edited = $state('');
  let editing = $state(false);
  let ready = $state(false);
  let loaded = $state(0);
  // Windowed mode: the page on show.
  let pageOff = $state(0);
  let pageData = $state('');
  let pageEof = $state(false);
  let pageBinary = $state(false);
  let pageError = $state<string>();
  // Save flow: a confirmation, then the op-done verdict off the history.
  let confirmSave = $state(false);
  let confirmClose = $state(false);
  let saved = $state(false);
  let savedAt = 0;

  const isLog = $derived(looksLikeLog(entry.name));
  const language = $derived(languageFor(entry.name));
  const dirty = $derived(edited !== content);

  const view = $derived($sftp.get(sourceId));
  const transfer = $derived(view ? transferState(view) : undefined);
  const saving = $derived(transfer != null && transfer.kind === 'write');
  const pageLines = $derived(pageData.split('\n'));

  function errMsg(err: unknown): string {
    return err instanceof Error ? err.message : String(err);
  }

  // --- The read pipeline: probe → (whole file | window) -----------------------------
  // Plain vars on purpose: they gate the store-event effects below, and their
  // writes must not retrigger them.
  let want: Want = null;
  let wantOff = 0;
  let chunks: string[] = [];
  let sawBinary = false;

  // Why a read failed decides where the reason lands: still assembling → the
  // whole viewer errors; paging a window → the footer keeps the page on show.
  function readFailed(reason: string, kind: Exclude<Want, null>): void {
    if (kind === 'page') pageError = reason;
    else {
      mode = 'error';
      error = reason;
    }
  }

  function request(off: number, kind: 'code' | 'page'): void {
    const was = kind;
    want = kind;
    wantOff = off;
    void sftpReadRange(sourceId, entry.path, off, PAGE).catch((err) => {
      if (want === was) want = null;
      readFailed(errMsg(err), was);
    });
  }

  function probe(): void {
    sftp.clearRange(sourceId);
    mode = 'loading';
    error = undefined;
    ready = false;
    loaded = 0;
    pageError = undefined;
    want = 'probe';
    void sftpReadRange(sourceId, entry.path, 0, 1).catch((err) => {
      if (want === 'probe') want = null;
      readFailed(errMsg(err), 'probe');
    });
  }

  onMount(probe);

  // Every `file-range` page lands here; positionally correlated — `want`/`wantOff`
  // name the one request this viewer has outstanding.
  $effect(() => {
    const r = view?.range;
    if (!r || r.path !== entry.path) return;
    if (want === 'probe') {
      // A probe is a 1-byte read at 0 (an empty file answers with none); anything
      // else is a stale page from a previous viewer still in flight — drop it.
      if (!(r.offset === 0 && (r.data.length === 1 || (r.eof && r.size <= 1)))) return;
      want = null;
      size = r.size;
      if (r.size > EDIT_LIMIT) {
        mode = 'windowed';
        // Logs open at the tail — the fresh end is what a log is read for.
        request(isLog ? tailStart(r.size) : 0, 'page');
      } else {
        mode = 'code';
        chunks = [];
        sawBinary = r.binary;
        request(0, 'code');
      }
    } else if (want === 'code') {
      if (r.offset !== wantOff) return;
      want = null;
      chunks.push(r.data);
      sawBinary = sawBinary || r.binary;
      loaded = r.offset + r.data.length;
      if (r.eof) {
        content = chunks.join('');
        edited = content;
        ready = true;
        chunks = [];
        // NUL / invalid UTF-8 anywhere: what the server has cannot round-trip
        // through a text editor — show it, but never offer to write it back.
        if (sawBinary) {
          mode = 'binary';
          editing = false;
        }
      } else {
        request(r.offset + r.data.length, 'code');
      }
    } else if (want === 'page') {
      if (r.offset !== wantOff) return;
      want = null;
      size = r.size || size;
      pageOff = r.offset;
      pageData = r.data;
      pageEof = r.eof;
      pageBinary = r.binary;
      pageError = undefined;
    }
  });

  // A failed read (`file-range-failed`) always surfaces — the preview path's
  // silent-drop lesson.
  $effect(() => {
    const e = view?.rangeError;
    if (!e || e.path !== entry.path || want == null) return;
    const was = want;
    want = null;
    readFailed(e.reason, was);
  });

  // --- Save ------------------------------------------------------------------------
  // The write runs on the tab's op queue; its verdict is the history entry that
  // lands after dispatch. Counted, not indexed — the history is capped and
  // slides. -1 is "no save in flight"; 0 is a real count (nothing written yet).
  let writeCount = -1;

  function save(): void {
    confirmSave = false;
    writeCount = (view?.history ?? []).filter((h) => h.kind === 'write').length;
    onSave(edited);
  }

  $effect(() => {
    const history = view?.history ?? [];
    if (writeCount < 0) return;
    const writes = history.filter((h) => h.kind === 'write');
    if (writes.length <= writeCount) return;
    writeCount = -1;
    const result = writes.at(-1)!;
    if (result.ok) {
      content = edited;
      savedAt = Date.now();
      saved = true;
      setTimeout(() => {
        if (savedAt + 2400 <= Date.now()) saved = false;
      }, 2500);
    } else {
      mode = 'error';
      error = result.error ?? translate('sftp.operationFailed');
    }
  });

  // --- Close -----------------------------------------------------------------------
  function close(): void {
    if (dirty && mode === 'code') confirmClose = true;
    else reallyClose();
  }

  function reallyClose(): void {
    confirmClose = false;
    sftp.clearRange(sourceId);
    onClose();
  }

  const toolBtn =
    'inline-flex items-center gap-1 rounded-full border border-default px-2 py-1 text-xs ' +
    'font-medium text-muted transition hover:border-strong hover:bg-accent hover:text-accent-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus ' +
    'disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent ' +
    'disabled:hover:text-muted disabled:hover:border-default';
</script>

<Modal label={$t('sftp.viewer.title')} onClose={close} wide>
  <div class="flex h-[min(76vh,44rem)] w-[min(72rem,calc(100vw-2rem))] flex-col">
    <header class="flex shrink-0 items-center gap-2 border-b border-default px-5 py-3">
      <div class="min-w-0 flex-1">
        <h2 class="truncate font-mono text-xs text-fg" title={entry.path}>{entry.path}</h2>
        <p class="mt-0.5 flex items-center gap-2 text-xs text-muted">
          {#if size > 0}{formatBytes(size)}{/if}
          {#if mode === 'code' && !editing && !dirty}
            · {$t('sftp.viewer.readOnly')}
          {:else if mode === 'windowed'}
            · {$t('sftp.viewer.tooLarge')}
          {/if}
          {#if saved}· <span class="text-status-ok">{$t('sftp.viewer.saved')}</span>{/if}
        </p>
      </div>
      {#if mode === 'code'}
        <button
          type="button"
          class={toolBtn}
          title={$t('sftp.viewer.wrap')}
          aria-pressed={$viewerPrefs.wrap}
          onclick={() => viewerPrefs.toggleWrap()}
        >
          <Icon name="wrap" size={13} />
        </button>
        <button
          type="button"
          class={toolBtn}
          title={$t('sftp.viewer.refresh')}
          aria-label={$t('sftp.viewer.refresh')}
          disabled={dirty || saving}
          onclick={probe}
        >
          <Icon name="refresh" size={13} />
        </button>
        {#if editing || dirty}
          <button type="button" class={toolBtn} onclick={() => (editing = !editing)}>
            {editing ? $t('sftp.viewer.done') : $t('sftp.viewer.edit')}
          </button>
          <button
            type="button"
            class="rounded-full bg-accent px-4 py-1.5 text-xs font-medium text-accent-fg transition
              hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
            disabled={!dirty || saving}
            onclick={() => (confirmSave = true)}
          >
            {saving ? $t('sftp.viewer.saving') : $t('sftp.viewer.save')}
          </button>
        {:else}
          <button
            type="button"
            class={toolBtn}
            disabled={saving}
            onclick={() => (editing = true)}
          >
            <Icon name="edit" size={13} />
            {$t('sftp.viewer.edit')}
          </button>
        {/if}
      {/if}
      <button
        type="button"
        class={toolBtn}
        title={$t('common.close')}
        aria-label={$t('common.close')}
        onclick={close}
      >
        <Icon name="close" size={13} />
      </button>
    </header>

    <div class="min-h-0 flex-1">
      {#if mode === 'loading' || (mode === 'code' && !ready)}
        <div class="flex h-full items-center justify-center p-10 text-center">
          <p class="text-sm text-muted">
            {$t('sftp.viewer.loading')}
            {#if mode === 'code' && size > 0}
              <span class="tabular-nums">{formatBytes(loaded)} / {formatBytes(size)}</span>
            {/if}
          </p>
        </div>
      {:else if mode === 'error'}
        <div class="flex h-full flex-col items-center justify-center gap-2 p-10 text-center">
          <p class="font-medium">{$t('sftp.viewer.readFailed')}</p>
          <p class="max-w-md text-sm text-status-crit">{$maskText(error ?? '')}</p>
        </div>
      {:else if mode === 'binary'}
        <div class="flex h-full flex-col items-center justify-center gap-2 p-10 text-center">
          <p class="font-medium">{$t('sftp.viewer.binaryTitle')}</p>
          <p class="max-w-md text-sm text-muted">{$t('sftp.viewer.binary')}</p>
        </div>
      {:else if mode === 'code'}
        {#if content === ''}
          <div class="flex h-full items-center justify-center p-10 text-center">
            <p class="text-sm text-faint">{$t('sftp.emptyFile')}</p>
          </div>
        {:else}
          <CodeEditor
            doc={content}
            readOnly={!editing}
            {language}
            onDoc={(text) => (edited = text)}
            onSave={() => (dirty ? (confirmSave = true) : undefined)}
          />
        {/if}
      {:else if mode === 'windowed'}
        {#if pageBinary}
          <div class="flex h-full flex-col items-center justify-center gap-2 p-10 text-center">
            <p class="font-medium">{$t('sftp.viewer.binaryTitle')}</p>
            <p class="max-w-md text-sm text-muted">{$t('sftp.viewer.binary')}</p>
          </div>
        {:else}
          <!-- One row per line: a page is ≤ 256 KiB, so its few thousand rows
               render fine without virtualization. -->
          <div class="h-full overflow-auto px-4 py-2" aria-label={$t('sftp.viewer.title')}>
            {#each pageLines as line, i (i)}
              <div class="whitespace-pre py-px font-mono text-xs leading-5">
                {#if isLog}
                  {#each highlightLogLine(line) as token, j (j)}
                    <span class={logTokenClass(token.kind)}>{token.text}</span>
                  {/each}
                {:else}
                  <span>{line}</span>
                {/if}
              </div>
            {/each}
          </div>
        {/if}
      {/if}
    </div>

    {#if mode === 'windowed'}
      <footer
        class="flex shrink-0 flex-wrap items-center justify-between gap-3 border-t border-default px-5 py-2.5 text-xs text-muted"
      >
        <span class="flex items-center gap-1.5">
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.viewer.top')}
            aria-label={$t('sftp.viewer.top')}
            disabled={pageOff === 0}
            onclick={() => request(0, 'page')}
          >
            <Icon name="arrow-up" size={13} />
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.viewer.prev')}
            aria-label={$t('sftp.viewer.prev')}
            disabled={pageOff === 0}
            onclick={() => request(Math.max(0, pageOff - PAGE), 'page')}
          >
            <Icon name="chevron-left" size={13} />
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.viewer.next')}
            aria-label={$t('sftp.viewer.next')}
            disabled={pageEof}
            onclick={() => request(pageOff + PAGE, 'page')}
          >
            <Icon name="chevron-right" size={13} />
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.viewer.tail')}
            aria-label={$t('sftp.viewer.tail')}
            disabled={pageEof}
            onclick={() => request(tailStart(size), 'page')}
          >
            <Icon name="arrow-down" size={13} />
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.refresh')}
            aria-label={$t('sftp.viewer.refresh')}
            onclick={() => request(pageOff, 'page')}
          >
            <Icon name="refresh" size={13} />
          </button>
        </span>
        <span class="tabular-nums" aria-live="polite">
          {#if pageError}
            <span class="text-status-crit">
              {$t('sftp.viewer.pageFailed', { reason: $maskText(pageError) })}
            </span>
          {:else if size > 0}
            {$t('sftp.viewer.range', {
              from: formatBytes(pageOff),
              to: formatBytes(pageOff + pageData.length),
              total: formatBytes(size)
            })}
          {/if}
        </span>
      </footer>
    {/if}
  </div>
</Modal>

{#if confirmSave}
  <Modal label={$t('sftp.viewer.confirmSave')} onClose={() => (confirmSave = false)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('sftp.viewer.confirmSave')}</h2>
      <p class="text-sm text-muted">
        {$t('sftp.viewer.confirmSave.pre')}
        <span class="font-mono">{entry.name}</span>{$t('sftp.viewer.confirmSave.post')}
      </p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (confirmSave = false)}>{$t('common.cancel')}</Button>
        <Button variant="primary" onclick={save}>{$t('sftp.viewer.save')}</Button>
      </div>
    </div>
  </Modal>
{/if}

{#if confirmClose}
  <Modal label={$t('sftp.viewer.confirmClose')} onClose={() => (confirmClose = false)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('sftp.viewer.confirmClose')}</h2>
      <p class="text-sm text-muted">{$t('sftp.viewer.confirmCloseBody')}</p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (confirmClose = false)}>
          {$t('common.cancel')}
        </Button>
        <Button variant="primary" onclick={reallyClose}>{$t('sftp.viewer.discard')}</Button>
      </div>
    </div>
  </Modal>
{/if}
