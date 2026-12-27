import { Children, createContext, isValidElement, useContext, useEffect, useId, useRef, useState } from 'react';
import type {
  ButtonHTMLAttributes,
  HTMLAttributes,
  KeyboardEvent,
  MouseEvent,
  InputHTMLAttributes,
  ReactElement,
  ReactNode,
  Ref,
  TextareaHTMLAttributes,
} from 'react';
import { cn } from '@/lib/utils';
import { useTooltip } from '@/components/ui/Tooltip';
import { Icon } from '@/components/Icon';
import type { IconName } from '@/components/Icon';

/* ---------------------------------------------------------------- Button */

export type ButtonVariant = 'primary' | 'outline' | 'ghost' | 'danger' | 'link';
type ButtonSize = 'default' | 'sm';

const BUTTON_VARIANTS: Record<ButtonVariant, string> = {
  primary:
    'bg-primary text-primary-foreground hover:bg-primary/90 shadow-brand-ring',
  // Outlined primary action: mint border + text, no fill — a quieter CTA that
  // still reads as the primary action, distinct from the neutral ghost button.
  outline: 'border border-primary/50 text-primary hover:bg-primary/10',
  ghost:
    'border border-border bg-surface/40 text-foreground hover:bg-surface hover:border-border',
  danger: 'border border-danger/40 text-danger hover:bg-danger/10 focus-visible:ring-danger/50',
  // An inline text action ("Show details", "Open folder") inside prose or a row: neutral, not
  // mint (the Signal Rule), underlined on hover. Sizes don't apply: it sits on the text line.
  link: 'h-auto rounded-sm px-0 text-text-secondary underline-offset-2 hover:text-foreground hover:underline active:scale-100',
};

const BUTTON_SIZES: Record<ButtonSize, string> = {
  default: 'h-9 px-4 text-sm',
  sm: 'h-8 px-3 text-xs',
};

/**
 * The Button classes for an element that must stay something else (a router `<Link>` that reads
 * as a button). Same look as `<Button variant size>`; no busy handling.
 */
export function buttonClass(variant: ButtonVariant = 'ghost', size: ButtonSize = 'default', className?: string): string {
  return cn(
    'inline-flex shrink-0 select-none items-center justify-center gap-2 whitespace-nowrap rounded-md font-medium transition-[background-color,border-color,color,opacity,transform] duration-150 ease-out',
    'active:scale-[0.98] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
    BUTTON_VARIANTS[variant],
    variant === 'link' ? (size === 'sm' ? 'text-xs' : 'text-sm') : BUTTON_SIZES[size],
    className,
  );
}

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: ButtonVariant;
  size?: ButtonSize;
  busy?: boolean;
  /** React 19 prop-style ref (focus hand-off after an action unmounts the old control). */
  ref?: Ref<HTMLButtonElement>;
}

/**
 * The one pending-button pattern: while `busy`, the button refuses clicks (no
 * double submit; aria-disabled, not `disabled`, so a focused button keeps keyboard
 * focus: WebKit drops focus from a button that becomes disabled) and keeps its exact width and its visible label. A leading
 * icon becomes the spinner in the same slot; a button without one shows the
 * spinner in the label's place (same grid cell, so nothing reflows). The swap
 * waits 120 ms, so an action that finishes sooner (open a folder, copy) never
 * flashes a spinner — it only blocks the re-click.
 */
/** A busy button's click: nothing happens (and no form submit). */
function swallowClick(e: MouseEvent<HTMLButtonElement>) {
  e.preventDefault();
  e.stopPropagation();
}

export function Button({
  variant = 'ghost',
  size = 'default',
  busy = false,
  disabled,
  className,
  children,
  ...rest
}: ButtonProps) {
  const kids = Children.toArray(children);
  const lead = kids[0];
  const leadIcon = isValidElement(lead) && (lead.type === 'svg' || isIconElement(lead));
  const blocked = busy && !disabled;
  return (
    <button
      type="button"
      disabled={disabled}
      aria-busy={busy || undefined}
      aria-disabled={blocked || undefined}
      className={cn(
        'inline-flex shrink-0 select-none items-center justify-center whitespace-nowrap rounded-md font-medium transition-[background-color,border-color,color,opacity,transform] duration-150 ease-out',
        'active:scale-[0.98] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
        'disabled:pointer-events-none disabled:opacity-50',
        // A busy button is blocked but not "unavailable": full strength, no press effect.
        blocked && 'cursor-progress active:scale-100',
        BUTTON_VARIANTS[variant],
        variant === 'link' ? (size === 'sm' ? 'text-xs' : 'text-sm') : BUTTON_SIZES[size],
        className,
      )}
      {...rest}
      onClick={blocked ? swallowClick : rest.onClick}
    >
      {/* min-w-0: a caller that lets the button shrink can truncate its label (tray popover, envkit-releases #237). */}
      {leadIcon ? (
        <span className="inline-flex min-w-0 max-w-full items-center gap-2">
          <span className="grid shrink-0 place-items-center [grid-template-areas:'stack']">
            <span className={cn('inline-flex [grid-area:stack]', busy && 'opacity-0 delay-[120ms]')}>{lead}</span>
            {/* The fade-in sits on a wrapper: on the spinner itself its \`animation\`
                shorthand would replace animate-spin and the arc would stand still. */}
            {busy && (
              <span className="pending-in inline-flex [grid-area:stack]">
                <Spinner />
              </span>
            )}
          </span>
          {kids.slice(1)}
        </span>
      ) : (
        // A text-only button keeps its label while busy and shows the spinner in front of it:
        // a label swapped for a lone spinner left an empty box (the Remove site dialog).
        <span className="inline-flex min-w-0 max-w-full items-center gap-2">
          {busy && (
            <span className="pending-in inline-flex shrink-0">
              <Spinner />
            </span>
          )}
          {children}
        </span>
      )}
    </button>
  );
}

