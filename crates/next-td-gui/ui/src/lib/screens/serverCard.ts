// Pure card-state derivation for the dashboard grid (tech-gui.md §2, 2.1). Kept
// free of Svelte components so the mapping is unit-testable; `Dashboard.svelte`
// renders `serverCards` and dispatches the quick actions.

import { derived } from 'svelte/store';
import type {
  ConnectionStatusDto,
  HostDto,
  LocalForwardDto,
  MetricsDto,
  ProcessDto,
  ServiceDto,
  ServiceKindDto,
  SqlConnectionDto,
  TunnelStatusDto
} from '$lib/bindings';
import type { Status } from '$lib/theme';
import type { SessionKind } from '$lib/stores/sessions';
import { hosts } from '$lib/stores/hosts';
import { statuses } from '$lib/stores/statuses';
import { metrics } from '$lib/stores/metrics';
import { services, type HostServices } from '$lib/stores/services';
import { tunnels } from '$lib/stores/tunnels';
import { displayHostname, REVEALS_NOTHING } from '$lib/stores/streamer';
import type { CardSort } from '$lib/stores/dashboardView';
import { LOCAL_TAB } from '$lib/stores/serverTabs';
import { bracketed } from './hostForm';

// Metric severity mirrors the core's `metrics::threshold_level` (Ok < 60 <= Warn <=
// 85 < Crit) — the single source of truth for server-state colour (tech-gui.md §5).
/** Bytes → compact human units ("3.1 GB"); anything under a KiB stays in B.
 *  The disk table and RAM absolutes share it. */
export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes)) return '0 B';
  if (bytes < 1024) return `${Math.max(0, Math.round(bytes))} B`;
  const units = ['KiB', 'MiB', 'GiB', 'TiB', 'PiB'];
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < units.length - 1) {
    value /= 1024;
    unit++;
  }
  return `${value >= 100 ? Math.round(value) : value.toFixed(1)} ${units[unit]}`;
}

export function metricStatus(percent: number): Status {
  if (percent < 60) return 'ok';
  if (percent <= 85) return 'warn';
  return 'crit';
}

/** A metric row's label id — the dashboard maps it to a localized label. */
export type MetricLabel = 'cpu' | 'ram' | 'disk';

export type MetricRow = { label: MetricLabel; percent: number | null; status: Status };

/** A service chip's localized detail: `null` renders the bare service name. The
 *  key/params shape keeps this pure module free of dictionary imports. */
export type ServiceDetail =
  | { key: 'dashboard.service.noContainers'; params?: undefined }
  | { key: 'dashboard.service.runningCount'; params: { running: number; total: number } };

export type CardService = { kind: ServiceKindDto; name: string; detail: ServiceDetail | null };

/** A tunnel state label id — the dashboard maps it to a localized label. */
export type TunnelLabel = 'connecting' | 'active' | 'retrying' | 'failed' | 'off';

/** Reachability of a `tcpPort` host; `undefined` for an SSH-monitored one. */
type Reachability = 'reachable' | 'unreachable' | 'checking';

export interface ServerCard {
  host: HostDto;
  /** Header dot: connected health, `off` when failed, else neutral. */
  overall: Status;
  /** Down/unprobed with no live metrics — the card shows an offline state. */
  offline: boolean;
  /** Set only for a reachability host, which has no metrics to show. */
  reachability?: Reachability;
  /** Why the last connection attempt failed; unset unless it did. */
  failure?: string;
  metricRows: MetricRow[];
  uptime?: string;
  /** The raw three-value load average string ("0.42 0.35 0.30"), when polled. */
  loadAvg?: string;
  osInfo?: string;
  topProcesses: ProcessDto[];
  detectedServices: CardService[];
  servicesError?: string;
  /** Set only for a host with port forwards. */
  tunnel?: CardTunnel;
}

export interface CardTunnel {
  forwards: LocalForwardDto[];
  /** Connecting, up or retrying — what a Stop button stops. */
  running: boolean;
  dot: Status;
  label: TunnelLabel;
  /** Why the last attempt failed, while retrying or after giving up. */
  message?: string;
  autostart: boolean;
}

