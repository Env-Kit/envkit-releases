// What a mail makes a browser do, in a real one: the policy, the parser and the look-ahead loads
// can't be judged from the text of the frame's document. Runs in the Edge or Chrome of this
// computer (ENVKIT_TEST_BROWSER names another Chromium) and is skipped where there is none.
import { spawn, type ChildProcess } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync } from 'node:fs';
import { rm } from 'node:fs/promises';
import http from 'node:http';
import net, { type AddressInfo } from 'node:net';
import { tmpdir, userInfo } from 'node:os';
import path from 'node:path';
import ts from 'typescript';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import type * as MailHtml from '../mail-html';

const BROWSER = [
  process.env.ENVKIT_TEST_BROWSER ?? '',
  'C:/Program Files (x86)/Microsoft/Edge/Application/msedge.exe',
  'C:/Program Files/Google/Chrome/Application/chrome.exe',
  '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
  '/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge',
  '/usr/bin/google-chrome',
  '/usr/bin/chromium',
].find((p) => p && existsSync(p));

type Opts = { remoteImages?: boolean; tld?: string; localHosts?: string[] };
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

const ROOT = path.resolve(__dirname, '../../../..');
/** The page's own policy, as index.html has it: the frame inherits it. */
const PAGE_POLICY = /<meta\s+http-equiv="Content-Security-Policy"[^>]*>/.exec(readFileSync(path.resolve(__dirname, '../../../index.html'), 'utf8'))![0];

let app: http.Server;
let internet: net.Server;
let dir = '';
/** Everything asked of the internet's stand-in: `http://host/path`, or `tls://host` for a connection. */
let asked: string[] = [];
/** Browsers still open, for a test that fails half-way. */
const running = new Set<ChildProcess>();
const home = userInfo().homedir;
/** Paths asked of this computer (Mailpit's stand-in is the app's own server). */
let local: string[] = [];

/** The host name in a TLS ClientHello. */
function tlsHost(hello: Buffer): string {
  return /[a-z0-9-]+(?:\.[a-z0-9-]+)*\.example/.exec(hello.toString('latin1'))?.[0] ?? 'unknown';
}

class Browser {
  private id = 0;
  private waiting = new Map<number, (m: { result?: unknown; error?: { message: string } }) => void>();
  private constructor(
    private readonly child: ChildProcess,
    private readonly ws: WebSocket,
    private readonly profile: string,
    private readonly debug: string,
  ) {
    ws.addEventListener('message', (m) => {
      const msg = JSON.parse(String(m.data));
      this.waiting.get(msg.id)?.(msg);
    });
  }

  private static async pages(debug: string): Promise<{ id: string; url: string; webSocketDebuggerUrl: string }[]> {
    const all = (await fetch(`${debug}/list`).then((r) => r.json())) as { id: string; type: string; url: string; webSocketDebuggerUrl: string }[];
    return all.filter((t) => t.type === 'page');
  }

  /** The address of a window the page opened, which is closed again; '' when none comes. */
  async opened(): Promise<string> {
    for (let i = 0; i < 100; i++) {
      const page = (await Browser.pages(this.debug)).find((p) => !p.url.startsWith('http://127.0.0.1:') && !/^(?:about:blank|edge:.*|chrome:.*|)$/.test(p.url));
      if (page) {
        await fetch(`${this.debug}/close/${page.id}`);
        return page.url;
      }
      await sleep(50);
    }
    return '';
  }

  /** Ends a browser that no longer answers. */
  kill(): void {
    this.child.kill();
  }

