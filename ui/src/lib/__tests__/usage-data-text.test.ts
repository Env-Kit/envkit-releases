import { describe, expect, it } from 'vitest';

const LANGS = ['en', 'ar', 'de', 'es', 'fa', 'id', 'ru'] as const;
/** "anonymous" in each bundled language. */
const ANONYMOUS = /anonym|anónim|anonim|مجهول|ناشناس|анонимн/i;

type Texts = {
  settings: { about: { telemetryLabel: string; telemetryHint: string } };
  polls: { telemetryOff: string; telemetryOffSettings: string; oneVote: string };
  feedback: { offNote: string; envNote: string };
  featureRequest: { offNote: string };
};

// Usage data carries an ID that stays the same for the computer (telemetry.rs, `hwid`).
describe('texts about usage data', () => {
  it.each(LANGS)('%s: never calls it anonymous, and names the ID', async (lang) => {
    const mod = (await import(`../locales/${lang}.ts`)) as { default: { translation: Texts } };
    const t = mod.default.translation;
    const all = [t.settings.about.telemetryLabel, t.settings.about.telemetryHint, t.polls.telemetryOff, t.polls.telemetryOffSettings, t.polls.oneVote, t.feedback.offNote, t.feedback.envNote, t.featureRequest.offNote];
    for (const text of all) expect(text).not.toMatch(ANONYMOUS);
    expect(t.settings.about.telemetryHint).toMatch(/\bID\b|معرّف|شناسه|Zufalls-ID/);
  });
});
