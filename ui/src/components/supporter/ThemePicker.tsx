import { useId, useState, type ReactElement } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { cn } from '@/lib/utils';
import { useTheme } from '@/lib/theme';
import { SUPPORTER_THEMES, THEME_SKINS, THEME_SWATCHES, type Swatch, type SupporterThemeId } from '@/lib/supporter';

// Sidebar rows of the mock window: [y, text width]. The first is the selected page.
const NAV: Array<[number, number]> = [
  [20, 16],
  [29, 13],
  [38, 18],
  [47, 12],
  [56, 15],
];
// Service rows of the mock list: [y, name width, second-hue tag?].
const ROWS: Array<[number, number, boolean]> = [
  [70, 22, true],
  [79, 16, false],
  [88, 26, false],
];
const SPARK = 'M106 51 L112 48 L118 49.5 L124 45 L130 46.5 L136 42 L142 43.5 L148 39';
// The five-bar chart in the first stat card (one bar per chart colour): [x, height].
const BARS: Array<[number, number]> = [
  [66, 9],
  [71, 13],
  [76, 7],
  [81, 15],
  [86, 11],
];

/** SVG ids must be unique per drawing (several windows share a page). */
function useSvgId(): string {
  return `ek${useId().replace(/[^a-zA-Z0-9]/g, '')}`;
}

/**
 * The skin's signature light (styles/supporter-themes.css .app-shell layers), drawn into the
 * 160×100 window: a city glow, gold corners, aurora ribbons, a dot grid, dusk, a canopy. Plus the
 * film grain for the warm themes.
 */
function SkinLight({ id, s, uid }: { id: SupporterThemeId; s: Swatch; uid: string }) {
  const skin = THEME_SKINS[id];
  const g = (key: string, cx: number, cy: number, rx: number, ry: number, color: string) => (
    <radialGradient key={key} id={`${uid}${key}`} gradientUnits="userSpaceOnUse" cx={cx} cy={cy} r={rx} gradientTransform={`translate(${cx} ${cy}) scale(1 ${ry / rx}) translate(${-cx} ${-cy})`}>
      <stop offset="0" stopColor={color} />
      <stop offset="0.7" stopColor={color} stopOpacity="0" />
    </radialGradient>
  );
  let grads: ReactElement[] = [];
  switch (skin.light) {
    case 'glow':
      grads = [g('a', 80, -25, 190, 70, s.washA), g('b', 160, 0, 88, 45, s.washB)];
      break;
    case 'corners':
      grads = [g('a', 0, 0, 136, 60, s.washA), g('b', 160, 100, 120, 65, s.washB)];
      break;
    case 'ribbons':
      grads = [g('a', 29, -4, 88, 38, s.washA), g('b', 115, -8, 96, 44, s.washB), g('c', 72, 0, 64, 30, s.washA)];
      break;
    case 'canopy':
      grads = [g('a', 0, 0, 128, 60, s.washA), g('b', 160, 100, 112, 60, s.washB)];
      break;
    case 'dusk':
      grads = [g('b', 160, 0, 112, 55, s.washB)];
      break;
    default:
      break;
  }
  return (
    <>
      <defs>
        {grads}
        {skin.light === 'dusk' && (
          <linearGradient id={`${uid}d`} x1="0" y1="0" x2="0" y2="1">
            <stop offset="0.35" stopColor={s.washA} stopOpacity="0" />
            <stop offset="1" stopColor={s.washA} />
          </linearGradient>
        )}
        {skin.light === 'dots' && (
          <pattern id={`${uid}p`} width="4.5" height="4.5" patternUnits="userSpaceOnUse">
            <circle cx="0.4" cy="0.4" r="0.35" fill={s.washA} />
          </pattern>
        )}
        {skin.grain && (
          <filter id={`${uid}n`} x="0" y="0" width="100%" height="100%">
            <feTurbulence type="fractalNoise" baseFrequency="1.6" numOctaves="2" stitchTiles="stitch" />
            <feColorMatrix values="0 0 0 0 .5 0 0 0 0 .5 0 0 0 0 .5 0 0 0 .16 0" />
          </filter>
        )}
      </defs>
      {grads.map((el) => (
        <rect key={el.key} width="160" height="100" fill={`url(#${uid}${el.key})`} />
      ))}
      {skin.light === 'dusk' && <rect width="160" height="100" fill={`url(#${uid}d)`} />}
      {skin.light === 'dots' && <rect width="160" height="100" fill={`url(#${uid}p)`} />}
      {skin.grain && <rect width="160" height="100" filter={`url(#${uid}n)`} />}
    </>
  );
}

