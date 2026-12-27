import { describe, expect, it } from 'vitest';
import { SITE_NOTES_MAX_LENGTH, normalizeSiteNotes, siteNotesPreview } from '../site-notes';

describe('normalizeSiteNotes', () => {
  it('keeps line breaks, normalizes CRLF and trims the ends', () => {
    expect(normalizeSiteNotes('\r\n  Client: Acme  \r\nStaging creds in 1Password \n\n')).toBe(
      'Client: Acme\nStaging creds in 1Password',
    );
  });
  it('drops control characters but keeps tabs', () => {
    expect(normalizeSiteNotes('a\u0000b\u0007c\td')).toBe('abc\td');
  });
  it('treats empty / whitespace / null / undefined as "no notes"', () => {
    expect(normalizeSiteNotes('')).toBeNull();
    expect(normalizeSiteNotes(' \n\t ')).toBeNull();
    expect(normalizeSiteNotes(null)).toBeNull();
    expect(normalizeSiteNotes(undefined)).toBeNull();
  });
  it('rejects non-strings and over-long notes', () => {
    expect(() => normalizeSiteNotes(42)).toThrow(/text/);
    expect(() => normalizeSiteNotes('x'.repeat(SITE_NOTES_MAX_LENGTH + 1))).toThrow(/characters/);
    expect(normalizeSiteNotes('x'.repeat(SITE_NOTES_MAX_LENGTH))).toHaveLength(SITE_NOTES_MAX_LENGTH);
  });
});

describe('siteNotesPreview', () => {
  it('is the first non-empty line with whitespace collapsed', () => {
    expect(siteNotesPreview('\n  Needs   PHP 7.4\nuntil the upgrade')).toBe('Needs PHP 7.4');
    expect(siteNotesPreview(undefined)).toBe('');
  });
});