/** An `<Icon …/>` element (Icon.displayName, which minification keeps). */
function isIconElement(el: ReactElement): boolean {
  const t = el.type as { displayName?: string } | string;
  return typeof t !== 'string' && t.displayName === 'Icon';
}

/**
 * The one loading spinner: a quiet arc on a faint track, in the current text
 * colour. Spins with `transform` only; frozen (still readable as "busy") under
 * reduced motion / Reduce visual effects by the global rule in globals.css.
 */
export function Spinner({ className, label }: { className?: string; label?: string }) {
  return (
    <svg
      viewBox="0 0 16 16"
      fill="none"
      role={label ? 'status' : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      className={cn('inline-block size-3.5 shrink-0 animate-spin [animation-duration:700ms]', className)}
    >
      <circle cx="8" cy="8" r="6.25" stroke="currentColor" strokeOpacity="0.22" strokeWidth="1.75" />
      <path
        d="M14.25 8A6.25 6.25 0 0 0 8 1.75"
        stroke="currentColor"
        strokeWidth="1.75"
        strokeLinecap="round"
      />
    </svg>
  );
}

/* ------------------------------------------------------------ ProgressBar */

/**
 * Determinate progress bar. Animates the fill with a compositor-only
 * `transform: scaleX()` (never `width` — that relayouts every frame), masked by
 * the rounded, overflow-hidden track; `rtl:origin-right` keeps the fill growing
 * from the reading edge in RTL. Fill is the flat brand primary (progress is
 * one of the meanings mint is reserved for).
 */
export function ProgressBar({
  percent,
  indeterminate = false,
  className,
  trackClassName,
}: {
  /** 0–100; clamped. Ignored when `indeterminate` is set. */
  percent?: number;
  /**
   * No real progress available (a single-promise operation): a short fill
   * segment sweeps the track instead of pretending a percentage is real.
   * Compositor-only (translateX keyframes); fades in place under
   * the OS reduced-motion setting (globals.css, "Loaders").
   */
  indeterminate?: boolean;
  className?: string;
  trackClassName?: string;
}) {
  const pct = Math.min(100, Math.max(0, percent ?? 0));
  return (
    <div
      role="progressbar"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={indeterminate ? undefined : Math.round(pct)}
      className={cn('h-1.5 w-full overflow-hidden rounded-full bg-surface-raised', className)}
    >
      {indeterminate ? (
        <div
          className={cn(
            'h-full w-1/3 rounded-full',
            'bg-primary',
            'animate-progress-indeterminate',
            trackClassName,
          )}
        />
      ) : (
        <div
          className={cn(
            'h-full w-full origin-left rounded-full rtl:origin-right',
            'bg-primary',
            'transition-transform duration-300 ease-out motion-reduce:transition-none',
            trackClassName,
          )}
          style={{ transform: `scaleX(${Math.max(0.03, pct / 100)})` }}
        />
      )}
    </div>
  );
}

/* ------------------------------------------------------------ IconButton */

type IconTone = 'default' | 'primary' | 'danger';
type IconButtonSize = 'default' | 'sm' | 'xs';

const ICON_TONES: Record<IconTone, string> = {
  default: 'text-text-secondary hover:text-foreground',
  primary: 'text-text-secondary hover:text-primary',
  danger: 'text-text-secondary hover:text-danger',
};

/** Matches the Button heights so a mixed row of Buttons + IconButtons lines up. */
const ICON_SIZES: Record<IconButtonSize, string> = {
  default: 'size-9',
  sm: 'size-8',
  xs: 'size-7',
};

export interface IconButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  tone?: IconTone;
  size?: IconButtonSize;
  busy?: boolean;
  /**
   * The button's name: used as `aria-label` (unless one is given) and shown as a
   * tooltip on hover and keyboard focus. `title` is accepted as an alias and
   * rendered the same way instead of as the native browser tooltip.
   */
  label?: string;
  /** React 19 prop-style ref (menus anchor their popover to the trigger). */
  ref?: Ref<HTMLButtonElement>;
}