/**
 * A small EnvKit window in one theme and mode, drawn from that theme's real tokens (THEME_SWATCHES)
 * and skin (THEME_SKINS): its signature light, the title bar with the mark, the sidebar with the
 * selected page, the page title (its heading weight) and a primary "New site" button, two stat
 * cards (a bar chart in the chart palette, a line in the primary) and a service list with running
 * dots in the theme's own status green and a tag in the second hue. Corners follow the theme's
 * radius. Pure SVG, so it stays sharp at every size.
 */
export function ThemeWindow({ id, s, dark = false, className }: { id: SupporterThemeId; s: Swatch; dark?: boolean; className?: string }) {
  const uid = useSvgId();
  const skin = THEME_SKINS[id];
  const r = skin.radius * 0.25; // px → the drawing's scale
  const run = s.run;
  const headH = skin.headingWeight >= 700 ? 3.6 : skin.headingWeight <= 500 ? 2.5 : 3;
  return (
    <svg
      viewBox="0 0 160 100"
      preserveAspectRatio="xMidYMid slice"
      aria-hidden
      focusable="false"
      className={cn('block', className)}
      style={{ direction: 'ltr' }}
      data-dark={dark ? '' : undefined}
    >
      <rect width="160" height="100" fill={s.bg} />
      <SkinLight id={id} s={s} uid={uid} />
      {/* Title bar */}
      <circle cx="6.5" cy="6" r="1.6" fill="#ff5f57" />
      <circle cx="11.5" cy="6" r="1.6" fill="#febc2e" />
      <circle cx="16.5" cy="6" r="1.6" fill="#28c840" />
      <g transform="translate(23 3.6)">
        <rect width="4.5" height="1.3" rx="0.4" fill={s.text} />
        <rect y="2" width="3.4" height="1.3" rx="0.4" fill={s.text} />
        <rect y="4" width="4.5" height="1.3" rx="0.4" fill={s.text} />
        <path d="M7.6 0.4 5.6 2.65l2 2.25" fill="none" stroke={s.accent} strokeWidth="1.3" strokeLinecap="round" strokeLinejoin="round" />
      </g>
      <rect x="34" y="5.3" width="10" height="1.4" rx="0.7" fill={s.text} opacity="0.7" />
      <rect y="11.5" width="160" height="0.5" fill={s.border} />
      {/* Sidebar */}
      <rect x="38" y="12" width="0.5" height="88" fill={s.border} />
      {NAV.map(([y, w], i) => (
        <g key={y}>
          {i === 0 && <rect x="3" y={y - 3.2} width="32" height="7.4" rx={Math.min(r, 3)} fill={s.card} stroke={s.border} strokeWidth="0.4" />}
          <rect x="7" y={y - 1.3} width="3.2" height="3.2" rx="0.8" fill={i === 0 ? s.accent : s.line} opacity={i === 0 ? 1 : 0.55} />
          <rect x="13" y={y - 0.2} width={w} height="1.6" rx="0.8" fill={i === 0 ? s.text : s.line} opacity={i === 0 ? 0.9 : 0.55} />
        </g>
      ))}
      <rect x="3" y="92" width="32" height="0.5" fill={s.border} />
      <rect x="7" y="94.8" width="14" height="1.6" rx="0.8" fill={s.line} opacity="0.55" />
      {/* Page header */}
      <rect x="45" y={19 - headH / 2} width="26" height={headH} rx={headH / 2} fill={s.text} />
      <rect x="74" y="17.3" width="14" height="3.4" rx="1.7" fill={run} opacity="0.18" />
      <circle cx="77" cy="19" r="0.9" fill={run} />
      <rect x="133" y="15" width="21" height="8" rx={Math.min(r, 4)} fill={s.accent} />
      <rect x="138" y="18.3" width="11" height="1.4" rx="0.7" fill={s.onAccent} />
      {/* Stat cards: the chart palette, then a line in the primary */}
      <rect x="45" y="28" width="52" height="27" rx={r} fill={s.card} stroke={s.border} strokeWidth="0.5" />
      <rect x="49" y="32" width="14" height="1.4" rx="0.7" fill={s.line} />
      <rect x="49" y="37" width="10" height="4" rx="1" fill={s.text} />
      {BARS.map(([x, h], i) => (
        <rect key={x} x={x} y={51 - h} width="3.4" height={h} rx="0.8" fill={s.chart[i]} />
      ))}
      <rect x="49" y="46" width="12" height="1.4" rx="0.7" fill={s.line} opacity="0.5" />
      <rect x="102" y="28" width="52" height="27" rx={r} fill={s.card} stroke={s.border} strokeWidth="0.5" />
      <rect x="106" y="32" width="18" height="1.4" rx="0.7" fill={s.line} />
      <path d={`${SPARK} L148 52.5 L106 52.5 Z`} fill={s.accent} opacity="0.14" />
      <path d={SPARK} fill="none" stroke={s.accent} strokeWidth="1" strokeLinecap="round" strokeLinejoin="round" />
      {/* Service list */}
      <rect x="45" y="60" width="109" height="35" rx={r} fill={s.card} stroke={s.border} strokeWidth="0.5" />
      {ROWS.map(([y, w, tag], i) => (
        <g key={y}>
          {i > 0 && <rect x="45" y={y - 4.5} width="109" height="0.4" fill={s.border} />}
          <rect x="49" y={y - 1} width="3" height="3" rx="0.7" fill={s.line} opacity="0.6" />
          <rect x="55" y={y - 0.3} width={w} height="1.6" rx="0.8" fill={s.text} opacity="0.85" />
          {tag && <rect x={58 + w} y={y - 1.4} width="12" height="3.8" rx="1.9" fill="none" stroke={s.second} strokeWidth="0.5" />}
          {tag && <rect x={61 + w} y={y - 0.1} width="6" height="1.2" rx="0.6" fill={s.second} />}
          <rect x="133" y={y - 1.6} width="17" height="4.2" rx="2.1" fill={run} opacity="0.16" />
          <circle cx="136.5" cy={y + 0.5} r="0.9" fill={run} />
          <rect x="139" y={y - 0.1} width="8" height="1.2" rx="0.6" fill={run} />
        </g>
      ))}
    </svg>
  );
}

