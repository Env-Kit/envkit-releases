// The Tauri build's window.envkit (desktop/bridge/envkit-bridge.js) when envkitd is not
// connected: Settings → Updates spun on "Checking for updates…" for good on a machine where
// Smart App Control blocked envkitd.exe. The check now ends as an error status that
// says the engine is down, and "Download the latest version" goes to the window, not envkitd.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';
import type { UpdateStatus } from '@shared/ipc';
import { canDownloadLatest, openLatestDownload, RELEASES_PAGE_URL } from '../latest-download';
import { updateErrorText } from '../update-error';

type Api = {
  update: {
    check: () => Promise<UpdateStatus>;
    onStatus: (cb: (s: UpdateStatus) => void) => () => void;
    openLatestDownload: () => Promise<unknown>;
  };
};

function loadBridge(answer: (cmd: string, args: { name?: string }) => unknown) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const commands: string[] = [];
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name?: string }) => {
            commands.push(cmd === 'envkit_op' ? `op:${args.name}` : cmd);
            return answer(cmd, args);
          },
        },
      },
    },
    navigator: { userAgent: 'node' },
    localStorage: { setItem() {}, getItem() { return null; } },
    console,
    setTimeout: (fn: () => void) => setTimeout(fn, 1),
    clearTimeout,
    TextEncoder,
    TextDecoder,
    URL,
    Promise,
  };
  vm.createContext(ctx);
  vm.runInContext(src.replace("value: wrap(api, '')", "value: (window.__raw = api, wrap(api, ''))"), ctx);
  return { api: (ctx.window as { __raw: Api }).__raw, commands };
}

const down = { code: 'DISCONNECTED', message: 'EnvKit engine (envkitd) is not connected', connecting: false };

describe('tauri bridge: updates while the engine is not connected', () => {
  it('ends the check as an engine-down error instead of spinning on checking', async () => {
    const { api } = loadBridge(() => {
      throw down;
    });
    const seen: UpdateStatus[] = [];
    api.update.onStatus((s) => seen.push(s));
    const st = await api.update.check();
    expect(seen.map((s) => s.state)).toEqual(['checking', 'error']);
    expect(st).toMatchObject({ state: 'error', engineDown: true });
    const last = seen[seen.length - 1];
    // The fallback page is every release, never /releases/latest (classic).
    expect(last).toMatchObject({ manual: { releaseUrl: RELEASES_PAGE_URL } });
    expect(JSON.stringify(last)).not.toContain('/releases/latest');
  });

  it('any other failure also leaves checking, and still rejects', async () => {
    const { api } = loadBridge(() => {
      throw { code: 'INTERNAL', message: 'boom' };
    });
    const seen: UpdateStatus[] = [];
    api.update.onStatus((s) => seen.push(s));
    await expect(api.update.check()).rejects.toThrow('boom');
    expect(seen[seen.length - 1]).toMatchObject({ state: 'error', engineDown: false });
  });

  it('the download link is the window command, not an envkitd op', async () => {
    const { api, commands } = loadBridge((cmd) => {
      if (cmd === 'open_latest_download') return { url: 'https://example/EnvKit-Setup-1.0.0.exe', version: '1.0.0', direct: true };
      throw down;
    });
    await expect(api.update.openLatestDownload()).resolves.toMatchObject({ direct: true });
    expect(commands).toEqual(['open_latest_download']);
  });
});

describe('Download the latest version (renderer)', () => {
  const t = (k: string) => k;

  it('is offered only where the shell has it (never in classic)', () => {
    expect(canDownloadLatest({ update: {} as never })).toBe(false);
    expect(canDownloadLatest({ update: { openLatestDownload: async () => ({ url: '', version: null, direct: false }) } as never })).toBe(true);
  });

  it('opens the releases page when the window command fails', async () => {
    const opened: string[] = [];
    await openLatestDownload({
      update: { openLatestDownload: async () => Promise.reject(new Error('no')) } as never,
      shell: { openExternal: async (u: string) => void opened.push(u) } as never,
    });
    expect(opened).toEqual([RELEASES_PAGE_URL]);
  });

  it('an engine-down status reads as plain words, not the RPC error', () => {
    expect(updateErrorText({ state: 'error', message: 'EnvKit engine (envkitd) is not connected', reason: 'unknown', engineDown: true }, t)).toEqual({
      text: 'update.reasons.engineDown',
    });
    // Classic statuses carry no engineDown: unchanged.
    expect(updateErrorText({ state: 'error', message: 'raw', reason: 'unknown' }, t)).toEqual({ text: 'raw' });
  });
});
