<script lang="ts">
  // The FinalShell-style monitor dock: pinned to the right of a live session
  // (terminal or SFTP), tracking that session's host, collapsible via the
  // strip's ⓘ or its own chevron. Layout note: this sits in a flex row beside
  // the session layer, so the terminal refits through its ResizeObserver. The
  // inner (left) edge carries the resize handle: pointer-dragged live,
  // persisted once on release, arrows for the keyboard.
  import { t } from '$lib/i18n';
  import { hosts } from '$lib/stores/hosts';
  import { metrics } from '$lib/stores/metrics';
  import { streamerMode, displayHostname } from '$lib/stores/streamer';
  import { monitorPanel } from '$lib/stores/monitorPanel';
  import { monitorWidth } from '$lib/stores/monitorWidth';
  import { StatusDot, statusToken } from '$lib/theme';
  import { metricStatus } from '$lib/screens/serverCard';
  import HostMonitorBody from '$lib/components/HostMonitorBody.svelte';

  let { hostName }: { hostName: string } = $props();

  const host = $derived($hosts.find((h) => h.name === hostName));
  const m = $derived($metrics.get(hostName));
  const overall = $derived(
    m?.cpuPercent == null ? 'unknown' : metricStatus(m.cpuPercent)
  );

  // --- The resize handle -----------------------------------------------------
  let root = $state<HTMLElement>();

  function startResize(e: PointerEvent): void {
    if (e.button !== 0 || !root) return;
    const handle = e.currentTarget as HTMLElement;
    handle.setPointerCapture(e.pointerId);
    // The outer (right) edge is fixed while dragging, so its start position
    // turns each pointer move into a width: dragging left widens.
    const anchor = root.getBoundingClientRect().right;
    const move = (ev: PointerEvent) => {
      monitorWidth.setSize(anchor - ev.clientX);
    };
    const finish = () => {
      handle.removeEventListener('pointermove', move);
      handle.removeEventListener('pointerup', finish);
      handle.removeEventListener('lostpointercapture', finish);
      monitorWidth.commitSize();
    };
    handle.addEventListener('pointermove', move);
    handle.addEventListener('pointerup', finish);
    handle.addEventListener('lostpointercapture', finish);
  }

  function onHandleKey(e: KeyboardEvent): void {
    if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    e.preventDefault();
    const step = e.shiftKey ? 96 : 24;
    monitorWidth.nudge(e.key === 'ArrowLeft' ? step : -step);
  }
</script>

<aside
  bind:this={root}
  class="relative flex h-full shrink-0 flex-col border-l border-default bg-surface"
  style="width: {$monitorWidth}px;"
  aria-label={$t('monitor.aria', { name: hostName })}
>
  <header class="flex items-center gap-2 border-b border-default px-3 pb-2 pt-[max(var(--titlebar-h),0.75rem)]">
    <StatusDot status={overall} size={8} />
    <div class="min-w-0 flex-1">
      <p class="truncate text-xs font-semibold text-fg">{hostName}</p>
      <p class="truncate font-mono text-[10px] text-faint">
        {#if host}{host.user}@{displayHostname(host.hostname, $streamerMode)}{/if}
      </p>
    </div>
    <button
      type="button"
      class="shrink-0 rounded p-1 text-faint transition hover:text-fg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-focus"
      title={$t('monitor.hide')}
      aria-label={$t('monitor.hide')}
      onclick={() => monitorPanel.set(false)}
    >
      <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
        <polyline points="9 18 15 12 9 6" />
      </svg>
    </button>
  </header>

  <div class="min-h-0 flex-1 overflow-y-auto overscroll-contain px-3 py-3">
    <HostMonitorBody {hostName} />
  </div>

  <!-- The inner edge: drag to resize (live in memory, persisted on release);
       a button so it is focusable for the keyboard — the arrows nudge. -->
  <button
    type="button"
    aria-label={$t('monitor.resizeWidth')}
    class="absolute left-0 top-0 z-10 h-full w-1 cursor-col-resize touch-none
      transition-colors hover:bg-accent focus-visible:bg-accent focus-visible:outline-none"
    onpointerdown={startResize}
    onkeydown={onHandleKey}
  ></button>
</aside>
