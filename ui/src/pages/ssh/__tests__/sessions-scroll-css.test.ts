import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

// "When I have many server sessions, I can't scroll down to see the
// remaining servers." .ssh-home had only an implicit auto row, which grew to the list's full height, so
// .ssh-main (overflow-y: auto) never overflowed and the sessions past the window were clipped.
const css = readFileSync(resolve(__dirname, '../../../styles/ssh.css'), 'utf8').replace(/\r\n/g, '\n');
/** The body of the top-level rule for `selector` (a line that starts with it), or '' when there is none. */
const rule = (selector: string): string => {
  const start = css.indexOf(`\n${selector} {`);
  if (start < 0) return '';
  const open = css.indexOf('{', start);
  return css.slice(open + 1, css.indexOf('}', open));
};

describe('Servers → Sessions home scrolls with many sessions', () => {
  it('bounds the home grid row so its columns scroll inside it', () => {
    expect(rule('.ssh-home')).toMatch(/grid-template-rows:\s*minmax\(0,\s*1fr\)/);
  });

  it('keeps the list and the groups rail as the scroll containers', () => {
    expect(rule('.ssh-main')).toMatch(/overflow-y:\s*auto/);
    expect(rule('.ssh-groups')).toMatch(/overflow-y:\s*auto/);
  });

  // 1.0.12-test.1 (26 sessions, macOS and Windows): .ssh-list is a flex item of .ssh-main (a column)
  // with overflow: hidden, so its automatic minimum height is 0 and it shrank to the room left,
  // clipping the rows; .ssh-main then had nothing to scroll. Checked in Chromium and WebKit with
  // 5, 26 and 60 sessions, flat and grouped: the last row scrolls into view only with this.
  it('keeps the session list at its full height so .ssh-main overflows and scrolls', () => {
    expect(rule('.ssh-main')).toMatch(/flex-direction:\s*column/);
    expect(rule('.ssh-list')).toMatch(/overflow:\s*hidden/);
    expect(rule('.ssh-list')).toMatch(/(?:^|;|\s)flex:\s*none|flex-shrink:\s*0/);
  });
});
