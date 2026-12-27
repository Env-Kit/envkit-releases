import { afterEach, describe, expect, it, vi } from 'vitest';

// boot-snapshot reads window.__envkitBoot once per module instance: re-import per case.
async function load() {
  vi.resetModules();
  return import('../boot-snapshot');
}

describe('boot snapshot (a window rebuilt after an unload)', () => {
  afterEach(() => {
    delete (globalThis as { window?: unknown }).window;
  });

  it('is absent on a normal launch (Electron never sets it)', async () => {
    (globalThis as { window?: unknown }).window = {};
    const m = await load();
    expect(m.bootSnapshot()).toBeNull();
    expect(m.isReopen()).toBe(false);
  });

  it('reads the shell-injected snapshot once and removes it from window', async () => {
    const w: { __envkitBoot?: unknown } = { __envkitBoot: { status: { sites: [] }, config: { tld: 'test' } } };
    (globalThis as { window?: unknown }).window = w;
    const m = await load();
    expect(m.bootSnapshot()).toEqual({ status: { sites: [] }, config: { tld: 'test' } });
    expect(w.__envkitBoot).toBeUndefined();
    // Still answers after removal: the store and main.tsx read it at different times.
    expect(m.isReopen()).toBe(true);
  });

  it('ignores a value that is not an object', async () => {
    (globalThis as { window?: unknown }).window = { __envkitBoot: 'nope' };
    const m = await load();
    expect(m.isReopen()).toBe(false);
  });
});