export function IconButton({
  tone = 'default',
  size = 'default',
  busy = false,
  label,
  title,
  disabled,
  className,
  children,
  onPointerEnter,
  onPointerLeave,
  onPointerDown,
  onFocus,
  onBlur,
  ...rest
}: IconButtonProps) {
  const name = label ?? title;
  const { triggerProps: tip, tooltip } = useTooltip(name);
  return (
    <>
      <button
        type="button"
        disabled={disabled}
        aria-busy={busy || undefined}
        aria-disabled={(busy && !disabled) || undefined}
        aria-label={name}
        className={cn(
          'inline-flex shrink-0 items-center justify-center rounded-md border border-border bg-surface/40 transition-[background-color,border-color,color,transform] duration-150 ease-out active:scale-[0.96]',
          'hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
          'disabled:pointer-events-none disabled:opacity-40',
          busy && !disabled && 'cursor-progress',
          ICON_SIZES[size],
          ICON_TONES[tone],
          className,
        )}
        {...rest}
        onPointerEnter={(e) => {
          tip.onPointerEnter?.(e);
          onPointerEnter?.(e);
        }}
        onPointerLeave={(e) => {
          tip.onPointerLeave?.();
          onPointerLeave?.(e);
        }}
        onPointerDown={(e) => {
          tip.onPointerDown?.();
          onPointerDown?.(e);
        }}
        onFocus={(e) => {
          tip.onFocus?.(e);
          onFocus?.(e);
        }}
        onBlur={(e) => {
          tip.onBlur?.();
          onBlur?.(e);
        }}
        onClick={busy && !disabled ? swallowClick : rest.onClick}
      >
        <span className="grid place-items-center [grid-template-areas:'stack']">
          <span className={cn('inline-flex [grid-area:stack]', busy && 'opacity-0 delay-[120ms]')}>{children}</span>
          {/* The fade-in sits on a wrapper: on the spinner itself its \`animation\`
                shorthand would replace animate-spin and the arc would stand still. */}
            {busy && (
              <span className="pending-in inline-flex [grid-area:stack]">
                <Spinner />
              </span>
            )}
        </span>
      </button>
      {tooltip}
    </>
  );
}

/* ----------------------------------------------------------------- Badge */

/**
 * A tag that is NOT a state: a count, "recommended", "LTS", "built-in", a version, a flag on a
 * row ("N+1", "from local"). The state of a service, site, process or feature (running,
 * stopped, starting, failed, not installed, off …) is a `StatusPill` (one component and
 * one tone map). No dot and no live region: a tag
 * doesn't change while you look at it.
 */
export type BadgeTone = 'neutral' | 'muted' | 'warning' | 'danger' | 'primary' | 'accent' | 'success';

// Opaque edges (globals.css `--pill-edge-*`): a translucent hairline on a round end blurs on Retina.
const BADGE_TONES: Record<BadgeTone, string> = {
  neutral: 'border-pill-neutral text-text-secondary',
  muted: 'border-pill-neutral text-text-muted',
  warning: 'border-pill-warning text-warning',
  danger: 'border-pill-danger text-danger',
  primary: 'border-pill-primary text-primary',
  accent: 'border-pill-accent text-accent',
  success: 'border-pill-success text-success',
};

export function Badge({
  tone,
  count = false,
  className,
  children,
}: {
  tone: BadgeTone;
  /** A number beside a label or tab ("Logs 3"): compact, tabular, centred. */
  count?: boolean;
  className?: string;
  children: ReactNode;
}) {
  return (
    <span
      className={cn(
        'inline-flex items-center rounded-full border bg-surface/30 font-medium leading-none',
        // Whole-pixel heights (20 / 26) so the round ends sit on the pixel grid.
        count ? 'h-5 min-w-5 justify-center px-1.5 text-2xs tabular-nums' : 'h-[26px] gap-1.5 px-2.5 text-xs',
        BADGE_TONES[tone],
        className,
      )}
    >
      {children}
    </span>
  );
}

/* --------------------------------------------------------------- NewDot */

/**
 * The "new feature" marker. Signal blue, not green: green is "running", and a
 * new tab must not read as a live one. Static (no pulse) and not a live region: it is a label,
 * announced once as an image, never re-announced. One per feature; pair with
 * {@link useSeenFeature} so it goes away after the first look and never nags.
 */
export function NewDot({ className, title }: { className?: string; title?: string }) {
  return (
    <span
      role="img"
      aria-label={title ?? 'New'}
      title={title ?? 'New'}
      className={cn('relative inline-flex size-2 shrink-0', className)}
    >
      <span className="absolute inline-flex size-full rounded-full bg-accent/35" />
      <span className="relative inline-flex size-2 rounded-full bg-accent" />
    </span>
  );
}

/* ------------------------------------------------------ Inputs & fields */

/**
 * Height of a form control. `sm` matches `Button size="sm"` (h-8) so a field and
 * its button line up in a toolbar row; `default` matches the default Button (h-9).
 * (Not `size` — that is a native attribute on <input>/<select>.)
 */
