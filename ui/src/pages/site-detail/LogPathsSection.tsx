import { useEffect, useMemo, useState } from 'react';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { useSavedDraft } from '@/lib/saved-draft';
import { useTranslation } from 'react-i18next';
import { Button, Empty, FieldError, IconButton, Input, Section } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { logPathProblem, MAX_LOG_PATHS, normalizeLogPath, type LogPathProblem } from '@shared/log-paths';
import type { SiteDetail as SiteDetailData } from '@/lib/types';

interface Draft {
  key: string;
  value: string;
}

type ListedSource = Awaited<ReturnType<typeof envkit.logs.list>>[number];

const toDrafts = (paths: string[] | undefined): Draft[] => (paths ?? []).map((p, i) => ({ key: `saved-${i}-${p}`, value: p }));

function rowProblems(drafts: Draft[]): (LogPathProblem | null)[] {
  const seen = new Set<string>();
  return drafts.map((d) => {
    const problem = logPathProblem(d.value);
    if (problem) return problem;
    const p = normalizeLogPath(d.value);
    if (seen.has(p)) return 'duplicate';
    seen.add(p);
    return null;
  });
}

/**
 * Custom log files (#143): paths or globs relative to the site root that the
 * Logs tab lists under "Custom". Patterns from the project's envkit.json are
 * shown read-only. Same validation as the engine (shared/log-paths.ts).
 */
export function LogPathsSection({
  name,
  detail,
  sources,
  onSaved,
}: {
  name: string;
  detail: SiteDetailData;
  /** This site's custom sources as the engine lists them now. */
  sources: ListedSource[];
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const toast = useToast();
  const [drafts, setDrafts, draftsStored] = useSavedDraft(toDrafts(detail.log_paths));
  const [showErrors, setShowErrors] = useState(false);

  useEffect(() => {
    setShowErrors(false);
  }, [detail.log_paths]);

  const problems = useMemo(() => rowProblems(drafts), [drafts]);
  const saved = JSON.stringify(detail.log_paths ?? []);
  const current = drafts.map((d) => normalizeLogPath(d.value));
  const dirty = JSON.stringify(current) !== saved;
  const stored = useDirtyFlag(dirty, undefined, JSON.stringify(current));
  const valid = problems.every((p) => p === null);

  const projectPatterns = useMemo(
    () => [...new Set(sources.filter((s) => s.origin === 'project' && s.pattern).map((s) => s.pattern!))],
    [sources],
  );
  const matchInfo = (pattern: string) => {
    const files = sources.filter((s) => s.pattern === pattern && !s.logical && s.size !== null);
    return { count: files.length, truncated: sources.some((s) => s.pattern === pattern && s.truncated) };
  };

  const add = (value = '') => setDrafts((list) => [...list, { key: crypto.randomUUID().slice(0, 8), value }]);

  const browse = () =>
    runAction({
      key: `site-log-pick-${name}`,
      successToast: false,
      run: async () => {
        const rel = await envkit.sitesActions.pickLogFile(name);
        if (rel) add(rel);
      },
    });

  const save = () => {
    if (!valid) {
      setShowErrors(true);
      return;
    }
    void runAction({
      key: `site-log-paths-${name}`,
      label: t('siteDetail.logPaths.title'),
      successToast: false,
      run: async () => {
        await envkit.sitesActions.setLogPaths(name, current);
        stored();
        draftsStored();
        await onSaved();
        toast.success(t('siteDetail.logPaths.saved'));
      },
    });
  };

  return (
    <Section
      title={t('siteDetail.logPaths.title')}
      actions={
        <>
          <Button size="sm" variant="ghost" disabled={drafts.length >= MAX_LOG_PATHS} onClick={browse}>
            <Icon name="folder" size={13} aria-hidden />
            {t('siteDetail.logPaths.browse')}
          </Button>
          <Button size="sm" disabled={drafts.length >= MAX_LOG_PATHS} onClick={() => add()}>
            <Icon name="plus" size={13} aria-hidden />
            {t('siteDetail.logPaths.add')}
          </Button>
        </>
      }
    >
      <p className="text-sm text-text-muted">{t('siteDetail.logPaths.intro')}</p>

      {drafts.length === 0 ? (
        <Empty className="mt-4 py-4">{t('siteDetail.logPaths.empty')}</Empty>
      ) : (
        <ul className="mt-4 flex flex-col gap-2">
          {drafts.map((d, i) => {
            const problem = showErrors ? problems[i] : null;
            const savedPattern = (detail.log_paths ?? []).includes(normalizeLogPath(d.value));
            const info = savedPattern && !dirty ? matchInfo(normalizeLogPath(d.value)) : null;
            return (
              <li key={d.key} className="flex flex-col gap-1">
                <div className="flex items-center gap-2">
                  <Input
                    controlSize="sm"
                    dir="ltr"
                    className="min-w-0 flex-1 font-mono"
                    aria-label={t('siteDetail.logPaths.pathLabel')}
                    aria-invalid={problem ? true : undefined}
                    placeholder="var/log/*.log"
                    value={d.value}
                    spellCheck={false}
                    onChange={(e) => setDrafts((list) => list.map((x) => (x.key === d.key ? { ...x, value: e.target.value } : x)))}
                    onBlur={() => d.value.trim() && setShowErrors(true)}
                  />
                  {info && (
                    <span className={cn('shrink-0 text-2xs tabular-nums', info.count ? 'text-text-secondary' : 'text-text-muted')}>
                      {info.count ? t('siteDetail.logPaths.matched', { count: info.count }) : t('siteDetail.logPaths.matchedNone')}
                      {info.truncated && ` · ${t('siteDetail.logPaths.truncated')}`}
                    </span>
                  )}
                  <IconButton
                    size="sm"
                    tone="danger"
                    label={t('siteDetail.logPaths.remove')}
                    onClick={() => setDrafts((list) => list.filter((x) => x.key !== d.key))}
                  >
                    <Icon name="trash" size={14} />
                  </IconButton>
                </div>
                {problem && (
                  <FieldError>
                    {t(`siteDetail.logPaths.errors.${problem}`, { max: MAX_LOG_PATHS })}
                  </FieldError>
                )}
              </li>
            );
          })}
        </ul>
      )}

      {projectPatterns.length > 0 && (
        <div className="mt-4">
          <p className="text-xs font-medium text-text-secondary">{t('siteDetail.logPaths.fromProject')}</p>
          <ul className="mt-1.5 flex flex-col gap-1">
            {projectPatterns.map((p) => {
              const info = matchInfo(p);
              return (
                <li key={p} className="flex items-center gap-2 text-xs">
                  <code dir="ltr" className="min-w-0 truncate rounded bg-surface-raised/60 px-1.5 py-0.5 font-mono text-text-secondary">{p}</code>
                  <span className="shrink-0 text-2xs text-text-muted">
                    {info.count ? t('siteDetail.logPaths.matched', { count: info.count }) : t('siteDetail.logPaths.matchedNone')}
                  </span>
                </li>
              );
            })}
          </ul>
          <p className="mt-1.5 text-2xs text-text-muted">{t('siteDetail.logPaths.projectHint')}</p>
        </div>
      )}

      <p className="mt-3 text-xs text-text-muted">{t('siteDetail.logPaths.hint')}</p>

      {dirty && (
        <div className="mt-3 flex items-center gap-2">
          <Button size="sm" variant="primary" onClick={save}>
            {t('siteDetail.logPaths.save')}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              setDrafts(toDrafts(detail.log_paths));
              setShowErrors(false);
            }}
          >
            {t('common.cancel')}
          </Button>
        </div>
      )}
    </Section>
  );
}
