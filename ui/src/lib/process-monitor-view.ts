/**
 * Monitor page: what the page makes of a reading (lib/process-monitor.ts reads it). Pure
 * functions: a site's split into its parts, the process tree, order, filter and search, and what
 * "Free memory" can offer and has really freed. Every field an older engine doesn't send is
 * optional here.
 */
import { qualifiesForSuggestion, type SleepRuleSite } from '@shared/site-sleep-rules';
import type { MonitorGroup, MonitorPartKind, MonitorProcess, ProcessMonitorReport } from '@shared/process-monitor-types';

/* ------------------------------------------------------------------ a site's parts */

/** What acts on a part: the first word of the engine's part key. */
export type PartUnit = 'dev' | 'worker' | 'process' | 'scheduler' | 'reverb' | 'octane' | 'script' | 'php';

export interface SitePart {
  key: string;
  kind: MonitorPartKind;
  /** Absent with an older engine: the part shows, without actions. */
  unit?: PartUnit;
  /** The worker's or process's id, the script's name, the PHP service. */
  id?: string;
  variant?: MonitorProcess['variant'];
  /** The user's or the engine's name for it (a worker's label, "PHP 8.3.14"). */
  label: string;
  rssBytes: number;
  cpuPercent: number;
  processes: MonitorProcess[];
}

const UNITS: readonly string[] = ['dev', 'worker', 'process', 'scheduler', 'reverb', 'octane', 'script', 'php'];

/** A site's parts, heaviest first. */
export function siteParts(group: Pick<MonitorGroup, 'processes'>): SitePart[] {
  const parts = new Map<string, SitePart>();
  for (const p of group.processes) {
    const role = p.role && p.role.kind !== 'app' ? p.role : undefined;
    const kind = role?.kind ?? 'custom';
    const label = role?.label ?? '';
    const key = p.part ?? `${kind}:${label}`;
    let part = parts.get(key);
    if (!part) {
      const unit = p.part?.split(':', 1)[0];
      part = {
        key,
        kind,
        unit: unit && UNITS.includes(unit) ? (unit as PartUnit) : undefined,
        id: p.partId,
        variant: p.variant,
        label,
        rssBytes: 0,
        cpuPercent: 0,
        processes: [],
      };
      parts.set(key, part);
    }
    part.rssBytes += p.rssBytes;
    part.cpuPercent += p.cpuPercent;
    part.processes.push(p);
  }
  return [...parts.values()].sort((a, b) => b.rssBytes - a.rssBytes);
}

export interface SplitItem {
  key: string;
  kind: MonitorPartKind;
  variant?: MonitorProcess['variant'];
  /** The one part's own label; empty when several are added up. */
  label: string;
  parts: number;
  processCount: number;
  rssBytes: number;
  cpuPercent: number;
}

/**
 * The split a site's row shows: its parts added up by kind (four queue workers are one item), in
 * a fixed order, so a colour and a place always mean the same thing. Custom processes and scripts
 * keep their own names: their kind says nothing about them.
 */
export function siteSplit(parts: readonly SitePart[]): SplitItem[] {
  const items = new Map<string, SplitItem>();
  for (const p of parts) {
    const key = p.kind === 'custom' || p.kind === 'script' ? p.key : p.kind;
    const item = items.get(key);
    if (item) {
      item.parts += 1;
      item.label = '';
      item.processCount += p.processes.length;
      item.rssBytes += p.rssBytes;
      item.cpuPercent += p.cpuPercent;
    } else {
      items.set(key, { key, kind: p.kind, variant: p.variant, label: p.label, parts: 1, processCount: p.processes.length, rssBytes: p.rssBytes, cpuPercent: p.cpuPercent });
    }
  }
  const rank = (i: SplitItem) => SPLIT_ORDER.indexOf(i.kind);
  return [...items.values()].sort((a, b) => rank(a) - rank(b) || (a.label < b.label ? -1 : a.label > b.label ? 1 : 0));
}

const SPLIT_ORDER: readonly MonitorPartKind[] = ['dev', 'octane', 'php', 'horizon', 'queue', 'scheduler', 'reverb', 'custom', 'script'];

/* ------------------------------------------------------------------ the process tree */

export interface TreeRow {
  process: MonitorProcess;
  /** 0 = nothing in this list started it. */
  depth: number;
}

/**
 * `processes` with children under what started them; siblings keep the given order. Without
 * parents (an older engine) it is the flat list. A process always appears once, whatever the
 * parents say.
 */
