import { useEffect, useMemo, useState } from 'react';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { useSavedDraft } from '@/lib/saved-draft';
import { useTranslation } from 'react-i18next';
import { Button, Empty, FieldError, IconButton, Input, Section, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import {
  isValidProxyRoutePort,
  MAX_PROXY_ROUTES,
  normalizeProxyRoutePath,
  proxyRoutePathProblem,
  type ProxyRoute,
  type ProxyRouteProblem,
} from '@shared/proxy-routes';
import type { SiteDetail as SiteDetailData } from '@/lib/types';

interface RouteDraft {
  key: string;
  path: string;
  port: string;
  strip: boolean;
}

function toDrafts(routes: ProxyRoute[] | undefined): RouteDraft[] {
  return (routes ?? []).map((r, i) => ({
    key: `saved-${i}-${r.path}`,
    path: r.path,
    port: String(r.port),
    strip: r.strip_prefix === true,
  }));
}

function toRoutes(drafts: RouteDraft[]): ProxyRoute[] {
  return drafts.map((d) => ({
    path: normalizeProxyRoutePath(d.path),
    port: Number(d.port.trim()),
    ...(d.strip ? { strip_prefix: true } : {}),
  }));
}

/** Per-row problems, the same rules the engine applies (shared/proxy-routes.ts). */
function rowProblems(drafts: RouteDraft[]): (ProxyRouteProblem | null)[] {
  const seen = new Set<string>();
  return drafts.map((d) => {
    const pathProblem = proxyRoutePathProblem(d.path);
    if (pathProblem) return pathProblem;
    const p = normalizeProxyRoutePath(d.path);
    if (seen.has(p)) return 'pathDuplicate';
    seen.add(p);
    return isValidProxyRoutePort(d.port.trim()) ? null : 'port';
  });
}

/**
 * Proxy routes: path prefixes this site's vhost forwards to other local ports
 * before its own catch-all — one hostname in front of several backends.
 */
export function ProxyRoutesSection({
  name,
  detail,
  onSaved,
}: {
  name: string;
  detail: SiteDetailData;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const toast = useToast();
  const [drafts, setDrafts, draftsStored] = useSavedDraft(toDrafts(detail.proxy_routes));
  // Problems only show once a row was touched or a save was attempted.
  const [showErrors, setShowErrors] = useState(false);
  const custom = detail.custom_config === true;
  const isProxy = Boolean(detail.isProxy);

  useEffect(() => {
    setShowErrors(false);
  }, [detail.proxy_routes]);

  const problems = useMemo(() => rowProblems(drafts), [drafts]);
  const savedJson = JSON.stringify(detail.proxy_routes ?? []);
  const draftJson = JSON.stringify(drafts.length ? toRoutes(drafts) : []);
  const dirty = draftJson !== savedJson;
  const stored = useDirtyFlag(dirty, undefined, draftJson);
  const valid = problems.every((p) => p === null);

  const update = (key: string, patch: Partial<RouteDraft>) =>
    setDrafts((list) => list.map((d) => (d.key === key ? { ...d, ...patch } : d)));

  const add = () =>
    setDrafts((list) => [
      ...list,
      { key: crypto.randomUUID().slice(0, 8), path: '', port: '', strip: false },
    ]);

  const save = () => {
    if (!valid) {
      setShowErrors(true);
      return;
    }
    void runAction({
      key: `site-proxy-routes-${name}`,
      label: t('siteDetail.proxyRoutes.title'),
      global: true,
      successToast: false,
      run: async () => {
        await envkit.sitesActions.setProxyRoutes(name, toRoutes(drafts));
        stored();
        draftsStored();
        await refresh();
        await onSaved();
        toast.success(t('siteDetail.proxyRoutes.saved'));
      },
    });
  };

  return (
    <Section
      title={t('siteDetail.proxyRoutes.title')}
      actions={
        drafts.length > 0 ? (
          <Button size="sm" disabled={custom || drafts.length >= MAX_PROXY_ROUTES} onClick={add}>
            <Icon name="plus" size={13} />
            {t('siteDetail.proxyRoutes.add')}
          </Button>
        ) : undefined
      }
    >
      <p className="text-sm text-text-muted">
        {t(isProxy ? 'siteDetail.proxyRoutes.introProxy' : 'siteDetail.proxyRoutes.intro')}
      </p>

      {custom && (
        <p className="mt-3 rounded-md border border-border bg-background/60 px-3 py-2 text-xs text-text-muted">
          {t('siteDetail.proxyRoutes.customNote')}
        </p>
      )}
      {!custom && detail.asleep === true && drafts.length > 0 && (
        <p className="mt-3 rounded-md border border-border bg-background/60 px-3 py-2 text-xs text-text-muted">
          {t('siteDetail.proxyRoutes.asleepNote')}
        </p>
      )}

      {drafts.length === 0 ? (
        <Empty
          className="mt-4 py-6"
          action={
            <Button size="sm" variant="primary" disabled={custom} onClick={add}>
              <Icon name="plus" size={13} />
              {t('siteDetail.proxyRoutes.add')}
            </Button>
          }
        >
          <p className="max-w-md">{t('siteDetail.proxyRoutes.empty')}</p>
        </Empty>
      ) : (
        <ul className="mt-4 flex flex-col gap-2">
          {drafts.map((d, i) => {
            const problem = showErrors ? problems[i] : null;
            const pathBad = problem !== null && problem !== 'port';
            const portBad = problem === 'port';
            const p = normalizeProxyRoutePath(d.path) || '/…';
            const port = d.port.trim() || '…';
            return (
              <li key={d.key} className="rounded-lg border border-border/60 px-3 py-2.5">
                <div className="flex flex-wrap items-center gap-2" dir="ltr">
                  <Input
                    controlSize="sm"
                    className="min-w-36 flex-1 font-mono"
                    aria-label={t('siteDetail.proxyRoutes.path')}
                    aria-invalid={pathBad || undefined}
                    placeholder="/users"
                    value={d.path}
                    disabled={custom}
                    spellCheck={false}
                    onChange={(e) => update(d.key, { path: e.target.value })}
                    onBlur={() => d.path.trim() && setShowErrors(true)}
                  />
                  <span className="shrink-0 font-mono text-xs text-text-muted">→ 127.0.0.1:</span>
                  <Input
                    controlSize="sm"
                    className="w-24 font-mono"
                    aria-label={t('siteDetail.proxyRoutes.port')}
                    aria-invalid={portBad || undefined}
                    placeholder="4001"
                    inputMode="numeric"
                    value={d.port}
                    disabled={custom}
                    onChange={(e) => update(d.key, { port: e.target.value })}
                    onBlur={() => d.port.trim() && setShowErrors(true)}
                  />
                  <div className="ms-2" dir="auto">
                    <Toggle
                      label={t('siteDetail.proxyRoutes.strip')}
                      checked={d.strip}
                      disabled={custom}
                      onChange={(v) => update(d.key, { strip: v })}
                    />
                  </div>
                  <IconButton
                    size="sm"
                    tone="danger"
                    className="ms-auto"
                    label={t('siteDetail.proxyRoutes.remove')}
                    disabled={custom}
                    onClick={() => setDrafts((list) => list.filter((x) => x.key !== d.key))}
                  >
                    <Icon name="trash" size={14} />
                  </IconButton>
                </div>
                <p
                  className={cn('mt-1.5 truncate font-mono text-2xs', problem ? 'hidden' : 'text-text-muted')}
                  dir="ltr"
                >
                  {`${p}/… → 127.0.0.1:${port}${d.strip ? '' : p}/…`}
                </p>
                {problem && (
                  <FieldError className="mt-1.5">
                    {t(`siteDetail.proxyRoutes.errors.${problem}`)}
                  </FieldError>
                )}
              </li>
            );
          })}
        </ul>
      )}

      <p className="mt-3 text-xs text-text-muted">
        {t(isProxy ? 'siteDetail.proxyRoutes.hintProxy' : 'siteDetail.proxyRoutes.hint')}
      </p>

      {(dirty || drafts.length > 0) && (
        <div className="mt-3 flex items-center gap-2">
          <Button size="sm" variant="primary" disabled={custom || !dirty} onClick={save}>
            {t('siteDetail.saveAndApply')}
          </Button>
          {dirty && (
            <Button
              size="sm"
              variant="ghost"
              onClick={() => {
                setDrafts(toDrafts(detail.proxy_routes));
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
