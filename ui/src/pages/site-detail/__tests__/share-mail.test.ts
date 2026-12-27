import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { beforeAll, describe, expect, it, vi } from 'vitest';
import type { TFunction } from 'i18next';
import { SHARE_PROVIDERS, SHARE_PROVIDER_TRAITS } from '@shared/share-providers';
import { isMail, parseMail, shareError } from '@/lib/share-mail';

vi.mock('@/lib/envkit', () => ({ envkit: { share: {} } }));
vi.mock('@/lib/toast', () => ({ toast: { success: vi.fn(), error: vi.fn() }, useToast: () => vi.fn() }));
(globalThis as unknown as { document: unknown }).document = { documentElement: {} };
(globalThis as unknown as { window: unknown }).window = { envkit: {}, addEventListener: () => {}, removeEventListener: () => {} };

let mod: typeof import('../ShareMail');
let t: TFunction;

beforeAll(async () => {
  const { default: i18n } = await import('@/lib/i18n');
  await i18n.changeLanguage('en');
  t = i18n.t;
  mod = await import('../ShareMail');
});

const noop = () => {};
const list = (more: object) => renderToStaticMarkup(createElement(mod.MailList, { supported: true, saved: false, on: true, text: '', onToggle: noop, onText: noop, ...more }));

describe('only these people can open it', () => {
  // The same cases as mail_list in share_tunnel.rs: what the window lets through, the engine takes.
  it('knows an address', () => {
    for (const good of ['sara@example.com', '*@example.com', 'a.b+c@mail.example.co', "o'neil@x.co"]) expect(isMail(good), good).toBe(true);
    for (const bad of ['', 'sara', 'a@b', '@b.co', 'a@@b.co', 'a@b.co,x', 'a*@b.co', '*', 'a@*.co', '.a@b.co', 'a..b@c.co', 'a@-b.co', 'a@b.co.', 'سارة@example.com', 'a@bücher.de', `${'a'.repeat(250)}@b.co`])
      expect(isMail(bad), bad).toBe(false);
  });

  it('reads one address per line, and a pasted list', () => {
    expect(parseMail(' Sara@Example.com \n\n*@b.co\nsara@example.com')).toEqual({ list: ['sara@example.com', '*@b.co'], bad: null });
    expect(parseMail('a@b.co, c@b.co; d@b.co').list).toHaveLength(3);
    expect(parseMail('a@b.co\nSara').bad).toBe('Sara');
    expect(parseMail(' \n')).toEqual({ list: [], bad: null });
  });

  it('names the line that is no address', () => {
    expect(list({ text: 'a@b.co' })).toContain('Use *@example.com for a whole company.');
    const html = list({ text: 'a@b.co\nsara' });
    expect(html).toContain('This is not an email address: sara');
    expect(html).toContain('aria-invalid="true"');
    expect(html).toContain('dir="ltr"');
    expect(list({ text: Array.from({ length: 51 }, (_, i) => `a${i}@b.co`).join('\n') })).toContain('up to 50');
    expect(list({ on: false })).not.toContain('<textarea');
  });

  it('says why an empty list starts nothing, tied to the box', () => {
    for (const text of ['', ' \n ']) {
      const html = list({ text });
      const note = /aria-describedby="([^"]+)"/.exec(html)![1];
      expect(html).toMatch(new RegExp(`<div id="${note}">(?:(?!</div>).)*Add at least one address`));
      expect(html).not.toContain('aria-invalid="true"');
    }
    expect(list({ text: 'a@b.co' })).not.toContain('Add at least one address');
    expect(list({ on: false })).not.toContain('Add at least one address');
  });

  it('is only on offer where the addresses are checked', () => {
    expect(SHARE_PROVIDERS.filter((p) => SHARE_PROVIDER_TRAITS[p].supportsEmailList)).toEqual(['cloudflare']);
    const html = list({ supported: false, text: 'a@b.co' });
    expect(html).toContain('Works with a Cloudflare quick tunnel. Here, use a password.');
    expect(html).toContain('disabled=""');
    expect(html).not.toContain('checked=""');
    expect(html).not.toContain('anyone with the link can open');
    expect(list({ supported: false, saved: true })).toContain('anyone with the link can open the site unless you set a password');
  });

  it("says the engine's refusals in the app's language", () => {
    const key = ((k: string, o?: object) => `${k} ${JSON.stringify(o ?? {})}`) as unknown as TFunction;
    const client = "The email list needs a newer tunnel client. EnvKit could not download it: Couldn't download cloudflared. Nothing was shared.";
    expect(shareError(new Error(client), t)).toBe(client);
    expect(shareError(new Error(client), key)).toBe('siteDetail.share.mail.needsClient {"error":"Couldn\'t download cloudflared"}');
    expect(shareError("The tunnel client didn't take the email list, so everybody with the link could have opened the site. Nothing was shared.", key)).toContain('mail.ignored');
    expect(shareError(new Error('The email list works with a Cloudflare quick tunnel. Here, use a password.'), key)).toContain('mail.quickOnly');
    expect(shareError(new Error('This is not an email address: sara'), key)).toContain('mail.bad {"value":"sara"}');
    expect(shareError(new Error('Site not found: shop'), t)).toBe('Site not found: shop');
  });
});
