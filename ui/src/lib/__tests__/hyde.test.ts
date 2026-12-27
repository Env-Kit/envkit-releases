import { describe, expect, it } from 'vitest';
import { frameworkLabel, frameworkLogoId, SITE_FRAMEWORK_CHOICES } from '../framework';
import { siteRuntime } from '../dashboard-model';
import { hydeState } from '../hyde';

describe('HydePHP sites (#269)', () => {
  it('tells live, built, off and failed apart', () => {
    expect(hydeState({ dev_server: undefined })).toBe('off');
    expect(hydeState({ dev_server: { enabled: true }, devServerStatus: { name: 'x', state: 'running' } })).toBe('live');
    expect(hydeState({ dev_server: { enabled: true }, devServerStatus: { name: 'x', state: 'error' } })).toBe('failed');
    expect(hydeState({ dev_server: { enabled: true, mode: 'prod' } })).toBe('built');
    // Back from the built site with the preview off: `mode` alone is stored.
    expect(hydeState({ dev_server: { mode: 'dev' } as never })).toBe('off');
  });

  it('has its own label, logo and Framework choice, and runs on PHP', () => {
    expect(frameworkLabel('hyde')).toBe('HydePHP');
    expect(frameworkLogoId('hyde')).toBe('hyde');
    expect(SITE_FRAMEWORK_CHOICES).toContain('hyde');
    expect(siteRuntime({ framework: 'hyde' })).toBe('php');
    expect(siteRuntime({ framework: 'hyde', dev_server: { enabled: true } })).toBe('php');
  });
});
