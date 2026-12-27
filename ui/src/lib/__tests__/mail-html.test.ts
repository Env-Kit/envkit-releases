import { describe, expect, it } from 'vitest';
import { MAIL_FRAME_SANDBOX, cssImageUrls, hasRemoteImages, mailFrameHtml, mailLocalHosts, srcsetUrls, type PreparedMail } from '../mail-html';

// #159: links in a Mailpit message body did nothing. The frame must let a click
// become a popup (main's setWindowOpenHandler opens http/https externally and
// denies the window) without granting anything else.
// What a real browser makes of a mail is in mail-frame.browser.test.ts.
describe('mail-html', () => {
  it('sandbox allows popups and nothing that would let the email act', () => {
    const flags = MAIL_FRAME_SANDBOX.split(/\s+/);
    expect(flags).toContain('allow-popups');
    for (const unsafe of [
      'allow-scripts',
      'allow-same-origin',
      'allow-forms',
      'allow-top-navigation',
      'allow-top-navigation-by-user-activation',
      'allow-popups-to-escape-sandbox',
    ]) {
      expect(flags).not.toContain(unsafe);
    }
  });

  const mail: PreparedMail = { doctype: '<!DOCTYPE html>', base: '', html: '<html><p>x</p></html>', imageOrigins: ['https://t.example'] };

  it('starts the document with the policy, and lets images in only when asked', () => {
    const head = (more: string) =>
      `<!DOCTYPE html><base target="_blank"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; font-src data:; ` +
      `img-src data: blob: https://localhost:* http://localhost:* https://127.0.0.1:* http://127.0.0.1:* https://*.test:* http://*.test:*${more}">` +
      '<meta http-equiv="x-dns-prefetch-control" content="off"><html><p>x</p></html>';
    expect(mailFrameHtml(mail, { remoteImages: false, localHosts: ['*.test'] })).toBe(head(''));
    expect(mailFrameHtml(mail, { remoteImages: true, localHosts: ['*.test'] })).toBe(head(' https: http:'));
  });

  it('offers to load images unless they all come from this computer', () => {
    const from = (...imageOrigins: string[]) => hasRemoteImages({ ...mail, imageOrigins }, ['*.test', 'shop.app']);
    expect(from('https://shop.test', 'http://a.b.test', 'https://shop.app', 'http://127.0.0.1', 'https://localhost')).toBe(false);
    for (const origin of ['https://t.example', 'https://shop.test.example', 'https://nottest', 'https://cdn.shop.app']) expect(from('https://shop.test', origin), origin).toBe(true);
  });

  // `.app` and `.dev` are full of real websites: `*.app` let a tracking picture on vercel.app in.
  it('takes a whole TLD for this computer only when the TLD is kept for local use', () => {
    const sites = [
      { hostname: 'Shop.app', aliases: ['www.shop.app', '*.shop.app'] },
      { hostname: 'live.example.com', publicNames: ['live.example.com'] },
      { hostname: 'moved.example.com', publicNames: ['moved.example.com'], publicHosts: true },
      { hostname: 'off.app', enabled: false },
      { hostname: 'x.test"><img src=https:' },
    ];
    expect(mailLocalHosts('test', [{ hostname: 'shop.test' }])).toEqual(['*.test']);
    expect(mailLocalHosts('app', sites)).toEqual(['shop.app', 'www.shop.app', 'moved.example.com']);
    expect(mailLocalHosts('dev', [])).toEqual([]);
    expect(mailLocalHosts('x"> <img src=https:', [])).toEqual([]);
  });

  it('finds the addresses in a srcset and in CSS', () => {
    expect(srcsetUrls('data:image/gif;base64,AA 1x, https://t.example/a,b.png 2x,https://t.example/c.png')).toEqual(['data:image/gif;base64,AA', 'https://t.example/a,b.png', 'https://t.example/c.png']);
    expect(cssImageUrls(`a{background:url( 'https://t.example/p.gif' )} b{background:/**/image-set("https://t.example/q.png" 1x)}`)).toEqual(['https://t.example/p.gif', 'https://t.example/q.png']);
    expect(cssImageUrls('@import url(https://f.example/a.css); @font-face{src:url(https://f.example/a.woff2)} /* url(https://f.example/x) */ a{filter:url(https://f.example/f.svg#a)}')).toEqual([]);
  });
});

// #159 again on 1.0.7 ("same issue happens again.. its comes in 1.0.7"): the new app's
// main window had no new-window handler, and wry then drops every popup request, so the
// frame's popups never reached the browser. The window must open http(s) externally and
// deny the window, like Electron's setWindowOpenHandler.
describe('mail links in the Tauri shell', () => {
  it('main window opens popup links in the browser and denies the window', async () => {
    const { readFileSync } = await import('node:fs');
    const { resolve } = await import('node:path');
    const src = readFileSync(resolve(__dirname, '../../../../desktop/src/main.rs'), 'utf8');
    const at = src.indexOf('main = main.on_new_window(');
    expect(at).toBeGreaterThan(-1);
    const handler = src.slice(at, src.indexOf('});', at));
    expect(handler).toMatch(/"http" \| "https"/);
    expect(handler).toContain('open_external(url.to_string())');
    expect(handler).toContain('NewWindowResponse::Deny');
    expect(handler).not.toContain('NewWindowResponse::Allow');
  });
});
