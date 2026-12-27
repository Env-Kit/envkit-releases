import { useTranslation } from 'react-i18next';
import { Button, Hint, Section, Textarea } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { useDirtyFlag } from '@/lib/dirty-guard';
import { envkit } from '@/lib/envkit';
import { useSavedDraft } from '@/lib/saved-draft';
import { useStore } from '@/lib/store';
import { SITE_NOTES_MAX_LENGTH, normalizeSiteNotes } from '@shared/site-notes';

/**
 * Free-text notes about the site (#154). The first line shows on the site's
 * card on the Sites page; the whole text stays here. Metadata only, kept with
 * the site in EnvKit (not written to the project's envkit.json).
 */
export function SiteNotesSection({
  name,
  notes,
  onSaved,
}: {
  name: string;
  notes: string | undefined;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const [draft, setDraft, draftStored] = useSavedDraft(notes ?? '');

  const tooLong = draft.length > SITE_NOTES_MAX_LENGTH;
  const dirty = !tooLong && (normalizeSiteNotes(draft) ?? '') !== (notes ?? '');
  const stored = useDirtyFlag(dirty || tooLong, undefined, draft);

  const save = () =>
    runAction({
      key: `site-notes-${name}`,
      label: t('siteDetail.notesSave'),
      successMessage: t('siteDetail.notesSaved'),
      run: async () => {
        await envkit.sitesActions.setNotes(name, draft.trim() ? draft : null);
        stored();
        draftStored();
        await refresh();
        await onSaved();
      },
    });

  return (
    <Section title={t('siteDetail.notesTitle')}>
      <div className="flex flex-col gap-2">
        <Textarea
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
          rows={4}
          dir={draft ? 'auto' : undefined}
          aria-label={t('siteDetail.notesTitle')}
          placeholder={t('siteDetail.notesPlaceholder')}
        />
        <div className="flex flex-wrap items-center gap-3">
          <Hint className="min-w-0 flex-1 text-xs">
            {tooLong
              ? t('siteDetail.notesTooLong', { max: SITE_NOTES_MAX_LENGTH })
              : t('siteDetail.notesHint')}
          </Hint>
          <Button size="sm" variant="primary" disabled={!dirty} onClick={() => void save()}>
            {t('siteDetail.notesSave')}
          </Button>
        </div>
      </div>
    </Section>
  );
}
