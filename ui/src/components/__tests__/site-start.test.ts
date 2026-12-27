import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, describe, expect, it, vi } from 'vitest';

// No DOM here: the buttons' own props are what the user's click reaches.
type ButtonProps = { onClick: () => void; variant?: string; 'aria-describedby'?: string; children: ReactNode };
const buttons: ButtonProps[] = [];
const calls: unknown[][] = [];
vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (k: string, p?: object) => (p ? `${k} ${JSON.stringify(p)}` : k), i18n: { language: 'en-GB' } }) }));
vi.mock('@/components/ui/primitives', () => ({
  Button: (p: ButtonProps) => {
    buttons.push(p);
    return createElement('button', { 'aria-describedby': p['aria-describedby'] }, p.children);
  },
  StatusPill: ({ children }: { children: ReactNode }) => createElement('span', null, children),
  NewDot: () => createElement('i', null, 'new'),
}));
vi.mock('@/lib/action', () => ({ useAction: () => ({ isBusy: () => false, runAction: (a: { run: () => Promise<void> }) => a.run() }) }));
let defaultMode: string | undefined;
vi.mock('@/lib/store', () => ({ useStore: () => ({ refresh: async () => {}, config: { general: { default_serve_mode: defaultMode } } }) }));
vi.mock('@/lib/envkit', () => ({
  envkit: { sitesActions: { setDevServer: async (...a: unknown[]) => void calls.push(a), setServeMode: async (...a: unknown[]) => void calls.push(a), wake: async (...a: unknown[]) => void calls.push(a) } },
}));

const { SiteNotStartedControls, SiteStartButton } = await import('../SiteStart');
const { SiteAwakeUntil } = await import('../SiteUsagePill');

afterEach(() => {
  buttons.length = 0;
  calls.length = 0;
  defaultMode = undefined;
});

describe('Start on a project auto-park found', () => {
  it('runs the dev server', async () => {
    renderToStaticMarkup(createElement(SiteStartButton, { siteName: 'shop' }));
    buttons[0]!.onClick();
    await vi.waitFor(() => expect(calls).toEqual([['shop', { enabled: true, mode: 'dev' }]]));
  });

  it('builds it for production when that is the default, and says so', async () => {
    defaultMode = 'prod';
    const html = renderToStaticMarkup(createElement(SiteNotStartedControls, { siteName: 'shop' }));
    expect(html).toContain('sites.parked.startsProd');
    buttons[0]!.onClick();
    await vi.waitFor(() => expect(calls).toEqual([['shop', 'prod']]));
  });

  it('says what it does where it is clicked, for a screen reader too', () => {
    const html = renderToStaticMarkup(createElement(SiteNotStartedControls, { siteName: 'shop' }));
    const id = buttons[0]!['aria-describedby'];
    expect(id).toBeTruthy();
    expect(html).toMatch(new RegExp(`<p id="${id}"[^>]*>sites\\.parked\\.starts</p>`));
    // One filled button per project would be a wall of them on the Sites page.
    expect(buttons[0]!.variant).not.toBe('primary');
  });

  it('is marked as new on one card, until Start is used', () => {
    const used = vi.fn();
    const html = (isNew: boolean) => renderToStaticMarkup(createElement(SiteNotStartedControls, { siteName: 'shop', isNew, onUsed: used }));
    expect(html(false)).not.toContain('<i>new</i>');
    expect(html(true)).toContain('<i>new</i>');
    buttons[1]!.onClick();
    expect(used).toHaveBeenCalledOnce();
  });
});

describe('a site woken for an hour', () => {
  it('says until when, and Keep awake is a plain wake', async () => {
    const until = new Date(2026, 11, 24, 15, 40).toISOString();
    const html = renderToStaticMarkup(createElement(SiteAwakeUntil, { siteName: 'shop', until }));
    expect(html).toContain('15:40');
    expect(html).toContain(`<span id="${buttons[0]!['aria-describedby']}" class="sr-only">sites.awake.hint</span>`);
    buttons[0]!.onClick();
    await vi.waitFor(() => expect(calls).toEqual([['shop']]));
  });

  it('shows nothing for a time it can’t read', () => {
    expect(renderToStaticMarkup(createElement(SiteAwakeUntil, { siteName: 'shop', until: 'soon' }))).toBe('');
  });
});
