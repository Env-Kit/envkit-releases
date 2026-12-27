import { describe, expect, it } from 'vitest';
import { lineTimestampMs, splitTimestamp, timestampMs } from '../log-entry';

const local = (y: number, mo: number, d: number, h: number, mi: number, s: number, ms = 0) =>
  new Date(y, mo - 1, d, h, mi, s, ms).getTime();

describe('log timestamps (#143)', () => {
  it('reads zone-less stamps as local time', () => {
    expect(lineTimestampMs('2026/10/14 18:20:01 [error] 1#1: boom')).toBe(local(2026, 10, 14, 18, 20, 1));
    expect(lineTimestampMs('[2026-10-14 18:20:01] local.ERROR: boom')).toBe(local(2026, 10, 14, 18, 20, 1));
    expect(lineTimestampMs('1:M 14 Oct 2026 18:20:01.123 * Ready')).toBe(local(2026, 10, 14, 18, 20, 1, 123));
    expect(lineTimestampMs('[14-Oct-2026 18:20:01 Europe/Berlin] PHP Warning')).toBe(local(2026, 10, 14, 18, 20, 1));
  });

  it('honours an explicit zone', () => {
    expect(lineTimestampMs('2026-10-14T18:20:01.123456Z 0 [Note] x')).toBe(Date.UTC(2026, 9, 14, 18, 20, 1, 123.456));
    expect(lineTimestampMs('2026-10-14 18:20:01.5 UTC [12] LOG: x')).toBe(Date.UTC(2026, 9, 14, 18, 20, 1, 500));
    expect(lineTimestampMs('[14-Oct-2026 18:20:01 UTC] PHP Fatal error')).toBe(Date.UTC(2026, 9, 14, 18, 20, 1));
    expect(lineTimestampMs('2026-10-14T20:20:01+02:00 x')).toBe(Date.UTC(2026, 9, 14, 18, 20, 1));
    expect(lineTimestampMs('2026-10-14T13:20:01-0500 x')).toBe(Date.UTC(2026, 9, 14, 18, 20, 1));
  });

  it('returns null rather than inventing a time', () => {
    expect(lineTimestampMs('#0 /app/vendor/foo.php(12): bar()')).toBeNull();
    expect(lineTimestampMs('')).toBeNull();
    expect(timestampMs('2026-13-40 99:99:99')).toBeNull();
    expect(splitTimestamp('[stacktrace]')).toBeNull();
    // artisan queue:work / schedule:work indent their lines; the rest starts after the indent + stamp.
    expect(splitTimestamp('  2026-10-27 03:40:12 App\\Jobs\\SendInvoice .... RUNNING')).toEqual([
      '2026-10-27 03:40:12',
      ' App\\Jobs\\SendInvoice .... RUNNING',
    ]);
    expect(splitTimestamp('          2026-10-27 03:40:12 deeply indented')).toBeNull();
  });
});
