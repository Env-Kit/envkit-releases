import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';
import { newestFirst, pauseControl } from '../stream-view';

const read = (rel: string) => fs.readFileSync(path.join(__dirname, '..', '..', rel), 'utf8');

describe('stream-view (#161: Dumps page and Site → Debug match)', () => {
  it('shows the newest event first without mutating the input', () => {
    const arrived = [{ id: 1 }, { id: 2 }, { id: 3 }];
    expect(newestFirst(arrived).map((e) => e.id)).toEqual([3, 2, 1]);
    expect(arrived.map((e) => e.id)).toEqual([1, 2, 3]);
  });

  it('uses a pause icon while live and play while paused', () => {
    expect(pauseControl(false)).toEqual({ icon: 'pause', action: 'pause' });
    expect(pauseControl(true)).toEqual({ icon: 'play', action: 'resume' });
  });

  it.each(['pages/Dumps.tsx', 'pages/site-detail/DebugSection.tsx'])('%s orders and pauses through the shared helper', (file) => {
    const src = read(file);
    expect(src).toContain('newestFirst(events)');
    expect(src).toContain('pauseControl(paused).icon');
    expect(src).not.toMatch(/paused \? 'play' : '(stop|pause)'/);
  });
});
