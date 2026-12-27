import { useTranslation } from 'react-i18next';
import { Icon, type IconName } from '@/components/Icon';
import { Dropdown } from '@/components/ui/Dropdown';
import { useTheme, type ThemePreference } from '@/lib/theme';
import { THEME_PREFERENCES } from '@/lib/theme-resolve';
import { cn } from '@/lib/utils';

const ICONS: Record<ThemePreference, IconName> = {
  light: 'sun',
  dark: 'moon',
  system: 'monitor',
};

/**
 * Title-bar theme picker: Light / Dark / System (follow the OS appearance).
 * The trigger shows the icon of the mode the app is IN (not the one a click
 * would switch to — that read as dissonant, #163); the list names each option.
 * A `Dropdown` with a compact trigger (one menu surface, portaled, keyboard like a select).
 */
export function ThemeMenu({ className }: { className?: string }) {
  const { t } = useTranslation();
  const { preference, setPreference } = useTheme();

  const labelFor = (p: ThemePreference) =>
    p === 'light' ? t('titlebar.themeLight') : p === 'dark' ? t('titlebar.themeDark') : t('titlebar.themeSystem');
  const name = `${t('titlebar.theme')}: ${labelFor(preference)}`;

  return (
    <div className={cn('app-no-drag', className)}>
      <Dropdown<ThemePreference>
        value={preference}
        onChange={setPreference}
        ariaLabel={name}
        listLabel={t('titlebar.theme')}
        align="end"
        options={THEME_PREFERENCES.map((p) => ({
          value: p,
          label: labelFor(p),
          icon: ICONS[p],
          hint: p === 'system' ? t('titlebar.themeSystemHint') : undefined,
        }))}
        trigger={{
          title: name,
          className:
            'relative flex size-7 items-center justify-center rounded-md text-text-secondary transition-colors duration-100 hover:bg-foreground/[0.07] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
          content: <Icon name={ICONS[preference]} size={15} />,
        }}
      />
    </div>
  );
}
