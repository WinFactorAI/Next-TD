<script lang="ts">
  // One labelled metric bar — the dashboard card's rows and the host-details
  // modal share this exact markup, so the shapes can never drift apart.
  import { statusToken, type Status } from './status';

  let {
    label,
    percent,
    status,
    value = null
  }: {
    label: string;
    percent: number | null;
    status: Status;
    /** Optional absolute text after the percentage ("3.1 / 8.0 GB"). */
    value?: string | null;
  } = $props();
</script>

<div class="flex items-center gap-3">
  <span class="w-9 shrink-0 text-[11px] uppercase tracking-wider text-faint">{label}</span>
  <div class="h-1.5 flex-1 overflow-hidden rounded-full bg-surface-inset">
    {#if percent != null}
      <div
        class="h-full rounded-full"
        style="width: {Math.min(percent, 100)}%; background-color: {statusToken(status)};"
      ></div>
    {/if}
  </div>
  <span class="w-24 shrink-0 text-right text-xs tabular-nums {percent == null ? 'text-faint' : 'text-muted'}">
    {percent != null ? `${Math.round(percent)}%` : '—'}{value ? ` · ${value}` : ''}
  </span>
</div>
