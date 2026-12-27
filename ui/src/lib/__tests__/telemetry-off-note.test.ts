import { describe, expect, it } from 'vitest';
import { telemetryOffKey } from '../telemetry-off-note';
import { localeLoaders, resources } from '../locales';

describe('the polls "usage data is off" note', () => {
  it('points at the Settings switch when that is what turned it off', () => {
    expect(telemetryOffKey('polls.telemetryOff', { telemetry: false })).toBe('polls.telemetryOffSettings');
  });

  it('keeps the ENVKIT_NO_TELEMETRY note otherwise', () => {
    expect(telemetryOffKey('polls.telemetryOff', undefined)).toBe('polls.telemetryOff');
    expect(telemetryOffKey('polls.telemetryOff', {})).toBe('polls.telemetryOff');
  });

  it('never tells a Settings-switch user to remove the environment variable', async () => {
    const all: [string, { translation: unknown }][] = [['en', resources.en]];
    for (const [lang, load] of Object.entries(localeLoaders)) all.push([lang, (await load()).default]);
    expect(all.length).toBe(7);
    for (const [lang, { translation }] of all) {
      const polls = (translation as { polls: Record<string, string> }).polls;
      for (const key of ['telemetryOffSettings']) {
        expect(polls[key], `${lang} ${key}`).toBeTruthy();
        expect(polls[key], `${lang} ${key}`).not.toContain('ENVKIT_NO_TELEMETRY');
      }
    }
  });
});
