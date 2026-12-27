// envkit-releases#277: "In the file browser, when the window width is reduced to a point where the
// three columns (Name, Size, Modified) no longer fit in the visible area, two horizontal scrollbars
// appear". The list's own vertical scrollbar and the wider row padding of Files were missing from the
// list's minimum width, so the list scrolled sideways inside a box that already did.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { ROW_PAD } from '@/lib/file-columns';

const css = (p: string) => readFileSync(join(__dirname, '../../..', p), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
const ssh = css('styles/ssh.css');
const files = css('styles/files.css');
const globals = css('globals.css');

/** Every declaration block of exactly this selector, joined. */
function rule(src: string, selector: string): string {
  const out: string[] = [];
  for (const m of src.matchAll(/([^{}]+)\{([^{}]*)\}/g)) if (m[1].split(',').some((s) => s.trim() === selector)) out.push(m[2]);
  return out.join(';');
}
const bar = Number(/width:\s*(\d+)px/.exec(rule(globals, '::-webkit-scrollbar'))?.[1]);

describe('"File browser: duplicate horizontal scrollbars when window is narrow"', () => {
  it('scrolls sideways in one box only', () => {
    expect(rule(ssh, '.fl')).toMatch(/overflow-x:\s*auto/);
    expect(rule(ssh, '.fl > .ssh-flist')).toMatch(/overflow-x:\s*hidden/);
  });

  it('leaves room for the vertical scrollbar, in the list and in the header above it', () => {
    expect(bar).toBeGreaterThan(0);
    const min = `min-width: calc(var(--fl-min) + var(--fl-pad, 0px) + ${bar}px)`;
    expect(rule(ssh, '.fl > .ssh-flist')).toContain(min);
    expect(rule(ssh, '.fl > .ssh-flist')).toMatch(/overflow-y:\s*scroll/);
    expect(rule(ssh, '.fl > .ssh-fhead')).toContain(min);
    expect(rule(ssh, '.fl > .ssh-fhead')).toContain(`border-inline-end: ${bar}px solid transparent`);
  });

  it('counts the row padding Files really uses', () => {
    const pad = Number(/padding:\s*0 (\d+)px/.exec(rule(files, '.fv-pane .ssh-frow'))?.[1]);
    expect(rule(files, '.fv-pane .fl')).toContain(`--fl-pad: ${2 * (pad - ROW_PAD)}px`);
  });
});
