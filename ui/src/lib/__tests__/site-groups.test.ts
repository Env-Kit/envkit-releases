import { describe, expect, it } from 'vitest';
import { groupSites, groupTitles } from '../site-groups';

const s = (name: string, group?: string, favorite = false) => ({ name, group, favorite });

describe('groupSites', () => {
  it('returns everything ungrouped when no site has a group', () => {
    const out = groupSites([s('b'), s('a')]);
    expect(out.groups).toEqual([]);
    expect(out.ungrouped.map((x) => x.name)).toEqual(['b', 'a']);
  });

  it('buckets by title, sorts titles case-insensitively, keeps incoming order inside', () => {
    const out = groupSites([
      s('fav', 'work', true),
      s('z', 'Zeta'),
      s('m', 'work'),
      s('loose'),
      s('a', 'Personal'),
    ]);
    // Case-insensitive: 'work' sorts before 'Zeta' (a plain codepoint sort would not).
    expect(out.groups.map((g) => g.title)).toEqual(['Personal', 'work', 'Zeta']);
    expect(out.groups[1].sites.map((x) => x.name)).toEqual(['fav', 'm']);
    expect(out.ungrouped.map((x) => x.name)).toEqual(['loose']);
  });

  it('treats blank titles as ungrouped and normalizes whitespace so variants merge', () => {
    const out = groupSites([s('a', '  Client  work '), s('b', 'Client work'), s('c', '   ')]);
    expect(out.groups).toHaveLength(1);
    expect(out.groups[0].title).toBe('Client work');
    expect(out.groups[0].sites.map((x) => x.name)).toEqual(['a', 'b']);
    expect(out.ungrouped.map((x) => x.name)).toEqual(['c']);
  });

  it('does not drop a site whose on-disk title is invalid', () => {
    const out = groupSites([s('a', 'x'.repeat(200))]);
    expect(out.groups).toEqual([]);
    expect(out.ungrouped.map((x) => x.name)).toEqual(['a']);
  });

  it('groupTitles lists distinct sorted titles', () => {
    expect(groupTitles([s('a', 'B'), s('b', 'a'), s('c', 'B'), s('d')])).toEqual(['a', 'B']);
  });
});