/** A host's tunnel as its card shows it; `undefined` when it has no forwards. */
export function deriveTunnel(host: HostDto, status: TunnelStatusDto | undefined): CardTunnel | undefined {
  if (host.localForwards.length === 0) return undefined;
  const base = { forwards: host.localForwards, autostart: host.tunnelAutostart };
  switch (status?.kind) {
    case 'connecting':
      return { ...base, running: true, dot: 'unknown', label: 'connecting' };
    case 'up':
      return { ...base, running: true, dot: 'ok', label: 'active' };
    case 'retrying':
      return { ...base, running: true, dot: 'warn', label: 'retrying', message: status.message };
    case 'failed':
      return { ...base, running: false, dot: 'off', label: 'failed', message: status.message };
    default:
      return { ...base, running: false, dot: 'unknown', label: 'off' };
  }
}

/** An address as a forward shows it: masked in streamer mode like any host address. */
function shown(address: string, streamerOn: boolean): string {
  return REVEALS_NOTHING.test(address) ? address : displayHostname(address, streamerOn);
}

/** Where a forward listens: `localhost` unless the rule names an address, `*` for all. */
export function forwardListen(f: LocalForwardDto, streamerOn: boolean): string {
  const bind = f.bindAddress == null ? 'localhost' : f.bindAddress === '' ? '*' : f.bindAddress;
  return `${bracketed(shown(bind, streamerOn))}:${f.bindPort}`;
}

/** Where a forward leads, resolved on the server. */
export function forwardTarget(f: LocalForwardDto, streamerOn: boolean): string {
  return `${bracketed(shown(f.remoteHost, streamerOn))}:${f.remotePort}`;
}

const SEVERITY: Status[] = ['ok', 'warn', 'crit'];

const SERVICE_NAMES: Record<ServiceKindDto, string> = {
  docker: 'Docker',
  nginx: 'Nginx',
  postgresql: 'PostgreSQL',
  redis: 'Redis',
  nodejs: 'Node.js'
};

function metricRow(label: MetricLabel, value: number | null | undefined): MetricRow {
  const percent = value ?? null;
  return { label, percent, status: percent == null ? 'unknown' : metricStatus(percent) };
}

/** The worst severity among the metrics that reported a value; `ok` when none did. */
function worstSeverity(rows: MetricRow[]): Status {
  let worst: Status = 'ok';
  for (const row of rows) {
    if (row.percent == null) continue;
    if (SEVERITY.indexOf(row.status) > SEVERITY.indexOf(worst)) worst = row.status;
  }
  return worst;
}

function metricValue(service: ServiceDto, name: string): number | undefined {
  return service.metrics.find((m) => m.name === name)?.value;
}

// The discovery quick-scan only carries Docker container counts (see the core's
// `docker::quick_metrics`); the other kinds arrive with no quick metrics, so their
// chip shows just the service name. Null detail => name only (tech-gui.md §4.1).
function serviceDetail(service: ServiceDto): ServiceDetail | null {
  if (service.kind !== 'docker') return null;
  const total = metricValue(service, 'containers_total');
  if (total == null) return null;
  if (total === 0) return { key: 'dashboard.service.noContainers' };
  const running = metricValue(service, 'containers_running') ?? 0;
  return { key: 'dashboard.service.runningCount', params: { running, total } };
}

/** Build a card's view state from a host and its live status/metrics/services. */
export function deriveCard(
  host: HostDto,
  status: ConnectionStatusDto | undefined,
  m: MetricsDto | undefined,
  svc: HostServices | undefined,
  tunnel?: TunnelStatusDto
): ServerCard {
  // A reachability host is probed by a TCP connect and never reports metrics, so
  // the tiles would be a fiction — the card shows the probe result instead.
  if (host.monitoring !== 'ssh') {
    const kind = status?.kind;
    return {
      host,
      overall: kind === 'connected' ? 'ok' : kind === 'failed' ? 'off' : 'unknown',
      offline: kind === 'failed',
      reachability: kind === 'connected' ? 'reachable' : kind === 'failed' ? 'unreachable' : 'checking',
      failure: failureOf(status),
      metricRows: [],
      topProcesses: [],
      detectedServices: [],
      tunnel: deriveTunnel(host, tunnel)
    };
  }

  const metricRows: MetricRow[] = [
    metricRow('cpu', m?.cpuPercent),
    metricRow('ram', m?.ramPercent),
    metricRow('disk', m?.diskPercent)
  ];
  const kind = status?.kind;
  const connected = kind === 'connected';
  const overall: Status = connected ? worstSeverity(metricRows) : kind === 'failed' ? 'off' : 'unknown';
  // Mirrors the TUI's `is_offline` (crates/next-td-tui/src/ui/card.rs): down/unprobed with
  // no metrics sample at all reads as offline; any sample — even os-info-only from
  // discovery — still renders. Connecting stays live.
  const offline = (kind === undefined || kind === 'unknown' || kind === 'failed') && m === undefined;

  const detectedServices: CardService[] =
    svc?.kind === 'detected'
      ? svc.services.map((s) => ({ kind: s.kind, name: SERVICE_NAMES[s.kind], detail: serviceDetail(s) }))
      : [];

  return {
    host,
    overall,
    offline,
    failure: failureOf(status),
    metricRows,
    uptime: m?.uptime ?? undefined,
    loadAvg: m?.loadAvg ?? undefined,
    osInfo: m?.osInfo ?? undefined,
    topProcesses: m?.topProcesses ?? [],
    detectedServices,
    servicesError: svc?.kind === 'failed' ? svc.message : undefined,
    tunnel: deriveTunnel(host, tunnel)
  };
}

