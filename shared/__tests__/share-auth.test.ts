import { describe, expect, it } from 'vitest';
import {
  SHARE_PASSWORD_ALPHABET,
  checkSharePassword,
  checkShareUser,
  generateSharePassword,
  shareAuthRequestFromArgs,
} from '../share-auth';

describe('checkShareUser', () => {
  it('accepts plain and dotted/underscored names, trimmed', () => {
    expect(checkShareUser('guest')).toEqual({ ok: true, value: 'guest' });
    expect(checkShareUser(' dev.team_1 ')).toEqual({ ok: true, value: 'dev.team_1' });
  });

  it('rejects what would break an htpasswd line or a Caddyfile token', () => {
    expect(checkShareUser('')).toEqual({ ok: false, reason: 'empty' });
    expect(checkShareUser('a:b')).toEqual({ ok: false, reason: 'charset' });
    expect(checkShareUser('has space')).toEqual({ ok: false, reason: 'charset' });
    expect(checkShareUser('a'.repeat(65))).toEqual({ ok: false, reason: 'too-long' });
    expect(checkShareUser('a'.repeat(64)).ok).toBe(true);
  });
});

describe('checkSharePassword', () => {
  it('accepts 8–72 printable ASCII characters verbatim', () => {
    expect(checkSharePassword('Tr0ub4dor&3')).toEqual({ ok: true, value: 'Tr0ub4dor&3' });
    expect(checkSharePassword('pass word').ok).toBe(true);
    expect(checkSharePassword('x'.repeat(72)).ok).toBe(true);
  });

  it('rejects lengths bcrypt or the dialog cannot honour', () => {
    expect(checkSharePassword('short12')).toEqual({ ok: false, reason: 'too-short' });
    expect(checkSharePassword('x'.repeat(73))).toEqual({ ok: false, reason: 'too-long' });
  });

  it('rejects edge spaces and non-printable characters', () => {
    expect(checkSharePassword(' password1')).toEqual({ ok: false, reason: 'edge-space' });
    expect(checkSharePassword('password1 ')).toEqual({ ok: false, reason: 'edge-space' });
    expect(checkSharePassword('pass\tword1')).toEqual({ ok: false, reason: 'charset' });
    expect(checkSharePassword('pässwörd1')).toEqual({ ok: false, reason: 'charset' });
  });
});

describe('generateSharePassword', () => {
  it('returns 16 characters from the unambiguous alphabet, different each time', () => {
    const a = generateSharePassword();
    const b = generateSharePassword();
    expect(a).toHaveLength(16);
    expect([...a].every((c) => SHARE_PASSWORD_ALPHABET.includes(c))).toBe(true);
    expect(a).not.toBe(b);
    expect(SHARE_PASSWORD_ALPHABET).not.toMatch(/[0O1lI]/);
    expect(checkSharePassword(a).ok).toBe(true);
  });
});

describe('shareAuthRequestFromArgs', () => {
  it('says nothing when no protection argument is given (keep the stored setting)', () => {
    expect(shareAuthRequestFromArgs({})).toBeUndefined();
  });

  it('treats a password or username alone as "protect it"', () => {
    expect(shareAuthRequestFromArgs({ password: 'Tr0ub4dor&3' })).toEqual({
      enabled: true,
      user: undefined,
      password: 'Tr0ub4dor&3',
    });
    expect(shareAuthRequestFromArgs({ username: 'client' })).toEqual({
      enabled: true,
      user: 'client',
      password: undefined,
    });
  });

  it('lets require_password: false win over a password', () => {
    expect(shareAuthRequestFromArgs({ require_password: false, password: 'Tr0ub4dor&3' })?.enabled).toBe(
      false,
    );
    expect(shareAuthRequestFromArgs({ require_password: true })).toEqual({
      enabled: true,
      user: undefined,
      password: undefined,
    });
  });
});
