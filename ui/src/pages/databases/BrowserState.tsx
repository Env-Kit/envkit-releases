import type { ReactNode } from 'react';
import { Button, Empty } from '@/components/ui/primitives';
import { Icon, type IconName } from '@/components/Icon';

/**
 * A data browser's non-data state — stopped, module missing, empty, error: one
 * line and at most one button. `tone="danger"` marks an error (text + border, not
 * colour alone: the line itself says what failed). Drawn by the shared `Empty`.
 */
export function BrowserState({
  message,
  action,
  tone = 'neutral',
  children,
}: {
  message: string;
  action?: { label: string; icon?: IconName; onClick: () => void; busy?: boolean; primary?: boolean };
  tone?: 'neutral' | 'danger';
  /** Extra content under the line (the install progress bar). */
  children?: ReactNode;
}) {
  return (
    <Empty
      tone={tone}
      role={tone === 'danger' ? 'alert' : 'status'}
      action={
        action && (
          <Button size="sm" variant={action.primary ? 'primary' : 'ghost'} busy={action.busy} onClick={action.onClick}>
            {action.icon && <Icon name={action.icon} />}
            {action.label}
          </Button>
        )
      }
    >
      <p className={tone === 'danger' ? 'text-danger' : undefined}>{message}</p>
      {children}
    </Empty>
  );
}
