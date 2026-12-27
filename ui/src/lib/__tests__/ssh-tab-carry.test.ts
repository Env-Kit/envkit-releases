// A Servers tab moving to another window carries its SFTP panel's listing and folder, its status
// numbers and whether the panel was hidden (lib/ssh-tab-memo.ts): the window it lands in shows them.
import { describe, expect, it } from 'vitest';
import { sshTabs } from '../ssh';
import { applySshCarry, sshCarry, tabMemo } from '../ssh-tab-memo';
import { acceptCarry } from '../tab-carry';

describe('Servers tab carry', () => {
  it('snapshots the named memos and the panel, and a window reads them back', () => {
    const files = tabMemo<{ path: string }>(null, () => [], 'files-test');
    const plain = tabMemo<number>(null, () => []);
    files.set('t1', { path: '/var/www' });
    plain.set('t1', 4);
    const c = sshCarry('t1', true);
    expect(c).toEqual({ v: 1, memos: { 'files-test': { path: '/var/www' } }, noPanel: true });

    // The other window: nothing kept for t2 yet; its carry answers, and hides its panel.
    acceptCarry('ssh:t2', { ...c, memos: { 'files-test': { path: '/srv' } } });
    expect(files.get('t2')).toEqual({ path: '/srv' });
    expect(sshTabs.get().noPanel.t2).toBe(true);

    // A newer carry (the tab came back) wins over what this window kept.
    applySshCarry('ssh:t1', { v: 1, memos: { 'files-test': { path: '/etc' } }, noPanel: false });
    expect(files.get('t1')).toEqual({ path: '/etc' });
    expect(sshTabs.get().noPanel.t1).toBeUndefined();
    applySshCarry('ssh:t2', { v: 1, memos: {}, noPanel: false });
    expect(sshTabs.get().noPanel.t2).toBeUndefined();
  });

  it('ignores what isn\'t a Servers carry', () => {
    const before = sshTabs.get();
    applySshCarry('files:x', { v: 1, memos: {}, noPanel: true });
    applySshCarry('ssh:x', { v: 2 });
    applySshCarry('ssh:x', null);
    expect(sshTabs.get()).toBe(before);
  });
});
