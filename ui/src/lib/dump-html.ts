/**
 * Rendering helpers for captured dump()/dd() HTML (var-dumper's HtmlDumper
 * output), shared by a site's Debug tab and the Dumps page.
 */

/** The markup var-dumper's HtmlDumper produces for a dump body. */
const ALLOWED_TAGS = new Set(['pre', 'span', 'a', 'abbr', 'samp', 'code', 'img']);

/**
 * Dropped together with everything inside them (their text is code or CSS, not
 * dump output). Void elements (embed, link, meta, img…) have no content and are
 * simply not on ALLOWED_TAGS.
 */
const DROP_WITH_CONTENT = new Set([
  'script',
  'style',
  'iframe',
  'object',
  'svg',
  'math',
  'template',
  'noscript',
  'noembed',
  'noframes',
  'textarea',
  'title',
  'xmp',
]);

/** An image dump is an inline raster data URI; anything else could fetch remotely. */
const IMG_SRC_RE = /^data:image\/(?:png|gif|jpe?g|webp|bmp);base64,[A-Za-z0-9+/=\s]*$/i;
/** Only var-dumper's own classes, so a crafted dump can't borrow the app's utility classes. */
const CLASS_TOKEN_RE = /^sf-dump[A-Za-z0-9_-]*$/;
const DATA_ATTR_RE = /^data-[a-z0-9-]+$/;
const ENTITY_RE = /^&(?:#\d+|#x[0-9a-f]+|[a-z][a-z0-9]*);/i;

/** Escape text/attribute content while keeping the entity references var-dumper already wrote. */
function escapeKeepingEntities(s: string, forAttribute: boolean): string {
  let out = '';
  for (let i = 0; i < s.length; i++) {
    const c = s[i];
    if (c === '&') {
      const m = ENTITY_RE.exec(s.slice(i, i + 40));
      if (m) {
        out += m[0];
        i += m[0].length - 1;
      } else {
        out += '&amp;';
      }
    } else if (c === '<') out += '&lt;';
    else if (c === '>') out += '&gt;';
    else if (c === '"' && forAttribute) out += '&quot;';
    else out += c;
  }
  return out;
}

interface ParsedTag {
  name: string;
  closing: boolean;
  attrs: [string, string][];
  /** Index just past the tag's `>`, or -1 when the tag never closes. */
  end: number;
}

const isSpace = (c: string | undefined): boolean => c === ' ' || c === '\n' || c === '\t' || c === '\r' || c === '\f';

/** Parse the tag starting at `html[start] === '<'`, with unquoted, single- and double-quoted values. */
function parseTag(html: string, start: number): ParsedTag {
  let i = start + 1;
  const closing = html[i] === '/';
  if (closing) i++;
  let name = '';
  while (i < html.length && !isSpace(html[i]) && html[i] !== '>' && html[i] !== '/') name += html[i++];
  const attrs: [string, string][] = [];
  while (i < html.length) {
    while (isSpace(html[i]) || html[i] === '/') i++;
    if (i >= html.length) break;
    if (html[i] === '>') return { name: name.toLowerCase(), closing, attrs, end: i + 1 };
    let attr = '';
    while (i < html.length && !isSpace(html[i]) && html[i] !== '>' && html[i] !== '/' && html[i] !== '=') {
      attr += html[i++];
    }
    // `=` right at an attribute start would otherwise never advance.
    if (!attr && html[i] === '=') attr = html[i++];
    while (isSpace(html[i])) i++;
    let value = '';
    if (html[i] === '=') {
      i++;
      while (isSpace(html[i])) i++;
      const q = html[i];
      if (q === '"' || q === "'") {
        const close = html.indexOf(q, i + 1);
        if (close === -1) break;
        value = html.slice(i + 1, close);
        i = close + 1;
      } else {
        while (i < html.length && !isSpace(html[i]) && html[i] !== '>') value += html[i++];
      }
    }
    attrs.push([attr.toLowerCase(), value]);
  }
  return { name: name.toLowerCase(), closing, attrs, end: -1 };
}

function renderAttrs(tag: string, attrs: [string, string][]): string {
  let out = '';
  for (const [name, value] of attrs) {
    let keep: string | null = null;
    if (name === 'class') {
      const tokens = value.split(/\s+/).filter((t) => CLASS_TOKEN_RE.test(t));
      if (tokens.length) keep = tokens.join(' ');
    } else if (name === 'title' || DATA_ATTR_RE.test(name)) {
      keep = value;
    } else if (name === 'src' && tag === 'img' && IMG_SRC_RE.test(value)) {
      keep = value.replace(/\s+/g, '');
    }
    if (keep !== null) out += ` ${name}="${escapeKeepingEntities(keep, true)}"`;
  }
  return out;
}

/**
 * Rebuild a captured dump's HTML from an allowlist, so it can't run code,
 * fetch anything or restyle the app: only var-dumper's pre/span/a/abbr/samp/code
 * survive (plus an inline `data:image` <img> for image dumps), with only
 * `class` (sf-dump-* tokens), `title` and `data-*` attributes. Every `on*`
 * handler, `href` (a `#fragment` would drive the app's hash router), `id`,
 * inline `style`, <style>/<script> block and other element is dropped. The
 * output is freshly serialized, never the input with pieces cut out, so a
 * malformed or mis-cased tag can't slip past.
 */
export function sanitizeDumpHtml(html: string): string {
  let out = '';
  let i = 0;
  while (i < html.length) {
    const lt = html.indexOf('<', i);
    if (lt === -1) {
      out += escapeKeepingEntities(html.slice(i), false);
      break;
    }
    out += escapeKeepingEntities(html.slice(i, lt), false);
    const next = html[lt + 1];
    if (html.startsWith('<!--', lt)) {
      const close = html.indexOf('-->', lt + 4);
      if (close === -1) break;
      i = close + 3;
      continue;
    }
    if (next === '!' || next === '?') {
      const close = html.indexOf('>', lt);
      if (close === -1) break;
      i = close + 1;
      continue;
    }
    if (!next || !(/[A-Za-z]/.test(next) || (next === '/' && /[A-Za-z]/.test(html[lt + 2] ?? '')))) {
      out += '&lt;';
      i = lt + 1;
      continue;
    }
    const tag = parseTag(html, lt);
    if (tag.end === -1) break;
    i = tag.end;
    if (!tag.closing && DROP_WITH_CONTENT.has(tag.name)) {
      const closeRe = new RegExp(`</${tag.name}`, 'gi');
      closeRe.lastIndex = i;
      const close = closeRe.exec(html);
      if (!close) break;
      const closeEnd = html.indexOf('>', close.index);
      if (closeEnd === -1) break;
      i = closeEnd + 1;
      continue;
    }
    if (!ALLOWED_TAGS.has(tag.name)) continue;
    if (tag.closing) {
      if (tag.name !== 'img') out += `</${tag.name}>`;
      continue;
    }
    if (tag.name === 'img') {
      const attrs = renderAttrs('img', tag.attrs);
      if (attrs.includes(' src="')) out += `<img${attrs}>`;
      continue;
    }
    out += `<${tag.name}${renderAttrs(tag.name, tag.attrs)}>`;
  }
  return out;
}

/** Plain text from a dump's HTML (for copy + search). */
export function htmlToText(html: string): string {
  const el = document.createElement('div');
  el.innerHTML = sanitizeDumpHtml(html);
  return (el.textContent || '').trim();
}

/** HH:MM:SS.mmm in local time. */
export function fmtTime(ts: number): string {
  const d = new Date(ts);
  const p = (n: number, w = 2) => String(n).padStart(w, '0');
  return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}.${p(d.getMilliseconds(), 3)}`;
}
