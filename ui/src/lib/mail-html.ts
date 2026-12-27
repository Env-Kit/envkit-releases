/**
 * How the Mail page shows a message's HTML body: in a sandboxed srcdoc frame that loads nothing
 * from the internet by itself.
 *
 * Links inside the body did nothing (#159). With `sandbox=""` a `target="_blank"`
 * link is a popup the sandbox refuses, so it never reaches the main window's
 * setWindowOpenHandler; a link without a target navigates the frame itself, which
 * the renderer CSP's `frame-src` blocks for any non-localhost host (and main's
 * `will-navigate` only sees the top frame). Both shapes now become popup requests:
 * `allow-popups` lets them through and `<base target="_blank">` makes every link
 * one. setWindowOpenHandler then opens http(s) in the user's browser and denies
 * everything else (javascript:, file:, …), so no window is ever created.
 *
 * What an email loads tells its sender that it was opened, and when. Two things stop that:
 *
 * 1. A Content-Security-Policy, the first thing in the frame's document. It refuses every load but
 *    images from this computer, and images from elsewhere once the user asks for them.
 * 2. No policy covers what a browser does ahead of a load (`<link rel=prerender|preconnect>`, the
 *    connection for a refused frame). So the email goes through the browser's own HTML parser into
 *    a document that loads and runs nothing, those elements are taken out, and the result is parsed
 *    once more to see that none came back. The frame gets that text and nothing else.
 */
import { LOCAL_TLDS } from '../../../shared/host-names';

/**
 * No scripts, no forms, no same-origin, no top navigation. Not
 * `allow-popups-to-escape-sandbox`: the window is always denied, never created.
 */
export const MAIL_FRAME_SANDBOX = 'allow-popups';

/** The parts of Mailpit's message this needs. */
export interface MailSource {
  ID: string;
  HTML: string;
  Text?: string;
  Inline?: MailPart[] | null;
  Attachments?: MailPart[] | null;
}
interface MailPart {
  PartID: string;
  ContentID?: string;
}

/** An email made safe to show; {@link mailFrameHtml} turns it into the frame's document. */
export interface PreparedMail {
  doctype: string;
  /** The email's own `<base href>`, http(s) only. */
  base: string;
  html: string;
  /** Where its images come from: each `https://host` or `http://host` once. */
  imageOrigins: string[];
}

/**
 * Elements that make a browser connect without asking the policy, or hold another document. A
 * `<template>` can become a live shadow root when the frame parses it, so its content counts too.
 */
const TAKEN_OUT = 'base,link,meta,script,template,iframe,frame,frameset,object,embed,applet,portal,fencedframe';

/** Longest time an email may take to parse, and the most elements the frame is given. */
export const MAIL_PARSE_MS = 1000;
export const MAIL_MAX_ELEMENTS = 100_000;
/** Tags parsed between two looks at the clock: one tag can cost as much as all those open before it. */
const TAGS_PER_STEP = 16;
/** Most attributes on one tag. The parser compares each with all others, and one tag can't be cut in steps. */
const MAX_ATTRIBUTES = 256;
/** Longest text shown for an email that can't be shown as HTML. */
const MAX_PLAIN = 200_000;

const NO_LOADS = "default-src 'none'; style-src 'unsafe-inline'; font-src data:; img-src data: blob:";
const THIS_COMPUTER = ['localhost', '127.0.0.1'];

const attr = (text: string) => text.replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;').replace(/>/g, '&gt;');

/** What comes before the email: how links open, the policy, and no name lookups for its links. */
function head(base: string, sources: string[]): string {
  return (
    `<base${base ? ` href="${attr(base)}"` : ''} target="_blank">` +
    `<meta http-equiv="Content-Security-Policy" content="${[NO_LOADS, ...sources].join(' ')}">` +
    '<meta http-equiv="x-dns-prefetch-control" content="off">'
  );
}
const HEAD_ELEMENTS = 3;

