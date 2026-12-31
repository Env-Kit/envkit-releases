import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Callout, Field, Hint, Input, NewDot, SegmentedControl, Toggle } from '@/components/ui/primitives';
import { Dropdown } from '@/components/ui/Dropdown';
import { useAction } from '@/lib/action';
import { backupProblemText, useBackupSchedule } from '@/lib/backup-schedule';
import { isolate, ltr, ltrList } from '@/lib/bidi';
import { weekday } from '@/lib/cron-describe';
import { envkit } from '@/lib/envkit';
import { errorMessage } from '@/lib/error-text';
import { formatBytes, formatWhen } from '@/lib/format';
import { useSeenAfterVisit } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';
import type { SiteBackupSchedule, SiteBackupSchedulePatch } from '../../../../shared/ipc';

const KEEP = [3, 5, 7, 14, 30, 60, 100];
/** Monday first; 0 = Sunday, as the engine counts. */
const DAYS = [1, 2, 3, 4, 5, 6, 0];

/** The last result and what comes next. */
function AutoBackupStatus({ schedule }: { schedule: SiteBackupSchedule }) {
  const { t } = useTranslation();
  const { last, next, nextTry, running } = schedule;
  const when = last ? isolate(formatWhen(last.at)) : '';
  const later = nextTry ?? next;
  const upcoming = running
    ? t('siteDetail.backups.auto.running')
    : later
      ? t(nextTry ? 'siteDetail.backups.auto.nextTry' : 'siteDetail.backups.auto.next', { when: isolate(formatWhen(later)) })
      : null;
  const missing = (
    <>
      {!!last?.leftOut?.length && <p>{t('siteDetail.backups.auto.leftOut', { list: ltrList(last.leftOut) })}</p>}
      {last?.oldKept && <p>{t('siteDetail.backups.auto.oldKept', { reason: ltr(last.oldKept) })}</p>}
    </>
  );
  if (last && last.status !== 'ok') {
    const problem = last.error ? backupProblemText(last.error) : null;
    return (
      <Callout
        tone={last.status === 'failed' ? 'danger' : 'warning'}
        title={
          last.status === 'failed'
            ? t('siteDetail.backups.auto.lastFailed', { when })
            : t('siteDetail.backups.auto.lastIncomplete', { when })
        }
      >
        <p className="break-words">{problem ? t(problem.key, problem.params) : ltr(last.reason ?? '')}</p>
        {missing}
        {upcoming && <p className="mt-1">{upcoming}</p>}
      </Callout>
    );
  }
  return (
    <div className="flex flex-col gap-1 text-xs text-muted-foreground" role="status">
      {last && <p>{t('siteDetail.backups.auto.lastOk', { when, size: ltr(formatBytes(last.size ?? 0)) })}</p>}
      {missing}
      {upcoming && <p>{upcoming}</p>}
    </div>
  );
}