export function processTree(processes: readonly MonitorProcess[]): TreeRow[] {
  const pids = new Set(processes.map((p) => p.pid));
  const children = new Map<number, MonitorProcess[]>();
  const tops: MonitorProcess[] = [];
  for (const p of processes) {
    if (p.ppid === undefined || p.ppid === p.pid || !pids.has(p.ppid)) tops.push(p);
    else children.set(p.ppid, [...(children.get(p.ppid) ?? []), p]);
  }
  const out: TreeRow[] = [];
  const seen = new Set<number>();
  const walk = (p: MonitorProcess, depth: number) => {
    if (seen.has(p.pid)) return;
    seen.add(p.pid);
    out.push({ process: p, depth });
    for (const c of children.get(p.pid) ?? []) walk(c, depth + 1);
  };
  for (const p of tops) walk(p, 0);
  for (const p of processes) walk(p, 0);
  return out;
}

/** How many processes `pid` started, directly or not. */
export function descendantCount(processes: readonly MonitorProcess[], pid: number): number {
  const seen = new Set([pid]);
  for (let grew = true; grew; ) {
    grew = false;
    for (const p of processes) {
      if (p.ppid !== undefined && !seen.has(p.pid) && seen.has(p.ppid)) {
        seen.add(p.pid);
        grew = true;
      }
    }
  }
  return seen.size - 1;
}

/* ------------------------------------------------------------------ order, filter, search */

export type MonitorSort = 'memory' | 'cpu' | 'name';
export type MonitorFilter = 'all' | 'site' | 'service';

/** The list is short enough to read below this many rows: no search box. */
export const SEARCH_MIN_GROUPS = 9;

export function viewGroups(
  groups: readonly MonitorGroup[],
  opts: { sort: MonitorSort; filter: MonitorFilter; query: string; labelOf: (g: MonitorGroup) => string },
): MonitorGroup[] {
  const q = opts.query.trim().toLocaleLowerCase();
  const matches = (g: MonitorGroup) =>
    q === '' ||
    opts.labelOf(g).toLocaleLowerCase().includes(q) ||
    g.processes.some((p) => p.name.toLocaleLowerCase().includes(q) || String(p.pid) === q || (p.role?.label ?? '').toLocaleLowerCase().includes(q));
  const name = (a: MonitorGroup, b: MonitorGroup) => opts.labelOf(a).localeCompare(opts.labelOf(b), undefined, { numeric: true, sensitivity: 'base' });
  const by: Record<MonitorSort, (a: MonitorGroup, b: MonitorGroup) => number> = {
    memory: (a, b) => b.rssBytes - a.rssBytes || name(a, b),
    cpu: (a, b) => b.cpuPercent - a.cpuPercent || b.rssBytes - a.rssBytes || name(a, b),
    name,
  };
  return groups.filter((g) => (opts.filter === 'all' || g.kind === opts.filter) && matches(g)).sort(by[opts.sort]);
}

/**
 * The order to show while the user is on the list (a focused button, the pointer over a row): the
 * one already there, without what is gone and with what is new at the end. A row that moves takes
 * the focus and the click with it.
 */
export function holdOrder(shown: readonly string[], next: readonly string[]): string[] {
  const there = new Set(next);
  const kept = shown.filter((id) => there.has(id));
  const known = new Set(kept);
  return [...kept, ...next.filter((id) => !known.has(id))];
}

/** The heaviest service or site, when there is something to compare it with. */
export function heaviestId(groups: readonly MonitorGroup[]): string | null {
  if (groups.length < 2) return null;
  const top = groups.reduce((a, b) => (b.rssBytes > a.rssBytes ? b : a));
  return top.rssBytes > 0 ? top.id : null;
}

/* ------------------------------------------------------------------ free memory */

/** A dev server counts as left running once nobody opened its site for this long. */
export const DEV_IDLE_HOURS = 4;

export interface FreeOption {
  /** Unique, and stable from one reading to the next. */
  id: string;
  kind: 'sleep' | 'dev' | 'php' | 'php-unused';
  /** The group it is measured in. */
  groupId: string;
  /** The site's name, or the PHP version's label. */
  name: string;
  /** What it uses now. A PHP restart gives back only what its workers piled up since they started. */
  bytes: number;
  lastVisit?: string;
  variant?: MonitorProcess['variant'];
  /** The engine's service id (`php`, `php-8.3.14`). */
  service?: string;
  /** Ticked from the start: nothing stops working because of it. */
  preselected: boolean;
}

/** What putting a site to sleep stops: not a script someone started, not its PHP. */
const SLEEP_KEEPS: readonly (PartUnit | undefined)[] = ['script', 'php'];

