<script lang="ts">
  // The monitor's content — everything from the performance curves down —
  // shared verbatim by the dashboard's details modal and the docked right
  // panel, so the two surfaces can never drift apart. Reads the metrics store
  // and its rolling history; an open panel tracks every metrics-updated event.
  import Sparkline from '$lib/components/Sparkline.svelte';
  import { MetricBar, statusToken } from '$lib/theme';
  import { t } from '$lib/i18n';
  import { metrics } from '$lib/stores/metrics';
  import { metricsHistory, sampleSeries } from '$lib/stores/metricsHistory';
  import { formatBytes, metricStatus } from '$lib/screens/serverCard';

  let { hostName }: { hostName: string } = $props();

  const m = $derived($metrics.get(hostName));
  const series = $derived(sampleSeries($metricsHistory.get(hostName)));
  const ramValue = $derived(
    m?.ramUsedBytes != null && m?.ramTotalBytes != null
      ? `${formatBytes(m.ramUsedBytes)} / ${formatBytes(m.ramTotalBytes)}`
      : null
  );
  const disks = $derived(m?.disks ?? []);
  const loadValues = $derived((m?.loadAvg ?? '').trim().split(/\s+/).filter(Boolean));

  const rate = (bps: number | null | undefined): string =>
    bps == null ? '—' : `${formatBytes(bps)}/s`;
  const cpuStatus = $derived(m?.cpuPercent == null ? 'unknown' : metricStatus(m.cpuPercent));
  const ramStatus = $derived(m?.ramPercent == null ? 'unknown' : metricStatus(m.ramPercent));
</script>

<div class="space-y-5">
  {#if m == null}
    <p class="py-6 text-center text-sm text-muted">{$t('hostDetails.noMetrics')}</p>
  {:else}
    <!-- CPU + RAM: current value, absolute where known, and the curve. -->
    <section class="space-y-2.5">
      <h3 class="text-[11px] font-medium uppercase tracking-[0.18em] text-faint">
        {$t('hostDetails.performance')}
      </h3>
      <div class="flex items-baseline justify-between gap-3">
        <span class="min-w-0 shrink truncate text-xs text-muted">{$t('dashboard.metric.cpu')}</span>
        <span class="shrink-0 font-mono text-sm tabular-nums text-fg">
          {m.cpuPercent != null ? `${Math.round(m.cpuPercent)}%` : '—'}
        </span>
      </div>
      <Sparkline
        values={series.cpu}
        color={statusToken(cpuStatus)}
        max={100}
        height={44}
        label={$t('hostDetails.cpuHistory')}
        placeholder={$t('hostDetails.collecting')}
      />
      <div class="flex items-baseline justify-between gap-3 pt-1">
        <span class="min-w-0 shrink truncate text-xs text-muted">{$t('dashboard.metric.ram')}</span>
        <span class="shrink-0 whitespace-nowrap font-mono text-sm tabular-nums text-fg">
          {m.ramPercent != null ? `${Math.round(m.ramPercent)}%` : '—'}{ramValue ? ` · ${ramValue}` : ''}
        </span>
      </div>
      <Sparkline
        values={series.ram}
        color={statusToken(ramStatus)}
        max={100}
        height={44}
        label={$t('hostDetails.ramHistory')}
        placeholder={$t('hostDetails.collecting')}
      />
      <div class="pt-1">
        <MetricBar label={$t('dashboard.metric.disk')} percent={m.diskPercent ?? null} status={m.diskPercent == null ? 'unknown' : metricStatus(m.diskPercent)} />
      </div>
    </section>

    <!-- Network: live down/up rates with their own curves. -->
    <section class="space-y-2.5">
      <h3 class="text-[11px] font-medium uppercase tracking-[0.18em] text-faint">
        {$t('hostDetails.network')}
      </h3>
      <div class="grid grid-cols-2 gap-4">
        <div class="space-y-1.5">
          <div class="flex items-baseline justify-between gap-2 text-xs">
            <span class="min-w-0 shrink truncate text-muted">↓ {$t('hostDetails.netIn')}</span>
            <span class="shrink-0 whitespace-nowrap font-mono tabular-nums text-fg">{rate(m.netInBps)}</span>
          </div>
          <Sparkline values={series.netIn} color="var(--accent)" height={38} label={$t('hostDetails.netInHistory')} placeholder={$t('hostDetails.collecting')} />
        </div>
        <div class="space-y-1.5">
          <div class="flex items-baseline justify-between gap-2 text-xs">
            <span class="min-w-0 shrink truncate text-muted">↑ {$t('hostDetails.netOut')}</span>
            <span class="shrink-0 whitespace-nowrap font-mono tabular-nums text-fg">{rate(m.netOutBps)}</span>
          </div>
          <Sparkline values={series.netOut} color={statusToken('ok')} height={38} label={$t('hostDetails.netOutHistory')} placeholder={$t('hostDetails.collecting')} />
        </div>
      </div>
    </section>

    <section class="space-y-1.5 text-xs text-muted">
      <h3 class="text-[11px] font-medium uppercase tracking-[0.18em] text-faint">
        {$t('hostDetails.system')}
      </h3>
      {#if m.osInfo}<p class="truncate">{m.osInfo}</p>{/if}
      {#if m.uptime}<p>{$t('dashboard.up', { uptime: m.uptime })}</p>{/if}
      {#if loadValues.length === 3}
        <p class="tabular-nums">{$t('hostDetails.load', { one: loadValues[0], five: loadValues[1], fifteen: loadValues[2] })}</p>
      {/if}
      {#if !m.osInfo && !m.uptime && !loadValues.length}
        <p class="text-faint">—</p>
      {/if}
    </section>

    {#if disks.length}
      <section class="space-y-1.5">
        <h3 class="text-[11px] font-medium uppercase tracking-[0.18em] text-faint">
          {$t('hostDetails.disks')}
        </h3>
        {#each disks as disk (disk.mount)}
          <div class="space-y-1">
            <div class="flex items-baseline justify-between gap-3 text-xs">
              <span class="min-w-0 truncate font-mono text-muted">{disk.mount}</span>
              <span class="shrink-0 whitespace-nowrap tabular-nums text-faint">
                {formatBytes(disk.usedKb * 1024)} / {formatBytes(disk.totalKb * 1024)}
              </span>
            </div>
            <div class="h-1.5 overflow-hidden rounded-full bg-surface-inset">
              <div
                class="h-full rounded-full"
                style="width: {Math.min(disk.percent, 100)}%; background-color: var(--{disk.percent > 85 ? 'status-crit' : disk.percent > 60 ? 'status-warn' : 'status-ok'});"
              ></div>
            </div>
          </div>
        {/each}
      </section>
    {/if}

    {#if m.topProcesses.length}
      <section class="space-y-1">
        <h3 class="text-[11px] font-medium uppercase tracking-[0.18em] text-faint">
          {$t('hostDetails.processes')}
        </h3>
        <ul class="space-y-1">
          {#each m.topProcesses as proc, i (i)}
            <li class="flex items-center justify-between gap-3 text-xs">
              <span class="min-w-0 truncate font-mono text-muted">{proc.name}</span>
              <span class="shrink-0 tabular-nums text-faint">
                {Math.round(proc.cpuPercent)}% {$t('hostDetails.cpu')}
              </span>
            </li>
          {/each}
        </ul>
      </section>
    {/if}
  {/if}
</div>
