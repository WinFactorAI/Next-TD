<script lang="ts">
  // The side-by-side compare view: both sides' lines in two columns, a
  // changed block's rows tinted (red where the base's line stands alone,
  // green where the target's does), and a header strip per block carrying
  // its apply toggle — the one decision a compare has: splice this block's
  // **left** lines over its **right** ones (left → right). Pure display and
  // decisions state; the parent performs the swap (a re-compare of the
  // sides the other way round) and the write-back of the merge.
  //
  // The list is windowed: a text compare can hold 120 000 rows of lines, and
  // only the rows near the scroll position are in the DOM. Headers share the
  // rows' fixed height, so one windowing math covers both.
  import Modal from '$lib/components/Modal.svelte';
  import { Button, Icon } from '$lib/theme';
  import type { DiffResultDto } from '$lib/bindings';
  import { formatBytes, formatDate } from '$lib/stores/sftp';
  import {
    allDecisions,
    appliedCount,
    freshDecisions,
    lineText,
    renderItems,
    toggleDecision,
    windowFor,
    type DiffEndpoint
  } from '$lib/stores/diff';
  import { diffApply } from '$lib/ipc/commands';
  import { maskText } from '$lib/stores/streamer';
  import { t } from '$lib/i18n';

  let {
    result,
    left,
    right,
    busy = false,
    onSwap,
    onSave,
    onClose
  }: {
    result: DiffResultDto;
    /** The base side — its blocks' lines are what an apply splices in. */
    left: DiffEndpoint;
    /** The target side — the write-back's destination. */
    right: DiffEndpoint;
    /** A re-compare in flight (a swap): the controls stand down for it. */
    busy?: boolean;
    /** Re-compare with the sides exchanged. */
    onSwap: () => void;
    /** Write the merge to the target; rejects on failure, which stays here. */
    onSave: (target: DiffEndpoint, merged: string) => Promise<void>;
    onClose: () => void;
  } = $props();

  /** A text compare's line arrays and blocks — `null` for metadata-only kinds. */
  const text = $derived(result.kind.kind === 'text' ? result.kind.diff : null);
  const items = $derived(text ? renderItems(text) : []);

  // Decisions reset with the result (a swap re-compares; the old blocks are
  // not the new ones), as does the scroll.
  let decisions = $state<boolean[]>([]);
  let scrollTop = $state(0);
  let viewport = $state(0);
  let confirmSave = $state(false);
  let saving = $state(false);
  let error = $state<string | undefined>(undefined);
  $effect(() => {
    // `result` for identity: a new outcome resets, the same one does not.
    result;
    decisions = freshDecisions(text?.blocks.length ?? 0);
    scrollTop = 0;
    error = undefined;
    confirmSave = false;
  });

  // One row's height, headers included (`h-6`).
  const ROW_H = 24;
  const win = $derived(windowFor(scrollTop, ROW_H, viewport || 32 * ROW_H, items.length));

  /** A side's header line: its place's label (the other host's name) and path. */
  function placeLabel(side: DiffEndpoint): string {
    if (side.place === 'local') return $t('sftp.diff.place.local');
    if (side.place === 'thisHost') return $t('sftp.diff.place.thisHost');
    return `${$t('sftp.diff.place.otherHost')}${side.hostName ? ` · ${side.hostName}` : ''}`;
  }

  async function save(): Promise<void> {
    if (!text || appliedCount(decisions) === 0) return;
    confirmSave = false;
    saving = true;
    error = undefined;
    try {
      // The merge is built where the engine lives: every applied block's left
      // lines spliced over its right ones, the rest of the right side kept.
      const merged = await diffApply(text, decisions);
      await onSave(right, merged);
      onClose();
    } catch (err) {
      error = err instanceof Error ? err.message : String(err);
    } finally {
      saving = false;
    }
  }

  const toolBtn =
    'inline-flex items-center gap-1 rounded-full border border-default px-2 py-1 text-xs ' +
    'font-medium text-muted transition hover:border-strong hover:bg-accent hover:text-accent-fg ' +
    'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus ' +
    'disabled:cursor-not-allowed disabled:opacity-40 disabled:hover:bg-transparent ' +
    'disabled:hover:text-muted disabled:hover:border-default';