export type ControlSize = 'default' | 'sm';

/* Even pixel heights (36 / 32). The frame is drawn with box-shadows, not a border (`.field`,
   globals.css), so the horizontal padding carries the 1px the border used to take. */
export const CONTROL_SIZES: Record<ControlSize, string> = {
  default: 'h-9 px-[13px] text-sm',
  sm: 'h-8 px-[11px] text-sm',
};

const CONTROL_BASE =
  'field rounded-md bg-background/60 text-foreground placeholder:text-text-muted disabled:cursor-not-allowed disabled:opacity-50';

/** What a `Field` with a hint or an error tells the text field inside it. */
const FieldContext = createContext<{ describedBy?: string; invalid: boolean } | null>(null);

/** A text field. `bare`: no frame of its own, for an input inside a joined control (the wrapper
 *  carries `field field-within`). */
export function Input({
  className,
  controlSize = 'default',
  bare = false,
  ...rest
}: InputHTMLAttributes<HTMLInputElement> & { ref?: Ref<HTMLInputElement>; controlSize?: ControlSize; bare?: boolean }) {
  const field = useContext(FieldContext);
  return (
    <input
      aria-describedby={field?.describedBy}
      aria-invalid={field?.invalid || undefined}
      className={cn(
        'w-full',
        bare ? 'field-bare text-foreground placeholder:text-text-muted disabled:cursor-not-allowed disabled:opacity-50' : CONTROL_BASE,
        CONTROL_SIZES[controlSize],
        field?.invalid && 'border-danger',
        className,
      )}
      {...rest}
    />
  );
}

// No native <select> or <datalist> wrapper: every picker is the themed `Dropdown`, and a text field
// with suggestions is the `Combobox` (components/ui/).

/** Multi-line text field with the same border, focus ring and colours as Input. */
export function Textarea({
  className,
  ...rest
}: TextareaHTMLAttributes<HTMLTextAreaElement> & { ref?: Ref<HTMLTextAreaElement> }) {
  return <textarea className={cn('w-full px-[13px] py-[9px] text-sm', CONTROL_BASE, className)} {...rest} />;
}

/** Stacked label + control, with an optional line of help and the field's own error under it. */
export function Field({
  label,
  inline = false,
  group = false,
  hint,
  error,
  className: extra,
  children,
}: {
  label: string;
  inline?: boolean;
  /**
   * The content holds a button (a file or folder picker next to a value): a `<label>` around it
   * would press that button on any click on the label text. Rendered as a named group instead;
   * an input inside it needs its own `aria-label`.
   */
  group?: boolean;
  /** One line of help under the control; the text field inside points at it. */
  hint?: ReactNode;
  /** What is wrong with the value: replaces the hint and marks the text field inside invalid. Pass
   *  null, not undefined, while it is fine, so the field keeps its place (and its focus). */
  error?: string | null;
  className?: string;
  children: ReactNode;
}) {
  const noteId = useId();
  const className = cn('flex gap-1.5 text-sm', inline ? 'items-center justify-between' : 'flex-col', extra);
  if (hint !== undefined || error !== undefined) {
    // The note sits outside the <label>, or it would be read as part of the field's name.
    const note = error || hint;
    const body = (
      <>
        <span className="text-text-secondary">{label}</span>
        {children}
      </>
    );
    return (
      <FieldContext.Provider value={{ describedBy: note ? noteId : undefined, invalid: !!error }}>
        <div className={cn('flex flex-col gap-1.5 text-sm', extra)}>
          {group ? (
            <div role="group" aria-label={label} className="flex flex-col gap-1.5">
              {body}
            </div>
          ) : (
            <label className="flex flex-col gap-1.5">{body}</label>
          )}
          {note && (
            <p id={noteId} className={cn('m-0 text-xs', error ? 'text-danger' : 'text-text-muted')}>
              {note}
            </p>
          )}
        </div>
      </FieldContext.Provider>
    );
  }
  if (group) {
    return (
      <div role="group" aria-label={label} className={className}>
        <span className="text-text-secondary">{label}</span>
        {children}
      </div>
    );
  }
  return (
    <label className={className}>
      <span className="text-text-secondary">{label}</span>
      {children}
    </label>
  );
}