  static async open(): Promise<Browser> {
    const profile = mkdtempSync(path.join(dir, 'profile-'));
    const port = (internet.address() as AddressInfo).port;
    const child = spawn(
      BROWSER!,
      [
        '--headless=new',
        '--remote-debugging-port=0',
        `--user-data-dir=${profile}`,
        `--log-net-log=${path.join(profile, 'net.json')}`,
        `--host-resolver-rules=MAP *.example 127.0.0.1:${port}`,
        '--window-size=900,700',
        '--no-first-run',
        '--disable-extensions',
        '--disable-background-networking',
        'about:blank',
      ],
      // The suite's stand-in home (vitest.setup.ts) is no home for a browser: it would not listen.
      { stdio: 'ignore', env: { ...process.env, HOME: home, USERPROFILE: home, LOCALAPPDATA: path.join(home, 'AppData', 'Local') } },
    );
    running.add(child);
    child.once('exit', () => running.delete(child));
    const active = path.join(profile, 'DevToolsActivePort');
    for (let i = 0; i < 300; i++) {
      await sleep(100);
      if (!existsSync(active)) continue;
      const debug = `http://127.0.0.1:${readFileSync(active, 'utf8').split('\n')[0]}/json`;
      const page = (await Browser.pages(debug).catch(() => []))[0];
      if (!page) continue;
      const ws = new WebSocket(page.webSocketDebuggerUrl);
      await new Promise((r) => ws.addEventListener('open', r));
      const browser = new Browser(child, ws, profile, debug);
      await browser.send('Page.navigate', { url: `http://127.0.0.1:${(app.address() as AddressInfo).port}/` });
      for (let n = 0; n < 300; n++) {
        if (await browser.run('typeof show === "function"').catch(() => false)) return browser;
        await sleep(50);
      }
      throw new Error(`the page did not load: ${await browser.run('document.documentElement.outerHTML')}`);
    }
    throw new Error(`${BROWSER} did not start`);
  }