const MONO_FONT = 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace';

/**
 * A few lines of an SSH session in the theme's terminal palette (--term-*): a prompt, a dev server
 * starting, a warning and an error, then the 8 ANSI colours as a strip. Text is mock, never real
 * output.
 */
export function ThemeTerminal({ s, className }: { s: Swatch; className?: string }) {
  const a = s.term.ansi;
  const line = (y: number, parts: Array<[string, string]>) => (
    <text y={y} x="5" fontFamily={MONO_FONT} fontSize="5" xmlSpace="preserve">
      {parts.map(([text, fill], i) => (
        <tspan key={i} fill={fill}>
          {text}
        </tspan>
      ))}
    </text>
  );
  return (
    <svg viewBox="0 0 160 52" aria-hidden focusable="false" className={cn('block', className)} style={{ direction: 'ltr' }}>
      <rect width="160" height="52" fill={s.term.bg} />
      {line(9, [['~/sites/shop', a[4]], [' main', a[5]], [' $ ', s.term.fg], ['php artisan serve', s.term.fg]])}
      {line(17, [[' INFO ', a[2]], [' Server running on ', s.term.fg], ['http://shop.test', a[6]]])}
      {line(25, [[' WARN ', a[3]], [' 2 queued jobs retried', s.term.fg]])}
      {line(33, [[' FAIL ', a[1]], [' SQLSTATE[HY000] 2002', s.term.fg]])}
      {line(41, [['~/sites/shop', a[4]], [' $ ', s.term.fg]])}
      <rect x="50" y="37" width="2.6" height="5" fill={s.accent} />
      {a.map((c, i) => (
        <rect key={i} x={5 + i * 19} y="46" width="17" height="2.4" rx="1.2" fill={c} />
      ))}
    </svg>
  );
}

/**
 * The themes as small EnvKit windows in the current mode (light or dark), names under.
 * Unlocked: a radio group that applies on click. Locked: every tile is a preview button (hover,
 * focus or click) feeding a larger preview below, the theme in light AND dark with its terminal,
 * its one-line note and how it unlocks. The preview is drawn, never applied: a locked install
 * keeps the default theme (html[data-supporter-theme] is not touched here).
 */
