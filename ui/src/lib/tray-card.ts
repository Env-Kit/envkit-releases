/**
 * The tray popover card's corner class. Below Windows 11 nothing rounds the popover window, which
 * is opaque with the theme's background, so a rounded card left that background in the four
 * corners (envkit-releases #235: black corners on Windows 10). The shell then sets
 * `window.__envkitSquarePopover` (desktop/src/popover.rs) and the card is drawn square.
 */
export function trayCardCorners(win: { __envkitSquarePopover?: unknown } = window as never): string {
  return win.__envkitSquarePopover === true ? 'rounded-none' : 'rounded-2xl';
}

/**
 * The page's #root is clipped to a 10px rounded rectangle (globals.css, for Linux's transparent
 * window). The main window squares it with `html.platform-win`, set by the title bar, which the
 * popover doesn't have: #root still cut the square card's corners and the window showed black
 * there (envkit-releases #235 again on 1.0.1). Where the card is square, #root is square too.
 */
export function applySquarePopoverRoot(
  root: { classList: { toggle(token: string, force?: boolean): boolean } } = document.documentElement,
  win: { __envkitSquarePopover?: unknown } = window as never,
): void {
  root.classList.toggle('square-popover', trayCardCorners(win) === 'rounded-none');
}

/**
 * A tray text button that keeps its whole label readable. The popover is a fixed 340 px, and the
 * shared Button never shrinks and never wraps, so a longer translation pushed "Stop all" out of the
 * services card and "Quit" past the footer's edge (envkit-releases #237). Cutting the label with an
 * ellipsis made it worse ("Останови…", "В…"): the button sizes to its label, a pair that doesn't fit
 * side by side wraps to a second row, and a label wider than the whole row wraps onto a second line.
 */
export const TRAY_TEXT_BUTTON = 'h-auto min-h-7 min-w-fit py-1';
export const TRAY_TEXT_LABEL = 'whitespace-normal break-words text-center leading-tight';
/** The Start all / Stop all row: share the width, and stack when the two labels don't fit. */
export const TRAY_PAIR_ROW = 'flex flex-wrap gap-2';
export const TRAY_PAIR_BUTTON = 'flex-auto';
/** A tile's small heading wraps instead of ending in "…" ("PHP по умолчан…"). */
export const TRAY_TILE_TITLE = 'break-words text-xs leading-tight text-text-muted';
