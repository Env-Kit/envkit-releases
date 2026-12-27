import { Fragment, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon, type IconName } from '@/components/Icon';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import { Button, type ButtonVariant } from '@/components/ui/primitives';
import { useTooltip } from '@/components/ui/Tooltip';
import { collapseSteps, modesAtStep, type ActionMode } from '@/lib/action-bar';
import { cn } from '@/lib/utils';

export interface ActionBarItem {
  id: string;
  /** Visible label, the icon-only tooltip/aria-label, and the menu entry. */
  label: string;
  icon?: IconName;
  onSelect?: () => void;
  variant?: ButtonVariant;
  /** Higher keeps its label longer when space runs out. Default 0. */
  priority?: number;
  /** Consecutive items with different groups get a divider between them. */
  group?: string;
  busy?: boolean;
  disabled?: boolean;
  /** Longer explanation, shown as the hover hint while the label is visible. */
  hint?: string;
  /** Extra content after the label (e.g. a NewDot); hidden once icon-only. */
  adornment?: ReactNode;
  /**
   * Custom control (a widget with its own state/dialog). Gets the current mode;
   * stays out of the overflow menu unless `onSelect` is also given.
   */
  render?: (mode: Exclude<ActionMode, 'menu'>) => ReactNode;
  /** Always in the "⋯" menu, never on the row (a secondary action, e.g. the top bar's Re-apply). */
  menuOnly?: boolean;
}

type BarSize = 'default' | 'sm';

/**
 * A row of actions that never wraps onto a second line. When the row doesn't
 * fit, the lowest-priority actions drop their labels (icon + tooltip), then move
 * into a "⋯" menu — see `lib/action-bar.ts` for the order. Re-expands when the
 * bar gets wider or its items change.
 */
export function ActionBar({
  items,
  label,
  size = 'sm',
  align = 'start',
  className,
}: {
  items: ActionBarItem[];
  /** Accessible name of the toolbar. */
  label: string;
  size?: BarSize;
  /** `end` pushes the actions to the trailing edge (header action groups). */
  align?: 'start' | 'end';
  className?: string;
}) {
  const { t } = useTranslation();
  const barRef = useRef<HTMLDivElement>(null);
  const rowRef = useRef<HTMLDivElement>(null);
  const [step, setStep] = useState(0);

  const rowItems = useMemo(() => items.filter((i) => !i.menuOnly), [items]);
  const collapsible = useMemo(
    () =>
      rowItems.map((i) => ({
        id: i.id,
        priority: i.priority,
        hasIcon: Boolean(i.icon || i.render),
        menuable: Boolean(i.onSelect),
      })),
    [rowItems],
  );
  const steps = useMemo(() => collapseSteps(collapsible), [collapsible]);
  const modes = modesAtStep(collapsible, steps, step);

  // A different set of actions starts expanded again.
  const signature = items.map((i) => `${i.id}:${i.label}:${i.busy ? 1 : 0}`).join('|');
  useLayoutEffect(() => setStep(0), [signature]);

  const overflows = () => {
    const bar = barRef.current;
    const row = rowRef.current;
    if (!bar || !row) return false;
    // The row fits in the bar's CONTENT box: clientWidth includes the focus-ring padding, and a
    // row that only fit the padded width was clipped by a few pixels (Site detail at 900 px).
    const style = getComputedStyle(bar);
    const inner = bar.clientWidth - (parseFloat(style.paddingLeft) || 0) - (parseFloat(style.paddingRight) || 0);
    return row.scrollWidth > inner + 1;
  };

  // Collapse one step per render until the row fits (layout effect → no paint
  // in between, so the user never sees the overflowing intermediate states).
  useLayoutEffect(() => {
    if (step < steps.length && overflows()) setStep((s) => s + 1);
  });

  useLayoutEffect(() => {
    const bar = barRef.current;
    const row = rowRef.current;
    if (!bar || !row) return;
    let lastWidth = bar.clientWidth;
    const observer = new ResizeObserver(() => {
      const width = bar.clientWidth;
      if (width > lastWidth + 1) setStep(0);
      else if (overflows()) setStep((s) => Math.min(s + 1, steps.length));
      lastWidth = width;
    });
    observer.observe(bar);
    observer.observe(row);
    return () => observer.disconnect();
  }, [steps.length]);

  const menuItems = items
    .filter((i) => (i.menuOnly || modes[i.id] === 'menu') && i.onSelect)
    .map((i) => ({
      id: i.id,
      label: i.label,
      title: i.hint,
      icon: i.icon,
      danger: i.variant === 'danger',
      disabled: i.disabled || i.busy,
      onSelect: i.onSelect!,
    }));

  const visible = rowItems.filter((i) => modes[i.id] !== 'menu');

  return (
    // overflow-hidden keeps an over-long row from ever widening the page; the
    // padding gives focus rings room inside the clip.
    <div
      ref={barRef}
      role="toolbar"
      aria-label={label}
      className={cn('-m-1 min-w-0 flex-1 overflow-hidden p-1', className)}
    >
      <div
        ref={rowRef}
        className={cn('flex w-max flex-nowrap items-center gap-2', align === 'end' && 'ms-auto')}
      >
        {visible.map((item, idx) => {
          const prev = visible[idx - 1];
          const divider = prev && prev.group !== item.group;
          const mode = modes[item.id] === 'icon' ? 'icon' : 'full';
          return (
            <Fragment key={item.id}>
              {divider && (
                <span className="h-5 w-px shrink-0 bg-border" role="separator" aria-orientation="vertical" />
              )}
              {item.render ? item.render(mode) : <ActionButton item={item} mode={mode} size={size} />}
            </Fragment>
          );
        })}
        {menuItems.length > 0 && (
          <OverflowMenu items={menuItems} label={t('sites.moreActions')} size={size} />
        )}
      </div>
    </div>
  );
}

function ActionButton({
  item,
  mode,
  size,
}: {
  item: ActionBarItem;
  mode: 'full' | 'icon';
  size: BarSize;
}) {
  const iconOnly = mode === 'icon' && Boolean(item.icon);
  const { triggerProps, tooltip } = useTooltip(iconOnly ? item.label : undefined);
  return (
    <>
      <Button
        variant={item.variant}
        size={size}
        busy={item.busy}
        disabled={item.disabled}
        onClick={item.onSelect}
        aria-label={iconOnly ? item.label : undefined}
        title={iconOnly ? undefined : item.hint}
        className={cn(iconOnly && (size === 'sm' ? 'w-8 px-0' : 'w-9 px-0'))}
        {...triggerProps}
      >
        {item.icon && <Icon name={item.icon} />}
        {!iconOnly && item.label}
        {!iconOnly && item.adornment}
      </Button>
      {tooltip}
    </>
  );
}
