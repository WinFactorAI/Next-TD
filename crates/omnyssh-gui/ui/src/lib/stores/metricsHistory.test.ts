// @vitest-environment jsdom
import { describe, expect, it, beforeEach } from 'vitest';
import { get } from 'svelte/store';
import { metricsHistory, appendSample, sampleSeries, HISTORY_LIMIT } from './metricsHistory';
import type { MetricsDto } from '$lib/bindings';

const sample = (partial: Partial<MetricsDto>): MetricsDto => ({
  cpuPercent: 10,
  ramPercent: 20,
  netInBps: 100,
  netOutBps: 50,
  topProcesses: [],
  disks: [],
  ageSeconds: 0,
  ...partial
});

describe('metrics history', () => {
  beforeEach(() => {
    metricsHistory.set(new Map());
  });

  it('appends samples per host and keeps the values for the charts', () => {
    appendSample('web', sample({ cpuPercent: 5, netInBps: 10, netOutBps: 5 }));
    appendSample('web', sample({ cpuPercent: 15, netInBps: 30, netOutBps: 8 }));
    appendSample('db', sample({ cpuPercent: 99 }));

    const series = sampleSeries(get(metricsHistory).get('web'));
    expect(series.cpu).toEqual([5, 15]);
    expect(series.netIn).toEqual([10, 30]);
    expect(sampleSeries(get(metricsHistory).get('db')).cpu).toEqual([99]);
  });

  it('absent metrics leave undefined holes, not zeros', () => {
    appendSample('web', sample({ cpuPercent: 7 }));
    appendSample('web', sample({ cpuPercent: undefined }));
    appendSample('web', sample({ cpuPercent: 9 }));
    expect(sampleSeries(get(metricsHistory).get('web')).cpu).toEqual([7, undefined, 9]);
  });

  it('trims to the rolling limit', () => {
    for (let i = 0; i < HISTORY_LIMIT + 20; i++) {
      appendSample('web', sample({ netInBps: i }));
    }
    const history = get(metricsHistory).get('web')!;
    expect(history).toHaveLength(HISTORY_LIMIT);
    // The oldest kept sample is the newest one retained, not the first pushed.
    expect(history[0].netIn).toBe(20);
  });

  it('an unknown host renders empty series, never a crash', () => {
    const series = sampleSeries(undefined);
    expect(series.cpu).toEqual([]);
    expect(series.netIn).toEqual([]);
  });
});