export function Toggle({
  label,
  checked,
  onChange,
  disabled,
  size = 'md',
}: {
  label: ReactNode;
  checked: boolean;
  onChange: (checked: boolean) => void;
  disabled?: boolean;
  /** `sm`: a smaller switch and text, for quiet secondary options. */
  size?: 'md' | 'sm';
}) {
  const sm = size === 'sm';
  return (
    <label
      className={cn(
        sm ? 'flex items-center gap-2 text-xs text-text-secondary' : 'flex items-center gap-3 text-sm text-foreground',
        disabled ? 'cursor-not-allowed opacity-70' : 'cursor-pointer',
      )}
    >
      <span className="relative inline-flex shrink-0">
        <input
          type="checkbox"
          className="peer sr-only"
          checked={checked}
          disabled={disabled}
          onChange={(e) => onChange(e.target.checked)}
        />
        <span
          className={cn(sm ? 'h-4 w-7' : 'h-5 w-9', 'rounded-full bg-surface-raised ring-1 ring-text-muted transition-[background-color,box-shadow] duration-200 ease-out motion-reduce:transition-none peer-checked:bg-primary peer-checked:ring-primary peer-focus-visible:ring-2 peer-focus-visible:ring-ring peer-focus-visible:ring-offset-2 peer-focus-visible:ring-offset-background')}
          aria-hidden
        />
        <span
          className={cn(
            'pointer-events-none absolute start-0.5 top-0.5 rounded-full bg-text-muted shadow-sm transition-[transform,background-color] peer-checked:bg-primary-foreground duration-200 ease-[cubic-bezier(0.16,1,0.3,1)] motion-reduce:transition-none',
            sm
              ? 'size-3 peer-checked:translate-x-3 rtl:peer-checked:-translate-x-3'
              : 'size-4 peer-checked:translate-x-4 rtl:peer-checked:-translate-x-4',
          )}
          aria-hidden
        />
      </span>
      <span>{label}</span>
    </label>
  );
}

/** The browser draws an unticked box or radio button white, whatever the theme. */
const DARK_UNTICKED =
  'dark:not-checked:not-indeterminate:appearance-none dark:not-checked:not-indeterminate:border dark:not-checked:not-indeterminate:border-text-muted dark:not-checked:not-indeterminate:bg-background';

/**
 * The one checkbox: the native control (keyboard, forms and screen readers for
 * free) at a fixed 16px in the brand colour. Wrap it in a <label> with its text,
 * or give it an aria-label.
 */
export function Checkbox({
  className,
  ...rest
}: Omit<InputHTMLAttributes<HTMLInputElement>, 'type'> & { ref?: Ref<HTMLInputElement> }) {
  return (
    <input
      type="checkbox"
      className={cn(
        'size-4 shrink-0 rounded accent-primary disabled:cursor-not-allowed disabled:opacity-50',
        DARK_UNTICKED,
        className,
      )}
      {...rest}
    />
  );
}

/** The one radio button: as `Checkbox`, round. Give the ones of a group the same `name`. */
export function Radio({ className, ...rest }: Omit<InputHTMLAttributes<HTMLInputElement>, 'type'>) {
  return (
    <input
      type="radio"
      className={cn(
        'size-4 shrink-0 rounded-full accent-primary disabled:cursor-not-allowed disabled:opacity-50',
        DARK_UNTICKED,
        className,
      )}
      {...rest}
    />
  );
}

/**
 * The one field-level error line under a form control. Announced (role=alert)
 * when it appears; pass `id` and point the control's aria-describedby at it.
 */
export function FieldError({ id, className, children }: { id?: string; className?: string; children: ReactNode }) {
  // A block <span>, not a <p>: it often sits inside a Field's <label>, which takes phrasing content only.
  return (
    <span id={id} role="alert" className={cn('block text-xs break-words text-danger', className)}>
      {children}
    </span>
  );
}

export interface SegmentOption<T extends string> {
  value: T;
  label: ReactNode;
  disabled?: boolean;
}

/**
 * The one segmented control (2–4 mutually exclusive choices shown at once: a
 * level filter, a runtime, a log category). A radiogroup with one tab stop:
 * Arrow keys move and select (direction-aware for RTL), Home/End jump.
 * Toolbar height (h-7 segments in an h-8 track) so it lines up with `sm` buttons.
 */
export function SegmentedControl<T extends string>({
  options,
  value,
  onChange,
  className,
  'aria-label': ariaLabel,
}: {
  options: SegmentOption<T>[];
  value: T;
  onChange: (value: T) => void;
  className?: string;
  'aria-label': string;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const move = (from: number, step: 1 | -1) => {
    for (let n = 1; n <= options.length; n++) {
      const i = (((from + n * step) % options.length) + options.length) % options.length;
      if (options[i].disabled) continue;
      ref.current?.querySelectorAll<HTMLButtonElement>('[role="radio"]')[i]?.focus();
      onChange(options[i].value);
      return;
    }
  };
  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const rtl = document.documentElement.dir === 'rtl';
    const next = rtl ? 'ArrowLeft' : 'ArrowRight';
    const prev = rtl ? 'ArrowRight' : 'ArrowLeft';
    if (e.key === next || e.key === 'ArrowDown') move(index, 1);
    else if (e.key === prev || e.key === 'ArrowUp') move(index, -1);
    else if (e.key === 'Home') move(-1, 1);
    else if (e.key === 'End') move(options.length, -1);
    else return;
    e.preventDefault();
  };
  const selectedIndex = options.findIndex((o) => o.value === value);
  return (
    <div
      ref={ref}
      role="radiogroup"
      aria-label={ariaLabel}
      className={cn('inline-flex h-8 w-fit shrink-0 items-center gap-0.5 rounded-lg bg-background/50 p-0.5 ring-1 ring-inset ring-border', className)}
    >
      {options.map((o, i) => {
        const selected = o.value === value;
        return (
          <button
            key={o.value}
            type="button"
            role="radio"
            aria-checked={selected}
            disabled={o.disabled}
            tabIndex={selected || (selectedIndex < 0 && i === 0) ? 0 : -1}
            onClick={() => onChange(o.value)}
            onKeyDown={(e) => onKeyDown(e, i)}
            className={cn(
              'inline-flex h-7 items-center gap-1.5 whitespace-nowrap rounded-md px-2.5 text-xs font-medium transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60 disabled:cursor-not-allowed disabled:opacity-40',
              selected ? 'bg-surface text-foreground shadow-sm' : 'text-text-secondary hover:text-foreground',
            )}
          >
            {o.label}
          </button>
        );
      })}
    </div>
  );
}