function failureOf(status: ConnectionStatusDto | undefined): string | undefined {
  return status?.kind === 'failed' ? status.message : undefined;
}

/** Live dashboard cards, one per host, recomputed as any live store changes. */
export const serverCards = derived(
  [hosts, statuses, metrics, services, tunnels],
  ([$hosts, $statuses, $metrics, $services, $tunnels]) =>
    $hosts.map((host) =>
      deriveCard(
        host,
        $statuses.get(host.name),
        $metrics.get(host.name),
        $services.get(host.name),
        $tunnels.get(host.name)
      )
    )
);

// Case-insensitive substring filter over a card's name / hostname / tags / notes,
// mirroring the TUI host search (crates/next-td-tui/src/app/host.rs `filter_hosts`). An
// empty query keeps every card.
export function filterHosts(cards: ServerCard[], query: string): ServerCard[] {
  const q = query.trim().toLowerCase();
  if (!q) return cards;
  return cards.filter(
    ({ host }) =>
      host.name.toLowerCase().includes(q) ||
      host.hostname.toLowerCase().includes(q) ||
      host.tags.some((t) => t.toLowerCase().includes(q)) ||
      (host.notes?.toLowerCase().includes(q) ?? false)
  );
}

/** Keep only one API-server tab's cards: '' keeps everything, LOCAL_TAB keeps
 *  what no configured server imported (a deleted server's imports fall back
 *  here), an id keeps that server's imports. */
export function filterByServer(
  cards: ServerCard[],
  tab: string,
  serverIds: readonly string[]
): ServerCard[] {
  if (!tab) return cards;
  if (tab === LOCAL_TAB) {
    return cards.filter(
      ({ host }) => !host.apiServer || !serverIds.includes(host.apiServer)
    );
  }
  return cards.filter(({ host }) => host.apiServer === tab);
}

// The TUI's status sort on card state: connected first, failed last. The card can't
// tell connecting from not yet probed, so those share the middle in config order.
function statusRank(card: ServerCard): number {
  if (card.overall === 'off') return 2;
  return card.overall === 'unknown' ? 1 : 0;
}

const nameKey = (h: HostDto): string => JSON.stringify([h.name]);
const addressKey = (h: HostDto): string => JSON.stringify([h.name, h.user, h.hostname, h.port]);

/** How the custom order names a host. Build it from every host, not a filtered few: a name
 *  that a hand-edited hosts.toml or ~/.ssh/config repeats gets user@hostname:port added,
 *  and a later entry at the same address its count too, which holds while config order
 *  does. The count is found by object, so key the hosts it was built from. So a unique
 *  host keeps its place when its address is edited; JSON keeps the parts from running
 *  together. */
export function orderKeys(hosts: readonly HostDto[]): (host: HostDto) => string {
  const seen = new Set<string>();
  const repeated = new Set<string>();
  for (const { name } of hosts) (seen.has(name) ? repeated : seen).add(name);
  const keyOf = (h: HostDto): string => (repeated.has(h.name) ? addressKey(h) : nameKey(h));
  const copies = new Map<string, number>();
  const later = new Map<HostDto, string>();
  for (const h of hosts) {
    const key = keyOf(h);
    const n = copies.get(key) ?? 0;
    copies.set(key, n + 1);
    if (n) later.set(h, JSON.stringify([h.name, h.user, h.hostname, h.port, n]));
  }
  return (h) => later.get(h) ?? keyOf(h);
}

// A fixed locale: the system's may be POSIX (C.UTF-8), whose collation puts every
// capital before any lowercase letter whatever the sensitivity.
const byHostName = new Intl.Collator('en', { numeric: true, sensitivity: 'base' });

