/**
 * Full text on hover for any text the layout cuts off (envkit-releases #223: site/service names,
 * menu items, tabs and dropdown options ended in "…" with longer translations, e.g. Russian, and
 * there was no way to read the rest). One delegated listener covers every `truncate` /
 * `text-ellipsis` / `line-clamp-*` element: when the pointer enters one whose text does not fit,
 * it gets a `title` with its text; when it fits again, the title it got is taken off. A title the
 * component set itself (on the element or a parent) is left alone.
 */

const CUT = '.truncate, .text-ellipsis, [class*="line-clamp-"]';
const MARK = 'ekAutoTitle';
/** A tooltip is not a reader: very long text is cut here too. */
const MAX = 500;

export interface Measured {
  scrollWidth: number;
  clientWidth: number;
  scrollHeight: number;
  clientHeight: number;
  textContent: string | null;
}

/** True when the element's content is wider (or, line-clamped, taller) than its box. */
export function isCutOff(el: Measured): boolean {
  return el.scrollWidth > el.clientWidth + 1 || el.scrollHeight > el.clientHeight + 1;
}

/** The hover text for a cut-off element: its text on one line, or null when there is none. */
export function hoverText(el: Measured): string | null {
  const text = (el.textContent ?? '').replace(/\s+/g, ' ').trim();
  if (!text) return null;
  return text.length > MAX ? `${text.slice(0, MAX - 1)}…` : text;
}

/** A title the app set itself, on the element or around it (not one this module added). */
function ownTitle(el: HTMLElement): boolean {
  for (let n: HTMLElement | null = el; n; n = n.parentElement) {
    const title = n.getAttribute('title');
    if (title && n.dataset[MARK] !== '1') return true;
  }
  return false;
}

export function updateTitle(el: HTMLElement): void {
  const ours = el.dataset[MARK] === '1';
  if (!ours && ownTitle(el)) return;
  const text = isCutOff(el) ? hoverText(el) : null;
  if (text) {
    if (el.getAttribute('title') !== text) el.setAttribute('title', text);
    el.dataset[MARK] = '1';
  } else if (ours) {
    el.removeAttribute('title');
    delete el.dataset[MARK];
  }
}

/** Installs the listener on a document (the main window, the tray popover). */
export function installTruncatedTitles(doc: Document = document): () => void {
  const onOver = (e: Event) => {
    const target = e.target;
    if (!(target instanceof Element)) return;
    const el = target.closest(CUT);
    if (el instanceof HTMLElement) updateTitle(el);
  };
  doc.addEventListener('pointerover', onOver, { capture: true, passive: true });
  doc.addEventListener('focusin', onOver, { capture: true, passive: true });
  return () => {
    doc.removeEventListener('pointerover', onOver, { capture: true });
    doc.removeEventListener('focusin', onOver, { capture: true });
  };
}
