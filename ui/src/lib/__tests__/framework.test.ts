import { describe, expect, it } from 'vitest';
import { SITE_FRAMEWORK_CHOICES, frameworkPickerOptions, siteFrameworkOptions, siteLogoId, siteStackLabel, stackNamesSite } from '../framework';

describe('site stack labels', () => {
  const statamic = { id: 'statamic' as const, label: 'Statamic 6', version: '6' };

  it('names a Laravel-served Statamic site Statamic', () => {
    const site = { framework: 'laravel', stack: statamic };
    expect(stackNamesSite(site)).toBe(true);
    expect(siteStackLabel(site)).toBe('Statamic 6');
    expect(siteLogoId(site)).toBe('statamic');
  });

  it('keeps the framework label for a plain Laravel site', () => {
    const site = { framework: 'laravel', stack: { id: 'laravel' as const, label: 'Laravel 12' } };
    expect(stackNamesSite(site)).toBe(false);
    expect(siteStackLabel(site)).toBe('Laravel');
    expect(siteLogoId(site)).toBe('laravel');
  });

  it('still prefers the stack for generic PHP sites', () => {
    const site = { framework: 'generic', stack: { id: 'codeigniter' as const, label: 'CodeIgniter 4' } };
    expect(siteStackLabel(site)).toBe('CodeIgniter 4');
  });

  it('names a Node site by its NestJS stack, keeping the Node logo', () => {
    const site = { framework: 'node', nodeStack: { id: 'nestjs' as const, label: 'NestJS' } };
    expect(siteStackLabel(site)).toBe('NestJS');
    expect(siteLogoId(site)).toBe('node');
    expect(siteStackLabel({ framework: 'node' })).toBe('Node');
  });
});

describe('frameworkPickerOptions', () => {
  // The Site → Configuration → Framework list as it shipped before #169:
  // "the popup list is in a scrambled order … I missed that WordPress was on the list".
  const shipped = ['laravel', 'wordpress', 'generic', 'node', 'nextjs', 'nuxtjs', 'vite', 'angular'] as const;

  it('orders the picker alphabetically by the label the user reads', () => {
    expect(frameworkPickerOptions(shipped).map((o) => o.label)).toEqual([
      'Angular',
      'Laravel',
      'Next.js',
      'Node',
      'Nuxt',
      'React · Vite',
      'Static',
      'WordPress',
    ]);
  });

  it('keeps every value paired with its own label and drops nothing', () => {
    const options = frameworkPickerOptions(shipped);
    expect(options.map((o) => o.value).sort()).toEqual([...shipped].sort());
    for (const o of options) expect(o.label).toBe(siteStackLabel({ framework: o.value }));
    // "Static" is the `generic` key: a key sort would have put it third.
    expect(options.findIndex((o) => o.value === 'generic')).toBe(6);
  });
});

// "Reverse proxy" stayed English on the Dashboard, the Sites page and a site's own page.
describe('labels in the user\'s language', () => {
  const t = (key: string) => (key === 'sites.newProxy' ? 'Обратный прокси' : key);

  it('translates "Reverse proxy" and leaves the names alone', () => {
    expect(siteStackLabel({ framework: 'proxy' }, t)).toBe('Обратный прокси');
    expect(siteStackLabel({ framework: 'laravel' }, t)).toBe('Laravel');
    expect(siteStackLabel({ framework: 'proxy' })).toBe('Reverse proxy');
  });

  it('the picker still sorts by the label shown', () => {
    const at = (list: { value: string }[]) => list.findIndex((o) => o.value === 'proxy');
    expect(at(siteFrameworkOptions('proxy', t))).toBe(SITE_FRAMEWORK_CHOICES.length);
    expect(at(siteFrameworkOptions('proxy'))).toBe(siteFrameworkOptions('proxy').findIndex((o) => o.label === 'Static') - 1);
  });
});

describe('SITE_FRAMEWORK_CHOICES', () => {
  it('offers Laravel for Rust and Laravel for Go, so a detected Rust app is shown and can be pinned', () => {
    const labels = frameworkPickerOptions(SITE_FRAMEWORK_CHOICES).map((o) => o.label);
    expect(labels).toContain('Laravel (Rust)');
    expect(labels).toContain('Laravel (Go)');
    expect(labels.indexOf('Laravel')).toBeLessThan(labels.indexOf('Laravel (Go)'));
    expect(labels.indexOf('Laravel (Go)')).toBeLessThan(labels.indexOf('Laravel (Rust)'));
  });

  it('always lists the current framework, so the select is never empty', () => {
    for (const f of ['laravel-rust', 'proxy', 'django']) {
      expect(siteFrameworkOptions(f).filter((o) => o.value === f)).toHaveLength(1);
    }
    expect(siteFrameworkOptions('laravel')).toHaveLength(SITE_FRAMEWORK_CHOICES.length);
  });

  it('keeps every framework the old list had', () => {
    for (const f of ['laravel', 'wordpress', 'generic', 'node', 'nextjs', 'nuxtjs', 'vite', 'angular']) {
      expect(SITE_FRAMEWORK_CHOICES).toContain(f);
    }
  });
});

// The onboarding wizard names an inspected project folder this way (projects.inspect sends `stack`).
it('a plain PHP folder is PHP, a plain HTML one is static', () => {
  expect(siteStackLabel({ framework: 'generic', stack: { id: 'php', label: 'PHP' } })).toBe('PHP');
  expect(siteStackLabel({ framework: 'generic', stack: { id: 'static', label: 'Static' } })).toBe('Static');
});
