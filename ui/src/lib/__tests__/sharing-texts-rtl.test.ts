import { describe, expect, it } from 'vitest';
import ar from '../locales/ar';
import fa from '../locales/fa';

type Texts = { [key: string]: string | Texts };

const flat = (texts: Texts, at = ''): [string, string][] =>
  Object.entries(texts).flatMap(([k, v]) => (typeof v === 'string' ? [[at + k, v] as [string, string]] : flat(v, `${at}${k}.`)));

const sharing = (bundle: { translation: unknown }): [string, string][] =>
  flat(bundle.translation as Texts).filter(([k]) => /^(siteDetail\.share|settings\.sharing\.|sites\.shareMark\.|ux\.error\.share)/.test(k));

/** Everyday Egyptian words and verb forms, which don't belong next to the formal Arabic of the app. */
const WORDS = 'مفيش|مش|لسه|عشان|علشان|ده|دي|دول|لحد|تاني|تانية|اللي|زي|كده|دلوقتي|معاه|معاك|حد|جوه|بره|برا|بس|لوحدها|طول|هتفضل|دوس|شوف|شيله|اديله|متشارك|الدومين|الإيميل|سيرفر|ممكن';
const VERBS = '(?:بي|بت|بن|هي|هت|هن)[\\u0621-\\u064a]{3,}';
const COLLOQUIAL = new RegExp(`(?<![\\u0621-\\u0652])(?:[وف]?(?:${WORDS})|[وف]?${VERBS})(?![\\u0621-\\u0652])`, 'u');
// Formal words that look like one of the verb forms.
const FORMAL = /بينما|بيانات\S*|بنا[ءؤ]\S*|بتوكن|بتاريخ|بتحميل/gu;

describe('the sharing texts in right-to-left languages', () => {
  it('are formal Arabic', () => {
    const texts = sharing(ar);
    expect(texts.length).toBeGreaterThan(150);
    expect(texts.filter(([, v]) => COLLOQUIAL.test(v.replace(FORMAL, '')))).toEqual([]);
  });

  it.each([
    ['ar', ar],
    ['fa', fa],
  ])('%s: an email address with a star keeps its order', (_, bundle) => {
    const mail = sharing(bundle).filter(([k]) => k.startsWith('siteDetail.share.mail.'));
    expect(mail.length).toBeGreaterThan(5);
    for (const [key, text] of mail) {
      const outside = text.replace(/[\u2066\u2068][^\u2069]*\u2069/gu, '');
      expect(outside, key).not.toMatch(/@|\{\{(?:value|error)\}\}/);
    }
  });
});
