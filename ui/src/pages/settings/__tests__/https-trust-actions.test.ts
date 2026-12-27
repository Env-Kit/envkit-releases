import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { beforeAll, describe, expect, it } from 'vitest';

(globalThis as unknown as { document: unknown }).document = { documentElement: {} };
(globalThis as unknown as { window: unknown }).window = { envkit: {} };

let mod: typeof import('../HttpsTrustActions');

beforeAll(async () => {
  const { default: i18n } = await import('@/lib/i18n');
  await i18n.changeLanguage('en');
  mod = await import('../HttpsTrustActions');
});

const render = (trusted: boolean) =>
  renderToStaticMarkup(createElement(mod.HttpsTrustActions, { trusted, onTrust: () => {}, onUntrust: () => {} }));

// #156: "trusted" only means the CA is in the OS store. The Trust button used
// to be disabled then, so a user whose browser still rejected the site had no
// way to run the trust step again.
describe('Settings → HTTPS trust actions', () => {
  it('offers the primary Trust button while the CA is not trusted', () => {
    const html = render(false);
    expect(html).toContain('Trust SSL certificate');
    expect(html).not.toContain('Remove trust');
    expect(html).not.toMatch(/\sdisabled=/);
  });

  it('still offers an enabled "Trust again" once the CA is trusted', () => {
    const html = render(true);
    expect(html).toContain('Trust again');
    expect(html).toContain('Remove trust');
    expect(html).toContain('Browser still warns?');
    expect(html).not.toMatch(/\sdisabled=/);
  });
});
