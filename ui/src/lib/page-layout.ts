/**
 * Sections whose page is exactly the viewport tall and scrolls inside its own
 * panes (the log viewer, the dump stream, the inbox). They need a definite
 * height to resolve their `h-full`. `servers` is the SSH section (terminal + file panel), `files` the two-pane file manager.
 */
const FILL_SECTIONS: ReadonlySet<string> = new Set(['logs', 'dumps', 'mailpit', 'servers', 'files']);

/**
 * Class for the per-section page wrapper inside the scrolling `<main>`. Every
 * other page must grow with its content: a fixed-height wrapper lets a long
 * page overflow it, and a scroll container only adds its bottom padding after
 * its children's boxes — so the last card sat flush with the window edge (#146).
 */
export function pageWrapperClass(section: string, animate = true): string {
  const fill = FILL_SECTIONS.has(section);
  if (!animate) return fill ? 'h-full' : '';
  return fill ? 'page-in h-full' : 'page-in';
}

/**
 * A section switch this soon after the previous one skips the entrance. Someone
 * moving fast through the sidebar is scanning, not arriving; replaying a 180 ms
 * fade-and-rise on every hop made fast moves feel laggy (perf-nav plan, Linux:
 * with the entrance off, a round of 12 quick switches took 2.8 s instead of
 * 4.5 s and frames over 33 ms per switch fell from 2.4 to 1.4).
 */
export const QUICK_SWITCH_MS = 400;

export function animateSectionEntrance(now: number, previousSwitch: number | null): boolean {
  return previousSwitch === null || now - previousSwitch >= QUICK_SWITCH_MS;
}