/** Site → Backups: the site's automatic backup. Each control saves when it is changed. */
export function AutoBackup({ name }: { name: string }) {
  const { t, i18n } = useTranslation();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const { schedule, save: store, error, reload } = useBackupSchedule(name, { check: true });
  const { seen, markSeen } = useSeenAfterVisit('feat-site-auto-backup', schedule !== null);
  // The time as it is typed; saved when the field is left or Enter is pressed.
  const [time, setTime] = useState<string | null>(null);

  if (error && !schedule) {
    return (
      <div className="mt-4 flex flex-wrap items-center gap-2 border-t border-border/60 pt-4 text-xs text-muted-foreground">
        <span>{t('siteDetail.backups.auto.loadFailed', { reason: ltr(error) })}</span>
        <Button size="sm" variant="outline" onClick={() => void reload()}>
          {t('common.retry')}
        </Button>
      </div>
    );
  }
  if (!schedule) return null;

  const key = `backup-schedule-${name}`;
  const busy = isBusy(key);
  const save = (patch: SiteBackupSchedulePatch, saved?: () => void) => {
    markSeen();
    void runAction({
      key,
      label: t('siteDetail.backups.auto.title'),
      successToast: false,
      run: async () => {
        await store(patch);
        saved?.();
      },
    });
  };
  const saveTime = () => {
    // What was typed stays in the field when it can't be saved.
    if (time && time !== schedule.time) save({ time }, () => setTime(null));
    else setTime(null);
  };
  const chooseFolder = async () => {
    try {
      const folder = await envkit.dialog.pickDirectory();
      if (folder) save({ folder });
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  const keeps = KEEP.includes(schedule.keep) ? KEEP : [...KEEP, schedule.keep].sort((a, b) => a - b);
  return (
    <div className="mt-4 flex flex-col gap-3 border-t border-border/60 pt-4">
      <div className="flex items-center gap-2">
        <Toggle
          label={t('siteDetail.backups.auto.toggle')}
          checked={schedule.enabled}
          disabled={busy}
          onChange={(enabled) => save({ enabled })}
        />
        {!seen && <NewDot title={t('nav.newFeature')} />}
      </div>
      <Hint className="text-xs">{t('siteDetail.backups.auto.hint')}</Hint>
      {schedule.enabled && (
        <>
          <div className="flex flex-wrap items-end gap-x-4 gap-y-3">
            <Field label={t('siteDetail.backups.auto.every')} group>
              <SegmentedControl
                aria-label={t('siteDetail.backups.auto.every')}
                value={schedule.every}
                options={[
                  { value: 'daily', label: t('siteDetail.backups.auto.daily'), disabled: busy },
                  { value: 'weekly', label: t('siteDetail.backups.auto.weekly'), disabled: busy },
                ]}
                onChange={(every) => {
                  if (every !== schedule.every) save(every === 'weekly' ? { every, weekday: 1 } : { every });
                }}
              />
            </Field>
            {schedule.every === 'weekly' && (
              <Field label={t('siteDetail.backups.auto.day')} group>
                <Dropdown
                  controlSize="sm"
                  className="w-40"
                  ariaLabel={t('siteDetail.backups.auto.day')}
                  value={String(schedule.weekday ?? 0)}
                  options={DAYS.map((d) => ({ value: String(d), label: weekday(d, i18n.language) }))}
                  disabled={busy}
                  onChange={(d) => save({ weekday: Number(d) })}
                />
              </Field>
            )}
            <Field label={t('siteDetail.backups.auto.time')}>
              <Input
                type="time"
                controlSize="sm"
                className="w-32 dark:[color-scheme:dark]"
                value={time ?? schedule.time}
                disabled={busy}
                onChange={(e) => setTime(e.target.value)}
                onBlur={saveTime}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') saveTime();
                }}
              />
            </Field>
            <Field label={t('siteDetail.backups.auto.keep')} group>
              <Dropdown
                controlSize="sm"
                className="w-48"
                ariaLabel={t('siteDetail.backups.auto.keep')}
                value={String(schedule.keep)}
                options={keeps.map((n) => ({ value: String(n), label: t('siteDetail.backups.auto.keepLast', { n }) }))}
                disabled={busy}
                onChange={(n) => save({ keep: Number(n) })}
              />
            </Field>
          </div>
          <Hint className="text-xs">{t('siteDetail.backups.auto.keepHint')}</Hint>
        </>
      )}
      {/* A folder of the user's stays changeable while it is off: turned on again, it has to be there. */}
      {(schedule.enabled || schedule.folder) && (
        <Field label={t('siteDetail.backups.auto.folder')} group hint={t('siteDetail.backups.auto.folderHint')}>
          <div className="flex flex-wrap items-center gap-2">
            <bdi dir="ltr" className="min-w-0 max-w-full break-all text-xs text-text-secondary">
              {schedule.folder ?? schedule.defaultFolder}
            </bdi>
            <Button size="sm" variant="outline" disabled={busy} onClick={() => void chooseFolder()}>
              {t('siteDetail.backups.auto.chooseFolder')}
            </Button>
            {schedule.folder && (
              <Button size="sm" variant="ghost" disabled={busy} onClick={() => save({ folder: null })}>
                {t('siteDetail.backups.auto.useDefault')}
              </Button>
            )}
          </div>
        </Field>
      )}
      {schedule.enabled && <AutoBackupStatus schedule={schedule} />}
      {schedule.folder && schedule.folderOk === false && (
        <p className="text-xs text-warning">{t('siteDetail.backups.auto.folderAway')}</p>
      )}
    </div>
  );
}
