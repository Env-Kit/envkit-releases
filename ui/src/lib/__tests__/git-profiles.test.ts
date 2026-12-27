import { describe, expect, it } from 'vitest';
import { initialKeyChoice, planSiteChanges, profileLabel, readyForKey } from '../git-profiles';

describe('initialKeyChoice', () => {
  it('starts a new profile on "create a key"', () => {
    expect(initialKeyChoice('', true)).toBe('create');
    expect(initialKeyChoice(null, true)).toBe('create');
  });
  it('shows the key an existing profile has', () => {
    expect(initialKeyChoice('C:/Users/me/.ssh/id_ed25519', false)).toBe('existing');
    expect(initialKeyChoice('  ', false)).toBe('none');
    expect(initialKeyChoice(undefined, false)).toBe('none');
  });
});

describe('profileLabel', () => {
  it('prefers the typed name, then the email, then the commit name', () => {
    expect(profileLabel(' Work ', 'me@acme.io', 'Me')).toBe('Work');
    expect(profileLabel('  ', ' me@acme.io ', 'Me')).toBe('me@acme.io');
    expect(profileLabel('', '', 'Me')).toBe('Me');
  });
});

describe('readyForKey', () => {
  it('needs a name and an email that looks like one', () => {
    expect(readyForKey('Me', 'me@acme.io')).toBe(true);
    expect(readyForKey('', 'me@acme.io')).toBe(false);
    expect(readyForKey('Me', 'me.acme.io')).toBe(false);
    expect(readyForKey('Me', 'me @acme.io')).toBe(false);
  });
});

describe('planSiteChanges', () => {
  it('applies to newly checked sites and reverts unchecked ones', () => {
    expect(planSiteChanges(new Set(['a', 'c']), ['a', 'b'])).toEqual({ apply: ['c'], revert: ['b'] });
  });
  it('does nothing when the selection is unchanged', () => {
    expect(planSiteChanges(new Set(['a', 'b']), ['b', 'a'])).toEqual({ apply: [], revert: [] });
  });
  it('reverts everything when all are unchecked', () => {
    expect(planSiteChanges(new Set(), ['a', 'b'])).toEqual({ apply: [], revert: ['a', 'b'] });
  });
});
