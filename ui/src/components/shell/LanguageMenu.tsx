import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Dropdown } from '@/components/ui/Dropdown';
import { useLanguage, type LangCode } from '@/lib/i18n';
import { cn } from '@/lib/utils';

/**
 * Language switcher: a compact trigger (globe + native language name) on the one picker,
 * `Dropdown` (same menu surface, portaled, RTL-aware placement, select keyboard), each
 * option labelled in its own script and direction.
 */
export function LanguageMenu({
  className,
  align = 'end',
}: {
  className?: string;
  /** Which edge the popover aligns to (logical: start/end respect RTL). */
  align?: 'start' | 'end';
}) {
  const { t } = useTranslation();
  const { language, setLanguage, languages } = useLanguage();
  const current = languages.find((l) => l.code === language) ?? languages[0];

  return (
    <div className={cn('app-no-drag', className)}>
      <Dropdown<string>
        value={current?.code ?? language}
        onChange={(code) => setLanguage(code as LangCode)}
        ariaLabel={t('titlebar.language')}
        align={align}
        options={languages.map((l) => ({ value: l.code, label: l.label, dir: l.dir }))}
        trigger={{
          title: t('titlebar.language'),
          className:
            'flex h-7 items-center gap-1 rounded-md px-2 text-xs text-text-secondary transition-colors duration-100 hover:bg-foreground/[0.07] hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
          content: (
            <>
              <Icon name="language" size={14} />
              <bdi className="font-medium">{current?.label}</bdi>
              <Icon name="chevronDown" size={12} />
            </>
          ),
        }}
      />
    </div>
  );
}
