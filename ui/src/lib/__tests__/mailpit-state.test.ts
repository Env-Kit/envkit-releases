import { describe, expect, it } from 'vitest';
import { canListMail, mailpitCard } from '../mailpit-state';

describe('mailpitCard (#167)', () => {
  it('shows the inbox only while the engine says running', () => {
    expect(mailpitCard(true, { state: 'running' })).toEqual({ kind: 'inbox' });
    expect(mailpitCard(true, { state: 'stopped' })).toEqual({ kind: 'stopped' });
    expect(mailpitCard(true, { state: 'not_configured' })).toEqual({ kind: 'stopped' });
  });

  it('is "not installed" before anything else, whatever the state', () => {
    expect(mailpitCard(false, { state: 'running' })).toEqual({ kind: 'not-installed' });
    expect(mailpitCard(false, { state: 'error', message: 'x' })).toEqual({ kind: 'not-installed' });
  });

  it('surfaces the engine message for an error state instead of calling it stopped', () => {
    const message =
      'Port 8025 is held by a leftover mailpit process from an earlier run of EnvKit, not by the running mailpit (PID 4321). Start mailpit again to clean it up.';
    expect(mailpitCard(true, { state: 'error', message })).toEqual({ kind: 'error', message });
    expect(mailpitCard(true, { state: 'error' })).toEqual({ kind: 'error', message: '' });
  });
});

describe('canListMail', () => {
  it('asks for the inbox only when Mailpit is installed and running', () => {
    expect(canListMail(mailpitCard(true, { state: 'running' }))).toBe(true);
    expect(canListMail(mailpitCard(false, { state: 'stopped' }))).toBe(false);
    expect(canListMail(mailpitCard(true, { state: 'stopped' }))).toBe(false);
    expect(canListMail(mailpitCard(true, { state: 'error', message: 'x' }))).toBe(false);
  });
});