/* --------------------------------------------------------------- Layout */

/**
 * Heading level for `Section` titles. Default 2 — the page title (TopBar) is the
 * h1, so a Section title sits one level below. A wrapper that adds its OWN heading
 * (e.g. a settings group) provides `3` so the cards nest correctly: h1 → group h2
 * → section h3.
 */
export const SectionHeadingLevelContext = createContext<2 | 3>(2);

/** The card surface every panel shares: border, tint and the small shadow. */
export const PANEL_CLASS = 'rounded-xl border border-border bg-surface/40 shadow-sm';

type PanelTag = 'section' | 'div' | 'ul' | 'ol' | 'aside';

/**
 * The one card surface for a panel that lays out its own header/rows (no
 * padding: a list, a table, a header strip + body). Content with a plain title
 * and padding goes in `Section`. `flush` clips children to the rounded corners.
 */
export function Panel({
  as: Tag = 'section',
  flush = false,
  className,
  children,
  ...rest
}: HTMLAttributes<HTMLElement> & { as?: PanelTag; flush?: boolean; children?: ReactNode }) {
  return (
    <Tag className={cn(PANEL_CLASS, flush && 'overflow-hidden', className)} {...rest}>
      {children}
    </Tag>
  );
}

export function Section({
  title,
  actions,
  wrapActions,
  children,
  className,
}: {
  title?: ReactNode;
  actions?: ReactNode;
  /** Many buttons: they go under the title instead of cutting it. */
  wrapActions?: boolean;
  children: ReactNode;
  className?: string;
}) {
  const Heading = useContext(SectionHeadingLevelContext) === 3 ? 'h3' : 'h2';
  return (
    <section className={cn(PANEL_CLASS, 'p-5', className)}>
      {(title || actions) && (
        <div className={cn('mb-4 flex items-center justify-between gap-3', wrapActions && 'flex-wrap')}>
          {title && (
            <Heading className="min-w-0 truncate text-base font-semibold text-foreground">{title}</Heading>
          )}
          {actions && (
            <div className={cn('flex items-center gap-2', wrapActions ? 'min-w-0 flex-wrap' : 'shrink-0')}>{actions}</div>
          )}
        </div>
      )}
      {children}
    </section>
  );
}

export function Hint({
  children,
  className,
  title,
}: {
  children: ReactNode;
  className?: string;
  title?: string;
}) {
  return (
    <p className={cn('text-sm text-text-secondary', className)} title={title}>
      {children}
    </p>
  );
}

/**
 * The one empty state: a dashed, centred box (`dash-frame`, globals.css). Text goes in `children`; an
 * optional `action` (a Button) sits under it. `align="start"` keeps the text
 * and action left-aligned (right in RTL) for wide, list-like panels.
 */
export function Empty({
  children,
  art,
  action,
  align = 'center',
  tone = 'neutral',
  role,
  className,
}: {
  children: ReactNode;
  /** A picture above the text, e.g. `<Anim name="empty" />` (components/ui/Anim.tsx). */
  art?: ReactNode;
  action?: ReactNode;
  align?: 'center' | 'start';
  /** `danger`: the box says why there is nothing (a failed load); announced as an alert. */
  tone?: 'neutral' | 'danger';
  role?: 'status' | 'alert';
  className?: string;
}) {
  return (
    <div
      role={role ?? (tone === 'danger' ? 'alert' : undefined)}
      className={cn(
        'dash-frame flex flex-col gap-3 rounded-lg px-4 py-8 text-sm text-text-muted',
        tone === 'danger' ? 'border-danger/30' : 'border-border',
        align === 'center' ? 'items-center text-center' : 'items-start text-start',
        className,
      )}
    >
      {art}
      {typeof children === 'string' ? <p className={tone === 'danger' ? 'text-danger' : undefined}>{children}</p> : children}
      {action}
    </div>
  );
}

/* --------------------------------------------------------------- Status */

