/**
 * What the Monitor page can do about a row. Everything EnvKit runs goes through its own operation
 * (a raw kill would be undone by the supervisor, or damage a database); "End process" is only for
 * a process without one, and the engine checks it again.
 */
import { useCallback, useMemo, useRef, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { descendantCount, servicePageId, type PartUnit, type SitePart } from '@/lib/process-monitor-view';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import type { SiteDetail } from '@/lib/types';
import { useConfirm } from '@/lib/use-confirm';
import type { MonitorGroup, MonitorProcess } from '@shared/process-monitor-types';
import { toggleId, useMonitorNames } from './names';

/** How a part is ended: `stop` until it is started again, `turnOff` is the site's own setting. */
export type PartEnding = 'stop' | 'turnOff' | null;

export function partEnding(unit: PartUnit | undefined): PartEnding {
  if (unit === 'dev' || unit === 'process' || unit === 'octane' || unit === 'script') return 'stop';
  if (unit === 'worker' || unit === 'scheduler' || unit === 'reverb') return 'turnOff';
  return null;
}

export function canRestartPart(unit: PartUnit | undefined): boolean {
  return unit !== undefined && unit !== 'script';
}

/** How many site names a question lists before "and 4 more". */
const SITES_NAMED = 8;

export interface MonitorActions {
  openSite: (name: string, tab?: 'logs') => void;
  openService: (group: MonitorGroup) => void;
  sleep: (name: string) => void;
  restartPart: (site: string, part: SitePart) => void;
  endPart: (site: string, part: SitePart) => void;
  restartService: (group: MonitorGroup) => void;
  stopService: (group: MonitorGroup) => void;
  endProcess: (group: MonitorGroup, process: MonitorProcess, part?: SitePart) => void;
}

const versionOf = (groupId: string, prefix: string) => groupId.slice(`service:${prefix}`.length);

/** Restart a service by the engine's id (`php-8.3.14`, `mysql-8.4.3`, `redis`). */
export function restartServiceById(id: string): Promise<unknown> {
  return id.startsWith('mysql-') ? envkit.mysql.restart(id.slice('mysql-'.length)) : envkit.service.restart(id);
}

export function useMonitorActions(onDone: () => void): { actions: MonitorActions; dialog: ReactNode } {
  const { t } = useTranslation();
  const navigate = useNavigate();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const names = useMonitorNames();
  const { confirm, dialog } = useConfirm();
  // The rows are memoized on this object: it stays the same while what it calls changes.
  const latest = useRef({ runAction, refresh, onDone, toast, confirm, navigate });
  latest.current = { runAction, refresh, onDone, toast, confirm, navigate };

  const run = useCallback(async (key: string, label: string, done: string, work: () => Promise<unknown>) => {
    const ok = await latest.current.runAction({
      key: `monitor-${key}`,
      label,
      successMessage: done,
      run: async () => {
        await work();
        return true;
      },
    });
    latest.current.onDone();
    if (ok === true) void latest.current.refresh();
  }, []);

  const actions = useMemo<MonitorActions>(() => {
    const partName = (site: string, part: SitePart) => t('monitor.part.ofSite', { part: names.part(part), site });
    const act = {
      restart: (name: string) => t('monitor.act.restartOne', { name }),
      restarted: (name: string) => t('monitor.act.restarted', { name }),
      stop: (name: string) => t('monitor.act.stopOne', { name }),
      stopped: (name: string) => t('monitor.act.stopped', { name }),
    };

    const restartPart = (site: string, part: SitePart) => {
      const name = partName(site, part);
      const work: Partial<Record<PartUnit, () => Promise<unknown>>> = {
        dev: () => envkit.site.restartDevServer(site),
        worker: () => envkit.site.restartQueueWorker(site, part.id ?? ''),
        process: () => envkit.site.restartProcess(site, part.id ?? ''),
        scheduler: () => envkit.site.restartScheduler(site),
        reverb: () => envkit.site.restartReverb(site),
        octane: () => envkit.site.restartOctane(site),
        php: () => restartServiceById(part.id ?? ''),
      };
      const go = part.unit && work[part.unit];
      if (go) void run(`restart-${site}-${part.key}`, act.restart(name), act.restarted(name), go);
    };

    const endPart = (site: string, part: SitePart) => {
      const name = partName(site, part);
      const work: Partial<Record<PartUnit, () => Promise<unknown>>> = {
        dev: () => envkit.site.stopDevServer(site),
        process: () => envkit.site.stopProcess(site, part.id ?? ''),
        octane: () => envkit.site.stopOctane(site),
        script: () => envkit.site.stopScriptRun(site, part.id ?? ''),
        worker: async () => {
          // The whole list is saved: read it now, so nothing changed meanwhile is undone.
          const { queueWorkers } = (await envkit.site.detail(site)) as SiteDetail;
          const workers = (queueWorkers ?? []) as Parameters<typeof envkit.sitesActions.setQueueWorkers>[1];
          await envkit.sitesActions.setQueueWorkers(site, workers.map((w) => (w.id === part.id ? { ...w, enabled: false } : w)));
        },
        scheduler: () => envkit.sitesActions.setScheduler(site, { enabled: false }),
        reverb: () => envkit.sitesActions.setReverb(site, { enabled: false }),
      };
      const go = part.unit && work[part.unit];
      if (!go) return;
      const off = partEnding(part.unit) === 'turnOff';
      void run(
        `end-${site}-${part.key}`,
        off ? t('monitor.act.turnOffOne', { name }) : act.stop(name),
        off ? t('monitor.act.turnedOff', { name }) : act.stopped(name),
        go,
      );
    };

    const stopService = async (group: MonitorGroup) => {
      const name = names.group(group);
      const id = group.id.slice('service:'.length);
      const php = servicePageId(group) === 'php';
      if (group.web || group.database || php) {
        const used = await (envkit.service.usedBy?.(id) ?? Promise.reject(new Error('not in this engine'))).catch(() => ({ known: false, sites: [] as string[] }));
        const listed = new Intl.ListFormat(document.documentElement.lang || 'en', { type: 'unit' }).format(used.sites.slice(0, SITES_NAMED));
        const rest = used.sites.length - SITES_NAMED;
        const lines = [t(group.web ? 'monitor.stop.web' : group.database ? 'monitor.stop.database' : 'monitor.stop.php')];
        if (used.sites.length > 0) lines.push(t('monitor.stop.sites', { sites: rest > 0 ? t('monitor.stop.more', { sites: listed, count: rest }) : listed }));
        if (!used.known) lines.push(t('monitor.stop.maybeMore'));
        const yes = await latest.current.confirm({ title: t('monitor.stop.title', { name }), message: lines.join(' '), confirmLabel: t('monitor.act.stop') });
        if (!yes) return;
      }
      const work = group.id.startsWith('service:mysql-')
        ? () => envkit.mysql.stopVersion(versionOf(group.id, 'mysql-'))
        : () => envkit.service.stop(id);
      await run(`stop-${group.id}`, act.stop(name), act.stopped(name), work);
    };

    const endProcess = async (group: MonitorGroup, p: MonitorProcess, part?: SitePart) => {
      const end = envkit.monitor.endProcess;
      const { started } = p;
      if (!end || p.end !== 'ok' || !started) return;
      const name = p.name || String(p.pid);
      const kids = descendantCount(group.processes, p.pid);
      const lines = [t('monitor.end.body', { name, pid: p.pid })];
      if (kids > 0) lines.push(t('monitor.end.tree', { processes: t('monitor.processCount', { count: kids }) }));
      if (group.kind !== 'other') lines.push(t('monitor.end.managed', { owner: part ? partName(group.label, part) : names.group(group) }));
      const yes = await latest.current.confirm({ title: t('monitor.end.title', { name }), message: lines.join(' '), confirmLabel: t('monitor.act.end') });
      if (!yes) return;
      await latest.current.runAction({
        key: `monitor-end-${p.pid}`,
        successToast: false,
        run: async () => {
          const res = await end(p.pid, started);
          if (res.ended) {
            latest.current.toast.success(t('monitor.end.done', { name }));
            // Its button goes with the next reading: keep the focus on the row it was in.
            document.getElementById(toggleId(group.id))?.focus({ preventScroll: true });
          } else latest.current.toast.info(t(`monitor.end.refused.${res.reason}`, { name }));
        },
      });
      latest.current.onDone();
    };

    return {
      openSite: (name, tab) => latest.current.navigate(`/sites/${encodeURIComponent(name)}${tab ? `?tab=${tab}` : ''}`),
      openService: (group) => latest.current.navigate(`/services/${servicePageId(group) ?? ''}`),
      sleep: (name) => void run(`sleep-${name}`, `${t('sites.sleep.putToSleep')}: ${name}`, t('sites.sleep.sleptToast', { name }), () => envkit.sitesActions.sleep(name)),
      restartPart,
      endPart,
      restartService: (group) => {
        const name = names.group(group);
        void run(`restart-${group.id}`, act.restart(name), act.restarted(name), () => restartServiceById(group.id.slice('service:'.length)));
      },
      stopService: (group) => void stopService(group),
      endProcess: (group, p, part) => void endProcess(group, p, part),
    };
  }, [t, names, run]);

  return { actions, dialog };
}
