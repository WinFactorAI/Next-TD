<script lang="ts">
  // The result list of a deep file search, shared by the dual-pane browser's
  // remote side and the terminal's docked file panel. Rows stay simple on
  // purpose: a hit is a name plus where it was found, and one click acts.
  import { Icon } from '$lib/theme';
  import { t } from '$lib/i18n';
  import type { FileEntryDto } from '$lib/bindings';

  let {
    hits,
    onPick,
    mask = false
  }: {
    hits: FileEntryDto[];
    onPick: (entry: FileEntryDto) => void;
    /** Paths carry hostnames; streamer mode keeps them out. */
    mask?: boolean;
  } = $props();
</script>

<ul class="space-y-0.5">
  {#each hits as hit (hit.path)}
    <li>
      <button
        type="button"
        class="flex w-full min-w-0 items-center gap-2 rounded px-2 py-1.5 text-left text-sm
          text-muted transition hover:bg-surface-inset hover:text-fg
          focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
        title={hit.path}
        onclick={() => onPick(hit)}
      >
        <Icon name={hit.isDir ? 'folder' : 'file'} size={15} />
        <span class="shrink-0 truncate {hit.isDir ? 'font-medium text-fg' : ''}">{hit.name}</span>
        <span class="min-w-0 flex-1 truncate text-right font-mono text-[10px] text-faint">
          {mask ? hit.path.replace(/[^/]+$/, '…/') : hit.path}
        </span>
      </button>
    </li>
  {/each}
</ul>
