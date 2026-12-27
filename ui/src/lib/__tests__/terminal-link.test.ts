import { describe, expect, it } from 'vitest';
import { terminalLinkTarget } from '../terminal-link';

describe('terminalLinkTarget', () => {
  it('opens http and https links', () => {
    expect(terminalLinkTarget('https://example.com/a?b=1')).toBe('https://example.com/a?b=1');
    expect(terminalLinkTarget(' http://shop.test ')).toBe('http://shop.test/');
  });

  it('refuses other schemes and junk', () => {
    expect(terminalLinkTarget('file:///etc/passwd')).toBeNull();
    expect(terminalLinkTarget('javascript:alert(1)')).toBeNull();
    expect(terminalLinkTarget('ms-settings:')).toBeNull();
    expect(terminalLinkTarget('not a url')).toBeNull();
  });
});
