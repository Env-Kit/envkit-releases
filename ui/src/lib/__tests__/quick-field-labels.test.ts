import { describe, expect, it, vi } from 'vitest';
import en from '../locales/en';

vi.mock('@/lib/envkit', () => ({ envkit: { platform: 'linux' } }));
vi.mock('../envkit', () => ({ envkit: { platform: 'linux' } }));

// The quick-settings forms show `t(labelKey)`. The keys are data, not literal t('…') calls,
// so the keys-used test does not see them: a missing one would draw its raw key as the label.
describe('quick-settings field labels', () => {
  it('every field has a label key that exists in en and matches its English label', async () => {
    const c = await import('../constants');
    const bundle = (en as { translation: Record<string, unknown> }).translation;
    const lookup = (key: string): unknown => key.split('.').reduce<unknown>((v, part) => (v && typeof v === 'object' ? (v as Record<string, unknown>)[part] : undefined), bundle);
    const all = [...c.PHP_QUICK_FIELDS, ...c.NGINX_QUICK_FIELDS, ...c.PMA_QUICK_FIELDS, ...c.MYSQL_QUICK_FIELDS];
    expect(all.length).toBeGreaterThan(30);
    for (const f of all) {
      expect(f.labelKey, f.key).toBeTruthy();
      expect(lookup(f.labelKey as string), f.labelKey).toBe(f.label);
    }
  });
});
