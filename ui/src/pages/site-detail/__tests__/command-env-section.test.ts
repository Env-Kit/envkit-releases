import { act, createElement } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { elementsIn, installMiniDom, MiniElement, propsOf } from '@/lib/__tests__/mini-dom';

/** Site → Run → Environment variables for commands, mounted for real. */
const h = vi.hoisted(() => ({
  stored: {} as Record<string, string>,
  saves: [] as object[],
  fail: '',
  errors: [] as string[],
  savedButDown: false,
  busy: [] as string[],
  /** Set: a save is stored when the test says so, and answered (or refused) later. */
  slow: null as null | { store: () => void; answer: () => void; refuse: () => void },
  server: 'running 41',
  shown: '',
}));

installMiniDom();
vi.mock('react-i18next', async (original) => {
  const api = { t: (key: string) => key.replace('siteDetail.commandEnv.', ''), i18n: { language: 'en', dir: () => 'ltr' } };
  return { ...(await original<object>()), useTranslation: () => api };
});
vi.mock('@/lib/envkit', () => ({
  envkit: {
    platform: 'win32',
    site: {
      commandEnv: async () => {
        if (h.fail) throw new Error(h.fail);
        return h.stored;
      },
    },
    sitesActions: {
      setCommandEnv: async (site: string, env: Record<string, string>) => {
        h.saves.push({ site, env });
        const slow = h.slow;
        if (slow) {
          slow.store = () => void (h.stored = env);
          return new Promise((resolve, reject) => {
            slow.answer = () => resolve(env);
            slow.refuse = () => reject(new Error('not saved'));
          });
        }
        if (h.fail) throw new Error(h.fail);
        h.stored = env;
        if (h.savedButDown) h.server = 'failed';
        if (h.savedButDown) throw new Error('The variables are saved, but');
        return env;
      },
    },
  },
}));
vi.mock('@/lib/action', () => ({
  useAction: () => ({ runAction: (o: { run: () => Promise<unknown> }) => o.run().catch((e: unknown) => h.errors.push(String(e))), isBusy: (key: string) => h.busy.includes(key) }),
}));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));

const { createRoot } = await import('react-dom/client');
const { hasUnsavedEdits } = await import('@/lib/dirty-guard');
const { CommandEnvSection } = await import('../CommandEnvSection');

let page: MiniElement;
let root: ReturnType<typeof createRoot>;
const show = (php = true) => act(async () => root.render(createElement(CommandEnvSection, { name: 'shop', php, onApplied: () => void (h.shown = h.server) })));
const byTag = (tag: string) => elementsIn(page).filter((e) => e.tagName === tag);
const values = () => byTag('INPUT').map((e) => propsOf(e).value);
const type = (i: number, value: string) =>
  act(async () => (propsOf(byTag('INPUT')[i]).onChange as (e: object) => void)({ target: { value } }));
const click = (label: string) =>
  act(async () => {
    const b = byTag('BUTTON').find((e) => e.textContent.includes(label) || propsOf(e)['aria-label'] === label);
    if (!b) throw new Error(`no button "${label}"`);
    (propsOf(b).onClick as (e: object) => void)({ preventDefault: () => {}, stopPropagation: () => {} });
  });

beforeEach(() => {
  Object.assign(h, { stored: {}, saves: [], fail: '', errors: [], savedButDown: false, busy: [], slow: null, server: 'running 41', shown: 'running 41' });
  page = new MiniElement('div');
  root = createRoot(page as unknown as HTMLElement);
});
afterEach(() => act(async () => root.unmount()));

