import { describe, expect, it } from 'vitest';
import { applyToastDetail } from '../toast';

describe('pending toast progress line', () => {
  const list = [
    { id: 1, tone: 'pending', detail: undefined as string | undefined },
    { id: 2, tone: 'ok', detail: undefined as string | undefined },
  ];

  it('shows the latest line on the pending toast only', () => {
    const a = applyToastDetail(list, 1, 'Downloading… 21.1 MB / 35.5 MB');
    expect(a[0]?.detail).toBe('Downloading… 21.1 MB / 35.5 MB');
    expect(applyToastDetail(a, 1, 'Downloading… 30.0 MB / 35.5 MB')[0]?.detail).toBe('Downloading… 30.0 MB / 35.5 MB');
    expect(applyToastDetail(list, 2, 'late line')).toBe(list);
  });

  it('keeps the same array when the line did not change or the toast is gone', () => {
    const a = applyToastDetail(list, 1, 'x');
    expect(applyToastDetail(a, 1, 'x')).toBe(a);
    expect(applyToastDetail(list, 9, 'x')).toBe(list);
  });
});