</script>

<Modal label={$t('sftp.diff.title')} onClose={onClose} wide>
  <div class="flex h-[min(76vh,44rem)] w-[min(72rem,calc(100vw-2rem))] flex-col">
    <header class="grid shrink-0 grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-start gap-3 border-b border-default px-5 py-3">
      <div class="min-w-0">
        <p class="label-caps truncate text-[0.65rem] font-semibold uppercase tracking-[0.14em] text-muted">
          {$t('sftp.diff.base')} · {placeLabel(left)}
        </p>
        <h2 class="mt-0.5 truncate font-mono text-xs text-fg" title={left.path}>{left.path}</h2>
        <p class="mt-0.5 text-xs text-muted">
          {formatBytes(result.left.size)} · {formatDate(result.left.modified)} ·
          <span class="font-mono">{result.left.sha256.slice(0, 12)}</span>
        </p>
      </div>
      <div class="flex shrink-0 items-center gap-1.5 pt-3">
        <button
          type="button"
          class={toolBtn}
          title={$t('sftp.diff.swap')}
          aria-label={$t('sftp.diff.swap')}
          disabled={busy || saving}
          onclick={onSwap}
        >
          <Icon name="swap" size={13} />
        </button>
        {#if text}
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.diff.applyAll')}
            disabled={busy || saving}
            onclick={() => (decisions = allDecisions(text.blocks.length, true))}
          >
            {$t('sftp.diff.applyAll')}
          </button>
          <button
            type="button"
            class={toolBtn}
            title={$t('sftp.diff.resetAll')}
            disabled={busy || saving}
            onclick={() => (decisions = allDecisions(text.blocks.length, false))}
          >
            {$t('sftp.diff.resetAll')}
          </button>
          <button
            type="button"
            class="rounded-full bg-accent px-4 py-1.5 text-xs font-medium text-accent-fg transition
              hover:opacity-90 disabled:cursor-not-allowed disabled:opacity-40"
            title={$t('sftp.diff.saveTitle')}
            disabled={appliedCount(decisions) === 0 || busy || saving}
            onclick={() => (confirmSave = true)}
          >
            {saving ? $t('sftp.viewer.saving') : $t('sftp.diff.save')}
          </button>
        {/if}
      </div>
      <div class="min-w-0">
        <p class="label-caps truncate text-[0.65rem] font-semibold uppercase tracking-[0.14em] text-muted">
          {$t('sftp.diff.target')} · {placeLabel(right)}
        </p>
        <h2 class="mt-0.5 truncate font-mono text-xs text-fg" title={right.path}>{right.path}</h2>
        <p class="mt-0.5 text-xs text-muted">
          {formatBytes(result.right.size)} · {formatDate(result.right.modified)} ·
          <span class="font-mono">{result.right.sha256.slice(0, 12)}</span>
        </p>
      </div>
    </header>

    {#if busy}
      <p class="shrink-0 px-5 py-4 text-sm text-muted">{$t('sftp.diff.comparing')}</p>
    {:else if !text}
      <!-- The metadata-only kinds: identical, or nothing to apply. -->
      <div class="min-h-0 flex-1 overflow-y-auto px-5 py-4">
        <p class="text-sm text-muted">
          {result.kind.kind === 'same'
            ? $t('sftp.diff.same')
            : result.kind.kind === 'binary'
              ? $t('sftp.diff.binary')
              : $t('sftp.diff.tooLarge')}
        </p>
      </div>
    {:else}
      <div
        class="min-h-0 flex-1 overflow-y-auto font-mono text-xs"
        bind:clientHeight={viewport}
        onscroll={(e) => (scrollTop = e.currentTarget.scrollTop)}
      >
        <div class="relative" style="height: {items.length * ROW_H}px">
          {#each items.slice(win.start, win.start + win.count) as item, i (win.start + i)}
            {@const index = win.start + i}
            {#if item.kind === 'header'}
              {@const applied = decisions[item.block]}
              <button
                type="button"
                role="checkbox"
                aria-checked={applied}
                aria-label={$t('sftp.diff.applyBlock')}
                class="absolute inset-x-0 flex h-6 items-center gap-2 px-3 text-left transition
                  hover:bg-surface-inset focus-visible:outline-none focus-visible:ring-2
                  focus-visible:ring-focus {applied ? 'bg-surface-inset' : ''}"
                style="top: {index * ROW_H}px"
                onclick={() => (decisions = toggleDecision(decisions, item.block))}
              >
                <span
                  class="grid h-3.5 w-3.5 shrink-0 place-items-center rounded border transition
                    {applied ? 'border-accent bg-accent text-accent-fg' : 'border-strong text-transparent'}"
                >
                  {#if applied}<Icon name="check" size={10} />{/if}
                </span>
                <span class="text-[0.65rem] font-semibold uppercase tracking-[0.12em] text-muted">
                  {$t('sftp.diff.block', { n: item.block + 1 })}
                </span>
              </button>
            {:else}
              {@const row = item.row}
              {@const changed = row.block != null}
              {@const applied = row.block != null && decisions[row.block] === true}
              <div
                class="absolute inset-x-0 grid grid-cols-2 divide-x divide-default"
                style="top: {index * ROW_H}px;{applied
                  ? 'box-shadow: inset 2px 0 0 var(--accent);'
                  : ''}"
              >
                <div
                  class="flex h-6 min-w-0 items-center gap-1.5 px-2
                    {changed && row.left != null ? 'bg-diff-del' : ''}"
                >
                  <span class="w-10 shrink-0 truncate text-right tabular-nums text-faint">
                    {row.left != null ? row.left + 1 : ''}
                  </span>
                  <span
                    class="min-w-0 flex-1 truncate"
                    title={row.left != null ? lineText(text.leftLines[row.left]) : ''}
                  >
                    {row.left != null ? lineText(text.leftLines[row.left]) : ''}
                  </span>
                </div>
                <div
                  class="flex h-6 min-w-0 items-center gap-1.5 px-2
                    {changed && row.right != null ? 'bg-diff-add' : ''}"
                >
                  <span class="w-10 shrink-0 truncate text-right tabular-nums text-faint">
                    {row.right != null ? row.right + 1 : ''}
                  </span>
                  <span
                    class="min-w-0 flex-1 truncate"
                    title={row.right != null ? lineText(text.rightLines[row.right]) : ''}
                  >
                    {row.right != null ? lineText(text.rightLines[row.right]) : ''}
                  </span>
                </div>
              </div>
            {/if}
          {/each}
        </div>
      </div>
    {/if}

    <footer
      class="flex shrink-0 items-center justify-between gap-3 border-t border-default px-5 py-2.5 text-xs text-muted"
    >
      <span>
        {#if text}
          {$t('sftp.diff.applied', {
            applied: appliedCount(decisions),
            count: text.blocks.length
          })}
        {/if}
      </span>
      {#if error}
        <span class="text-status-crit">{$maskText(error)}</span>
      {/if}
    </footer>
  </div>
</Modal>

{#if confirmSave}
  <Modal label={$t('sftp.diff.confirmTitle')} onClose={() => (confirmSave = false)}>
    <div class="space-y-3 px-5 py-4">
      <h2 class="text-sm font-semibold">{$t('sftp.diff.confirmTitle')}</h2>
      <p class="text-sm text-muted">{$t('sftp.diff.confirmBody')}</p>
      <p class="truncate font-mono text-xs text-faint" title={right.path}>{right.path}</p>
      <div class="flex justify-end gap-2 pt-1">
        <Button variant="ghost" onclick={() => (confirmSave = false)}>
          {$t('common.cancel')}
        </Button>
        <Button variant="primary" onclick={() => void save()}>{$t('sftp.diff.save')}</Button>
      </div>
    </div>
  </Modal>
{/if}