import { describe, expect, it } from 'vitest';
import { cn } from '../utils';
import {
  TRAY_PAIR_BUTTON,
  TRAY_PAIR_ROW,
  TRAY_TEXT_BUTTON,
  TRAY_TEXT_LABEL,
  TRAY_TILE_TITLE,
} from '../tray-card';

// envkit-releases #237: "In some languages, the labels are too long and don't fit in the narrow
// system tray menu window." The first fix cut them with an ellipsis, which was no better:
// "\"Запустить…\" / \"Останови…\": the buttons no longer say what they do (start/stop all
// services?), and the second one is cut in the middle of the word." / "\"PHP по умолчан…\": the
// label is truncated even though there's room to spare." / "\"В…\": the exit button is reduced to a
// single letter followed by an ellipsis, which carries no information at all."
describe('tray labels stay readable', () => {
  // The shared Button's own classes come first, the caller's last (components/ui/primitives.tsx).
  const button = (caller: string) =>
    cn('inline-flex shrink-0 whitespace-nowrap h-8 px-3 text-xs', caller).split(' ');

  it('never cuts a label with an ellipsis', () => {
    for (const cls of [TRAY_TEXT_LABEL, TRAY_TILE_TITLE]) {
      expect(cls.split(' ')).not.toContain('truncate');
      expect(cls.split(' ')).not.toContain('text-ellipsis');
    }
  });

  it('sizes Start all / Stop all to their labels and stacks them when both do not fit', () => {
    expect(TRAY_PAIR_ROW.split(' ')).toContain('flex-wrap');
    const classes = button(cn(TRAY_PAIR_BUTTON, TRAY_TEXT_BUTTON));
    expect(classes).toContain('min-w-fit');
    expect(classes).not.toContain('min-w-0');
    // The fixed height gives way, so a label wider than the row can take a second line.
    expect(classes).toContain('h-auto');
    expect(classes).not.toContain('h-8');
  });

  it('lets a label wider than the whole row wrap instead of overflowing', () => {
    expect(TRAY_TEXT_LABEL.split(' ')).toEqual(expect.arrayContaining(['whitespace-normal', 'break-words']));
    expect(TRAY_TILE_TITLE.split(' ')).toContain('break-words');
  });
});
