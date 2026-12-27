import { useCallback, useEffect, useRef, useState, type ReactNode } from 'react';
import type { ButtonVariant } from '@/components/ui/primitives';
import { ConfirmModal } from '@/components/ConfirmModal';

export interface ConfirmOptions {
  title: string;
  message: ReactNode;
  confirmLabel: string;
  variant?: ButtonVariant;
  noCancel?: boolean;
}

/** A question with two ways forward: `choose` resolves 'confirm', 'alt' or null (cancel). */
export interface ChooseOptions extends ConfirmOptions {
  altLabel: string;
}

type Answer = 'confirm' | 'alt' | null;

/**
 * Promise-based ConfirmModal for confirmations asked in the MIDDLE of an async
 * flow (e.g. "restart now?" after a save inside runAction), where the plain
 * "state holds the pending target" pattern would split the flow in two.
 * `await confirm({...})` resolves true on confirm, false on cancel/Escape/unmount.
 * Render the returned `dialog` once in the component. `choose` is the same dialog with a
 * second action (`altLabel`).
 */
export function useConfirm(): {
  confirm: (opts: ConfirmOptions) => Promise<boolean>;
  choose: (opts: ChooseOptions) => Promise<Answer>;
  dialog: ReactNode;
} {
  const [pending, setPending] = useState<(ConfirmOptions & { altLabel?: string }) | null>(null);
  const resolveRef = useRef<((a: Answer) => void) | null>(null);

  const settle = useCallback((a: Answer) => {
    const resolve = resolveRef.current;
    resolveRef.current = null;
    setPending(null);
    resolve?.(a);
  }, []);

  // A pending prompt must never leave its caller awaiting forever.
  useEffect(() => () => resolveRef.current?.(null), []);

  const choose = useCallback((opts: ConfirmOptions & { altLabel?: string }) => {
    resolveRef.current?.(null);
    return new Promise<Answer>((resolve) => {
      resolveRef.current = resolve;
      setPending(opts);
    });
  }, []);
  const confirm = useCallback((opts: ConfirmOptions) => choose(opts).then((a) => a === 'confirm'), [choose]);

  const dialog = (
    <ConfirmModal
      open={pending !== null}
      // ConfirmModal calls onClose() and then onConfirm() on confirm, so a cancel
      // is settled a microtask later; a confirm in between wins.
      onClose={() => queueMicrotask(() => settle(null))}
      onConfirm={() => settle('confirm')}
      altLabel={pending?.altLabel}
      onAlt={() => settle('alt')}
      title={pending?.title ?? ''}
      message={pending?.message ?? ''}
      confirmLabel={pending?.confirmLabel ?? ''}
      variant={pending?.variant}
      noCancel={pending?.noCancel}
    />
  );

  return { confirm, choose, dialog };
}