// An email can name its elements after the DOM's own members (`<img name="write">` replaces
// `document.write`, `<input name="getAttribute">` its form's), so these come from the prototypes.
const read = (el: Element, name: string) => Element.prototype.getAttribute.call(el, name);
const write = (el: Element, name: string, value: string) => Element.prototype.setAttribute.call(el, name, value);

/** The email went over one of the limits above. */
class TooMuch extends Error {}

/** One attribute as the HTML parser reads it, or nothing before the tag's end. */
const ATTRIBUTE = /[\t\n\f\r /]*[^\t\n\f\r />][^\t\n\f\r />=]*(?:[\t\n\f\r ]*=[\t\n\f\r ]*(?:"[^"]*"|'[^']*'|[^\t\n\f\r >"'][^\t\n\f\r >]*)?)?/y;

/** Looks at everything that could be a tag, also inside a comment: too strict there, never too loose. */
function countAttributes(html: string, deadline: number): void {
  for (const tag of html.matchAll(/<[a-z][^\t\n\f\r />]*/gi)) {
    ATTRIBUTE.lastIndex = tag.index + tag[0].length;
    let count = 0;
    while (ATTRIBUTE.test(html)) if (++count > MAX_ATTRIBUTES) throw new TooMuch();
    if (performance.now() > deadline) throw new TooMuch();
  }
}

/**
 * `html` parsed by the browser into a document that loads and runs nothing. In small steps, because
 * a few kilobytes can ask the parser for millions of elements.
 */
function parse(html: string, deadline: number): { root: Element; doctype: DocumentType | null } {
  countAttributes(html, deadline);
  const doc = document.implementation.createHTMLDocument('');
  const elements = doc.createTreeWalker(doc, NodeFilter.SHOW_ELEMENT);
  const doctypes = doc.createTreeWalker(doc, NodeFilter.SHOW_DOCUMENT_TYPE);
  (Document.prototype.open as (this: Document) => Document).call(doc);
  for (let from = 0; from < html.length; ) {
    let to = from;
    for (let tags = 0; tags < TAGS_PER_STEP && to >= 0; tags++) to = html.indexOf('<', to + 1);
    if (to < 0) to = html.length;
    Document.prototype.write.call(doc, html.slice(from, to));
    if (performance.now() > deadline) throw new TooMuch();
    from = to;
  }
  Document.prototype.close.call(doc);
  const root = elements.firstChild() as Element | null;
  if (!root || root.getElementsByTagName('*').length > MAIL_MAX_ELEMENTS) throw new TooMuch();
  return { root, doctype: doctypes.nextNode() as DocumentType | null };
}

/** The doctype as it was: it decides how old layouts are measured. */
function doctypeText(d: DocumentType | null): string {
  if (!d) return '';
  const quoted = (id: string) => (id.includes('"') ? `'${id}'` : `"${id}"`);
  const ids = d.publicId ? ` PUBLIC ${quoted(d.publicId)}${d.systemId ? ` ${quoted(d.systemId)}` : ''}` : d.systemId ? ` SYSTEM ${quoted(d.systemId)}` : '';
  return `<!DOCTYPE ${d.name}${ids}>`;
}

/** Images sent along with the email (`cid:`) come from Mailpit, on this computer. */
function inlineImages(root: Element, mail: MailSource, mailpit: string): void {
  const urls = new Map<string, string>();
  for (const part of [...(mail.Inline ?? []), ...(mail.Attachments ?? [])]) {
    if (part.ContentID) urls.set(part.ContentID, `${mailpit}/api/v1/message/${encodeURIComponent(mail.ID)}/part/${encodeURIComponent(part.PartID)}`);
  }
  if (!urls.size) return;
  const url = (cid: string) => {
    if (urls.has(cid)) return urls.get(cid);
    try {
      return urls.get(decodeURIComponent(cid));
    } catch {
      return undefined;
    }
  };
  const inText = (text: string) => text.replace(/cid:([^\s"'()<>,;]+)/gi, (all, cid: string) => url(cid) ?? all);
  for (const name of ['src', 'href', 'xlink:href', 'background', 'poster']) {
    for (const el of root.querySelectorAll(`[${name.replace(':', '\\:')}]`)) {
      const value = (read(el, name) ?? '').trim();
      const to = /^cid:/i.test(value) ? url(value.slice(4)) : undefined;
      if (to) write(el, name, to);
    }
  }
  for (const name of ['srcset', 'style']) {
    for (const el of root.querySelectorAll(`[${name}]`)) {
      const value = read(el, name) ?? '';
      if (/cid:/i.test(value)) write(el, name, inText(value));
    }
  }
  for (const el of root.querySelectorAll('style')) {
    if (/cid:/i.test(el.textContent ?? '')) el.textContent = inText(el.textContent ?? '');
  }
}

/** The addresses in a `srcset`, split the way a browser does (a `data:` one has commas in it). */
export function srcsetUrls(value: string): string[] {
  const urls: string[] = [];
  const next = /[\s,]*(\S+)/y;
  for (let m = next.exec(value); m; m = next.exec(value)) {
    urls.push(m[1].replace(/,+$/, ''));
    if (m[1].endsWith(',')) continue;
    const comma = value.indexOf(',', next.lastIndex);
    if (comma < 0) break;
    next.lastIndex = comma;
  }
  return urls;
}

/** The images CSS asks for. Style sheets, web fonts and filters never load, so they are left out. */
export function cssImageUrls(css: string): string[] {
  const plain = css
    .split('/*')
    .map((part, i) => (i ? part.slice((part.indexOf('*/') + 2 || part.length + 2)) : part))
    .join(' ')
    .replace(/@import[^;]*;?|@font-face[^{}]*\{[^}]*\}?|\b(?:filter|clip-path)\s*:[^;}]*/gi, ' ');
  return [...plain.matchAll(/url\([\s"']*([^\s"'()]+)|["']\s*((?:https?:)?\/\/[^\s"']+)/gi)].map((m) => m[1] ?? m[2]);
}

function imageOrigins(root: Element, base: string): string[] {
  const origins = new Set<string>();
  const add = (raw: string | null) => {
    if (!raw || /^\s*(?:data|cid|blob):/i.test(raw)) return;
    try {
      // Without a <base> a relative address is the app's own.
      const url = new URL(raw, base || 'http://localhost/');
      if (/^https?:$/.test(url.protocol)) origins.add(`${url.protocol}//${url.hostname}`);
    } catch {
      /* not an address */
    }
  };
  for (const el of root.querySelectorAll('img, input, image, feImage')) for (const name of ['src', 'href', 'xlink:href']) add(read(el, name));
  for (const el of root.querySelectorAll('img[srcset], picture > source[srcset]')) srcsetUrls(read(el, 'srcset') ?? '').forEach(add);
  for (const el of root.querySelectorAll('[background]')) add(read(el, 'background'));
  for (const el of root.querySelectorAll('video[poster]')) add(read(el, 'poster'));
  for (const el of root.querySelectorAll('[style]')) cssImageUrls(read(el, 'style') ?? '').forEach(add);
  for (const el of root.querySelectorAll('style')) cssImageUrls(el.textContent ?? '').forEach(add);
  return [...origins];
}

/** Takes out {@link TAKEN_OUT}; an `<object>` leaves what it shows when it can't load. */
function takeOut(elements: Element[]): void {
  for (const el of elements) {
    if (el.localName === 'object') while (el.firstChild) el.before(el.firstChild);
    el.remove();
  }
}

function clean(mail: MailSource, mailpit: string, deadline: number): PreparedMail {
  const first = parse(mail.HTML, deadline);
  const doctype = doctypeText(first.doctype);
  let base = '';
  const own = first.root.querySelector('base[href]');
  try {
    const url = new URL(own?.getAttribute('href') ?? '');
    if (/^https?:$/.test(url.protocol)) base = url.href;
  } catch {
    /* none, or not an address */
  }
  // `target="_self"` would load the page into this frame, which is refused: the link did nothing.
  for (const el of first.root.querySelectorAll('[target]')) Element.prototype.removeAttribute.call(el, 'target');
  // A link in a drawing takes no target from <base>, so it needs its own.
  for (const el of first.root.querySelectorAll('svg a')) write(el, 'target', '_blank');
  inlineImages(first.root, mail, mailpit);
  takeOut([...first.root.querySelectorAll(TAKEN_OUT)]);
  let html = first.root.outerHTML;

  // Written out and read again, odd markup can turn into other elements. So the text is good only
  // once the parser finds nothing to take out in exactly what the frame will get.
  for (let round = 0; round < 5; round++) {
    const { root } = parse(doctype + head(base, []) + html, deadline);
    const found = [...root.querySelectorAll(TAKEN_OUT)];
    const ours = found.splice(0, HEAD_ELEMENTS);
    if (ours.length !== HEAD_ELEMENTS || ours.some((el) => el.parentElement?.localName !== 'head')) break;
    if (!found.length) return { doctype, base, html, imageOrigins: imageOrigins(root, base) };
    takeOut([...found, ...ours]);
    html = root.outerHTML;
  }
  throw new TooMuch();
}

/**
 * The email made safe to show. One that can't be, because it would take the window too long, is
 * shown as its text. `mailpit` is Mailpit's address, for the images sent along with the email.
 */
export function prepareMail(mail: MailSource, mailpit: string): PreparedMail {
  try {
    return clean(mail, mailpit, performance.now() + MAIL_PARSE_MS);
  } catch {
    const text = attr((mail.Text || mail.HTML).slice(0, MAX_PLAIN));
    return { doctype: '<!DOCTYPE html>', base: '', html: `<pre style="white-space:pre-wrap;overflow-wrap:anywhere">${text}</pre>`, imageOrigins: [] };
  }
}

/** A site as the page knows it. */
interface MailSite {
  hostname: string;
  aliases?: string[];
  enabled?: boolean;
  publicNames?: string[];
  publicHosts?: boolean;
}

/**
 * The names whose images are this computer's own, as policy hosts. A TLD kept for local use is
 * taken whole; under any other (`.dev`, `.app`) most names are real websites, so only the sites
 * EnvKit points at this computer count.
 */
export function mailLocalHosts(tld: string, sites: MailSite[]): string[] {
  const t = tld.toLowerCase();
  const whole = /^[a-z0-9-]+(?:\.[a-z0-9-]+)*$/.test(t) && LOCAL_TLDS.some((l) => t === l || t.endsWith(`.${l}`));
  const hosts = new Set(whole ? [`*.${t}`] : []);
  for (const site of sites) {
    if (site.enabled === false) continue;
    const elsewhere = site.publicHosts ? [] : (site.publicNames ?? []).map((n) => n.toLowerCase());
    for (const name of [site.hostname, ...(site.aliases ?? [])].map((n) => n.toLowerCase())) {
      if (elsewhere.includes(name) || (whole && name.endsWith(`.${t}`))) continue;
      if (/^[a-z0-9-]+(?:\.[a-z0-9-]+)+$/.test(name)) hosts.add(name);
    }
  }
  return [...hosts];
}

/** The frame's document. `localHosts`: {@link mailLocalHosts}. */
export function mailFrameHtml(mail: PreparedMail, opts: { remoteImages: boolean; localHosts: string[] }): string {
  const sources = [...THIS_COMPUTER, ...opts.localHosts].flatMap((h) => [`https://${h}:*`, `http://${h}:*`]);
  if (opts.remoteImages) sources.push('https:', 'http:');
  return mail.doctype + head(mail.base, sources) + mail.html;
}

/**
 * Whether the email shows an image from the internet, so the Mail page can offer to load it.
 * Only decides about that offer; the policy is what keeps the images out.
 */
export function hasRemoteImages(mail: PreparedMail, localHosts: string[]): boolean {
  const local = (host: string) => [...THIS_COMPUTER, ...localHosts].some((h) => (h.startsWith('*.') ? host.endsWith(h.slice(1)) : host === h));
  return mail.imageOrigins.some((origin) => !local(origin.split('//')[1]));
}
