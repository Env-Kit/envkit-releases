import { describe, expect, it } from 'vitest';
import { siteDevView, siteScriptsPath } from '../site-dev';

describe('siteDevView', () => {
  it('shows only Start for a stopped process', () => {
    expect(siteDevView({ kind: 'devServer', state: 'stopped' })).toMatchObject({
      labelKey: null,
      tone: 'neutral',
      action: 'start',
      actionLabelKey: 'startServer',
      canShowOutput: true,
    });
    // A dev script that never ran has no output to show.
    expect(siteDevView({ kind: 'script', state: 'stopped' })).toMatchObject({
      labelKey: null,
      action: 'start',
      actionLabelKey: 'startScript',
      canShowOutput: false,
    });
  });

  it('shows the state and Stop while running', () => {
    expect(siteDevView({ kind: 'script', state: 'running' })).toMatchObject({
      labelKey: 'running',
      tone: 'running',
      action: 'stop',
      actionLabelKey: 'stopScript',
      canShowOutput: true,
    });
    expect(siteDevView({ kind: 'devServer', state: 'running' }).actionLabelKey).toBe('stopServer');
  });

  it('shows failures with their cause hint and a Start to retry', () => {
    expect(siteDevView({ kind: 'devServer', state: 'failed' })).toMatchObject({
      labelKey: 'failed',
      tone: 'error',
      hintKey: 'failedServer',
      action: 'start',
    });
    expect(siteDevView({ kind: 'script', state: 'failed', exitCode: 1 }).hintKey).toBe('failedCode');
    expect(siteDevView({ kind: 'script', state: 'failed', exitCode: null }).hintKey).toBe('failedScript');
  });

  it('shows an external Vite as running with nothing to press', () => {
    expect(siteDevView({ kind: 'script', state: 'external' })).toMatchObject({
      labelKey: 'external',
      tone: 'running',
      hintKey: 'externalHint',
      action: null,
      actionLabelKey: null,
      canShowOutput: false,
    });
  });
});

describe('siteScriptsPath', () => {
  it('links to the Scripts page, optionally with a run selected', () => {
    expect(siteScriptsPath('my app')).toBe('/sites/my%20app?tab=scripts');
    expect(siteScriptsPath('blog', 'dev')).toBe('/sites/blog?tab=scripts&output=dev');
  });
});
