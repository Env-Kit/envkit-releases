import { useId, type ReactElement } from 'react';
import { useTranslation } from 'react-i18next';
import { FieldError, Hint, NewDot, Textarea, Toggle } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { MAIL_MAX, parseMail } from '@/lib/share-mail';
import { useSeenFeature } from '@/lib/seen-feature';

const K = 'siteDetail.share.mail';

/** "Only these people can open it": the switch, and under it the addresses. */
export function MailList({
  supported,
  saved,
  on,
  text,
  onToggle,
  onText,
}: {
  /** The provider checks the addresses (SHARE_PROVIDER_TRAITS.supportsEmailList). */
  supported: boolean;
  /** The site has a saved list. */
  saved: boolean;
  on: boolean;
  text: string;
  onToggle: (on: boolean) => void;
  onText: (text: string) => void;
}): ReactElement {
  const { t } = useTranslation();
  const id = useId();
  const fresh = useSeenFeature('feat-share-email-list'); // 1.0.16

  if (!supported) {
    return (
      <div className="flex flex-col gap-1.5 rounded-lg border border-border bg-surface/40 p-3">
        <Toggle label={t(`${K}.toggle`)} checked={false} onChange={() => {}} disabled />
        <Hint className="text-xs">{t(`${K}.quickOnly`)}</Hint>
        {saved && (
          <p className="flex items-start gap-2 text-xs text-text-secondary">
            <Icon name="levelWarning" size={14} className="mt-0.5 shrink-0 text-warning" aria-hidden />
            {t(`${K}.notUsed`)}
          </p>
        )}
      </div>
    );
  }

  const { list, bad } = parseMail(text);
  const problem = bad !== null ? t(`${K}.bad`, { value: bad }) : list.length > MAIL_MAX ? t(`${K}.tooMany`, { max: MAIL_MAX }) : null;
  return (
    <div className="flex flex-col gap-2">
      <Toggle
        label={
          <span>
            {t(`${K}.toggle`)}
            {!fresh.seen && <NewDot className="ms-2 align-middle" title={t('nav.newFeature')} />}
          </span>
        }
        checked={on}
        onChange={(next) => {
          fresh.markSeen();
          onToggle(next);
        }}
      />
      {on && (
        <div className="flex flex-col gap-1.5 border-s-2 border-border/60 ps-3 text-sm">
          <label htmlFor={id} className="text-text-secondary">
            {t(`${K}.label`)}
          </label>
          <Textarea
            id={id}
            dir="ltr"
            rows={Math.min(8, Math.max(3, text.split('\n').length))}
            value={text}
            placeholder="sara@example.com"
            spellCheck={false}
            autoComplete="off"
            autoCapitalize="none"
            aria-invalid={problem !== null}
            aria-describedby={`${id}-note`}
            className={problem ? 'border-danger/60 font-mono' : 'font-mono'}
            onChange={(e) => onText(e.target.value)}
          />
          <div id={`${id}-note`}>
            {problem ? (
              <FieldError className="[overflow-wrap:anywhere]">{problem}</FieldError>
            ) : (
              <>
                {/* Start is off then: this says why. */}
                {list.length === 0 && <p className="text-xs font-medium text-foreground">{t(`${K}.empty`)}</p>}
                <Hint className="text-xs">{t(`${K}.hint`)}</Hint>
              </>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

/** While the share runs: who gets in. */
export function LiveMail({ list }: { list: readonly string[] }): ReactElement {
  const { t } = useTranslation();
  return (
    <div className="flex flex-col gap-2 border-t border-border/60 pt-3">
      <p className="flex items-center gap-1.5 text-xs font-medium text-text-secondary">
        <Icon name="shield" size={13} aria-hidden />
        {t(`${K}.toggle`)}
      </p>
      <ul dir="ltr" className="selectable flex max-h-32 flex-col gap-0.5 overflow-y-auto text-start font-mono text-xs text-foreground rtl:text-end">
        {list.map((m) => (
          <li key={m} className="[overflow-wrap:anywhere]">
            {m}
          </li>
        ))}
      </ul>
      <p className="text-xs text-text-secondary">{t(`${K}.liveHint`)}</p>
    </div>
  );
}
