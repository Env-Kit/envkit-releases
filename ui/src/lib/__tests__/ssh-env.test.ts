import { describe, expect, it } from 'vitest';
import type { SshSession } from '@shared/ssh';
import { allEnvs, chipStyle, envCss, envOf, tabColor } from '../ssh-env';
import { groupSessions } from '../ssh';

const t = (k: string) => k.replace('ssh.env.', '').toUpperCase();
const session = (over: Partial<SshSession>): SshSession => ({ id: 'a', name: 'shop', host: 'h', port: 22, user: 'root', auth: 'envkit', favorite: false, followCwd: true, shellIntegration: true, hasPassword: false, hasPassphrase: false, aiAllowed: false, ...over });

describe('environment tags', () => {
  const envs = allEnvs([{ id: 'e1', name: 'QA', color: 'violet', warn: false }, { id: 'e2', name: 'Acme live', color: 'blue', warn: true }], t);

  it('lists the built-ins first (names through i18n), then the custom ones A–Z', () => {
    expect(envs.map((e) => e.id)).toEqual(['local', 'testing', 'dev', 'staging', 'production', 'e2', 'e1']);
    expect(envs.find((e) => e.id === 'production')).toMatchObject({ name: 'PRODUCTION', warn: true, builtin: true });
    expect(envs.find((e) => e.id === 'e1')?.builtin).toBe(false);
  });

  it('a missing or deleted tag is none', () => {
    expect(envOf(session({}), envs)).toBeNull();
    expect(envOf(session({ env: 'gone' }), envs)).toBeNull();
    expect(envOf(session({ env: 'e1' }), envs)?.name).toBe('QA');
  });

  it('the session color wins; the tag colors the tab only without one; warn tags are danger', () => {
    expect(tabColor(session({ color: '#f472b6', env: 'production' }), envs)).toBe('#f472b6');
    expect(tabColor(session({ env: 'production' }), envs)).toBe('var(--danger)');
    expect(tabColor(session({ env: 'e2' }), envs)).toBe('var(--danger)');
    expect(tabColor(session({ env: 'e1' }), envs)).toBe('#a78bfa');
    expect(tabColor(session({}), envs)).toBeUndefined();
    expect(tabColor(null, envs)).toBeUndefined();
  });

  it('colors: palette keys, hex, anything else neutral; chips have no fill', () => {
    expect(envCss('teal')).toBe('var(--primary)');
    expect(envCss('#123abc')).toBe('#123abc');
    expect(envCss('url(x)')).toBe('var(--text-muted)');
    expect(chipStyle(envs[0])).toEqual({ color: 'var(--text-muted)', borderColor: 'color-mix(in srgb, var(--text-muted) 40%, var(--background))' });
  });

  it('filters and searches the list by tag', () => {
    const all = [session({ id: 'a', name: 'shop', env: 'production' }), session({ id: 'b', name: 'blog', env: 'e1' }), session({ id: 'c', name: 'pi' })];
    const name = (s: SshSession) => envOf(s, envs)?.name;
    expect(groupSessions(all, { kind: 'env', env: 'production' }, '', name).flatMap((g) => g.sessions.map((s) => s.id))).toEqual(['a']);
    expect(groupSessions(all, { kind: 'all' }, 'qa', name).flatMap((g) => g.sessions.map((s) => s.id))).toEqual(['b']);
  });
});