describe('Site → Environment variables for commands', () => {
  it('adds a variable and saves it with the others', async () => {
    h.stored = { APP_ENV: 'local' };
    await show();
    expect(values()).toEqual(['APP_ENV', 'local']);
    await click('add');
    await type(2, ' QUEUE_NAME ');
    await type(3, 'mails low');
    expect(hasUnsavedEdits()).toBe(true);
    await click('siteDetail.saveAndApply');
    expect(h.saves).toEqual([{ site: 'shop', env: { APP_ENV: 'local', QUEUE_NAME: 'mails low' } }]);
    expect(hasUnsavedEdits()).toBe(false);
  });

  it('removes the last one', async () => {
    h.stored = { APP_ENV: 'local' };
    await show();
    await click('remove');
    await click('siteDetail.saveAndApply');
    expect(h.saves).toEqual([{ site: 'shop', env: {} }]);
    expect(page.textContent).toContain('empty');
  });

  it('says what is wrong with a row instead of saving it', async () => {
    await show();
    await click('add');
    await type(0, 'path');
    await click('siteDetail.saveAndApply');
    expect(page.textContent).toContain('errors.reserved');
    await type(0, '1A');
    expect(page.textContent).toContain('errors.name');
    expect(h.saves).toEqual([]);
    await type(0, 'A1');
    expect(page.textContent).not.toContain('errors.');
  });

  it('keeps what was typed when the save fails', async () => {
    await show();
    await click('add');
    await type(0, 'A');
    h.fail = 'refused';
    await click('siteDetail.saveAndApply');
    expect(h.errors).toEqual(['Error: refused']);
    expect(values()).toEqual(['A', '']);
    expect(hasUnsavedEdits()).toBe(true);
  });

  it('has nothing left to save when the variables are stored but a program did not come back', async () => {
    await show();
    await click('add');
    await type(0, 'A');
    h.savedButDown = true;
    await click('siteDetail.saveAndApply');
    expect(h.errors).toEqual(['Error: The variables are saved, but']);
    expect(values()).toEqual(['A', '']);
    expect(hasUnsavedEdits()).toBe(false);
  });

  it('has the page read the site again after a save, also when the server did not come back', async () => {
    await show();
    await click('add');
    await type(0, 'A');
    h.server = 'running 42';
    await click('siteDetail.saveAndApply');
    expect(h.shown).toBe('running 42');
    await type(1, 'b');
    h.savedButDown = true;
    await click('siteDetail.saveAndApply');
    expect(h.errors).toHaveLength(1);
    expect(h.shown).toBe('failed');
  });

  it('asks nothing once the variables are stored, while the programs still start again', async () => {
    vi.useFakeTimers();
    try {
      const second = () => act(async () => void (await vi.advanceTimersByTimeAsync(1100)));
      const slow = (h.slow = { store: () => {}, answer: () => {}, refuse: () => {} });
      await show();
      await click('add');
      await type(0, 'A');
      await click('siteDetail.saveAndApply');
      await second();
      expect(hasUnsavedEdits(), 'not stored yet').toBe(true);
      slow.store();
      await second();
      expect(hasUnsavedEdits(), 'stored').toBe(false);
      await type(1, 'typed since');
      await second();
      expect(hasUnsavedEdits(), 'typed since').toBe(true);
      await act(async () => slow.answer());
      expect([values(), hasUnsavedEdits()]).toEqual([['A', 'typed since'], true]);

      await click('siteDetail.saveAndApply');
      await second();
      await act(async () => slow.refuse());
      await second();
      expect([h.errors, hasUnsavedEdits()]).toEqual([['Error: not saved'], true]);
    } finally {
      vi.useRealTimers();
    }
  });

  it('takes no second save while one is on its way', async () => {
    h.busy = ['site-command-env-shop'];
    await show();
    await click('add');
    await type(0, 'A');
    await click('siteDetail.saveAndApply');
    expect(h.saves).toEqual([]);
  });

  it('ties each message to the input it is about', async () => {
    await show();
    await click('add');
    await type(0, 'path');
    await click('siteDetail.saveAndApply');
    const described = () => byTag('INPUT').map((e) => propsOf(e)['aria-describedby']);
    const messageId = () => propsOf(elementsIn(page).find((e) => propsOf(e).role === 'alert')!).id;
    expect(messageId()).toBeTruthy();
    expect(described()).toEqual([messageId(), undefined]);
    await type(0, 'A');
    await type(1, 'a\nb');
    expect(described()).toEqual([undefined, messageId()]);
  });

  it('shows a failed read as failed, not as an empty list', async () => {
    h.fail = 'no answer';
    await show();
    expect(page.textContent).toContain('no answer');
    expect(page.textContent).not.toContain('empty');
    h.fail = '';
    await click('common.retry');
    expect(page.textContent).toContain('empty');
  });

  it('says that web requests do not get them, on a site PHP serves', async () => {
    await show();
    expect(page.textContent).toContain('webNote');
    await show(false);
    expect(page.textContent).not.toContain('webNote');
  });
});
