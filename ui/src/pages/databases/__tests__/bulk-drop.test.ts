import { describe, expect, it } from 'vitest';
import {
  confirmationMatches,
  effectiveSelection,
  isSelectable,
  runBulkDrop,
  selectAllState,
  toggleAllVisible,
  toggleOne,
} from '../bulk-drop';

describe('bulk drop selection', () => {
  it('never selects system databases or redis', () => {
    for (const n of ['mysql', 'information_schema', 'performance_schema', 'sys']) expect(isSelectable('mysql', n)).toBe(false);
    for (const n of ['postgres', 'template0', 'template1']) expect(isSelectable('postgres', n)).toBe(false);
    expect(isSelectable('mysql', 'shop')).toBe(true);
    expect(isSelectable('redis', 'db0')).toBe(false);
    expect(toggleOne('mysql', 'sys', new Set()).size).toBe(0);
  });

  it('select-all covers only selectable visible names and keeps hidden ticks', () => {
    const visible = ['mysql', 'a', 'b'];
    const start = new Set(['hidden']);
    const all = toggleAllVisible('mysql', visible, start);
    expect([...all].sort()).toEqual(['a', 'b', 'hidden']);
    expect(selectAllState('mysql', visible, all)).toBe('all');
    const none = toggleAllVisible('mysql', visible, all);
    expect([...none]).toEqual(['hidden']);
    expect(selectAllState('mysql', visible, toggleOne('mysql', 'a', new Set()))).toBe('some');
  });

  it('drops stale or system names from the effective selection', () => {
    expect(effectiveSelection('postgres', ['a', 'postgres', 'b'], new Set(['b', 'postgres', 'gone']))).toEqual(['b']);
  });

  it('needs the exact word', () => {
    expect(confirmationMatches('DROP')).toBe(true);
    expect(confirmationMatches(' DROP ')).toBe(true);
    expect(confirmationMatches('drop')).toBe(false);
  });

  it('continues past a failure and reports each result', async () => {
    const seen: string[] = [];
    const res = await runBulkDrop('mysql', ['a', 'bad', 'sys', 'c'], async (n) => {
      seen.push(n);
      if (n === 'bad') throw new Error('locked');
    });
    expect(seen).toEqual(['a', 'bad', 'c']);
    expect(res.map((r) => [r.name, r.ok])).toEqual([['a', true], ['bad', false], ['sys', false], ['c', true]]);
    expect(res[1].error).toBe('locked');
  });
});
