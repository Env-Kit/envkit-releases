import { describe, expect, it } from 'vitest';
import { placeBelow, placeBeside, tooltipMeasureKey } from '../Tooltip';

const viewport = { width: 1200, height: 800 };
const tip = { width: 80, height: 24 };

describe('placeBeside (collapsed sidebar tooltip)', () => {
  it('opens to the right of an LTR rail, centred on the row', () => {
    const anchor = { top: 100, left: 8, right: 56, height: 36 };
    expect(placeBeside(anchor, tip, viewport, false)).toEqual({ top: 106, left: 62, side: 'right' });
  });

  it('opens to the left of an RTL rail, whose icons sit at the right edge', () => {
    const anchor = { top: 100, left: 1144, right: 1192, height: 36 };
    expect(placeBeside(anchor, tip, viewport, true)).toEqual({ top: 106, left: 1058, side: 'left' });
  });

  it('flips to the other side when its own side has no room', () => {
    expect(placeBeside({ top: 100, left: 1144, right: 1192, height: 36 }, tip, viewport, false).side).toBe('left');
    expect(placeBeside({ top: 100, left: 8, right: 56, height: 36 }, tip, viewport, true).side).toBe('right');
  });

  it('stays inside the window for the last row and for the first', () => {
    const last = placeBeside({ top: 780, left: 8, right: 56, height: 36 }, tip, viewport, false);
    expect(last.top + tip.height).toBeLessThanOrEqual(viewport.height - 6);
    expect(placeBeside({ top: -10, left: 8, right: 56, height: 8 }, tip, viewport, false).top).toBe(6);
  });
});

describe('placeBelow (icon tooltip)', () => {
  it('stays inside a narrow window when its text gets wider', () => {
    // The tray's Quit button sits at the right edge of the 340 px popover.
    const anchor = { top: 400, bottom: 428, left: 306, width: 28 };
    const view = { width: 340, height: 480 };
    const narrow = placeBelow(anchor, { width: 40, height: 24 }, view);
    const wide = placeBelow(anchor, { width: 120, height: 24 }, view);
    expect(narrow.left + 40).toBeLessThanOrEqual(334);
    expect(wide.left + 120).toBeLessThanOrEqual(334);
  });
});

describe('tooltipMeasureKey', () => {
  it('changes with the text, so an open tooltip is placed again', () => {
    expect(tooltipMeasureKey('Quit')).not.toBe(tooltipMeasureKey('Beenden'));
    expect(tooltipMeasureKey(undefined)).toBe('');
  });
});
