import { useEffect, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Empty, Field, Input, Toggle } from '@/components/ui/primitives';
import { Skeleton, SkeletonGroup } from '@/components/ui/Skeleton';
import { Dropdown } from '@/components/ui/Dropdown';
import { useAction } from '@/lib/action';
import type { QuickField } from '@/lib/constants';
import { buildQuickSettingsPatch } from '@/lib/quick-settings';
import { useSavedForm } from '@/lib/saved-form';
import { errorMessage } from '@/lib/error-text';

type FormValue = string | boolean;
type Values = Record<string, FormValue>;

interface QuickSettingsFormProps {
  version: string;
  fields: QuickField[];
  actionKey: string;
  saveLabel: string;
  load: (version: string) => Promise<Record<string, unknown> | null>;
  save: (patch: Record<string, string | number | boolean>, version: string) => Promise<void>;
  emptyText: string;
  toolbar?: ReactNode;
  footnote?: ReactNode;
}

/**
 * Generic quick-edit settings form for a list of fields. Loads current values
 * for the selected version, renders typed inputs, and saves a patch.
 */
export function QuickSettingsForm(props: QuickSettingsFormProps) {
  // Another version is another form: text typed for one never lands in the other.
  return <VersionSettingsForm key={props.version} {...props} />;
}

function VersionSettingsForm({
  version,
  fields,
  actionKey,
  saveLabel,
  load,
  save,
  emptyText,
  toolbar,
  footnote,
}: QuickSettingsFormProps) {
  const { runAction } = useAction();
  const { t } = useTranslation();
  const [saved, setSaved] = useState<Values | null>(null);
  const { form: values, set, stored } = useSavedForm(saved);
  const [missing, setMissing] = useState(false);
  // Why the settings could not be read (the skeleton would otherwise stay forever).
  const [loadError, setLoadError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);

  useEffect(() => {
    let alive = true;
    void (async () => {
      let data: Record<string, unknown> | null;
      try {
        data = await load(version);
      } catch (e) {
        if (alive) setLoadError(errorMessage(e));
        return;
      }
      if (!alive) return;
      setLoadError(null);
      if (!data) {
        setMissing(true);
        setSaved(null);
        return;
      }
      const next: Values = {};
      for (const f of fields) {
        const raw = data[f.key];
        next[f.key] = f.type === 'checkbox' ? Boolean(raw) : raw == null ? '' : String(raw);
      }
      setMissing(false);
      setSaved(next);
    })();
    return () => {
      alive = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [version, attempt]);

  const onSave = () =>
    runAction({
      key: actionKey,
      label: saveLabel,
      run: async () => {
        await save(buildQuickSettingsPatch(fields, values), version);
        stored();
        setSaved(values);
      },
    });

  if (loadError && !saved) {
    return (
      <Empty
        tone="danger"
        action={
          <Button size="sm" variant="outline" onClick={() => setAttempt((n) => n + 1)}>
            {t('common.retry')}
          </Button>
        }
      >
        {t('common.loadFailed', { reason: loadError })}
      </Empty>
    );
  }
  if (missing) return <Empty>{emptyText}</Empty>;
  if (!saved) {
    return (
      <SkeletonGroup label={t('common.loading')} className="flex flex-col gap-4">
        <Skeleton className="h-9 w-64" />
        <Skeleton className="h-9 w-64" />
      </SkeletonGroup>
    );
  }

  return (
    <div className="flex flex-col gap-4">
      {toolbar}
      {footnote}
      <div className="grid grid-cols-1 gap-3 sm:grid-cols-2">
        {fields.map((f0) => {
          // The label in the user's language; directive names stay as they are.
          const f = f0.labelKey ? { ...f0, label: t(f0.labelKey) } : f0;
          if (f.type === 'checkbox') {
            return (
              <Toggle
                key={f.key}
                label={f.label}
                checked={Boolean(values[f.key])}
                onChange={(c) => set(f.key, c)}
              />
            );
          }
          if (f.type === 'select') {
            return (
              <Field key={f.key} label={f.label} inline>
                <Dropdown
                  className="min-w-44"
                  ariaLabel={f.label}
                  value={String(values[f.key] ?? '')}
                  options={(f.options ?? []).map((o) => ({
                    value: String(o.value),
                    label: o.label,
                  }))}
                  onChange={(v) => set(f.key, v)}
                />
              </Field>
            );
          }
          return (
            <Field key={f.key} label={f.label} inline>
              <Input
                type={f.type === 'number' ? 'number' : 'text'}
                className="max-w-44"
                value={String(values[f.key] ?? '')}
                onChange={(e) => set(f.key, e.target.value)}
              />
            </Field>
          );
        })}
      </div>
      <div>
        <Button size="sm" variant="primary" onClick={onSave}>
          {saveLabel}
        </Button>
      </div>
    </div>
  );
}
