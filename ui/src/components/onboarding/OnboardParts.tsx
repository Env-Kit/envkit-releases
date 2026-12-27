import { AnimatePresence, motion } from 'motion/react';
import type { ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { ServiceLogo } from '@/components/ServiceLogo';
import { ToolMark } from '@/components/tools/ToolMark';
import { POP, REFLOW, SETTLE, SNAP } from '@/lib/springs';
import { cn } from '@/lib/utils';
import { DrawnCheck, RISE } from './OnboardMotion';

/**
 * Building blocks for the first-run wizard (App.tsx → FirstRunOnboarding):
 * the backdrop, the labelled stepper, the page heading and choice cards. Logic
 * stays in the wizard; these only draw.
 */

/**
 * The wizard's backdrop: the plain app background. (It used to carry a dot
 * grid and a blurred brand glow; mint is kept for meaning only.)
 */
export function OnboardBackdrop() {
  return null;
}

/** Numbered steps with labels; done steps get a check, the current one is mint. */
export function OnboardStepper({ steps, current }: { steps: string[]; current: number }) {
  const { t } = useTranslation();
  return (
    <ol className="flex items-center gap-2" aria-label={t('tour.stepCount', { n: Math.min(current + 1, steps.length), total: steps.length })}>
      {steps.map((label, i) => {
        const done = i < current;
        const active = i === current;
        return (
          <li key={label} className="flex items-center gap-2" aria-current={active ? 'step' : undefined}>
            {i > 0 && (
              <span
                aria-hidden
                className="relative h-0.5 w-8 overflow-hidden rounded-full bg-border"
              >
                <motion.span
                  className="absolute inset-0 origin-left bg-primary/70 rtl:origin-right"
                  initial={false}
                  animate={{ scaleX: done || active ? 1 : 0 }}
                  transition={REFLOW}
                />
              </span>
            )}
            <motion.span
              initial={false}
              animate={{ scale: active ? [1, 1.12, 1] : 1 }}
              transition={{ duration: 0.32, ease: 'easeOut' }}
              className={cn(
                'relative flex size-5 items-center justify-center rounded-full text-2xs font-semibold tabular-nums transition-colors duration-300',
                active && 'bg-primary text-primary-foreground',
                done && 'bg-primary/20 text-primary',
                !active && !done && 'bg-surface-raised text-text-muted ring-1 ring-inset ring-border',
              )}
            >
              {active && (
                <motion.span initial={{ scale: 0.6, opacity: 0 }} animate={{ scale: 1, opacity: 1 }} transition={REFLOW} className="absolute -inset-1 rounded-full bg-primary/20" />
              )}
              <span className="relative">{done ? <DrawnCheck size={12} delay={0.08} /> : i + 1}</span>
            </motion.span>
            <span
              className={cn(
                'hidden text-xs font-medium sm:inline',
                active ? 'text-foreground' : done ? 'text-text-secondary' : 'text-text-muted',
              )}
            >
              {label}
            </span>
          </li>
        );
      })}
    </ol>
  );
}

/** Title + one plain sentence under it. */
export function OnboardHeading({
  title,
  body,
  headingRef,
}: {
  title: string;
  body?: ReactNode;
  headingRef?: React.Ref<HTMLHeadingElement>;
}) {
  return (
    <motion.div variants={RISE} className="mb-7 flex flex-col items-center text-center wizard-short:mb-3">
      <h1
        ref={headingRef}
        tabIndex={-1}
        className="text-balance text-2xl font-semibold tracking-tight text-foreground focus:outline-none"
      >
        {title}
      </h1>
      {body && <p className="mt-2 max-w-md text-pretty text-sm leading-6 wizard-short:mt-0.5 text-text-secondary">{body}</p>}
    </motion.div>
  );
}

/** A small section label above a group of cards. */
export function OnboardGroupLabel({ children }: { children: ReactNode }) {
  return <p className="mb-2 mt-1 text-xs font-medium text-text-muted">{children}</p>;
}

type ChoiceMode = 'radio' | 'check' | 'action';

/**
 * One selectable card. `radio`/`check` show a selection dot at the end edge;
 * `action` cards navigate and show a chevron that nudges on hover.
 */
export function ChoiceCard({
  mode,
  selected = false,
  disabled,
  onClick,
  logo,
  title,
  badge,
  description,
  footer,
  layout = 'stack',
}: {
  mode: ChoiceMode;
  selected?: boolean;
  disabled?: boolean;
  onClick: () => void;
  logo: ReactNode;
  title: ReactNode;
  badge?: ReactNode;
  description?: ReactNode;
  footer?: ReactNode;
  /** `stack` = logo above the text (grids); `row` = logo beside it (lists). */
  layout?: 'stack' | 'row';
}) {
  const mark = mode !== 'action' && (
    <span
      aria-hidden
      className={cn(
        'flex size-5 shrink-0 items-center justify-center border transition-colors duration-200',
        // On the title's line in a row, so the text under it keeps the full width.
        layout === 'stack' ? 'absolute end-3.5 top-3.5' : 'ms-auto',
        mode === 'radio' ? 'rounded-full' : 'rounded-md',
        selected
          ? 'border-primary bg-primary text-primary-foreground'
          : 'border-border bg-background/40 group-hover:border-text-muted/60',
      )}
    >
      <AnimatePresence>
        {selected && (
          <motion.span initial={{ scale: 0.4 }} animate={{ scale: 1 }} exit={{ scale: 0, opacity: 0 }} transition={POP}>
            <DrawnCheck size={13} />
          </motion.span>
        )}
      </AnimatePresence>
    </span>
  );
  return (
    <motion.button
      type="button"
      variants={RISE}
      whileHover={{ y: -3, transition: SETTLE }}
      whileTap={{ scale: 0.98, transition: SNAP }}
      onClick={onClick}
      disabled={disabled}
      aria-pressed={mode === 'action' ? undefined : selected}
      className={cn(
        'group relative flex w-full rounded-2xl border p-4 text-start wizard-short:px-3.5 wizard-short:py-2.5 wizard-tight:py-2',
        'transition-[border-color,background-color] duration-200 ease-out motion-reduce:transition-none',
        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60 disabled:pointer-events-none disabled:opacity-60',
        layout === 'stack' ? 'flex-col gap-3 wizard-short:gap-2' : mode !== 'action' && description ? 'items-start gap-3.5' : 'items-center gap-3.5',
        selected
          ? 'border-primary/70 bg-primary/[0.07]'
          : 'border-border bg-surface/50 hover:border-text-muted/40 hover:bg-surface',
      )}
    >
      {/* A nod, back to exactly 1: a logo left scaled up has blurred borders. */}
      <motion.span className="shrink-0" initial={false} animate={{ scale: selected ? [1, 1.1, 1] : 1 }} transition={{ duration: 0.32, ease: 'easeOut' }}>{logo}</motion.span>
      <span className="flex min-w-0 flex-1 flex-col gap-1">
        <span className={cn('flex items-center gap-x-2 gap-y-1', layout === 'stack' && 'flex-wrap', layout === 'stack' && 'pe-6')}>
          <span className="text-sm font-semibold text-foreground">{title}</span>
          {badge}
          {layout === 'row' && mark}
        </span>
        {description && <span className="text-xs leading-5 text-text-secondary wizard-short:leading-[18px]">{description}</span>}
        {footer && <span className="mt-1.5">{footer}</span>}
      </span>
      {mode === 'action' ? (
        disabled ? null : <Icon
          name="chevronRight"
          size={16}
          className={cn(
            'shrink-0 text-text-muted transition-transform duration-200 group-hover:translate-x-0.5 group-hover:text-foreground rtl:rotate-180 rtl:group-hover:-translate-x-0.5',
            layout === 'stack' && 'absolute end-3.5 top-4',
          )}
        />
      ) : (
        layout === 'stack' && mark
      )}
    </motion.button>
  );
}

/** The mark for one onboarding tool id (service logo or tool brand mark). */
export function ToolLogo({ id, size = 16 }: { id: string; size?: number }) {
  if (id === 'composer' || id === 'git') return <ToolMark id={id} size={size} />;
  return <ServiceLogo id={id} size={size} />;
}
