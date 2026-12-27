import { useState, type InputHTMLAttributes, type Ref } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Input } from '@/components/ui/primitives';
import { cn } from '@/lib/utils';

/**
 * A password/secret field with a show/hide toggle (envkit-releases #137): typing
 * a password blind made it easy to save one with a typo. Hidden by default; the
 * toggle never steals focus from the field, so the caret stays put while
 * revealing. Use it for every password/token input instead of a bare
 * `<Input type="password">`.
 */
export function PasswordInput({
  className,
  wrapperClassName,
  ...rest
}: Omit<InputHTMLAttributes<HTMLInputElement>, 'type'> & {
  ref?: Ref<HTMLInputElement>;
  /** Classes for the wrapper (width lives here; `className` styles the input). */
  wrapperClassName?: string;
}) {
  const { t } = useTranslation();
  const [revealed, setRevealed] = useState(false);
  const label = revealed ? t('common.hidePassword') : t('common.showPassword');
  return (
    <div className={cn('relative w-full', wrapperClassName)}>
      <Input
        {...rest}
        type={revealed ? 'text' : 'password'}
        spellCheck={false}
        // ek-password-input hides the browser's own reveal eye (globals.css): ours is the only one.
        className={cn('ek-password-input pe-10', className)}
      />
      <button
        type="button"
        aria-label={label}
        title={label}
        aria-pressed={revealed}
        disabled={rest.disabled}
        // Keep focus (and the caret) in the input while toggling.
        onMouseDown={(e) => e.preventDefault()}
        onClick={(e) => {
          e.preventDefault();
          setRevealed((v) => !v);
        }}
        className={cn(
          'absolute inset-y-0 end-0 flex w-9 items-center justify-center rounded-e-md text-text-muted',
          'hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
          'disabled:pointer-events-none disabled:opacity-40',
        )}
      >
        <Icon name={revealed ? 'eyeOff' : 'eye'} size={16} />
      </button>
    </div>
  );
}
