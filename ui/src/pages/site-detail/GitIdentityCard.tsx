import { useCallback, useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate } from 'react-router-dom';
import type { SiteGitIdentity } from '@shared/ipc';
import { Button, Callout, NewDot, PANEL_CLASS } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { useSeenFeature } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';

/**
 * Site → Git → Identity (#212): who commits here, where that comes from, and the Git profile
 * EnvKit applied (with Revert). A profile whose remote pattern matches is only offered.
 * Loaded once when the tab opens and after each change: no poll.
 */
export function GitIdentityCard({ name }: { name: string }) {
  const { t } = useTranslation();
  const toast = useToast();
  const navigate = useNavigate();
  const feature = useSeenFeature('feat-site-git-identity');
  const [id, setId] = useState<SiteGitIdentity | null>(null);
  const [busy, setBusy] = useState('');
  const api = envkit.gitProfiles;

  const load = useCallback(async () => {
    if (!api) return;
    try {
      setId(await api.siteIdentity(name));
    } catch {
      setId(null);
    }
  }, [api, name]);
  useEffect(() => {
    void load();
  }, [load]);

  if (!api || !id?.repo) return null;

  const apply = async (profileId: string) => {
    feature.markSeen();
    setBusy('apply');
    try {
      const next = await api.applyToSite(name, profileId);
      setId(next);
      toast.success(t('gitProfiles.applied', { label: next.applied?.label ?? '' }));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy('');
    }
  };
  const revert = async () => {
    feature.markSeen();
    setBusy('revert');
    try {
      const r = await api.revertSite(name);
      setId(r.identity);
      const kept = r.keys.filter((k) => !k.restored).map((k) => k.key);
      toast.success(kept.length ? t('gitProfiles.revertedKept', { keys: kept.join(', ') }) : t('gitProfiles.reverted'));
    } catch (e) {
      toast.error(prettifyError(e));
    } finally {
      setBusy('');
    }
  };
  const manage = () => {
    feature.markSeen();
    try {
      sessionStorage.setItem('envkit-tools-tab', 'gitProfiles');
    } catch {
      // ignore
    }
    navigate('/tools');
  };

  const source =
    id.applied?.label != null
      ? t('gitProfiles.fromProfile', { label: id.applied.label })
      : id.source === 'local'
        ? t('gitProfiles.fromLocal')
        : id.source === 'global'
          ? id.defaultProfile
            ? t('gitProfiles.fromDefault', { label: id.defaultProfile.label })
            : t('gitProfiles.fromGlobal')
          : id.source
            ? t('gitProfiles.fromOther', { scope: id.source })
            : '';
  const sshKey = id.local?.sshCommand?.match(/-i '([^']+)'/)?.[1] ?? null;

  return (
    <div className={cn(PANEL_CLASS, 'flex flex-col gap-2 px-3 py-2.5')}>
      <div className="flex flex-wrap items-center gap-3">
        <Icon name="user" size={15} className="shrink-0 text-text-secondary" />
        <span className="flex items-center gap-1.5 text-sm font-medium">
          {t('gitProfiles.identity')}
          {!feature.seen && <NewDot title={t('nav.newFeature')} />}
        </span>
        <span className="min-w-0 flex-1 truncate text-sm">
          {id.userEmail || id.userName ? (
            <>
              {id.userName} <span className="font-mono text-text-secondary">&lt;{id.userEmail ?? ''}&gt;</span>
              {source && <span className="ms-2 text-xs text-text-muted">{source}</span>}
            </>
          ) : (
            <span className="text-warning">{t('gitProfiles.noIdentity')}</span>
          )}
        </span>
        <div className="flex items-center gap-1.5">
          {id.profiles.length > 0 && (
            <Dropdown
              value={id.applied?.id ?? ''}
              placeholder={t('gitProfiles.useProfile')}
              ariaLabel={t('gitProfiles.useProfile')}
              controlSize="sm"
              disabled={busy !== ''}
              options={id.profiles.map((p) => ({ value: p.id, label: p.label, hint: p.userEmail }))}
              onChange={(v) => void apply(v)}
            />
          )}
          {id.applied && (
            <Button size="sm" variant="ghost" busy={busy === 'revert'} onClick={() => void revert()}>
              {t('gitProfiles.revert')}
            </Button>
          )}
          <Button size="sm" variant="ghost" onClick={manage}>
            {id.profiles.length ? t('gitProfiles.manage') : t('gitProfiles.add')}
          </Button>
        </div>
      </div>
      {sshKey && <p className="truncate ps-7 text-xs text-text-muted">{t('gitProfiles.sshKeyActive', { path: sshKey })}</p>}
      {id.suggestion && (
        <Callout
          tone="info"
          actions={
            <Button size="sm" variant="primary" busy={busy === 'apply'} onClick={() => void apply(id.suggestion!.id)}>
              {t('gitProfiles.suggestApply', { label: id.suggestion.label })}
            </Button>
          }
        >
          {t('gitProfiles.suggest', { label: id.suggestion.label, remote: id.remote ?? '' })}
        </Callout>
      )}
    </div>
  );
}
