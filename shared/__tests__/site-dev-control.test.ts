import { describe, expect, it } from 'vitest';
import {
  devServerDevState,
  scriptDevState,
  siteDevAction,
  siteDevKind,
  type SiteDevKindInput,
} from '../site-dev-control';

const base: SiteDevKindInput = {
  isNode: false,
  isProxy: false,
  enabled: true,
  serveMode: 'dev',
  hasPackageJson: true,
  hasDevScript: true,
};

describe('siteDevKind', () => {
  it('gives Node sites the managed dev server, whatever their scripts', () => {
    expect(siteDevKind({ ...base, isNode: true })).toBe('devServer');
    expect(siteDevKind({ ...base, isNode: true, hasDevScript: false })).toBe('devServer');
  });

  it('gives no control to a Node site served in production mode', () => {
    expect(siteDevKind({ ...base, isNode: true, serveMode: 'prod' })).toBeNull();
  });

  it('gives PHP sites with a dev script the in-app script run', () => {
    expect(siteDevKind(base)).toBe('script');
    expect(siteDevKind({ ...base, serveMode: 'prod' })).toBe('script');
  });

  it('gives no control without a dev script or package.json', () => {
    expect(siteDevKind({ ...base, hasDevScript: false })).toBeNull();
    expect(siteDevKind({ ...base, hasPackageJson: false })).toBeNull();
    expect(siteDevKind({ ...base, isNode: true, hasPackageJson: false })).toBeNull();
  });

  it('gives no control to proxy or disabled sites', () => {
    expect(siteDevKind({ ...base, isProxy: true })).toBeNull();
    expect(siteDevKind({ ...base, enabled: false })).toBeNull();
    expect(siteDevKind({ ...base, isNode: true, enabled: false })).toBeNull();
  });
});

describe('devServerDevState', () => {
  it('maps the managed process state honestly', () => {
    expect(devServerDevState('running')).toBe('running');
    expect(devServerDevState('error')).toBe('failed');
    expect(devServerDevState('stopped')).toBe('stopped');
    expect(devServerDevState('not_configured')).toBe('stopped');
    expect(devServerDevState(undefined)).toBe('stopped');
  });
});

describe('scriptDevState', () => {
  it('reports an in-app run that is running, even with a hot file', () => {
    expect(scriptDevState({ state: 'running' }, false)).toBe('running');
    expect(scriptDevState({ state: 'running' }, true)).toBe('running');
  });

  it('reports a live Vite started outside EnvKit as external', () => {
    expect(scriptDevState(undefined, true)).toBe('external');
    expect(scriptDevState({ state: 'failed' }, true)).toBe('external');
    expect(scriptDevState({ state: 'stopped' }, true)).toBe('external');
  });

  it('reports a non-zero exit as failed, a clean exit or Stop as stopped', () => {
    expect(scriptDevState({ state: 'failed' }, false)).toBe('failed');
    expect(scriptDevState({ state: 'exited' }, false)).toBe('stopped');
    expect(scriptDevState({ state: 'stopped' }, false)).toBe('stopped');
    expect(scriptDevState(undefined, false)).toBe('stopped');
  });
});

describe('siteDevAction', () => {
  it('stops what EnvKit runs, starts otherwise, and never touches an external Vite', () => {
    expect(siteDevAction({ kind: 'devServer', state: 'running' })).toBe('stop');
    expect(siteDevAction({ kind: 'script', state: 'running' })).toBe('stop');
    expect(siteDevAction({ kind: 'devServer', state: 'stopped' })).toBe('start');
    expect(siteDevAction({ kind: 'script', state: 'failed' })).toBe('start');
    expect(siteDevAction({ kind: 'script', state: 'external' })).toBeNull();
  });
});
