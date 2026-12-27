import i18n from 'i18next';
import { describe, expect, it } from 'vitest';
// Import every per-language bundle directly — `resources` from ../locales only
// carries English now that the other languages are code-split.
import en from '../locales/en';
import ar from '../locales/ar';
import de from '../locales/de';
import fa from '../locales/fa';
import es from '../locales/es';

const resources = { en, ar, de, fa, es };

/**
 * The projects-dir notes used to hardcode "%LOCALAPPDATA%\envkit\projects" and
 * ignored the configured projects directory (envkit-releases #67). They must now
 * interpolate the live value — including a Windows path, which i18next's default
 * HTML escaping must leave intact.
 */
describe('projects-dir notes interpolate {{dir}}', () => {
  const t = i18n.createInstance();
  t.init({ lng: 'en', fallbackLng: 'en', resources: resources as never });

  const KEYS = ['sites.laravelCreatesNote', 'sites.nodeCreatesNote', 'sites.cloneNote'];

  it.each(KEYS)('%s renders the configured dir verbatim', (key) => {
    const dir = 'C:\\EnvKit\\projects';
    const out = t.t(key, { dir });
    expect(out).toContain(dir);
    expect(out).not.toContain('{{dir}}');
    expect(out).not.toContain('%LOCALAPPDATA%');
  });

  it('no bundled language hardcodes the old default path', () => {
    expect(JSON.stringify(resources)).not.toContain('%LOCALAPPDATA%');
  });
});
