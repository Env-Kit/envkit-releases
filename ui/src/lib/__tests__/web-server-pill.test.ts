import { describe, expect, it } from 'vitest';
import { pillLabelClasses, pillLabelledWidth } from '../web-server-pill';

/**
 * With Nginx, Apache, Caddy and FrankenPHP all
 * installed, the Dashboard's web-server pill overflowed the sites card and the
 * labels overlapped ("Ngin", "Apach", "CaddyFrankenPHP"). Labels now show only
 * when the switch's container fits every equal-width labelled segment.
 */
// The sites card is w-60 (240px) with px-4 on each side at desktop widths.
const CARD_PX = 240 - 32;
const labelledInCard = (ids: string[]) => pillLabelClasses(ids).minRem * 16 <= CARD_PX;

describe('pillLabelClasses', () => {
  it('keeps Nginx + Apache labelled in the dashboard card', () => {
    expect(labelledInCard(['nginx', 'apache'])).toBe(true);
  });

  it('collapses a pair with FrankenPHP to icons in the card', () => {
    expect(labelledInCard(['caddy', 'frankenphp'])).toBe(false);
  });

  it.each([
    [['nginx', 'apache', 'caddy']],
    [['nginx', 'apache', 'caddy', 'frankenphp']],
  ])('collapses three or more servers to icons in the card (%j)', (ids) => {
    expect(labelledInCard(ids)).toBe(false);
  });

  it.each([
    [['nginx', 'apache']],
    [['caddy', 'frankenphp']],
    [['nginx', 'apache', 'caddy', 'frankenphp']],
  ])('never shows labels before they fit (%j)', (ids) => {
    expect(pillLabelClasses(ids).minRem * 16).toBeGreaterThanOrEqual(pillLabelledWidth(ids));
  });

  it('switches the segment labels and the active-name caption at the same width', () => {
    const { minRem, label, activeName } = pillLabelClasses(['nginx', 'caddy', 'frankenphp']);
    expect(label).toBe(`sr-only @min-[${minRem}rem]/ws:not-sr-only`);
    expect(activeName).toBe(`@min-[${minRem}rem]/ws:hidden`);
  });
});
