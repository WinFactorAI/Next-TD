<script lang="ts">
  // A one-series mini chart for the monitor panel: an SVG polyline stretched
  // over the box (preserveAspectRatio none), optionally with an area fill.
  // Percent series pin the scale to 0–100; rate series auto-scale to their own
  // peak so the curve always fills the box. Gaps (a metric absent in a sample)
  // break the line — no fiction lines through missing data.
  let {
    values,
    color,
    fill = true,
    max = null,
    height = 40,
    label,
    placeholder = ''
  }: {
    values: (number | undefined)[];
    /** A CSS color (token value via statusToken or a literal from the caller's palette). */
    color: string;
    fill?: boolean;
    /** Fixed upper bound (percent charts); null auto-scales. */
    max?: number | null;
    height?: number;
    label?: string;
    /** Shown instead of the chart while fewer than two samples exist — an
     *  empty box reads as broken, "collecting…" reads as waiting. */
    placeholder?: string;
  } = $props();

  const W = 100;
  const H = 100;

  // The polyline segments: consecutive defined runs, `undefined` splits.
  const segments = $derived.by(() => {
    const runs: string[] = [];
    let run: string[] = [];
    const peak = max ?? Math.max(1, ...values.filter((v): v is number => v != null));
    values.forEach((v, i) => {
      if (v == null) {
        if (run.length > 1) runs.push(run.join(' '));
        run = [];
        return;
      }
      const x = values.length > 1 ? (i / (values.length - 1)) * W : 0;
      const y = H - (Math.min(v, peak) / peak) * H;
      run.push(`${x.toFixed(2)},${y.toFixed(2)}`);
    });
    if (run.length > 1) runs.push(run.join(' '));
    return runs;
  });

  const areaPath = $derived.by(() => {
    const seg = segments[0];
    if (!fill || !seg) return '';
    const pts = seg.split(' ');
    const first = pts[0].split(',')[0];
    const last = pts[pts.length - 1].split(',')[0];
    return `M${first},${H} L${seg.replace(/ /g, ' L')} L${last},${H} Z`;
  });
</script>

{#if segments.length === 0}
  <div
    class="flex w-full items-center justify-center rounded bg-surface-inset text-[10px] text-faint"
    style="height: {height}px;"
    role={label ? 'img' : 'presentation'}
    aria-label={label}
  >
    {placeholder}
  </div>
{:else}
  <svg
    viewBox="0 0 {W} {H}"
    preserveAspectRatio="none"
    class="block w-full"
    style="height: {height}px;"
    role={label ? 'img' : 'presentation'}
    aria-label={label}
    aria-hidden={label ? undefined : 'true'}
  >
    {#if fill && areaPath}
      <path d={areaPath} fill={color} opacity="0.18"></path>
    {/if}
    {#each segments as seg, i (i)}
      <polyline points={seg} fill="none" stroke={color} stroke-width="2.5" vector-effect="non-scaling-stroke"></polyline>
    {/each}
  </svg>
{/if}
