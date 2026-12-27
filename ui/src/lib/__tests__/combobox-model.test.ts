import { describe, expect, it } from 'vitest';
import { filterSuggestions, stepSuggestion } from '../combobox-model';

const values = (typed: string, options: Parameters<typeof filterSuggestions>[0]) => filterSuggestions(options, typed).map((o) => o.value);
const REGIONS = ['us-east-1', 'eu-west-1', 'eu-central-1', 'us-west-1'].map((value) => ({ value }));

describe('filterSuggestions', () => {
  it('offers everything while nothing is typed', () => {
    expect(values('', REGIONS)).toHaveLength(4);
    expect(values('  ', REGIONS)).toHaveLength(4);
  });

  it('puts what starts with the text before what contains it', () => {
    expect(values('w', [{ value: 'eu-west-1' }, { value: 'west' }])).toEqual(['west', 'eu-west-1']);
    expect(values('eu', REGIONS)).toEqual(['eu-west-1', 'eu-central-1']);
  });

  it('ignores case and accents', () => {
    expect(values('equipe', [{ value: 'Équipe' }])).toEqual(['Équipe']);
  });

  it("finds a user by the exact id, not by part of it", () => {
    const users = [{ value: 'www-data', hint: '33' }, { value: 'deploy', hint: '1033' }];
    expect(values('33', users)).toEqual(['www-data']);
    expect(values('3', users)).toEqual([]);
  });

  it('has nothing left to suggest once the text is the only match', () => {
    expect(values('eu-central-1', REGIONS)).toEqual([]);
    expect(values('my-own-region', REGIONS)).toEqual([]);
  });
});

describe('stepSuggestion', () => {
  it('starts at the near end and wraps', () => {
    expect(stepSuggestion(3, -1, 1)).toBe(0);
    expect(stepSuggestion(3, -1, -1)).toBe(2);
    expect(stepSuggestion(3, 2, 1)).toBe(0);
    expect(stepSuggestion(3, 0, -1)).toBe(2);
    expect(stepSuggestion(0, -1, 1)).toBe(-1);
  });
});
