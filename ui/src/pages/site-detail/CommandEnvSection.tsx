import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button, Empty, FieldError, IconButton, Input, Section } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { envkit } from '@/lib/envkit';
import { errorMessage } from '@/lib/error-text';
import { useSavedDraft } from '@/lib/saved-draft';
import { useToast } from '@/lib/toast';
import { useVisibilityPausedInterval } from '@/lib/use-visibility-paused-interval';
import { commandVarProblems, MAX_COMMAND_VARS, type CommandVar } from '@shared/command-env';

interface VarDraft extends CommandVar {
  key: string;
}

const toDrafts = (env: Record<string, string>): VarDraft[] =>
  Object.entries(env).map(([name, value]) => ({ key: `saved-${name}`, name, value }));

const toEnv = (drafts: CommandVar[]): Record<string, string> =>
  Object.fromEntries(drafts.map((d) => [d.name.trim(), d.value]));

/** Independent of the order: the engine keeps the names sorted. */
const asText = (rows: CommandVar[]) =>
  JSON.stringify(rows.map((r) => [r.name.trim(), r.value]).sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0)));

/**
 * The environment variables every command EnvKit starts for the site gets. They are read on their
 * own, not with the site's details: the values can be secrets. `onApplied` reads those details
 * again after a save, which starts the site's programs again.
 */
export function CommandEnvSection({ name, php, onApplied }: { name: string; php: boolean; onApplied: () => Promise<void> | void }) {
  const { t } = useTranslation();
  const [saved, setSaved] = useState<Record<string, string> | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);

  const load = useCallback(() => {
    setLoadError(null);
    envkit.site.commandEnv(name).then(setSaved, (e: unknown) => setLoadError(errorMessage(e)));
  }, [name]);
  useEffect(load, [load]);

  if (saved) return <CommandEnvForm name={name} php={php} saved={saved} onSaved={setSaved} onApplied={onApplied} />;
  if (!loadError) return null;
  return (
    <Section title={t('siteDetail.commandEnv.title')}>
      <Empty
        tone="danger"
        action={
          <Button size="sm" variant="outline" onClick={load}>
            {t('common.retry')}
          </Button>
        }
      >
        {loadError}
      </Empty>
    </Section>
  );
}

