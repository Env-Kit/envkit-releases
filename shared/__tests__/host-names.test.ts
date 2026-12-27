import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { classifyHost, RESERVED_DOMAINS, reservedDomain } from '../host-names';

// The same file envkit-core's host_classification_matches_the_renderer reads: one rule on both sides.
const fixture = JSON.parse(readFileSync(join(__dirname, '..', 'host-classification-cases.json'), 'utf8')) as {
  reserved: string[];
  cases: [string, string, string][];
};

describe('classifyHost (envkit-core hosts_file::classify_host)', () => {
  it.each(fixture.cases)('%s with TLD %s is %s', (name, tld, kind) => {
    expect(classifyHost(name, tld)).toBe(kind);
  });

  it('keeps the same reserved list as envkit-helper', () => {
    expect([...RESERVED_DOMAINS]).toEqual(fixture.reserved);
  });

  it('matches a reserved domain without case, trailing dot or wildcard, and not a look-alike', () => {
    expect(reservedDomain('API.GitHub.com.')).toBe('github.com');
    expect(reservedDomain('*.objects.githubusercontent.com')).toBe('githubusercontent.com');
    expect(reservedDomain('mygithub.com')).toBeNull();
  });
});
