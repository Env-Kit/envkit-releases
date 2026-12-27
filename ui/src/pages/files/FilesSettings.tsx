/**
 * Settings → Files: how many copies the transfer queue runs at once (files.prefs, kept in
 * <data>/files/prefs.json; default 3).
 */
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Dropdown } from '@/components/ui/Dropdown';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

export function FilesSettingsSection() {
  const { t } = useTranslation();
  const toast = useToast();
  const api = envkit.files;
  const [prefs, setPrefs] = useState<{ concurrency: number; max: number } | null>(null);
  useEffect(() => {
    void api?.prefs().then(setPrefs, (e) => toast.error(errText(e)));
  }, [api, toast]);
  if (!api || !prefs) return null;
  const options = Array.from({ length: prefs.max }, (_, i) => String(i + 1)).map((v) => ({ value: v, label: v }));
  return (
    <div className="flex max-w-xl flex-col gap-2">
      <label className="flex items-center justify-between gap-4 text-sm" htmlFor="files-concurrency">
        <span>
          <span className="block">{t('settings.files.concurrency')}</span>
          <span className="block text-2xs text-text-muted">{t('settings.files.concurrencyHint')}</span>
        </span>
        <Dropdown
          id="files-concurrency"
          className="w-24"
          value={String(prefs.concurrency)}
          options={options}
          onChange={(v) => {
            const concurrency = Number(v);
            const before = prefs;
            setPrefs({ ...prefs, concurrency });
            api.setPrefs({ concurrency }).catch((e) => {
              setPrefs(before);
              toast.error(errText(e));
            });
          }}
        />
      </label>
    </div>
  );
}
