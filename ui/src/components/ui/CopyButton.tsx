import { useEffect, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button, IconButton } from '@/components/ui/primitives';
import { copyText } from '@/lib/clipboard';
import { useToast } from '@/lib/toast';

/**
 * The one copy-to-clipboard icon button. The icon turns into a check for a
 * moment after a successful copy. `toast` adds a success toast with that text;
 * `failToast` an error toast when the clipboard refuses (both off by default,
 * so a caller keeps the feedback it had). With `children` it is a text button
 * ("Copy example") with the same icon swap instead of the icon-only one.
 */
export function CopyButton({
  value,
  label,
  toast: successToast,
  failToast,
  size = 'sm',
  iconSize = 14,
  className,
  disabled,
  variant = 'ghost',
  children,
}: {
  /** Text to copy, or a function that builds it at click time. */
  value: string | (() => string);
  /** Accessible name + tooltip. Defaults to "Copy". */
  label?: string;
  toast?: string;
  failToast?: string;
  size?: 'default' | 'sm';
  iconSize?: number;
  className?: string;
  disabled?: boolean;
  /** Button variant of the text form. */
  variant?: 'ghost' | 'outline';
  /** Visible text: renders a text Button instead of the icon button. */
  children?: ReactNode;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [copied, setCopied] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);

  const onClick = async () => {
    const ok = await copyText(typeof value === 'function' ? value() : value);
    if (ok) {
      setCopied(true);
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setCopied(false), 1200);
      if (successToast) toast.success(successToast);
    } else if (failToast) {
      toast.error(failToast);
    }
  };

  const icon = <Icon name={copied ? 'check' : 'copy'} size={iconSize} className={copied ? 'text-success' : undefined} />;
  if (children) {
    return (
      <Button size={size} variant={variant} className={className} disabled={disabled} onClick={() => void onClick()}>
        {icon}
        {children}
      </Button>
    );
  }
  return (
    <IconButton size={size} className={className} label={label ?? t('common.copy')} disabled={disabled} onClick={() => void onClick()}>
      {icon}
    </IconButton>
  );
}
