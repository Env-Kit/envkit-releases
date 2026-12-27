import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

const state = vi.hoisted(() => ({ unlocked: false, activate: false, support: { enabled: true, url: 'https://ko-fi.com/envkit', goal: 150, raised: 60, currency: 'USD' } }));
vi.mock('react-i18next', () => ({
  useTranslation: () => ({
    t: (k: string, o?: Record<string, string>) => (o ? `${k}:${Object.values(o).join('|')}` : k),
    i18n: { language: 'en' },
  }),
}));
vi.mock('@/lib/envkit', () => ({ envkit: { shell: { openExternal: vi.fn() } } }));
vi.mock('@/lib/use-support', () => ({ useSupportConfig: () => state.support }));
vi.mock('@/components/ui/Modal', () => ({
  Modal: ({ title, className, children }: { title: string; className?: string; children: ReactNode }) =>
    createElement('div', { 'data-title': title, className }, children),
}));
vi.mock('@/lib/supporter', () => ({
  useSupporter: () => ({ panelOpen: true, unlocked: state.unlocked, panelActivate: state.activate, theme: 'default', icon: 'default' }),
  closeSupporterPanel: () => {},
  setSupporterActivateOpen: () => {},
  SUPPORTER_THEMES: ['default', 'midnight', 'gold', 'aurora', 'mono', 'rose', 'forest'],
  THEME_SWATCHES: new Proxy({}, { get: () => ({ light: {}, dark: {} }) }),
  applySupporterTheme: () => {},
  chooseSupporterIcon: async () => {},
  chooseSupporterTheme: async () => {},
  loadSupporter: async () => ({}),
  verifySupporterEmail: async () => ({ state: 'not_found' }),
}));
vi.mock('../ThemePicker', () => ({ ThemePicker: () => null, ThemePreview: () => null, ThemeWindow: () => null }));
vi.mock('@/lib/theme', () => ({ useTheme: () => ({ theme: 'dark' }) }));
vi.mock('../AppIconPicker', () => ({ AppIconPicker: () => null }));
vi.mock('@/lib/store', () => ({ useStore: () => ({ config: null, setConfig: () => {} }) }));
const { SupporterPanel, KOFI_URL } = await import('../SupporterPanel');
const { resources } = await import('@/lib/locales');

const { supportGoalView } = await import('@/lib/support');
const render = () => renderToStaticMarkup(createElement(SupporterPanel));
const base = { enabled: true, url: 'https://ko-fi.com/envkit', goal: 150, raised: 60, currency: 'USD' };

describe('supportGoalView', () => {
  it('formats "$X of $Y" and the fill', () => {
    expect(supportGoalView(base, true, 'en')).toEqual({ fraction: 0.4, raised: '$60', goal: '$150', monthly: false });
    expect(supportGoalView({ ...base, period: 'month' }, true, 'en')?.monthly).toBe(true);
  });
  it('keeps Latin digits and a plain $ in RTL languages', () => {
    expect(supportGoalView(base, true, 'ar')?.goal).toBe('$150');
  });
  it('is hidden offline, when the data did not load (support off), or without a goal', () => {
    expect(supportGoalView(base, false, 'en')).toBeNull();
    expect(supportGoalView({ ...base, enabled: false }, true, 'en')).toBeNull();
    expect(supportGoalView({ ...base, goal: 0 }, true, 'en')).toBeNull();
  });
});

describe('SupporterPanel', () => {
  it('not a supporter: ONE screen with the ask, goal, one Ko-fi button, the theme strip and a folded Activate', () => {
    const html = render();
    expect(html).toContain('data-title="supporter.title"');
    expect(html).toContain('max-w-[540px]');
    expect(html).toContain('supporter.askTitle');
    expect(html).toContain('supporter.askBody');
    // A running total unless the backend says the total is this month's.
    expect(html).toContain('supporter.goalTotal:$60|$150');
    expect(html).not.toContain('goalMonth');
    expect(html).toContain('aria-valuenow="40"');
    expect(html).toContain('width:40%');
    expect(html).toContain('supporter.koFi');
    expect(html).toContain('data-support-kofi');
    expect(html.match(/bg-primary /g)?.length).toBe(1);
    // The strip: one preview button per supporter theme, nothing previewed until a click.
    expect(html).toContain('data-supporter-strip');
    for (const id of ['midnight', 'gold', 'aurora', 'mono', 'rose', 'forest']) expect(html).toContain(`data-supporter-theme-preview="${id}"`);
    expect(html).not.toContain('data-supporter-theme-preview="default"');
    // Activation is a link that opens in place, not another page.
    expect(html).toContain('supporter.alreadyShort');
    expect(html).toContain('data-supporter-activate-link');
    expect(html).not.toContain('data-supporter-unlock=""');
    expect(html).toContain('supporter.discordLink');
    expect(html).toContain('supporter.optional');
    expect(html).not.toContain('data-supporter-pickers');
  });

  it('says "this month" only when the backend reports period "month"', () => {
    state.support = { ...base, period: 'month' } as typeof base;
    expect(render()).toContain('supporter.goalMonth:$60|$150');
    state.support = base;
  });

  it('Activate expands the email field and button in place, the ask stays on the same screen', () => {
    state.activate = true;
    let html: string;
    try {
      html = render();
    } finally {
      state.activate = false;
    }
    expect(html).toContain('data-supporter-unlock');
    expect(html).toContain('type="email"');
    expect(html).toContain('data-supporter-activate');
    expect(html).toContain('data-supporter-activate-cancel');
    expect(html).not.toContain('data-supporter-activate-link');
    expect(html).toContain('supporter.askTitle');
    expect(html).toContain('supporter.koFi');
    expect(html).toContain('supporter.emailNote');
  });

  it('a supporter: thank-you header with the heart badge, the pickers, then a quieter Support again and the goal; no email', () => {
    state.unlocked = true;
    let html: string;
    try {
      html = render();
    } finally {
      state.unlocked = false;
    }
    expect(html).toContain('data-supporter-status');
    expect(html).toContain('supporter.thanksTitle');
    expect(html).toContain('data-supporter-pickers');
    expect(html.indexOf('data-supporter-pickers')).toBeLessThan(html.indexOf('data-supporter-again'));
    expect(html).toContain('supporter.koFiAgain');
    expect(html).toContain('data-support-goal');
    expect(html).not.toContain('supporter.askTitle');
    expect(html).not.toContain('data-supporter-unlock=""');
    expect(html).not.toContain('data-supporter-activate-link');
    expect(html).not.toContain('type="email"');
    // Support again is the quiet button, not the primary one.
    expect(html).not.toMatch(/bg-primary text-primary-foreground/);
  });

  it('hides the goal block when the data could not load', () => {
    state.support = { ...base, enabled: false };
    const html = render();
    expect(html).not.toContain('progressbar');
    expect(html).toContain('supporter.koFi');
    state.support = base;
  });

  it('opens the Ko-fi page when the remote config is off', () => {
    expect(KOFI_URL).toBe('https://ko-fi.com/envkit');
  });

  it('says plainly what EnvKit costs to make', () => {
    const s = resources.en.translation.supporter;
    expect(s.askTitle).toBe('Help keep EnvKit going');
    expect(s.askBody).toContain('AI tools');
    expect(s.optional).toBe('What is free today stays free. Supporting is optional.');
  });
});
