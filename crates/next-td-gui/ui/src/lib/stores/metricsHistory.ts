import { writable } from 'svelte/store';
import type { MetricsDto } from '$lib/bindings';

// Rolling per-host sample history for the monitor panel's curves: every
// `metrics-updated` appends one sample; the buffer keeps the last
// HISTORY_LIMIT of them. In-memory by design — curves describe this app run.
export interface MetricSample {
  /** Wall-clock ms of the sample. */
  t: number;
  cpu?: number;
  ram?: number;
  netIn: number;
  netOut: number;
}

export const HISTORY_LIMIT = 90;

export const metricsHistory = writable<Map<string, MetricSample[]>>(new Map());

/** Append one sample for a host, trimming to the rolling limit. Pure enough
 *  for tests: only the store mutates. */
export function appendSample(hostName: string, m: MetricsDto): void {
  metricsHistory.update((map) => {
    const next = new Map(map);
    const history = [...(next.get(hostName) ?? [])];
    history.push({
      t: Date.now(),
      cpu: m.cpuPercent ?? undefined,
      ram: m.ramPercent ?? undefined,
      netIn: m.netInBps ?? 0,
      netOut: m.netOutBps ?? 0
    });
    next.set(hostName, history.slice(-HISTORY_LIMIT));
    return next;
  });
}

/** The chartable series for a host: equally-indexed value arrays with the
 *  stale tail (`undefined`) where a metric was absent. */
export function sampleSeries(history: MetricSample[] | undefined): {
  cpu: (number | undefined)[];
  ram: (number | undefined)[];
  netIn: number[];
  netOut: number[];
} {
  const h = history ?? [];
  return {
    cpu: h.map((s) => s.cpu),
    ram: h.map((s) => s.ram),
    netIn: h.map((s) => s.netIn),
    netOut: h.map((s) => s.netOut)
  };
}
