/**
 * Servers → SSH: the server status row under a terminal: host name, CPU with a small sparkline,
 * memory, network up/down, uptime, user and the disks, read with ssh.stats every 3 s while this tab is in front and
 * the window is visible. Linux servers only: any other answer hides the row. Colour only for meaning: a value ≥ 85 %
 * turns warning, ≥ 95 % danger, each with an icon. A narrow row moves chips into a "+N" overflow.
 */
import { memo, useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';
import { tabMemo } from '@/lib/ssh-tab-memo';
import { useTranslation } from 'react-i18next';
import type { TFunction } from 'i18next';
import type { SshDiskStat } from '@shared/ssh';
import { Icon, type IconName } from '@/components/Icon';
import { NewDot } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { useDocumentHidden } from '@/lib/use-document-hidden';
import { useSeenFeature } from '@/lib/seen-feature';
import { useContextActions } from '@/lib/context-actions';
import { useToast } from '@/lib/toast';
import {
  chipSpecs,
  classifyAnswer,
  cpuTone,
  fitChips,
  MORE_WIDTH,
  formatBytes,
  formatPct,
  formatRate,
  formatUsedTotal,
  setServerStatsPref,
  shouldPoll,
  sparklinePoints,
  startStatsPoller,
  toneFor,
  uptimeParts,
  useServerStatsPref,
  type ChipId,
  type StatsAnswer,
  type StatsTone,
} from '@/lib/ssh-stats';
import { cn } from '@/lib/utils';

/** The numbers before the first answer: every value shows "–". */
const EMPTY: StatsAnswer = { supported: true, os: null, host: null, user: null, cpu: null, cpuHistory: [], load1: null, mem: null, swap: null, net: null, uptimeS: null, disks: null, at: 0 };

const SPARK_W = 48;
const SPARK_H = 14;

/** The CPU sparkline: redrawn only when a sample arrives (memo on the history), no animation. */
const Sparkline = memo(function Sparkline({ values }: { values: readonly number[] }) {
  const pts = sparklinePoints(values, SPARK_W, SPARK_H);
  return (
    <svg className="ssh-sys-spark" width={SPARK_W} height={SPARK_H} viewBox={`0 0 ${SPARK_W} ${SPARK_H}`} aria-hidden>
      <line x1="0" y1={SPARK_H - 0.5} x2={SPARK_W} y2={SPARK_H - 0.5} />
      {pts && <polyline points={pts} />}
    </svg>
  );
}, (a, b) => a.values.length === b.values.length && a.values[a.values.length - 1] === b.values[b.values.length - 1] && a.values[0] === b.values[0]);

function uptimeText(t: TFunction, s: number | null, exact: boolean): string {
  const p = uptimeParts(s);
  if (!p) return '–';
  if (!exact) return p.unit === 'd' ? t('ssh.sys.days', { n: p.d }) : p.unit === 'h' ? t('ssh.sys.hours', { n: p.h }) : t('ssh.sys.minutes', { n: p.m });
  const parts: string[] = [];
  if (p.d) parts.push(t('ssh.sys.days', { n: p.d }));
  if (p.d || p.h) parts.push(t('ssh.sys.hours', { n: p.h }));
  parts.push(t('ssh.sys.minutes', { n: p.m }));
  return parts.join(' ');
}

interface Chip {
  id: ChipId;
  icon: IconName;
  tone: StatsTone;
  /** The short value in the row (LTR). */
  value: string;
  /** Fixed width of the value slot in ch, so a changing number never moves the chips after it. */
  slot?: number;
  title: string;
  label: string;
  spark?: readonly number[];
}

const toneIcon = (tone: StatsTone, icon: IconName): IconName => (tone === 'danger' ? 'levelError' : tone === 'warn' ? 'levelWarning' : icon);

/** Every chip the numbers allow, in row order. */
export function buildChips(t: TFunction, s: StatsAnswer): Chip[] {
  const out: Chip[] = [];
  if (s.host) out.push({ id: 'host', icon: 'server', tone: 'normal', value: s.host, title: t('ssh.sys.hostTitle', { host: s.host }), label: t('ssh.sys.host') });
  const ct = cpuTone(s.cpu, s.cpuHistory);
  out.push({
    id: 'cpu',
    icon: toneIcon(ct, 'cpu'),
    tone: ct,
    value: formatPct(s.cpu),
    slot: 4,
    spark: s.cpuHistory,
    label: t('ssh.sys.cpu'),
    title: s.cpu == null ? t('ssh.sys.waiting') : [t('ssh.sys.cpuTitle', { pct: `${s.cpu.toFixed(1)}%` }), s.load1 != null ? t('ssh.sys.loadTitle', { load: s.load1.toFixed(2) }) : ''].filter(Boolean).join(' · '),
  });
  const memPct = s.mem && s.mem.total > 0 ? (s.mem.used / s.mem.total) * 100 : null;
  const mt = toneFor(memPct);
  out.push({
    id: 'ram',
    icon: toneIcon(mt, 'memory'),
    tone: mt,
    value: s.mem ? formatUsedTotal(s.mem.used, s.mem.total) : '–',
    slot: 15,
    label: t('ssh.sys.ram'),
    title: s.mem
      ? [t('ssh.sys.ramTitle', { used: formatBytes(s.mem.used), total: formatBytes(s.mem.total), pct: formatPct(memPct) }), s.swap && s.swap.total > 0 ? t('ssh.sys.swapTitle', { used: formatBytes(s.swap.used), total: formatBytes(s.swap.total) }) : ''].filter(Boolean).join(' · ')
      : t('ssh.sys.waiting'),
  });
  out.push({ id: 'up', icon: 'upload', tone: 'normal', value: formatRate(s.net?.tx), slot: 10, label: t('ssh.sys.up'), title: s.net ? t('ssh.sys.upTitle', { rate: formatRate(s.net.tx), exact: Math.round(s.net.tx).toLocaleString() }) : t('ssh.sys.waiting') });
  out.push({ id: 'down', icon: 'download', tone: 'normal', value: formatRate(s.net?.rx), slot: 10, label: t('ssh.sys.down'), title: s.net ? t('ssh.sys.downTitle', { rate: formatRate(s.net.rx), exact: Math.round(s.net.rx).toLocaleString() }) : t('ssh.sys.waiting') });
  out.push({ id: 'uptime', icon: 'clock', tone: 'normal', value: uptimeText(t, s.uptimeS, false), slot: 6, label: t('ssh.sys.uptime'), title: s.uptimeS != null ? t('ssh.sys.uptimeTitle', { time: uptimeText(t, s.uptimeS, true) }) : t('ssh.sys.waiting') });
  if (s.user) out.push({ id: 'user', icon: 'user', tone: 'normal', value: s.user, label: t('ssh.sys.user'), title: t('ssh.sys.userTitle', { user: s.user }) });
  for (const d of s.disks ?? []) out.push(diskChip(t, d));
  return out;
}

function diskChip(t: TFunction, d: SshDiskStat): Chip {
  const tone = toneFor(d.usedPct);
  return {
    id: `disk:${d.mount}`,
    icon: toneIcon(tone, 'disk'),
    tone,
    value: `${d.mount} ${formatPct(d.usedPct)}`,
    label: t('ssh.sys.disk'),
    title: t('ssh.sys.diskTitle', { mount: d.mount, pct: formatPct(d.usedPct), used: formatBytes(d.usedKb * 1024), size: formatBytes(d.sizeKb * 1024) }),
  };
}

function ChipView({ c }: { c: Chip }) {
  return (
    <span className={cn('ssh-sys-chip', c.tone !== 'normal' && c.tone)} title={c.title} data-chip={c.id}>
      <Icon name={c.icon} size={13} aria-hidden />
      <span className="sr-only">{c.label}</span>
      <span className={cn('ssh-sys-v', c.id === 'host' || c.id === 'user' || c.id.startsWith('disk:') ? 'txt' : 'num')} dir={c.id === 'uptime' ? undefined : 'ltr'} style={c.slot ? { minWidth: `${c.slot}ch` } : undefined}>
        {c.value}
      </span>
      {c.spark && <Sparkline values={c.spark} />}
    </span>
  );
}

/** The row as drawn for these numbers and this width (no polling: ServerStats feeds it). */
export function ServerStatsRow({
  stats,
  width,
  stale,
  showDot,
  onSeen,
  rowRef,
}: {
  stats: StatsAnswer;
  width: number;
  stale: boolean;
  showDot: boolean;
  onSeen?: () => void;
  rowRef?: React.Ref<HTMLDivElement>;
}) {
  const { t } = useTranslation();
  const chips = buildChips(t, stats);
  // Each chip as drawn (and the "+N" button): the estimates are a floor, a wider font or a longer value moves the cut
  // instead of running a chip under the next one. Only ever grows, so a chip never flips in and out. The host name
  // is not measured: it truncates (fitChips counts it at HOST_MIN_WIDTH when it has to).
  const [measured, setMeasured] = useState<Record<string, number>>({});
  const ownRef = useRef<HTMLDivElement | null>(null);
  const setRow = useCallback(
    (el: HTMLDivElement | null) => {
      ownRef.current = el;
      if (typeof rowRef === 'function') rowRef(el);
      else if (rowRef) (rowRef as React.MutableRefObject<HTMLDivElement | null>).current = el;
    },
    [rowRef],
  );
  const specs = chipSpecs(stats).map((c) => (c.id !== 'host' && measured[c.id] ? { ...c, width: Math.max(c.width, measured[c.id]) } : c));
  const fit = fitChips(specs, width > 0 ? width - (showDot ? 20 : 0) : Number.POSITIVE_INFINITY, Math.max(MORE_WIDTH, measured.more ?? 0));
  const byId = new Map(chips.map((c) => [c.id, c]));
  const shown = fit.shown.map((id) => byId.get(id)).filter((c): c is Chip => !!c);
  const more = fit.more.map((id) => byId.get(id)).filter((c): c is Chip => !!c);
  const [open, setOpen] = useState(false);
  const moreRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (!moreRef.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => e.key === 'Escape' && setOpen(false);
    window.addEventListener('pointerdown', onDown);
    window.addEventListener('keydown', onKey);
    return () => {
      window.removeEventListener('pointerdown', onDown);
      window.removeEventListener('keydown', onKey);
    };
  }, [open]);
  useEffect(() => {
    if (!more.length) setOpen(false);
  }, [more.length]);
  useLayoutEffect(() => {
    const el = ownRef.current;
    if (!el) return;
    const grown: Record<string, number> = {};
    for (const node of el.querySelectorAll<HTMLElement>(':scope > .ssh-sys-chip[data-chip]')) {
      const id = node.dataset.chip as string;
      // Its content, not its box (a shrunk chip's box is the space it was given), plus the separator; the first chip
      // has no start padding, which it gets back when a chip before it returns.
      const cs = typeof getComputedStyle === 'function' ? getComputedStyle(node) : null;
      const pad = cs && parseFloat(cs.paddingInlineStart) === 0 ? parseFloat(cs.paddingInlineEnd) || 0 : 0;
      const w = Math.ceil(node.scrollWidth + 1 + pad);
      if (id !== 'host' && w > (measured[id] ?? 0)) grown[id] = w;
    }
    const wrap = el.querySelector<HTMLElement>(':scope > .ssh-sys-morewrap');
    const mw = wrap ? Math.ceil(wrap.scrollWidth + 1) : 0;
    if (mw > (measured.more ?? 0)) grown.more = mw;
    if (Object.keys(grown).length) setMeasured((m) => ({ ...m, ...grown }));
  });
  const moreWarn = more.some((c) => c.tone !== 'normal');
  return (
    <div ref={setRow} className={cn('ssh-sys', stale && 'stale')} role="group" aria-label={t('ssh.sys.label')} title={stale ? t('ssh.sys.stale') : undefined} onPointerEnter={onSeen} onFocus={onSeen}>
      {showDot && <NewDot title={t('nav.newFeature')} />}
      {shown.map((c) => (
        <ChipView key={c.id} c={c} />
      ))}
      {more.length > 0 && (
        <div className="ssh-sys-morewrap" ref={moreRef}>
          <button
            type="button"
            className={cn('ssh-sys-more', moreWarn && 'warn')}
            aria-expanded={open}
            aria-label={t('ssh.sys.moreTitle', { n: more.length })}
            title={more.map((c) => c.title).join('\n')}
            onClick={() => {
              onSeen?.();
              setOpen((v) => !v);
            }}
          >
            {moreWarn && <Icon name="levelWarning" size={12} aria-hidden />}
            <span dir="ltr">{t('ssh.sys.more', { n: more.length })}</span>
          </button>
          {open && (
            <div className="ssh-sys-pop" role="group" aria-label={t('ssh.sys.moreTitle', { n: more.length })}>
              {more.map((c) => (
                <div key={c.id} className="ssh-sys-poprow">
                  <ChipView c={c} />
                  <span className="ssh-sys-poptitle">{c.title}</span>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/**
 * The row for one tab, or nothing: off in Settings or for this session, an envkitd without ssh.stats, a server that
 * isn't Linux or refuses an extra channel, a tab that isn't connected. Asks only while `connected` and the window is
 * visible (one TabView is mounted at a time, so "mounted" = "the tab in front").
 */
/** The last numbers per tab: a tab brought back to front shows them at once (lib/ssh-tab-memo.ts). */
const lastStats = tabMemo<{ stats: StatsAnswer | null; unsupported: boolean }>(undefined, undefined, 'stats');

export function ServerStats({ tab, connected }: { tab: string; connected: boolean }) {
  const { t } = useTranslation();
  const toast = useToast();
  const api = envkit.ssh;
  const capable = !!api?.stats && !!api.caps?.().stats;
  const hidden = useDocumentHidden();
  const globalOn = useServerStatsPref();
  const [stats, setStats] = useState<StatsAnswer | null>(() => lastStats.get(tab)?.stats ?? null);
  const [unsupported, setUnsupported] = useState(() => lastStats.get(tab)?.unsupported ?? false);
  const [gaveUp, setGaveUp] = useState(false);
  const [stale, setStale] = useState(false);
  const [width, setWidth] = useState(0);
  const feature = useSeenFeature('feat-ssh-server-stats');
  const rowRef = useRef<HTMLDivElement | null>(null);

  // A new connection (Reconnect) asks again from scratch; a view mounting on a connected tab keeps
  // the last numbers (switching tabs, coming back to the page).
  const wasConnected = useRef(connected);
  useEffect(() => {
    const was = wasConnected.current;
    wasConnected.current = connected;
    if (!connected || was) return;
    lastStats.delete(tab);
    setUnsupported(false);
    setGaveUp(false);
    setStats(null);
    setStale(false);
  }, [connected, tab]);

  const polling = shouldPoll({ connected, hidden, capable, globalOn, unsupported, gaveUp });
  useEffect(() => {
    if (!polling || !api?.stats) return;
    const ask = api.stats;
    return startStatsPoller({
      ask: () => ask(tab),
      onAnswer: (a) => {
        const what = classifyAnswer(a);
        if (what === 'hide') {
          setUnsupported(true);
          lastStats.set(tab, { stats: null, unsupported: true });
        } else if (what === 'show' && a.supported && !a.pending) {
          lastStats.set(tab, { stats: a, unsupported: false });
          setStats(a);
          setStale(false);
        }
      },
      onGiveUp: () => setGaveUp(true),
      onStale: () => setStale(true),
    });
  }, [polling, api, tab]);

  const visible = connected && capable && globalOn === true && !unsupported && !gaveUp;

  // The row's width decides which chips fit (rounded, so a sub-pixel change doesn't re-render).
  useEffect(() => {
    const el = rowRef.current;
    if (!visible || !el || typeof ResizeObserver === 'undefined') return;
    const ro = new ResizeObserver((entries) => {
      // Rounded down: a width rounded up let the last chip run under the "+N" button.
      const w = Math.floor((entries[0]?.contentRect.width ?? 0) / 8) * 8;
      setWidth((cur) => (cur === w ? cur : w));
    });
    ro.observe(el);
    return () => ro.disconnect();
  }, [visible]);

  useContextActions(rowRef, () =>
    visible
      ? [
          {
            id: 'ssh-sys-hide',
            label: t('ssh.sys.hide'),
            icon: 'eyeOff',
            onSelect: () =>
              void setServerStatsPref(false)
                .then(() => toast.info(t('ssh.sys.hiddenNote')))
                .catch(() => {}),
          },
        ]
      : [],
  );

  if (!visible) return <div className="ssh-sys-slot" />;
  return <ServerStatsRow rowRef={rowRef} stats={stats ?? EMPTY} width={width} stale={stale} showDot={!feature.seen} onSeen={feature.seen ? undefined : feature.markSeen} />;
}
