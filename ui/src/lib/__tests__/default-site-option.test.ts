import { describe, expect, it } from 'vitest';
import en from '../locales/en';
import ar from '../locales/ar';
import de from '../locales/de';
import fa from '../locales/fa';
import es from '../locales/es';
import id from '../locales/id';

// #211: "You might want to update the menu option from "EnvKit dashboard (list all sites)" to
// "Show 404" until the dashboard functionality is returned." The new app has no dashboard page:
// with no default site, localhost and 127.0.0.1 answer with the 404 (render.rs loopback_404_block).
const bundles = { en, ar, de, fa, es, id } as const;

describe('Settings → Default site wording', () => {
  for (const [code, bundle] of Object.entries(bundles)) {
    it(`${code}: the empty choice and its hint promise no dashboard`, () => {
      const ws = bundle.translation.settings.webServer as Record<string, string>;
      expect(ws.dashboardOption).toBeUndefined();
      expect(ws.noDefaultSiteOption).toContain('404');
      expect(ws.defaultSiteHint).toContain('404');
      for (const text of [ws.noDefaultSiteOption, ws.defaultSiteHint]) {
        expect(text).not.toMatch(/dashboard|EnvKit dashboard \(list all sites\)|لوحة|داشبورد|Panel de/i);
      }
    });
  }
});