export function ThemePicker({
  value,
  locked,
  onPick,
}: {
  value: SupporterThemeId;
  locked: boolean;
  onPick?: (id: SupporterThemeId) => void;
}) {
  const { t } = useTranslation();
  const { theme: mode } = useTheme();
  const dark = mode === 'dark';
  const [preview, setPreview] = useState<SupporterThemeId>(SUPPORTER_THEMES.find((id) => id !== 'default') ?? 'default');
  const previewId = useId();
  return (
    <div className="space-y-3">
      <div
        role={locked ? 'group' : 'radiogroup'}
        aria-label={t('supporter.themesHeading')}
        className="grid grid-cols-[repeat(auto-fill,minmax(8.75rem,1fr))] gap-3"
      >
        {SUPPORTER_THEMES.map((id) => {
          const sw = THEME_SWATCHES[id];
          const lockedTile = locked && id !== 'default';
          const selected = locked ? preview === id : value === id;
          const name = t(`supporter.theme.${id}`);
          return (
            <button
              key={id}
              type="button"
              {...(locked
                ? {
                    'aria-pressed': selected,
                    'aria-controls': previewId,
                    'aria-label': lockedTile ? `${name} (${t('supporter.locked')})` : name,
                    'data-supporter-theme-preview': id,
                    onClick: () => setPreview(id),
                    onPointerEnter: () => setPreview(id),
                    onFocus: () => setPreview(id),
                  }
                : {
                    role: 'radio',
                    'aria-checked': selected,
                    'aria-label': name,
                    'data-supporter-theme-option': id,
                    onClick: () => onPick?.(id),
                  })}
              className="group rounded-xl p-0.5 text-start focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
            >
              <span
                className={cn(
                  'block aspect-[160/100] w-full overflow-hidden rounded-lg border border-border shadow-sm transition-[box-shadow,border-color] duration-150',
                  selected ? 'ring-2 ring-primary ring-offset-2 ring-offset-background' : 'group-hover:border-text-muted',
                )}
              >
                <ThemeWindow id={id} s={dark ? sw.dark : sw.light} dark={dark} className="h-full w-full" />
              </span>
              <span
                className={cn(
                  'mt-1.5 flex items-center justify-center gap-1 text-xs',
                  selected ? 'font-medium text-foreground' : 'text-text-secondary',
                )}
              >
                {selected && !locked && <Icon name="check" size={12} />}
                {lockedTile && <Icon name="lock" size={11} className="text-text-muted" />}
                {name}
              </span>
            </button>
          );
        })}
      </div>
      {locked && <ThemePreview id={preview} domId={previewId} />}
    </div>
  );
}

/**
 * One theme large: the window in light and dark, its SSH terminal in both, its name and note and,
 * for a supporter theme, how it unlocks (unless `unlockNote` is off: the support dialog says so
 * itself).
 */
export function ThemePreview({ id, domId, unlockNote = true }: { id: SupporterThemeId; domId?: string; unlockNote?: boolean }) {
  const { t } = useTranslation();
  const sw = THEME_SWATCHES[id];
  const frame = 'block overflow-hidden rounded-lg border border-border shadow-sm';
  return (
    <div id={domId} className="rounded-xl border border-border bg-surface/40 p-3" data-supporter-theme-large={id}>
      <div className="grid grid-cols-2 gap-3">
        <span className={cn(frame, 'aspect-[160/100]')}>
          <ThemeWindow id={id} s={sw.light} className="h-full w-full" />
        </span>
        <span className={cn(frame, 'aspect-[160/100]')}>
          <ThemeWindow id={id} s={sw.dark} dark className="h-full w-full" />
        </span>
        <span className={cn(frame, 'aspect-[160/52]')}>
          <ThemeTerminal s={sw.light} className="h-full w-full" />
        </span>
        <span className={cn(frame, 'aspect-[160/52]')}>
          <ThemeTerminal s={sw.dark} className="h-full w-full" />
        </span>
      </div>
      <div className="mt-3 flex flex-wrap items-baseline gap-x-2 gap-y-0.5" aria-live="polite">
        <span className="text-sm font-medium text-foreground">{t(`supporter.theme.${id}`)}</span>
        <span className="text-sm text-text-secondary">{t(`supporter.themeNote.${id}`)}</span>
      </div>
      {unlockNote && id !== 'default' && (
        <p className="mt-1 flex items-center gap-1.5 text-xs text-text-muted">
          <Icon name="lock" size={12} />
          {t('supporter.previewLocked')}
        </p>
      )}
    </div>
  );
}
