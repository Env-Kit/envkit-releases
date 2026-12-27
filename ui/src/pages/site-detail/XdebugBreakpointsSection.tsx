import { useTranslation } from 'react-i18next';
import { Hint, NewDot, Section, StatusPill, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { useSeenFeature } from '@/lib/seen-feature';
import { useStore } from '@/lib/store';
import type { SiteDetail } from '@/lib/types';

/**
 * "Debug automatically when PhpStorm has breakpoints" (#192). The switch is
 * global (it sits under Xdebug in Tools → Composer too); this card says what it
 * does for THIS site right now, so a slow request has a visible reason. No
 * polling: the state comes with the site detail, reloaded after a toggle.
 */
export function XdebugBreakpointsSection({
  detail,
  onSaved,
}: {
  detail: SiteDetail;
  onSaved: () => Promise<void> | void;
}) {
  const { t } = useTranslation();
  const { runAction } = useAction();
  const { refresh } = useStore();
  const seen = useSeenFeature('feat-xdebug-breakpoints');
  const state = detail.xdebugBreakpoints;
  if (!state || state.blocker === 'not-php') return null;

  const xdebugMissing = state.blocker === 'xdebug-off' || state.blocker === 'xdebug-missing';
  const on = state.settingOn && !xdebugMissing;

  const setOn = (next: boolean) =>
    runAction({
      key: 'xdebug-breakpoints-toggle',
      label: t('siteDetail.xdebugBreakpoints.title'),
      global: true,
      run: async () => {
        seen.markSeen();
        await envkit.settings.save({ general: { xdebug_breakpoints: next } });
        await refresh();
        await onSaved();
      },
    });

  const badge = state.debugging ? (
    <StatusPill state="running">{t('siteDetail.xdebugBreakpoints.debugging')}</StatusPill>
  ) : (
    <StatusPill state="muted">{t('siteDetail.xdebugBreakpoints.off')}</StatusPill>
  );

  let status: string;
  switch (state.blocker) {
    case null:
      status = state.debugging
        ? t('siteDetail.xdebugBreakpoints.statusDebugging')
        : t('siteDetail.xdebugBreakpoints.statusNone');
      break;
    case 'setting-off':
      status = state.hasBreakpoints
        ? t('siteDetail.xdebugBreakpoints.statusFoundOff')
        : t('siteDetail.xdebugBreakpoints.statusOff');
      break;
    case 'xdebug-off':
      status = t('siteDetail.xdebugBreakpoints.needsXdebug');
      break;
    case 'xdebug-missing':
      status = t('siteDetail.xdebugBreakpoints.xdebugMissing', { version: state.phpVersion });
      break;
    case 'web-server':
      status = t('siteDetail.xdebugBreakpoints.webServer');
      break;
    case 'php-version':
      status = t('siteDetail.xdebugBreakpoints.phpVersion', { version: state.phpVersion });
      break;
    case 'octane':
      status = t('siteDetail.xdebugBreakpoints.octane');
      break;
    case 'custom-config':
      status = t('siteDetail.xdebugBreakpoints.customConfig');
      break;
    default:
      status = t('siteDetail.xdebugBreakpoints.disabledSite');
  }

  return (
    <Section
      title={
        <span className="flex items-center gap-2">
          <Icon name="code" size={15} />
          <span>{t('siteDetail.xdebugBreakpoints.title')}</span>
          {!seen.seen && <NewDot title={t('nav.newFeature')} />}
          {badge}
        </span>
      }
      actions={
        <Toggle
          label={<span className="sr-only">{t('siteDetail.xdebugBreakpoints.toggle')}</span>}
          checked={on}
          disabled={xdebugMissing}
          onChange={(v) => void setOn(v)}
        />
      }
    >
      <div className="flex flex-col gap-2">
        <Hint>{t('siteDetail.xdebugBreakpoints.hint')}</Hint>
        <Hint className={state.debugging ? 'text-success' : 'text-text-muted'}>{status}</Hint>
      </div>
    </Section>
  );
}
