import { describe, expect, it } from 'vitest';
import { hoverText, isCutOff, updateTitle } from '../truncated-title';

// envkit-releases #223: menu items, site/service names and tabs ended in "…" with Russian
// strings and there was no way to read the rest.

/** Just enough of an HTMLElement for updateTitle. */
function fakeEl(text: string, scrollWidth: number, clientWidth: number, parent: object | null = null) {
  const attrs = new Map<string, string>();
  const el = {
    textContent: text,
    scrollWidth,
    clientWidth,
    scrollHeight: 20,
    clientHeight: 20,
    dataset: {} as Record<string, string | undefined>,
    parentElement: parent as unknown,
    getAttribute: (k: string) => attrs.get(k) ?? null,
    setAttribute: (k: string, v: string) => void attrs.set(k, v),
    removeAttribute: (k: string) => void attrs.delete(k),
  };
  return el;
}

describe('truncated titles', () => {
  it('sees cut-off text, across or down (line clamp)', () => {
    expect(isCutOff({ scrollWidth: 240, clientWidth: 180, scrollHeight: 20, clientHeight: 20, textContent: '' })).toBe(true);
    expect(isCutOff({ scrollWidth: 181, clientWidth: 180, scrollHeight: 20, clientHeight: 20, textContent: '' })).toBe(false);
    expect(isCutOff({ scrollWidth: 100, clientWidth: 100, scrollHeight: 60, clientHeight: 40, textContent: '' })).toBe(true);
  });

  it('gives the text on one line, capped', () => {
    const m = { scrollWidth: 0, clientWidth: 0, scrollHeight: 0, clientHeight: 0 };
    expect(hoverText({ ...m, textContent: '  Включить\n  автоперезагрузку ' })).toBe('Включить автоперезагрузку');
    expect(hoverText({ ...m, textContent: '   ' })).toBeNull();
    expect(hoverText({ ...m, textContent: 'x'.repeat(900) })).toHaveLength(500);
  });

  it('adds the full text as a title while the text is cut, and takes it off again', () => {
    const el = fakeEl('Показать в Проводнике', 240, 160);
    updateTitle(el as unknown as HTMLElement);
    expect(el.getAttribute('title')).toBe('Показать в Проводнике');
    el.clientWidth = 400; // the window got wider
    updateTitle(el as unknown as HTMLElement);
    expect(el.getAttribute('title')).toBeNull();
  });

  it("never replaces a title the app set (on the element or a parent)", () => {
    const own = fakeEl('Start all', 240, 160);
    own.setAttribute('title', 'Start every installed & enabled service');
    updateTitle(own as unknown as HTMLElement);
    expect(own.getAttribute('title')).toBe('Start every installed & enabled service');

    const button = fakeEl('', 0, 0);
    button.setAttribute('title', 'Open in Explorer');
    const label = fakeEl('Показать в Проводнике', 240, 160, button);
    updateTitle(label as unknown as HTMLElement);
    expect(label.getAttribute('title')).toBeNull();
  });
});
