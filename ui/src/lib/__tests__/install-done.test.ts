import { beforeAll, describe, expect, it } from 'vitest';
import i18n from 'i18next';
import en from '../locales/en';
import { installDoneText } from '../install-done';

beforeAll(async () => {
  await i18n.init({ lng: 'en', resources: { en }, interpolation: { escapeValue: false } });
});

describe('installDoneText', () => {
  it('says that a second PHP leaves the default alone and where to use it', () => {
    const text = installDoneText({ serviceId: 'php', version: '8.3.37', message: 'Installed beside 8.5.13, which stays the default' }, 'PHP');
    expect(text).toContain('PHP 8.3.37 is installed next to PHP 8.5.13, which stays the default');
    expect(text).toContain("on a site's page");
  });
  it('names MySQL as MySQL', () => {
    expect(installDoneText({ serviceId: 'mysql', version: '8.4.3', message: 'Installed successfully' }, 'MariaDB')).toBe('MySQL 8.4.3 is installed.');
    expect(installDoneText({ serviceId: 'mysql', version: '11.8.10', message: 'Installed successfully' }, 'MariaDB')).toBe('MariaDB 11.8.10 is installed.');
  });
  it('names any other service', () => {
    expect(installDoneText({ serviceId: 'nginx', version: '1.30.7', message: 'Installed successfully' }, 'Nginx')).toBe('Nginx is installed.');
  });
});