/**
 * One status vocabulary for every page. Shape carries the state as well as
 * colour (filled = running/ok, hollow = stopped/off, dashed = not set up,
 * ✕ = failed) so it survives colour blindness; the word is always next to it
 * or in the accessible name.
 */
export type StatusState = 'running' | 'starting' | 'paused' | 'stopped' | 'notSetUp' | 'error' | 'muted' | 'ready';

const STATUS_DOT: Record<Exclude<StatusState, 'error'>, string> = {
  running: 'bg-success',
  starting: 'bg-warning',
  paused: 'bg-warning',
  stopped: 'border border-text-muted',
  notSetUp: 'border border-dashed border-text-muted',
  muted: 'bg-text-muted/60',
  ready: 'bg-primary',
};

export function StatusDot({
  state,
  pulse = false,
  size = 'sm',
  className,
  title,
}: {
  state: StatusState;
  /** Breathing dot for something in flight (motion-safe only). */
  pulse?: boolean;
  size?: 'xs' | 'sm';
  className?: string;
  title?: string;
}) {
  if (state === 'error') {
    return <Icon name="dismiss" size={size === 'xs' ? 9 : 10} className={cn('shrink-0 text-danger', className)} aria-hidden />;
  }
  return (
    <span
      aria-hidden
      title={title}
      className={cn(
        'shrink-0 rounded-full',
        size === 'xs' ? 'size-1.5' : 'size-2',
        STATUS_DOT[state],
        // In flight: a steady dot with a halo growing out of it (styles/motion.css .m-ping).
        pulse && 'm-ping',
        className,
      )}
    />
  );
}

const STATUS_PILL: Record<StatusState, string> = {
  running: 'bg-success/10 text-success ring-success/25',
  starting: 'bg-warning/10 text-warning ring-warning/25',
  paused: 'bg-warning/10 text-warning ring-warning/25',
  stopped: 'bg-surface-raised/60 text-text-muted ring-border',
  notSetUp: 'bg-surface-raised/60 text-text-muted ring-border',
  muted: 'bg-surface-raised/60 text-text-muted ring-border',
  ready: 'bg-primary/10 text-primary ring-primary/25',
  error: 'bg-danger/10 text-danger ring-danger/25',
};

/** Classes of the status pill, for a control (e.g. a Live/Paused button) that must stay a <button>. */
export function statusPillClass(state: StatusState): string {
  return cn('inline-flex shrink-0 items-center gap-1.5 rounded-full px-2.5 text-xs font-medium leading-none ring-1 ring-inset', STATUS_PILL[state]);
}

/**
 * THE state chip: dot + word for the state of a service, site, process or feature, the
 * same on every page. Tone map:
 *   running / live / on / enabled ........ running   (filled green)
 *   starting / installing / pending ...... starting  (filled amber; `pulse` while in flight)
 *   paused ............................... paused    (filled amber)
 *   stopped (enabled, not running) ....... stopped   (hollow)
 *   not installed / not set up ........... notSetUp  (dash)
 *   failed / error / expired ............. error     (✕)
 *   off / disabled / inactive / asleep ... muted     (grey)
 *   installed / ready / done ............. ready     (filled brand: installed, nothing to run)
 * A live region (role=status): a screen reader hears the word when the state changes.
 */
export function StatusPill({
  state,
  pulse,
  className,
  title,
  children,
}: {
  state: StatusState;
  pulse?: boolean;
  className?: string;
  title?: string;
  children: ReactNode;
}) {
  return (
    <span role="status" title={title} className={cn(statusPillClass(state), 'h-[22px] transition-colors duration-200', className)}>
      {state === 'notSetUp' ? (
        // A dash, not the dashed ring: at 6 px that ring read as a loading spinner.
        <Icon name="minus" size={10} strokeWidth={3} className="shrink-0" aria-hidden />
      ) : (
        <StatusDot
          state={state}
          size="xs"
          pulse={pulse}
          className={state === 'stopped' ? 'border-current' : state === 'error' ? undefined : 'bg-current'}
        />
      )}
      {/* The word changes in place with the state (fade + 4px rise) instead of snapping. */}
      <span key={state} className="m-swap">
        {children}
      </span>
    </span>
  );
}

/* -------------------------------------------------------------- Callout */

export type CalloutTone = 'danger' | 'warning' | 'info' | 'success';

const CALLOUT_TONES: Record<CalloutTone, { box: string; icon: string; name: IconName }> = {
  danger: { box: 'border-danger/30 bg-danger/5', icon: 'text-danger', name: 'levelError' },
  warning: { box: 'border-warning/40 bg-warning/5', icon: 'text-warning', name: 'levelWarning' },
  info: { box: 'border-primary/30 bg-primary/5', icon: 'text-primary', name: 'levelInfo' },
  success: { box: 'border-success/30 bg-success/5', icon: 'text-success', name: 'check' },
};

/**
 * The one in-page banner (error, warning, note, success). The tone shows in the
 * border, tint and icon; the text stays in the readable foreground colours so
 * it passes WCAG AA in both themes. `actions` sit at the end of the row;
 * `onDismiss` adds the close button.
 */
