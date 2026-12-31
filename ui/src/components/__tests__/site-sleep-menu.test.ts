import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { afterEach, describe, expect, it, vi } from 'vitest';
import fs from 'fs';
import path from 'path';
import type { OverflowMenuItem } from '@/components/ui/OverflowMenu';

const calls: string[] = [];
let refreshFails = false;
vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (k: string) => k, i18n: { language: 'en' } }) }));
vi.mock('@/lib/action', () => ({ useAction: () => ({ isBusy: () => false, runAction: (a: { run: () => Promise<void> }) => a.run().catch(() => undefined) }) }));
vi.mock('@/lib/store', () => ({ useStore: () => ({ refresh: async () => {
  calls.push('refresh');
  if (refreshFails) throw new Error('refresh failed');
} }) }));
vi.mock('@/lib/envkit', () => ({ envkit: { sitesActions: { sleep: async (n: string) => void calls.push(`sleep ${n}`) } } }));

const { useSleepMenuItems } = await import('../site-sleep-menu');
type Build = ReturnType<typeof useSleepMenuItems>;

function items(site: Parameters<Build>[0], opts: Partial<Parameters<Build>[1]> = {}): OverflowMenuItem[] {
  let out: OverflowMenuItem[] = [];
  function Probe() {
    out = useSleepMenuItems()(site, { isNew: false, onUsed: () => {}, ...opts });
    return null;
  }
  renderToStaticMarkup(createElement(Probe));
  return out;
}

afterEach(() => {
  calls.length = 0;
  refreshFails = false;
});

describe('"Put to sleep" in the site menus', () => {
  it('is there for an awake site with nothing running, and puts it to sleep', async () => {
    const onUsed = vi.fn();
    const onChanged = vi.fn();
    const [item] = items({ name: 'shop' }, { isNew: true, onUsed, onChanged });
    expect(item).toMatchObject({ label: 'sites.sleep.putToSleep', disabled: false, newDot: 'nav.newFeature' });
    item!.onSelect();
    expect(onUsed).toHaveBeenCalledOnce();
    await vi.waitFor(() => expect(onChanged).toHaveBeenCalledOnce());
    expect(calls).toEqual(['sleep shop', 'refresh']);
  });

  it('tells the site page as soon as the site sleeps, also when reading the app state again fails', async () => {
    refreshFails = true;
    const onChanged = vi.fn();
    items({ name: 'shop' }, { onSlept: () => void calls.push('slept'), onChanged })[0]!.onSelect();
    await vi.waitFor(() => expect(calls).toEqual(['sleep shop', 'slept', 'refresh']));
    expect(onChanged).not.toHaveBeenCalled();
  });

  it('is not offered while the site is asleep, refused or not started', () => {
    expect(items({ name: 'shop', asleep: true })).toEqual([]);
    expect(items({ name: 'shop', not_ready: 'refused' })).toEqual([]);
    expect(items({ name: 'shop', not_ready: 'start' })).toEqual([]);
  });

  it('is disabled with the reason where the engine refuses it', () => {
    expect(items({ name: 'shop', custom_config: true }, { isNew: true })[0]).toMatchObject({ disabled: true, hint: 'sites.sleep.unavailableCustomVhost', newDot: undefined });
    expect(items({ name: 'shop', enabled: false })[0]).toMatchObject({ disabled: true, hint: 'sites.sleep.unavailableDisabled' });
  });

  it('says that custom nginx directives are paused', () => {
    expect(items({ name: 'shop', nginx_extra: 'gzip off;' })[0]).toMatchObject({ disabled: false, hint: 'sites.sleep.nginxNote' });
  });

  it('is in the menus of the site card and the site page', () => {
    for (const page of ['Sites.tsx', 'SiteDetail.tsx']) {
      expect(fs.readFileSync(path.join(__dirname, '../../pages', page), 'utf8')).toContain('...sleepMenuItems(');
    }
  });
});
