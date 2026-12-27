import { describe, expect, it } from 'vitest';
import { withToast } from '@/lib/toast';

type T = Parameters<typeof withToast>[1];
const err = (id: number, text: string): T => ({ id, tone: 'err', text });
const warn = (id: number, text: string): T => ({ id, tone: 'warn', text });
const hosts = (names: string) => `Couldn't update the hosts file (access denied). ${names} won't open in the browser until the hosts file maps them to 127.0.0.1.`;
const ids = (list: T[]) => list.map((t) => t.id);

describe('withToast', () => {
  it('one failure told by the button and by the install is one toast, the one that names the action', () => {
    const plain = err(1, 'Mailpit 9.9.9 was not found.');
    const named = err(2, 'Install Mailpit: Mailpit 9.9.9 was not found.');
    expect(ids(withToast([plain], named))).toEqual([2]);
    expect(ids(withToast([named], plain))).toEqual([2]);
    expect(ids(withToast([plain], err(3, 'Something else')))).toEqual([1, 3]);
  });

  it('a pending toast that fails takes the place of the same message', () => {
    const pending: T = { id: 1, tone: 'pending', text: 'Install Mailpit' };
    expect(ids(withToast([pending, err(2, 'x'), err(3, 'other')], err(1, 'Install Mailpit: x')))).toEqual([1, 3]);
  });

  it('the hosts file warning is shown once, with the newest list of sites', () => {
    const list = withToast([warn(1, hosts('a.test')), warn(2, 'Another warning')], warn(3, hosts('a.test, b.test')));
    expect(ids(list)).toEqual([2, 3]);
  });

  it('the same text in another tone stays', () => {
    expect(ids(withToast([warn(1, 'x')], err(2, 'x')))).toEqual([1, 2]);
  });
});
