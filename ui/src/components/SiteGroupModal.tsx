import { useEffect, useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Field, FieldError, Hint, Input } from '@/components/ui/primitives';
import { Modal } from '@/components/ui/Modal';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useStore } from '@/lib/store';
import { cn } from '@/lib/utils';
import { SITE_GROUP_MAX_LENGTH, isValidSiteGroup, normalizeSiteGroup } from '../../../shared/site-group';

/**
 * "Move to group…" picker: existing groups as a single-choice list, a field to
 * create a new one, and (when the site is already filed) a remove action.
 * Performs the write itself and refreshes the store so both the Sites list and
 * SiteDetail can use it unchanged; `onChanged` lets a page re-pull its own data.
 */
export function SiteGroupModal({
  open,
  onClose,
  site,
  groups,
  onChanged,
}: {
  open: boolean;
  onClose: () => void;
  site: { name: string; group?: string };
  /** Distinct existing titles (from `groupTitles`). */
  groups: string[];
  onChanged?: () => void | Promise<void>;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const [draft, setDraft] = useState('');
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    if (open) setDraft('');
  }, [open]);

  const current = useMemo(() => {
    try {
      return normalizeSiteGroup(site.group);
    } catch {
      return null;
    }
  }, [site.group]);
  const draftValid = isValidSiteGroup(draft);
  const draftTitle = draftValid ? normalizeSiteGroup(draft) : null;

  const move = (title: string | null) => {
    if (busy) return;
    setBusy(true);
    void runAction({
      key: `group-${site.name}`,
      label: t('sites.groups.moveTo'),
      startToast: false,
      successMessage: title ? t('sites.groups.moved', { title }) : t('sites.groups.removedFrom'),
      run: async () => {
        await envkit.sitesActions.setGroup(site.name, title);
        await refresh();
        await onChanged?.();
        onClose();
      },
    }).finally(() => setBusy(false));
  };

  return (
    <Modal open={open} onClose={onClose} title={t('sites.groups.moveTitle', { name: site.name })}>
      <div className="flex flex-col gap-4">
        {groups.length > 0 ? (
          <div className="flex flex-col gap-1.5">
            <span className="text-sm text-text-secondary">{t('sites.groups.existing')}</span>
            <ul role="listbox" aria-label={t('sites.groups.existing')} className="flex max-h-64 flex-col gap-1 overflow-auto">
              {groups.map((title) => {
                const selected = title === current;
                return (
                  <li key={title} role="none">
                    <button
                      type="button"
                      role="option"
                      aria-selected={selected}
                      disabled={busy || selected}
                      onClick={() => move(title)}
                      className={cn(
                        'flex w-full items-center gap-2.5 rounded-lg border px-3 py-2 text-start text-sm transition-colors',
                        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
                        selected
                          ? 'border-primary/40 bg-primary/10 text-foreground'
                          : 'border-border bg-surface/40 text-foreground hover:bg-surface disabled:opacity-50',
                      )}
                    >
                      <Icon name="folder" size={15} className="shrink-0 text-text-secondary" />
                      <span className="min-w-0 flex-1 truncate">{title}</span>
                      {selected && <Icon name="check" size={15} className="shrink-0 text-primary" />}
                    </button>
                  </li>
                );
              })}
            </ul>
          </div>
        ) : (
          <Hint>{t('sites.groups.noneYet')}</Hint>
        )}

        <form
          className="flex flex-col gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (draftTitle) move(draftTitle);
          }}
        >
          <Field label={t('sites.groups.newGroup')}>
            <Input
              value={draft}
              maxLength={SITE_GROUP_MAX_LENGTH + 10}
              placeholder={t('sites.groups.newGroupPlaceholder')}
              onChange={(e) => setDraft(e.target.value)}
              aria-invalid={draft.trim() !== '' && !draftValid ? true : undefined}
            />
          </Field>
          {draft.trim() !== '' && !draftValid && (
            <FieldError>{t('sites.groups.invalidTitle')}</FieldError>
          )}
          <div className="flex items-center justify-between gap-2">
            {current ? (
              <Button variant="danger" size="sm" disabled={busy} onClick={() => move(null)}>
                {t('sites.groups.removeFrom')}
              </Button>
            ) : (
              <span />
            )}
            <div className="flex items-center gap-2">
              <Button size="sm" onClick={onClose}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="primary" size="sm" busy={busy} disabled={!draftTitle || draftTitle === current}>
                {t('sites.groups.createAndMove')}
              </Button>
            </div>
          </div>
        </form>
      </div>
    </Modal>
  );
}
