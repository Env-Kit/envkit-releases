import { describe, expect, it } from 'vitest';
import { PROJECT_CONFIG_REASON_CODES } from '../../../../shared/project-config';
import en from '../locales/en';
import ar from '../locales/ar';
import de from '../locales/de';
import fa from '../locales/fa';
import es from '../locales/es';
import id from '../locales/id';
import ru from '../locales/ru';

const placeholders = (text: string) => [...new Set([...text.matchAll(/\{\{(\w+)\}\}/g)].map((m) => m[1]))].sort();

describe('envkit.json plan reasons', () => {
  it('every reason code the engine can send has a translation with the same placeholders in every language', () => {
    for (const [code, bundle] of Object.entries({ en, ar, de, fa, es, id, ru })) {
      const reasons = bundle.translation.siteDetail.projectConfig.reason as Record<string, string>;
      for (const reason of PROJECT_CONFIG_REASON_CODES) {
        expect(reasons[reason], `${code}: siteDetail.projectConfig.reason.${reason}`).toBeTruthy();
        expect(placeholders(reasons[reason]), `${code}: ${reason}`).toEqual(
          placeholders((en.translation.siteDetail.projectConfig.reason as Record<string, string>)[reason]),
        );
      }
    }
  });
});
