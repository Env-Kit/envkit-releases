/**
 * Layout of the Dashboard's compact web-server switch (the segmented pill).
 *
 * The pill sits in the narrow "sites" entry card of the stack map (~208px of
 * room). Its segments are equal width (the sliding highlight is index x one
 * segment), so every segment is as wide as the widest label: with four servers
 * installed "Nginx / Apache / Caddy / FrankenPHP" needed ~450px and the labels
 * overlapped and clipped ("Ngin", "Apach", "CaddyFrankenPHP").
 *
 * The fix is a container query: the segments show their text label only when the
 * switch's own container is wide enough for every labelled segment; below that
 * they collapse to brand marks (the label stays the button's accessible name and
 * tooltip) and the active server's name is shown as text next to the pill.
 * Nginx + Apache still fit the card labelled; any set with FrankenPHP, or three
 * and more servers, collapse there and expand again when the card is full width.
 *
 * Class names must be complete literals so Tailwind's scanner emits them.
 */

/** Rendered width of each label at text-xs / font-medium, px (rounded up). */
export const LABEL_TEXT_PX: Record<string, number> = {
  nginx: 34,
  apache: 42,
  caddy: 36,
  frankenphp: 66,
};
/** Per labelled segment besides the text: px-1.5 x2 + logo disc + gap + pe-1.5, px. */
export const SEGMENT_CHROME_PX = 44;
/** The pill's border + padding, plus slack for font differences, px. */
export const PILL_CHROME_PX = 14;

export interface PillLabelClasses {
  /** Container width (rem) from which labels are shown. */
  minRem: number;
  /** On each segment's text label: hidden (screen-reader only) below the threshold. */
  label: string;
  /** On the active-name text next to the pill: shown only below the threshold. */
  activeName: string;
}

const LADDER: PillLabelClasses[] = [
  { minRem: 11, label: 'sr-only @min-[11rem]/ws:not-sr-only', activeName: '@min-[11rem]/ws:hidden' },
  { minRem: 12, label: 'sr-only @min-[12rem]/ws:not-sr-only', activeName: '@min-[12rem]/ws:hidden' },
  { minRem: 13, label: 'sr-only @min-[13rem]/ws:not-sr-only', activeName: '@min-[13rem]/ws:hidden' },
  { minRem: 14, label: 'sr-only @min-[14rem]/ws:not-sr-only', activeName: '@min-[14rem]/ws:hidden' },
  { minRem: 15, label: 'sr-only @min-[15rem]/ws:not-sr-only', activeName: '@min-[15rem]/ws:hidden' },
  { minRem: 17, label: 'sr-only @min-[17rem]/ws:not-sr-only', activeName: '@min-[17rem]/ws:hidden' },
  { minRem: 19, label: 'sr-only @min-[19rem]/ws:not-sr-only', activeName: '@min-[19rem]/ws:hidden' },
  { minRem: 22, label: 'sr-only @min-[22rem]/ws:not-sr-only', activeName: '@min-[22rem]/ws:hidden' },
  { minRem: 25, label: 'sr-only @min-[25rem]/ws:not-sr-only', activeName: '@min-[25rem]/ws:hidden' },
  { minRem: 29, label: 'sr-only @min-[29rem]/ws:not-sr-only', activeName: '@min-[29rem]/ws:hidden' },
];

/** Width (px) the pill needs to show every label for these server ids. */
export function pillLabelledWidth(ids: readonly string[]): number {
  const widest = Math.max(0, ...ids.map((id) => LABEL_TEXT_PX[id] ?? LABEL_TEXT_PX.frankenphp));
  return ids.length * (SEGMENT_CHROME_PX + widest) + PILL_CHROME_PX;
}

/** Classes for a pill over these server ids: the smallest ladder step that fits the labels. */
export function pillLabelClasses(ids: readonly string[]): PillLabelClasses {
  const need = pillLabelledWidth(ids);
  return LADDER.find((step) => step.minRem * 16 >= need) ?? LADDER[LADDER.length - 1];
}
