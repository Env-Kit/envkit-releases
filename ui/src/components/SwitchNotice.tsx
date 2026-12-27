import { useEffect } from 'react';
import { useTranslation } from 'react-i18next';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';

/**
 * The Rust app's first start on a classic (Electron) install: one calm notice that the switch
 * happened and where the way back is. Shown once per switch (the engine
 * keeps the flag in the data folder), never in the classic app (no `switchBack` API there).
 */
export function SwitchNotice(): null {
  const { t } = useTranslation();
  const toast = useToast();
  useEffect(() => {
    const api = envkit.update.switchBack;
    if (!api) return;
    let live = true;
    void api
      .status()
      .then((s) => {
        if (!live || !s.showNotice) return;
        toast.info(t('settings.updates.switchedNotice'));
        void api.noticeShown().catch(() => {});
      })
      .catch(() => {});
    return () => {
      live = false;
    };
    // Once per window.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  return null;
}