function CommandEnvForm({
  name,
  php,
  saved,
  onSaved,
  onApplied,
}: {
  name: string;
  php: boolean;
  saved: Record<string, string>;
  onSaved: (env: Record<string, string>) => void;
  onApplied: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const saveKey = `site-command-env-${name}`;
  const id = useId();
  const toast = useToast();
  const [drafts, setDrafts, draftsStored] = useSavedDraft(toDrafts(saved));
  // Problems only show once a row was left or a save was attempted.
  const [showErrors, setShowErrors] = useState(false);

  const problems = useMemo(() => commandVarProblems(drafts, envkit.platform === 'win32'), [drafts]);
  const draftText = asText(drafts);
  const dirty = draftText !== asText(toDrafts(saved));
  const stored = useDirtyFlag(dirty, undefined, draftText);

  // A save is answered only once the site's programs run again, which can take minutes, and the
  // variables are stored long before. From then on leaving loses nothing, so it doesn't ask.
  const saving = useRef<{ sent: string; stored: () => void } | null>(null);
  useVisibilityPausedInterval(() => {
    const save = saving.current;
    if (!save) return;
    envkit.site.commandEnv(name).then(
      (now) => {
        if (saving.current === save && asText(toDrafts(now)) === save.sent) save.stored();
      },
      () => {}, // not known: it still asks
    );
  }, 1000);

  const update = (key: string, patch: Partial<CommandVar>) =>
    setDrafts((list) => list.map((d) => (d.key === key ? { ...d, ...patch } : d)));

  const add = () => {
    setShowErrors(false);
    setDrafts((list) => [...list, { key: crypto.randomUUID().slice(0, 8), name: '', value: '' }]);
  };

  const save = () => {
    if (problems.some((p) => p !== null)) {
      setShowErrors(true);
      return;
    }
    void runAction({
      key: saveKey,
      label: t('siteDetail.commandEnv.title'),
      global: true,
      successToast: false,
      run: async () => {
        const sent = toEnv(drafts);
        const took = (now: Record<string, string>) => {
          stored();
          draftsStored();
          onSaved(now);
        };
        saving.current = { sent: asText(toDrafts(sent)), stored };
        try {
          took(await envkit.sitesActions.setCommandEnv(name, sent));
        } catch (e) {
          // Saved, but a program did not start again with them: the form has nothing left to save.
          const now = await envkit.site.commandEnv(name).catch(() => null);
          if (now && asText(toDrafts(now)) === asText(toDrafts(sent))) took(now);
          throw e;
        } finally {
          saving.current = null;
          // Also after an error: a server that ran and did not come back is no longer running.
          void onApplied();
        }
        toast.success(t('siteDetail.commandEnv.saved'));
      },
    });
  };

  return (
    <Section
      title={t('siteDetail.commandEnv.title')}
      actions={
        drafts.length > 0 ? (
          <Button size="sm" disabled={drafts.length >= MAX_COMMAND_VARS} onClick={add}>
            <Icon name="plus" size={13} />
            {t('siteDetail.commandEnv.add')}
          </Button>
        ) : undefined
      }
    >
      <p className="text-sm text-text-muted">{t('siteDetail.commandEnv.intro')}</p>
      {php && (
        <p className="mt-3 rounded-md border border-border bg-background/60 px-3 py-2 text-xs text-text-muted">
          {t('siteDetail.commandEnv.webNote')}
        </p>
      )}

      {drafts.length === 0 ? (
        <Empty
          className="mt-4 py-6"
          action={
            <Button size="sm" variant="primary" onClick={add}>
              <Icon name="plus" size={13} />
              {t('siteDetail.commandEnv.add')}
            </Button>
          }
        >
          <p className="max-w-md">{t('siteDetail.commandEnv.empty')}</p>
        </Empty>
      ) : (
        <ul className="mt-4 flex flex-col gap-2">
          {drafts.map((d, i) => {
            const problem = showErrors ? problems[i] : null;
            const errorId = `${id}-${d.key}`;
            return (
              <li key={d.key}>
                <div className="flex flex-wrap items-center gap-2" dir="ltr">
                  <Input
                    controlSize="sm"
                    className="w-56 font-mono"
                    aria-label={t('siteDetail.commandEnv.name')}
                    aria-invalid={(problem !== null && problem !== 'value') || undefined}
                    aria-describedby={problem !== null && problem !== 'value' ? errorId : undefined}
                    placeholder="APP_ENV"
                    value={d.name}
                    spellCheck={false}
                    onChange={(e) => update(d.key, { name: e.target.value })}
                    onBlur={() => d.name.trim() && setShowErrors(true)}
                  />
                  <span className="shrink-0 font-mono text-xs text-text-muted">=</span>
                  <Input
                    controlSize="sm"
                    className="min-w-36 flex-1 font-mono"
                    aria-label={t('siteDetail.commandEnv.value')}
                    aria-invalid={problem === 'value' || undefined}
                    aria-describedby={problem === 'value' ? errorId : undefined}
                    placeholder="local"
                    value={d.value}
                    spellCheck={false}
                    autoComplete="off"
                    onChange={(e) => update(d.key, { value: e.target.value })}
                  />
                  <IconButton
                    size="sm"
                    tone="danger"
                    label={t('siteDetail.commandEnv.remove')}
                    onClick={() => setDrafts((list) => list.filter((x) => x.key !== d.key))}
                  >
                    <Icon name="trash" size={14} />
                  </IconButton>
                </div>
                {problem && (
                  <FieldError id={errorId} className="mt-1.5">
                    {t(`siteDetail.commandEnv.errors.${problem}`)}
                  </FieldError>
                )}
              </li>
            );
          })}
        </ul>
      )}

      <p className="mt-3 text-xs text-text-muted">{t('siteDetail.commandEnv.hint')}</p>

      {(dirty || drafts.length > 0) && (
        <div className="mt-3 flex items-center gap-2">
          <Button size="sm" variant="primary" disabled={!dirty} busy={isBusy(saveKey)} onClick={save}>
            {t('siteDetail.saveAndApply')}
          </Button>
          {dirty && (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                setDrafts(toDrafts(saved));
                setShowErrors(false);
              }}
            >
              {t('common.cancel')}
            </Button>
          )}
        </div>
      )}
    </Section>
  );
}