export function Callout({
  tone,
  title,
  icon = true,
  actions,
  onDismiss,
  dismissLabel,
  role,
  flush = false,
  className,
  children,
}: {
  tone: CalloutTone;
  title?: ReactNode;
  /** false hides the tone icon. */
  icon?: boolean;
  actions?: ReactNode;
  onDismiss?: () => void;
  dismissLabel?: string;
  role?: 'alert' | 'status';
  /** A strip across the bottom of a panel (top border only, no corners), e.g. a failure footer. */
  flush?: boolean;
  className?: string;
  children?: ReactNode;
}) {
  const t = CALLOUT_TONES[tone];
  return (
    <div
      role={role}
      className={cn(
        'flex items-start gap-3 px-4 py-3 text-sm',
        t.box,
        flush ? 'flex-wrap border-t' : 'rounded-lg border',
        className,
      )}
    >
      {icon && <Icon name={t.name} size={16} className={cn('mt-0.5 shrink-0', t.icon)} aria-hidden />}
      {/* A strip wraps its buttons under the text rather than squeezing it into a column. */}
      <div className={cn('flex min-w-0 flex-col gap-1.5', flush ? 'flex-[1_1_16rem]' : 'flex-1')}>
        {title && <p className="font-semibold text-foreground">{title}</p>}
        {children && <div className="min-w-0 text-text-secondary [overflow-wrap:anywhere]">{children}</div>}
      </div>
      {actions && <div className="flex shrink-0 flex-wrap items-center gap-2">{actions}</div>}
      {onDismiss && (
        <IconButton size="sm" className="-me-1 -mt-1 shrink-0" label={dismissLabel ?? 'Dismiss'} onClick={onDismiss}>
          <Icon name="dismiss" size={14} />
        </IconButton>
      )}
    </div>
  );
}

/* ---------------------------------------------------------- SearchInput */

/**
 * The one search/filter box: magnifier at the start, `type="search"`, toolbar
 * height. Size the box with `wrapperClassName` (width lives on the wrapper so
 * the icon stays inside); everything else goes to the Input.
 */
export function SearchInput({
  wrapperClassName,
  className,
  controlSize = 'sm',
  type = 'search',
  ...rest
}: InputHTMLAttributes<HTMLInputElement> & {
  ref?: Ref<HTMLInputElement>;
  controlSize?: ControlSize;
  wrapperClassName?: string;
}) {
  // The wrapper is the frame (`field field-within`, globals.css) at an even height; the input
  // inside is bare and transparent, so the focus edge and glow come from one shape.
  return (
    <div
      className={cn(
        'field field-within flex min-w-0 items-center rounded-md bg-background/60',
        controlSize === 'sm' ? 'h-8' : 'h-9',
        rest.disabled && 'cursor-not-allowed opacity-50',
        wrapperClassName,
      )}
    >
      <Icon name="search" size={14} className="pointer-events-none ms-2.5 shrink-0 text-text-muted" aria-hidden />
      <input
        type={type}
        className={cn(
          'field-bare h-full w-full min-w-0 ps-2 pe-3 text-sm text-foreground placeholder:text-text-muted disabled:cursor-not-allowed',
          className,
        )}
        {...rest}
      />
    </div>
  );
}

/**
 * Height that glides open and shut (grid rows 0fr <-> 1fr, which also works where `height: auto`
 * can't be animated). The content mounts on open and unmounts after the close has played, so a
 * closed section costs nothing; while closed it is inert. Already open on first render: no
 * animation. Reduced motion / Reduce visual effects: instant (the global rules flatten it).
 */
export function Collapse({ open, children, className }: { open: boolean; children: ReactNode; className?: string }) {
  const [mounted, setMounted] = useState(open);
  const [shown, setShown] = useState(open);
  useEffect(() => {
    if (open) {
      setMounted(true);
      // Two frames: the 0fr state has to be laid out once before 1fr, or nothing animates.
      let second = 0;
      const first = requestAnimationFrame(() => {
        second = requestAnimationFrame(() => setShown(true));
      });
      return () => {
        cancelAnimationFrame(first);
        cancelAnimationFrame(second);
      };
    }
    setShown(false);
    // transitionend never comes with transitions switched off: unmount anyway.
    const t = setTimeout(() => setMounted(false), 400);
    return () => clearTimeout(t);
  }, [open]);
  return (
    <div
      inert={!open}
      className={cn(
        'grid transition-[grid-template-rows,opacity] duration-300 ease-[cubic-bezier(0.16,1,0.3,1)]',
        shown ? 'grid-rows-[1fr] opacity-100' : 'grid-rows-[0fr] opacity-0',
        className,
      )}
      onTransitionEnd={(e) => {
        if (e.target === e.currentTarget && !open) setMounted(false);
      }}
    >
      <div className="min-h-0 overflow-hidden">{mounted && children}</div>
    </div>
  );
}