  send(method: string, params: object = {}): Promise<Record<string, unknown>> {
    return new Promise((resolve, reject) => {
      const id = ++this.id;
      this.waiting.set(id, (m) => (m.error ? reject(new Error(`${method}: ${m.error.message}`)) : resolve(m.result as Record<string, unknown>)));
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async run<T>(expression: string): Promise<T> {
    const r = (await this.send('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true, userGesture: true })) as {
      result: { value: T };
      exceptionDetails?: { exception?: { description?: string } };
    };
    if (r.exceptionDetails) throw new Error(r.exceptionDetails.exception?.description ?? 'failed in the page');
    return r.result.value;
  }

  /** Shows one mail in a frame like the Mail page's and waits until it has loaded. */
  show(html: string, opts: Opts = {}, more: Partial<MailHtml.MailSource> = {}): Promise<{ held: boolean; blocked: number; html: string }> {
    return this.run(`show(${JSON.stringify({ ID: 'm1', HTML: html, ...more })}, ${JSON.stringify(opts)})`);
  }

  /** Clicks where the mail is. It counts only once the frame is drawn, which a loaded page is not yet
   *  (and which waits while a window the page opened covers it). */
  async click(x: number, y: number): Promise<void> {
    await this.run('new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r)))');
    for (const type of ['mousePressed', 'mouseReleased']) await this.send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 });
  }

  /** Shows each mail in a frame of its own, a few at a time. */
  async showEach(mails: string[], opts: Opts = {}): Promise<void> {
    for (let i = 0; i < mails.length; i += 12) {
      await this.run(`Promise.all(${JSON.stringify(mails.slice(i, i + 12))}.map((HTML, n) => show({ ID: 'm1', HTML }, { ...${JSON.stringify(opts)}, keep: n > 0 })))`);
    }
  }

  /** Ends the browser and returns its record of everything it did on the network. */
  async close(): Promise<string> {
    const gone = new Promise((r) => this.child.once('exit', r));
    await this.send('Browser.close').catch(() => undefined);
    await gone;
    // The network service writes its record as it goes.
    const log = path.join(this.profile, 'net.json');
    for (let i = 0; i < 100 && !(existsSync(log) && readFileSync(log, 'utf8').trimEnd().endsWith('}')); i++) await sleep(100);
    return readFileSync(log, 'utf8');
  }
}

const PAGE = `<!doctype html><html><head>${PAGE_POLICY}<script type="module" src="/page.js"></script></head><body></body></html>`;
const PAGE_JS = `
  import * as mail from '/ui/src/lib/mail-html';
  window.show = function show(message, { remoteImages = false, tld = 'test', localHosts = mail.mailLocalHosts(tld, []), keep = false }) {
    if (!keep) document.querySelectorAll('iframe').forEach((f) => f.remove());
    let last = performance.now(), blocked = 0;
    const tick = () => { const now = performance.now(); blocked = Math.max(blocked, now - last); last = now; };
    const timer = setInterval(tick, 10);
    return new Promise((resolve) => {
      setTimeout(() => {
        const ready = mail.prepareMail(message, location.origin);
        const html = mail.mailFrameHtml(ready, { remoteImages, localHosts });
        const held = !remoteImages && mail.hasRemoteImages(ready, localHosts);
        const frame = document.createElement('iframe');
        frame.setAttribute('sandbox', mail.MAIL_FRAME_SANDBOX);
        frame.style.cssText = 'position:fixed;inset:0;width:900px;height:700px;border:0';
        frame.onload = () => setTimeout(() => { tick(); clearInterval(timer); resolve({ held, blocked, html: html.slice(0, 100000) }); }, 50);
        frame.srcdoc = html;
        document.body.append(frame);
      }, 50);
    });
  }
`;

beforeAll(async () => {
  if (!BROWSER) return;
  dir = mkdtempSync(path.join(tmpdir(), 'envkit-mail-frame-'));
  app = http.createServer((req, res) => {
    local.push(req.url ?? '');
    const source = path.join(ROOT, `${req.url}.ts`);
    const [type, body] =
      req.url === '/'
        ? ['text/html', PAGE]
        : req.url === '/page.js'
          ? ['text/javascript', PAGE_JS]
          : /^\/(?:ui|shared)\//.test(req.url ?? '') && existsSync(source)
            ? ['text/javascript', ts.transpileModule(readFileSync(source, 'utf8'), { compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 } }).outputText]
            : ['image/gif', ''];
    res.writeHead(200, { 'content-type': type }).end(body);
  });
  internet = net.createServer((socket) => {
    socket.on('error', () => undefined);
    socket.once('data', (d) => {
      const [, at, host] = /^\w+ (\S+) [\s\S]*?\r\nhost: ([^\r]+)/i.exec(d.toString('latin1')) ?? [];
      asked.push(host ? `http://${host}${at}` : `tls://${tlsHost(d)}`);
      socket.end(host ? 'HTTP/1.1 200 OK\r\nContent-Type: image/gif\r\nContent-Length: 0\r\nConnection: close\r\n\r\n' : '');
    });
  });
  await Promise.all([app, internet].map((s) => new Promise<void>((r) => s.listen(0, '127.0.0.1', r))));
});

afterAll(async () => {
  if (!BROWSER) return;
  await Promise.all([...running].map((child) => new Promise((r) => (child.once('exit', r), child.kill()))));
  app.close();
  internet.close();
  // The browser's other processes still write for a moment after it ended. Not rmSync: on Linux it does not try again.
  await rm(dir, { recursive: true, force: true, maxRetries: 20, retryDelay: 100 });
});

/** Each way to make a mail load something, `U` being its own address. The first group is images. */
const IMAGES: Record<string, string> = {
  img: '<img src="U">',
  srcset: '<img srcset="data:image/gif;base64,AA 1x, U 2x">',
  'srcset-only': '<img srcset="U 1x">',
  picture: '<picture><source srcset="U"><img alt=""></picture>',
  'alt-gt': '<img alt="a > b" src="U">',
  slash: '<img/src="U">',
  entity: '<img src="&#104;ttp&#58;//entity-HOST/x">',
  newline: '<img src="\n U \n">',
  'css-url': '<div style="background:url(U)">x</div>',
  'css-escape': '<div style="background:u\\72l(U)">x</div>',
  'css-image-set': `<div style='background:image-set("U" 1x)'>x</div>`,
  'css-list': '<ul><li style="list-style-image:url(U)">x</li></ul>',
  'css-content': '<style>.c::before{content:url(U)}</style><b class="c">x</b>',
  'css-after-import': '<style>@import url(https://nothing.example/a.css);.d{background:url(U)}</style><b class="d">x</b>',
  'css-comment': '<style>/* a */.e{background:/**/url(U)}</style><b class="e">x</b>',
  background: '<table background="U"><tr><td>x</td></tr></table>',
  'svg-image': '<svg><image href="U" width="9" height="9"/></svg>',
  'svg-xlink': '<svg><image xlink:href="U" width="9" height="9"/></svg>',
  poster: '<video poster="U"></video>',
  input: '<input type="image" src="U">',
  'broken-comment': '<!--><img src="U"> -->',
  'bang-comment': '<!-- a --!><img src="U"><!-- -->',
  'open-tag': '<img <p src="U">',
};
const OTHERS: Record<string, string> = {
  prerender: '<link rel="prerender" href="U">',
  prefetch: '<link rel="prefetch" href="U">',
  preload: '<link rel="preload" as="image" href="U">',
  modulepreload: '<link rel="modulepreload" href="U">',
  preconnect: '<link rel="preconnect" href="U">',
  'dns-prefetch': '<link rel="dns-prefetch" href="U">',
  stylesheet: '<link rel="stylesheet" href="U">',
  icon: '<link rel="icon" href="U">',
  manifest: '<link rel="manifest" href="U">',
  'dns-links': '<meta http-equiv="x-dns-prefetch-control" content="on"><a href="U">x</a>',
  refresh: '<meta http-equiv="refresh" content="0;url=U">',
  'looser-policy': `<meta http-equiv="Content-Security-Policy" content="default-src *"><script src="U"></script>`,
  import: '<style>@import url(U);</style>',
  'import-string': '<style>@import "U"</style>',
  font: '<style>@font-face{font-family:F;src:url(U)}p{font-family:F}</style><p>x</p>',
  script: '<script src="U"></script>',
  onerror: `<img src="data:," onerror="new Image().src='U'">`,
  speculation: `<script type="speculationrules">{"prerender":[{"source":"list","urls":["U"]}]}</script>`,
  iframe: '<iframe src="U"></iframe>',
  'iframe-srcdoc': `<iframe srcdoc="<img src='U'>"></iframe>`,
  object: '<object data="U"></object>',
  embed: '<embed src="U">',
  video: '<video src="U" autoplay></video>',
  'video-source': '<video autoplay><source src="U"></video>',
  audio: '<audio src="U" autoplay></audio>',
  track: '<video><track default src="U"></video>',
  'svg-use': '<svg><use href="U#a"/></svg>',
  'svg-filter': '<div style="filter:url(U#a)">x</div>',
  'shadow-root': '<div><template shadowrootmode="open"><link rel="prerender" href="U"><iframe src="U"></iframe></template></div>',
  noscript: '<noscript><link rel="preconnect" href="U"></noscript>',
  'comment-link': '<!--><link rel="prerender" href="U"> -->',
  'nested-forms': '<form><math><mtext></form><form><mglyph><style></math><link rel="prerender" href="U"><iframe src="U"></iframe>',
  'svg-style': '<svg></p><style><a title="</style><link rel=prerender href=U>">',
  'named-members': '<img name="write"><img name="querySelectorAll"><form><input name="getAttribute"></form><link rel="prerender" href="U">',
  attribution: '<img src="data:," attributionsrc="U">',
};
/** Everything in one mail, over http and https, each address with a name of its own. */
const every = (group: Record<string, string>) =>
  Object.entries(group)
    .flatMap(([name, html]) => ['http', 'https'].map((s) => html.replaceAll('U', `${s}://${name}-${s}.example/x`).replace('entity-HOST', `entity-${s}.example`)))
    .join('\n');

const alone = Object.entries({ ...OTHERS, ...IMAGES }).map(([name, html]) => every({ [name]: html }));

/** What may stand before the mail: text of the mail read before the policy leaves it without effect. */
const STARTS: Record<string, string> = {
  plain: '',
  doctype: '<!DOCTYPE html>',
  xhtml: '<?xml version="1.0"?>\n<!-- a --><!DOCTYPE html PUBLIC "-//W3C//DTD XHTML 1.0 Transitional//EN" "http://www.w3.org/TR/xhtml1/DTD/xhtml1-transitional.dtd">\n<html xmlns="http://www.w3.org/1999/xhtml"><head></head>',
  'image-between-comments': '<!-- a --><img src="http://start.example/p.gif"><!-- b --><!DOCTYPE html>',
  'no-break-space': '\u00a0<!DOCTYPE html>',
  'vertical-tab': '\v<!DOCTYPE html>',
  'two-boms': '\ufeff\ufeff<!DOCTYPE html>',
  'break-bom': '\n\ufeff<!DOCTYPE html>',
  'head-in-comment': '<!-- <head> --><img src="http://start.example/p.gif"><html><head></head>',
  'quote-in-doctype': '<!DOCTYPE html "><img src=http://start.example/p.gif>">',
};

// Generous limits: starting a browser takes half a minute on a machine that is busy with builds.
describe.skipIf(!BROWSER)('a mail in a real browser', { timeout: 240_000 }, () => {
  /** One browser for all tests but the first, which reads its network record. */
  let browser: Browser;
  const open = async () => (browser ??= await Browser.open());

  it('loads nothing from the internet by itself', async () => {
    asked = [];
    const browser = await Browser.open();
    for (const start of Object.values(STARTS)) {
      const { held } = await browser.show(start + every(OTHERS) + every(IMAGES));
      expect(held).toBe(true);
      await sleep(300);
    }
    // Alone as well: in one long mail, one open tag could hide what comes after it.
    await browser.showEach(alone);
    await sleep(1000);
    // The record does hold names: this one is asked for outside any mail.
    await browser.run(`fetch('https://control.example/', { mode: 'no-cors' }).catch(() => 0)`);
    const log = await browser.close();
    expect(asked.filter((a) => !a.includes('control'))).toEqual([]);
    expect(log).toContain('control.example');
    // No request, no connection, no name lookup.
    expect([...new Set(log.match(/[a-z0-9-]+\.example/g))]).toEqual(['control.example']);
  });

  it('loads its images, and only those, once asked', async () => {
    asked = [];
    await open();
    await browser.showEach(alone, { remoteImages: true });
    await sleep(1000);
    const names = new Set(asked.map((a) => /\/\/(.+)-https?\.example/.exec(a)?.[1]));
    // `srcset` leaves the choice of the picture to the browser.
    expect(Object.keys(IMAGES).filter((n) => n !== 'srcset' && !names.has(n))).toEqual([]);
    expect(Object.keys(OTHERS).filter((n) => names.has(n))).toEqual([]);
  });

  it('offers to load images for every kind of image, and only for images', async () => {
    await open();
    const wrong: string[] = [];
    for (const [name, html] of Object.entries(IMAGES)) if (name !== 'css-escape' && !(await browser.show(every({ [name]: html }))).held) wrong.push(`no offer: ${name}`);
    for (const [name, html] of Object.entries(OTHERS)) if ((await browser.show(every({ [name]: html }))).held) wrong.push(`offer: ${name}`);
    const offer = async (html: string, opts?: Opts) => (await browser.show(html, opts)).held;
    if (!(await offer('<base href="https://t.example/"><img src="p.gif">'))) wrong.push('no offer: base');
    if (!(await offer('<style>@import url(https://f.example/a.css)</style><img src="https://t.example/p.gif">'))) wrong.push('no offer: after an open @import');
    if (await offer('<img src="https://shop.test/a.png"><img src="https://SHOP.test:8443/a.png"><img src="http://127.0.0.1:1/a.png"><img src="https://localhost/a.png">')) wrong.push('offer: this computer');
    if (!(await offer('<img src="https://shop.test.example/a.png">'))) wrong.push('no offer: a name that only looks like a site');
    if (!(await offer('<img src="https://shop.vercel.app/p.gif">', { tld: 'app' }))) wrong.push('no offer: a real website under the site TLD');
    if (await offer('<img src="https://shop.app/p.gif">', { localHosts: ['shop.app'] })) wrong.push('offer: a site under .app');
    expect(wrong).toEqual([]);
  });

  it('shows the images of this computer and those sent along', async () => {
    await open();
    local = [];
    const origin = `http://127.0.0.1:${(app.address() as AddressInfo).port}`;
    const { held } = await browser.show(
      `<img src="${origin}/logo.png"><img src="cid:logo@shop.test"><td><div style="background:url('cid:sp%20ace')">x</div><img src="cid:gone"><style>i{content:url(cid:in-css)}</style><i>x</i>`,
      {},
      { Inline: [{ PartID: '2', ContentID: 'logo@shop.test' }, { PartID: '3', ContentID: 'sp ace' }], Attachments: [{ PartID: '4', ContentID: 'in-css' }] },
    );
    await sleep(500);
    expect(held).toBe(false);
    expect(local.sort()).toEqual(['/api/v1/message/m1/part/2', '/api/v1/message/m1/part/3', '/api/v1/message/m1/part/4', '/logo.png']);
  });

  it('opens a link outside the frame, whatever target it asks for', async () => {
    await open();
    const link = (more: string) => `<a style="display:block;height:300px" href="https://shop.example/verify?a=1&amp;b=2"${more}>Verify</a>`;
    // An SVG link takes no target from <base>.
    const svg = (attrs: string) => `<svg width="800" height="300"><a ${attrs}><rect width="800" height="300"/></a></svg>`;
    const drawn = ['href="https://shop.example/verify?a=1&amp;b=2"', 'xlink:href="https://shop.example/verify?a=1&amp;b=2" target="_self"'].map(svg);
    for (const html of [link(''), link(' target="_self"'), link(' target="_top"'), `<base href="https://shop.example/" target="_self"><a style="display:block;height:300px" href="verify?a=1&amp;b=2">Verify</a>`, ...drawn]) {
      await browser.show(html);
      await browser.click(100, 100);
      expect(await browser.opened(), html).toBe('https://shop.example/verify?a=1&b=2');
    }
  });

  it('keeps the look of the mail', async () => {
    await open();
    const { html } = await browser.show('<!DOCTYPE html PUBLIC "-//W3C//DTD HTML 4.01 Transitional//EN"><html lang="ar" dir="rtl"><head><style>p > b{color:red}</style></head><body bgcolor="#eee"><p>1 &lt; 2 &amp; <b>x</b></p></body></html>');
    expect(html).toMatch(/^<!DOCTYPE html PUBLIC "-\/\/W3C\/\/DTD HTML 4\.01 Transitional\/\/EN"><base target="_blank"><meta http-equiv="Content-Security-Policy"/);
    expect(html).toContain('<html lang="ar" dir="rtl"><head><style>p > b{color:red}</style></head><body bgcolor="#eee"><p>1 &lt; 2 &amp; <b>x</b></p></body></html>');
  });

  it('never keeps the window waiting', async () => {
    const many = (n: number, f: (i: number) => string) => Array.from({ length: n }, (_, i) => f(i)).join('');
    const hostile: Record<string, string> = {
      comments: `${'<!-- x -->\n'.repeat(100_000)}<html><p>x`,
      'one long comment': `<!--${'x '.repeat(2_500_000)}--><p>x`,
      'open comments': '<!--'.repeat(500_000),
      'open tags': '<img '.repeat(200_000),
      'open formatting': many(20_000, (i) => `<b a${i}>`) + '<p>x'.repeat(50_000),
      'deep elements': '<div>'.repeat(300_000),
      'deep tables': '<table><tr><td>'.repeat(20_000),
      'wrong ends': '<span>'.repeat(150_000) + '</i>'.repeat(150_000),
      'links in tables': '<table><a href=x>'.repeat(50_000),
      'attributes of one tag': `<div ${many(200_000, (i) => `a${i} `)}>x`,
      'attributes of a second body': `<p>x<body a=">" ${many(200_000, (i) => `a${i} `)}>x`,
      'attributes behind quotes': `<p>x<body a='"' b=">" c=x"> d = '>' ${many(200_000, (i) => `a${i} `)}>x`,
      'attributes of formatting': `<b ${many(50_000, (i) => `a${i} `)}>`.repeat(5),
      'attributes just allowed': `<a ${'<a '.repeat(255)}>`.repeat(4000),
      'attributes of many bodies': `<p>x${many(100_000, (i) => `<body a${i}>`)}`,
      'font faces': `<style>${'@font-face{'.repeat(100_000)}</style>`,
      'css comments': `<style>${'/*'.repeat(500_000)}</style>`,
      'css blanks': `<style>url(${' '.repeat(1_000_000)}</style>`,
      'css addresses': `<style>${many(50_000, (i) => `.a${i}{background:url(https://t${i}.example/x)}`)}</style>`,
      srcset: `<img srcset="${', '.repeat(500_000)}">`,
      'inline images': `<div style="${'cid:'.repeat(300_000)}">`,
      'many cells': `<table>${`<tr>${'<td>x</td>'.repeat(10)}</tr>`.repeat(20_000)}</table>`,
    };
    await open();
    const times: Record<string, number> = {};
    for (const [name, html] of Object.entries(hostile)) {
      const shown = browser.show(html, {}, { Inline: [{ PartID: '2', ContentID: 'a' }] }).then((r) => r.blocked);
      times[name] = Math.round(await Promise.race([shown, sleep(20_000).then(() => Infinity)]));
      if (process.env.ENVKIT_TEST_TIMES) console.log(name, times[name]);
      if (times[name] === Infinity) {
        browser.kill();
        browser = await Browser.open();
      }
    }
    expect(Object.entries(times).filter(([, ms]) => ms > 4000)).toEqual([]);
  });
});
