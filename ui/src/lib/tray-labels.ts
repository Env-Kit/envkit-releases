import type { i18n as I18n } from 'i18next';
import type { TrayLabels } from '@shared/ipc';

/**
 * The native tray menu's texts in the current language (envkit-releases #223: the tray menu
 * stayed English in a Russian UI). The count templates keep their placeholders; the shell
 * fills them in (desktop/src/tray.rs).
 */
export function trayLabels(i18n: Pick<I18n, 't'>): TrayLabels {
  const t = i18n.t.bind(i18n) as (key: string, opts?: Record<string, string>) => string;
  return {
    open: t('tray.openEnvKit'),
    startAll: t('topbar.startAll'),
    stopAll: t('topbar.stopAll'),
    settings: t('nav.settings'),
    quit: t('tray.quit'),
    noServices: t('tray.noServices'),
    runningOf: t('tray.runningOf', { running: '{{running}}', total: '{{total}}' }),
    failedCount: t('tray.failedCount', { n: '{{n}}' }),
    disconnected: t('tray.engineDisconnected'),
    connecting: t('tray.connecting'),
    noTray: t('tray.noTray'),
    noWindow: t('tray.noWindow'),
    cancel: t('common.cancel'),
    backupTitle: t('tray.backupTitle'),
    backupBody: t('tray.backupBody', { site: '{{site}}' }),
  };
}

/**
 * Sends the labels now and again whenever the language changes or a language's strings load
 * (a community `<code>.json` arrives after first paint). Unchanged labels are not sent twice.
 * i18next emits `added` on its resource store only, not on the instance: listening on the
 * instance missed a community file loaded at startup, so the tray stayed English after every
 * launch in a Russian UI (envkit-releases #236).
 */
export function installTrayLabels(
  i18n: Pick<I18n, 't' | 'on' | 'off' | 'store'>,
  send: (labels: TrayLabels) => Promise<unknown> | void,
): () => void {
  let last = '';
  let queued = false;
  const flush = () => {
    queued = false;
    const labels = trayLabels(i18n);
    const key = JSON.stringify(labels);
    if (key === last) return;
    last = key;
    try {
      void Promise.resolve(send(labels)).catch(() => {});
    } catch {
      // an older shell without the command: the menu stays English
    }
  };
  const schedule = () => {
    if (queued) return;
    queued = true;
    queueMicrotask(flush);
  };
  i18n.on('languageChanged', schedule);
  i18n.store?.on('added', schedule);
  schedule();
  return () => {
    i18n.off('languageChanged', schedule);
    i18n.store?.off('added', schedule);
  };
}
