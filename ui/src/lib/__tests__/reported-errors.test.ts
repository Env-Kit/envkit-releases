// "Our team has been notified and we'll fix it" under an error toast: shown only for an error
// envkitd says it reported. It used to be judged by the text alone, so a mistyped nginx value, a
// damaged zip and any error with telemetry turned off promised a fix nobody was told about.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';
import { errorMessage } from '../error-text';
import { prettifyError } from '../pretty-error';
import { toastReported } from '../toast';

type Api = { nginx: { saveSettings: (s: unknown) => Promise<unknown> } };

function loadBridge(refuse: (name: string) => unknown): Api {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (_cmd: string, args: { name: string }) => {
            throw refuse(args.name);
          },
        },
      },
    },
    navigator: { userAgent: 'node' },
    localStorage: { setItem() {}, getItem() { return null; } },
    console,
    setTimeout: () => 0,
    clearTimeout: () => {},
    TextEncoder,
    TextDecoder,
    URL,
    Promise,
    Error,
  };
  vm.createContext(ctx);
  vm.runInContext(src.replace("value: wrap(api, '')", "value: (window.__raw = api, wrap(api, ''))"), ctx);
  return (ctx.window as { __raw: Api }).__raw;
}

const failure = async (message: string, reported?: boolean) => {
  const api = loadBridge(() => ({ code: 'FAILED', message, ...(reported ? { reported } : {}) }));
  return api.nginx.saveSettings({}).then(
    () => Promise.reject(new Error('it did not fail')),
    (e: unknown) => e,
  );
};

describe('"Our team has been notified"', () => {
  it('is shown for an error envkitd reported', async () => {
    const e = await failure('nginx died strangely', true);
    expect(toastReported(prettifyError(e))).toBe(true);
    expect(toastReported(`Save: ${prettifyError(e)}`)).toBe(true);
    const plain = await failure('another strange one', true);
    expect(toastReported(errorMessage(plain))).toBe(true);
    expect(toastReported(prettifyError(errorMessage(plain)))).toBe(true);
  });

  it('is not shown for one it did not: the user’s mistake, telemetry off', async () => {
    const e = await failure('Invalid nginx value for client_max_body_size — use a whole number with an nginx unit (sizes: 64m).');
    expect(toastReported(prettifyError(e))).toBe(false);
    expect(toastReported('Something nobody reported')).toBe(false);
  });

  it('follows the last answer when the same error comes again', async () => {
    expect(toastReported(prettifyError(await failure('on and off', true)))).toBe(true);
    expect(toastReported(prettifyError(await failure('on and off')))).toBe(false);
  });

  it('stays away from a problem of the user’s machine, reported or not', async () => {
    const e = await failure('nginx could not start.\n[diag] ComSpec=x', true);
    expect(toastReported(prettifyError(e))).toBe(false);
  });
});