function sum(parts: readonly SitePart[]): number {
  return parts.reduce((n, p) => n + p.rssBytes, 0);
}

/**
 * What can really be given back, heaviest first within its kind. Only what the engine is sure of:
 * a site whose last visit isn't known is never called idle, and databases aren't offered at all
 * (another program may use one).
 */
export function freeOptions(report: ProcessMonitorReport, sites: readonly SleepRuleSite[], now: Date, sleepDays: number): FreeOption[] {
  const byName = new Map(sites.map((s) => [s.name, s]));
  const out: FreeOption[] = [];
  for (const g of report.groups) {
    const base = { groupId: g.id };
    if (g.kind === 'site') {
      const parts = siteParts(g);
      for (const p of parts) {
        if (p.unit === 'php' && p.id) out.push({ ...base, id: `php:${p.id}`, kind: 'php', name: p.label, service: p.id, bytes: p.rssBytes, preselected: false });
      }
      const site = byName.get(g.label);
      const visit = g.lastVisit ? new Date(g.lastVisit) : null;
      if (!site || !visit || Number.isNaN(visit.getTime())) continue;
      const pauses = sum(parts.filter((p) => !SLEEP_KEEPS.includes(p.unit)));
      if (qualifiesForSuggestion(site, visit, pauses, now, sleepDays)) {
        out.push({ ...base, id: `sleep:${g.label}`, kind: 'sleep', name: g.label, bytes: pauses, lastVisit: g.lastVisit, preselected: true });
        continue;
      }
      const dev = parts.find((p) => p.unit === 'dev');
      if (dev && site.asleep !== true && now.getTime() - visit.getTime() >= DEV_IDLE_HOURS * 3_600_000) {
        out.push({ ...base, id: `dev:${g.label}`, kind: 'dev', name: g.label, variant: dev.variant, bytes: dev.rssBytes, lastVisit: g.lastVisit, preselected: false });
      }
    } else if (g.kind === 'service') {
      const service = g.id.slice('service:'.length);
      if (g.helper || !(service === 'php' || service.startsWith('php-'))) continue;
      out.push({ ...base, id: `php:${service}`, kind: g.unused ? 'php-unused' : 'php', name: g.label, service, bytes: g.rssBytes, preselected: g.unused === true });
    }
  }
  const order: readonly FreeOption['kind'][] = ['sleep', 'php-unused', 'dev', 'php'];
  return out.filter((o) => o.bytes > 0).sort((a, b) => order.indexOf(a.kind) - order.indexOf(b.kind) || b.bytes - a.bytes);
}

/** What `option` uses in `report`: 0 once it is gone. */
export function optionBytes(report: ProcessMonitorReport, option: FreeOption): number {
  if (option.kind === 'php' || option.kind === 'php-unused') {
    // The pool may be listed as a service or, when one site has it for itself, under that site.
    const own = report.groups.find((g) => g.id === `service:${option.service}`);
    if (own) return own.rssBytes;
    return report.groups.flatMap((g) => (g.kind === 'site' ? siteParts(g) : [])).filter((p) => p.unit === 'php' && p.id === option.service).reduce((n, p) => n + p.rssBytes, 0);
  }
  const group = report.groups.find((g) => g.id === option.groupId);
  if (!group) return 0;
  const parts = siteParts(group);
  return sum(option.kind === 'dev' ? parts.filter((p) => p.unit === 'dev') : parts.filter((p) => !SLEEP_KEEPS.includes(p.unit)));
}

/**
 * What the chosen options gave back between two readings, or null when either couldn't be
 * measured. Only their own processes count, so a build running meanwhile changes nothing. Can be
 * zero or less (a PHP that came back as big as it was): that is what happened.
 */
export function freedBytes(before: ProcessMonitorReport, after: ProcessMonitorReport, done: readonly FreeOption[]): number | null {
  if (!before.measured || !after.measured) return null;
  return done.reduce((n, o) => n + optionBytes(before, o) - optionBytes(after, o), 0);
}

/* ------------------------------------------------------------------ services */

/** The id the window knows a service by (its page, its logo); null for a helper without a page. */
export function servicePageId(group: Pick<MonitorGroup, 'id' | 'helper'>): string | null {
  if (group.helper) return null;
  return serviceLogoId(group.id);
}

export function serviceLogoId(groupId: string): string {
  const id = groupId.replace(/^service:/, '');
  if (id === 'php' || id.startsWith('php-')) return 'php';
  if (id === 'mariadb' || id.startsWith('mysql-')) return 'mysql';
  return id === 'mongo-express' ? 'mongodb' : id;
}
