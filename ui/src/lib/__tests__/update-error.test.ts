import { describe, expect, it } from 'vitest';
import { UPDATE_REASON_KEYS, updateErrorText } from '../update-error';
import en from '../locales/en';
import ar from '../locales/ar';
import de from '../locales/de';
import fa from '../locales/fa';
import es from '../locales/es';
import id from '../locales/id';

const t = (key: string) => `<${key}>`;

describe('updateErrorText', () => {
  it('explains a classified failure and keeps the raw message as detail', () => {
    expect(updateErrorText({ state: 'error', message: 'net::ERR_INTERNET_DISCONNECTED', reason: 'network' }, t)).toEqual({
      text: '<update.reasons.network>',
      detail: 'net::ERR_INTERNET_DISCONNECTED',
    });
  });

  it('keeps the manual-install copy for a signature rejection', () => {
    expect(updateErrorText({ state: 'error', message: 'New version 1 is not signed', reason: 'signature' }, t)).toEqual({
      text: '<update.manualBody>',
    });
  });

  it.each([
    ['an unknown reason', 'unknown' as const],
    ['a status from an older main process without a reason', undefined],
  ])('shows the raw message for %s', (_label, reason) => {
    expect(updateErrorText({ state: 'error', message: 'EPIPE: broken pipe', reason }, t)).toEqual({
      text: 'EPIPE: broken pipe',
    });
  });

  it('has copy for every reason in every bundled language', () => {
    for (const [code, bundle] of Object.entries({ en, ar, de, fa, es, id })) {
      for (const key of Object.values(UPDATE_REASON_KEYS)) {
        const text = key
          .split('.')
          .reduce<unknown>((node, part) => (node as Record<string, unknown> | undefined)?.[part], bundle.translation);
        expect(typeof text === 'string' && text.length > 0, `${code}: ${key}`).toBe(true);
      }
    }
  });
});