/** Cards in dashboard order. `order` is the custom order by `keyOf` (`orderKeys`); hosts
 *  it doesn't list follow in config order. The sort is stable, so ties keep config order. */
export function sortCards(
  cards: ServerCard[],
  sort: CardSort,
  order: readonly string[],
  keyOf: (host: HostDto) => string
): ServerCard[] {
  const sorted = [...cards];
  if (sort === 'name') return sorted.sort((a, b) => byHostName.compare(a.host.name, b.host.name));
  if (sort === 'status') return sorted.sort((a, b) => statusRank(a) - statusRank(b));
  const rank = new Map(order.map((key, i) => [key, i]));
  // A namesake coming or going changes a host's key; its other forms keep its place.
  const at = ({ host: h }: ServerCard): number =>
    rank.get(keyOf(h)) ?? rank.get(addressKey(h)) ?? rank.get(nameKey(h)) ?? order.length;
  return sorted.sort((a, b) => at(a) - at(b));
}

/** The custom order after moving `run[from]` to index `to` of `run`, a run of cards on
 *  screen (a section, or the whole grid). `all` is every card in screen order; cards
 *  outside the run keep their places. */
export function moveCard(
  all: ServerCard[],
  run: ServerCard[],
  from: number,
  to: number,
  keyOf: (host: HostDto) => string
): string[] {
  const moved = keyOf(run[from].host);
  const rest = run.filter((_, i) => i !== from).map((c) => keyOf(c.host));
  // Anchor on a neighbour in the run.
  const next: string | undefined = rest[to];
  const prev = to > 0 ? rest[to - 1] : undefined;
  const order = all.map((c) => keyOf(c.host)).filter((k) => k !== moved);
  const at =
    next !== undefined ? order.indexOf(next) : prev !== undefined ? order.indexOf(prev) + 1 : order.length;
  order.splice(at, 0, moved);
  return order;
}

const byTagName = (a: string, b: string): number => {
  const la = a.toLowerCase();
  const lb = b.toLowerCase();
  if (la !== lb) return la < lb ? -1 : 1;
  return a < b ? -1 : a > b ? 1 : 0;
};

/** One dashboard section; `tag` is `null` for the "Untagged" section. */
type CardGroup = { tag: string | null; cards: ServerCard[] };

// Group-by-tag, mirroring the TUI's `g`: a card goes under its first non-blank tag, so it
// shows once. Sections sort case-insensitively, "Untagged" last; input order is kept
// inside a section.
export function groupByTag(cards: ServerCard[]): CardGroup[] {
  const sections = new Map<string | null, ServerCard[]>();
  for (const card of cards) {
    const tag = card.host.tags.map((t) => t.trim()).find((t) => t !== '') ?? null;
    const section = sections.get(tag);
    if (section) section.push(card);
    else sections.set(tag, [card]);
  }
  return [...sections]
    .map(([tag, cards]) => ({ tag, cards }))
    .sort((a, b) => (a.tag === null ? 1 : b.tag === null ? -1 : byTagName(a.tag, b.tag)));
}

/** The db-card twin of `groupByTag`: a connection sits under its first
 *  non-blank tag, sections sort the same way, "Untagged" last. */
export function groupConnectionsByTag(
  connections: SqlConnectionDto[]
): { tag: string | null; connections: SqlConnectionDto[] }[] {
  const sections = new Map<string | null, SqlConnectionDto[]>();
  for (const connection of connections) {
    const tag = connection.tags.map((t) => t.trim()).find((t) => t !== '') ?? null;
    const section = sections.get(tag);
    if (section) section.push(connection);
    else sections.set(tag, [connection]);
  }
  return [...sections]
    .map(([tag, connections]) => ({ tag, connections }))
    .sort((a, b) => (a.tag === null ? 1 : b.tag === null ? -1 : byTagName(a.tag, b.tag)));
}

// Host-first quick actions (tech-gui.md §2): `sh` opens a terminal, `files` opens
// SFTP — both through the shared spawn path. The kind is a valid icon name too;
// the label is resolved from the id at render time (dashboard.action.*).
export type QuickAction = { id: 'sh' | 'files'; kind: 'terminal' | 'sftp' };

export const QUICK_ACTIONS: readonly QuickAction[] = [
  { id: 'sh', kind: 'terminal' },
  { id: 'files', kind: 'sftp' }
];
