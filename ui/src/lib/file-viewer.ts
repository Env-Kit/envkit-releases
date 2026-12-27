/**
 * Servers → SSH: the file viewer's logic (pure, testable). Which viewer a remote file opens in
 * (by its name), how many bytes each may load, the image viewer's zoom / pan math, and the small
 * readers the previews use: a hex dump, CSV/TSV rows, and a safe Markdown parser that builds a
 * tree (rendered as React elements, never as HTML, so a file's own HTML shows as text).
 */

export type ViewerKind = 'image' | 'video' | 'audio' | 'pdf' | 'font' | 'archive' | 'markdown' | 'json' | 'csv' | 'text';

const ext = (name: string): string => {
  const n = name.toLowerCase();
  if (/\.tar\.(gz|bz2|xz)$/.test(n)) return n.slice(n.lastIndexOf('.tar.') + 1);
  const i = n.lastIndexOf('.');
  return i > 0 ? n.slice(i + 1) : '';
};

const KINDS: Record<string, ViewerKind> = {
  png: 'image', jpg: 'image', jpeg: 'image', gif: 'image', webp: 'image', svg: 'image', bmp: 'image', ico: 'image', avif: 'image',
  mp4: 'video', webm: 'video', mov: 'video', m4v: 'video', ogv: 'video',
  mp3: 'audio', wav: 'audio', ogg: 'audio', oga: 'audio', m4a: 'audio', aac: 'audio', flac: 'audio', opus: 'audio',
  pdf: 'pdf',
  ttf: 'font', otf: 'font', woff: 'font', woff2: 'font',
  zip: 'archive', tar: 'archive', 'tar.gz': 'archive', tgz: 'archive', gz: 'archive', 'tar.bz2': 'archive', tbz2: 'archive', 'tar.xz': 'archive', txz: 'archive',
  md: 'markdown', markdown: 'markdown', mdx: 'markdown',
  json: 'json', geojson: 'json', webmanifest: 'json',
  csv: 'csv', tsv: 'csv',
};

/** The viewer a file opens in; everything else is text/code (the editor; a binary gets the hex view). */
export function viewerKind(name: string): ViewerKind {
  return KINDS[ext(name)] ?? 'text';
}

/** Kinds shown from the file's bytes (sftp.readRange), not its text. */
export function isByteViewer(k: ViewerKind): boolean {
  return k === 'image' || k === 'video' || k === 'audio' || k === 'pdf' || k === 'font';
}

/** Kinds that are the editor with a preview beside it (Preview / Source). */
export function hasPreview(k: ViewerKind): boolean {
  return k === 'markdown' || k === 'json' || k === 'csv';
}

const MB = 1024 * 1024;
/** How large a file each viewer loads into the window; larger ones are offered as a download. */
export const VIEW_LIMITS: Record<'image' | 'video' | 'audio' | 'pdf' | 'font', number> = {
  image: 40 * MB,
  video: 250 * MB,
  audio: 80 * MB,
  pdf: 80 * MB,
  font: 10 * MB,
};
/** The hex view shows the first bytes of a binary file. */
export const HEX_BYTES = 4096;
/** One sftp.readRange call. */
export const CHUNK = 4 * MB;

export function tooLargeToView(kind: ViewerKind, size: number): boolean {
  return isByteViewer(kind) && size > VIEW_LIMITS[kind as keyof typeof VIEW_LIMITS];
}

export function mimeFor(name: string): string {
  const e = ext(name);
  const m: Record<string, string> = {
    png: 'image/png', jpg: 'image/jpeg', jpeg: 'image/jpeg', gif: 'image/gif', webp: 'image/webp', svg: 'image/svg+xml', bmp: 'image/bmp', ico: 'image/x-icon', avif: 'image/avif',
    mp4: 'video/mp4', m4v: 'video/mp4', webm: 'video/webm', mov: 'video/quicktime', ogv: 'video/ogg',
    mp3: 'audio/mpeg', wav: 'audio/wav', ogg: 'audio/ogg', oga: 'audio/ogg', m4a: 'audio/mp4', aac: 'audio/aac', flac: 'audio/flac', opus: 'audio/ogg',
    pdf: 'application/pdf',
    ttf: 'font/ttf', otf: 'font/otf', woff: 'font/woff', woff2: 'font/woff2',
  };
  return m[e] ?? 'application/octet-stream';
}

/** A PDF starts with `%PDF-` (anything else is not handed to the PDF viewer). */
export function looksLikePdf(b: Uint8Array): boolean {
  return b.length >= 5 && b[0] === 0x25 && b[1] === 0x50 && b[2] === 0x44 && b[3] === 0x46 && b[4] === 0x2d;
}

/** The ranges to read for `size` bytes, `chunk` at a time. */
export function chunkPlan(size: number, chunk = CHUNK): { offset: number; length: number }[] {
  const out: { offset: number; length: number }[] = [];
  for (let o = 0; o < size; o += chunk) out.push({ offset: o, length: Math.min(chunk, size - o) });
  return out;
}

export function base64ToBytes(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) out[i] = bin.charCodeAt(i);
  return out;
}

// ── image zoom / pan ─────────────────────────────────────────────────────────────────────

export const MIN_ZOOM = 0.05;
export const MAX_ZOOM = 32;
/** The steps the + / − buttons and Cmd/Ctrl + / − go through. */
export const ZOOM_STEPS = [0.05, 0.1, 0.25, 0.33, 0.5, 0.67, 0.75, 1, 1.25, 1.5, 2, 3, 4, 6, 8, 12, 16, 24, 32] as const;

export interface ImageView {
  /** 'fit': the scale follows the box; 'free': zoomed by hand. */
  mode: 'fit' | 'free';
  scale: number;
  /** The image centre's offset from the box centre, in CSS pixels. */
  x: number;
  y: number;
  /** Quarter turns clockwise (0..3). */
  rot: number;
}

export const clampZoom = (s: number): number => Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, s));

/** The scale that fits the (rotated) image in the box, never above 100 % (a small image stays crisp). */
export function fitScale(w: number, h: number, boxW: number, boxH: number, rot = 0): number {
  if (w <= 0 || h <= 0 || boxW <= 0 || boxH <= 0) return 1;
  const [iw, ih] = rot % 2 ? [h, w] : [w, h];
  return Math.min(1, boxW / iw, boxH / ih);
}

/** The next zoom step above (dir 1) or below (dir -1) the current scale. */
export function stepZoom(scale: number, dir: 1 | -1): number {
  if (dir > 0) return ZOOM_STEPS.find((s) => s > scale + 1e-6) ?? MAX_ZOOM;
  return [...ZOOM_STEPS].reverse().find((s) => s < scale - 1e-6) ?? MIN_ZOOM;
}

/**
 * Zoom to `next` keeping the point `p` (relative to the box centre) where it is on screen:
 * the pointer for the wheel / a pinch, the centre (0, 0) for the buttons.
 */
export function zoomAt(v: ImageView, next: number, px = 0, py = 0): ImageView {
  const s = clampZoom(next);
  const k = s / v.scale;
  return { ...v, mode: 'free', scale: s, x: px - (px - v.x) * k, y: py - (py - v.y) * k };
}

/** A wheel / pinch delta as a zoom factor (smooth, the same both ways). */
export const wheelFactor = (deltaY: number): number => Math.exp(-deltaY * 0.0025 * (Math.abs(deltaY) < 50 ? 4 : 1));

/**
 * Keeps the image in the box as Preview / Photos do: a side larger than the box pans only until
 * its edge meets the box's edge; a side that fits stays centred.
 */
export function clampPan(v: ImageView, w: number, h: number, boxW: number, boxH: number): ImageView {
  const [iw, ih] = v.rot % 2 ? [h * v.scale, w * v.scale] : [w * v.scale, h * v.scale];
  const mx = Math.max(0, (iw - boxW) / 2);
  const my = Math.max(0, (ih - boxH) / 2);
  const c = (n: number, m: number) => Math.min(m, Math.max(-m, n)) || 0;
  return { ...v, x: c(v.x, mx), y: c(v.y, my) };
}

/** Whether the image is larger than the box (then a drag pans it). */
export function canPan(v: ImageView, w: number, h: number, boxW: number, boxH: number): boolean {
  const [iw, ih] = v.rot % 2 ? [h, w] : [w, h];
  return iw * v.scale > boxW + 0.5 || ih * v.scale > boxH + 0.5;
}

/** Cmd/Ctrl+0 (or a click on the zoom level): fit ↔ 100 %. At 100 % already (a small image fits at 100 %), it fits. */
export function toggleActual(v: ImageView, fit: number): ImageView {
  const actual = Math.abs(v.scale - 1) < 1e-6;
  return v.mode === 'fit' && !actual ? { ...v, mode: 'free', scale: 1, x: 0, y: 0 } : { ...v, mode: 'fit', scale: fit, x: 0, y: 0 };
}

// ── hex ──────────────────────────────────────────────────────────────────────────────────

/** `00000010  48 65 6c 6c 6f 20 77 6f  72 6c 64 0a 00 00 00 00  |Hello world.....|` lines. */
export function hexDump(b: Uint8Array, width = 16): string[] {
  const lines: string[] = [];
  for (let o = 0; o < b.length; o += width) {
    const row = b.subarray(o, o + width);
    const hex: string[] = [];
    for (let i = 0; i < width; i++) hex.push(i < row.length ? row[i].toString(16).padStart(2, '0') : '  ');
    const half = width / 2;
    const ascii = Array.from(row, (c) => (c >= 0x20 && c < 0x7f ? String.fromCharCode(c) : '.')).join('');
    lines.push(`${o.toString(16).padStart(8, '0')}  ${hex.slice(0, half).join(' ')}  ${hex.slice(half).join(' ')}  |${ascii}|`);
  }
  return lines;
}

// ── CSV / TSV ────────────────────────────────────────────────────────────────────────────

/** Rows of a CSV/TSV text (quotes, doubled quotes and newlines in quotes), at most `max` rows. */
export function parseDelimited(text: string, delim: ',' | '\t' | ';', max = 500): { rows: string[][]; more: boolean } {
  const rows: string[][] = [];
  let row: string[] = [];
  let cell = '';
  let q = false;
  let i = 0;
  const t = text.charCodeAt(0) === 0xfeff ? text.slice(1) : text;
  while (i < t.length) {
    const c = t[i];
    if (q) {
      if (c === '"') {
        if (t[i + 1] === '"') {
          cell += '"';
          i += 2;
          continue;
        }
        q = false;
      } else cell += c;
      i++;
      continue;
    }
    if (c === '"' && cell === '') q = true;
    else if (c === delim) {
      row.push(cell);
      cell = '';
    } else if (c === '\n' || c === '\r') {
      row.push(cell);
      cell = '';
      rows.push(row);
      row = [];
      if (c === '\r' && t[i + 1] === '\n') i++;
      if (rows.length > max) return { rows: rows.slice(0, max), more: true };
    } else cell += c;
    i++;
  }
  if (cell !== '' || row.length) {
    row.push(cell);
    rows.push(row);
  }
  return { rows: rows.slice(0, max), more: rows.length > max };
}

/** The delimiter: tab for .tsv, else whichever of , ; tab the first line has most of. */
export function sniffDelimiter(name: string, text: string): ',' | '\t' | ';' {
  if (/\.tsv$/i.test(name)) return '\t';
  const first = text.slice(0, text.search(/\r?\n|$/));
  const n = (ch: string) => first.split(ch).length - 1;
  const best = ([',', '\t', ';'] as const).reduce((a, b) => (n(b) > n(a) ? b : a));
  return best;
}

// ── Markdown (a safe subset) ─────────────────────────────────────────────────────────────

export type MdInline =
  | { t: 'text'; v: string }
  | { t: 'code'; v: string }
  | { t: 'strong'; c: MdInline[] }
  | { t: 'em'; c: MdInline[] }
  | { t: 'del'; c: MdInline[] }
  | { t: 'link'; href: string | null; c: MdInline[] }
  | { t: 'br' };

export type MdBlock =
  | { t: 'h'; level: number; c: MdInline[] }
  | { t: 'p'; c: MdInline[] }
  | { t: 'code'; lang: string; v: string }
  | { t: 'quote'; c: MdBlock[] }
  | { t: 'list'; ordered: boolean; start: number; items: { task: boolean | null; c: MdBlock[] }[] }
  | { t: 'hr' }
  | { t: 'table'; align: ('left' | 'center' | 'right' | null)[]; head: MdInline[][]; rows: MdInline[][][] };

/** Only web and mail links are kept (javascript:, data:, file: … become plain text). */
export function safeHref(href: string): string | null {
  const h = href.trim();
  return /^(https?:\/\/|mailto:)/i.test(h) ? h : null;
}

export function parseInline(src: string): MdInline[] {
  const out: MdInline[] = [];
  let text = '';
  const flush = () => {
    if (text) out.push({ t: 'text', v: text });
    text = '';
  };
  let i = 0;
  while (i < src.length) {
    const c = src[i];
    const rest = src.slice(i);
    if (c === '\\' && i + 1 < src.length && /[\\`*_{}[\]()#+\-.!~|<>]/.test(src[i + 1])) {
      text += src[i + 1];
      i += 2;
      continue;
    }
    if (c === '`') {
      const m = /^(`+)([\s\S]*?[^`])\1(?!`)/.exec(rest);
      if (m) {
        flush();
        out.push({ t: 'code', v: m[2].replace(/^ (.*) $/, '$1') });
        i += m[0].length;
        continue;
      }
    }
    if (c === '!' && src[i + 1] === '[') {
      // Images are not loaded (a remote image would call out); the alt text stays as a link.
      const m = /^!\[([^\]]*)\]\(([^)\s]*)(?:\s+"[^"]*")?\)/.exec(rest);
      if (m) {
        flush();
        out.push({ t: 'link', href: safeHref(m[2]), c: [{ t: 'text', v: m[1] || m[2] }] });
        i += m[0].length;
        continue;
      }
    }
    if (c === '[') {
      const m = /^\[([^\]]*)\]\(([^)\s]*)(?:\s+"[^"]*")?\)/.exec(rest);
      if (m) {
        flush();
        out.push({ t: 'link', href: safeHref(m[2]), c: parseInline(m[1]) });
        i += m[0].length;
        continue;
      }
    }
    if (c === '<') {
      const m = /^<((?:https?:\/\/|mailto:)[^\s>]+)>/i.exec(rest);
      if (m) {
        flush();
        out.push({ t: 'link', href: safeHref(m[1]), c: [{ t: 'text', v: m[1] }] });
        i += m[0].length;
        continue;
      }
    }
    if ((c === '*' || c === '_') && src[i + 1] === c) {
      const m = c === '*' ? /^\*\*(?=\S)([\s\S]*?\S)\*\*/.exec(rest) : /^__(?=\S)([\s\S]*?\S)__(?!\w)/.exec(rest);
      if (m) {
        flush();
        out.push({ t: 'strong', c: parseInline(m[1]) });
        i += m[0].length;
        continue;
      }
    }
    if (c === '*' || (c === '_' && !/\w/.test(src[i - 1] ?? ''))) {
      const m = c === '*' ? /^\*(?=\S)([\s\S]*?\S)\*(?!\*)/.exec(rest) : /^_(?=\S)([\s\S]*?\S)_(?!\w)/.exec(rest);
      if (m) {
        flush();
        out.push({ t: 'em', c: parseInline(m[1]) });
        i += m[0].length;
        continue;
      }
    }
    if (c === '~' && src[i + 1] === '~') {
      const m = /^~~(?=\S)([\s\S]*?\S)~~/.exec(rest);
      if (m) {
        flush();
        out.push({ t: 'del', c: parseInline(m[1]) });
        i += m[0].length;
        continue;
      }
    }
    if (c === '\n') {
      if (/ {2,}$/.test(text) || text.endsWith('\\')) {
        text = text.replace(/( {2,}|\\)$/, '');
        flush();
        out.push({ t: 'br' });
      } else text += ' ';
      i++;
      continue;
    }
    const auto = /^https?:\/\/[^\s<>()]+[^\s<>().,;:!?'"]/.exec(rest);
    if (auto && !/\w/.test(src[i - 1] ?? '')) {
      flush();
      out.push({ t: 'link', href: auto[0], c: [{ t: 'text', v: auto[0] }] });
      i += auto[0].length;
      continue;
    }
    text += c;
    i++;
  }
  flush();
  return out;
}

const splitRow = (line: string): string[] => {
  const s = line.trim().replace(/^\|/, '').replace(/(?<!\\)\|$/, '');
  return s.split(/(?<!\\)\|/).map((x) => x.trim().replace(/\\\|/g, '|'));
};

/** Block-level Markdown: headings, paragraphs, fences, quotes, lists (nested, tasks), rules, tables. */
export function parseMarkdown(src: string, depth = 0): MdBlock[] {
  const lines = src.replace(/\r\n?/g, '\n').replace(/\t/g, '    ').split('\n');
  const out: MdBlock[] = [];
  let i = 0;
  const isBlank = (l: string | undefined) => l === undefined || l.trim() === '';
  const listRe = /^( {0,3})([-*+]|\d{1,9}[.)])( +|$)(.*)$/;
  const startsBlock = (l: string) => /^ {0,3}(#{1,6}(\s|$)|```|~~~|>|([-*_])( *\3){2,} *$)/.test(l) || listRe.test(l);
  while (i < lines.length) {
    const line = lines[i];
    if (isBlank(line)) {
      i++;
      continue;
    }
    const fence = /^ {0,3}(`{3,}|~{3,})\s*([^`\s]*)/.exec(line);
    if (fence) {
      const close = fence[1];
      const body: string[] = [];
      i++;
      while (i < lines.length && !lines[i].trimStart().startsWith(close)) body.push(lines[i++]);
      i++;
      out.push({ t: 'code', lang: fence[2], v: body.join('\n') });
      continue;
    }
    const h = /^ {0,3}(#{1,6})(?:\s+(.*?))?\s*#*\s*$/.exec(line);
    if (h && /^ {0,3}#{1,6}(\s|$)/.test(line)) {
      out.push({ t: 'h', level: h[1].length, c: parseInline(h[2] ?? '') });
      i++;
      continue;
    }
    if (/^ {0,3}([-*_])( *\1){2,} *$/.test(line)) {
      out.push({ t: 'hr' });
      i++;
      continue;
    }
    if (/^ {0,3}>/.test(line)) {
      const body: string[] = [];
      while (i < lines.length && !isBlank(lines[i]) && (/^ {0,3}>/.test(lines[i]) || !startsBlock(lines[i]))) body.push(lines[i++].replace(/^ {0,3}> ?/, ''));
      out.push({ t: 'quote', c: depth < 8 ? parseMarkdown(body.join('\n'), depth + 1) : [{ t: 'p', c: [{ t: 'text', v: body.join(' ') }] }] });
      continue;
    }
    const li = listRe.exec(line);
    if (li) {
      const ordered = /\d/.test(li[2]);
      const items: { task: boolean | null; c: MdBlock[] }[] = [];
      const start = ordered ? parseInt(li[2], 10) : 1;
      while (i < lines.length) {
        const m = listRe.exec(lines[i]);
        if (!m || /\d/.test(m[2]) !== ordered) break;
        const indent = m[1].length + m[2].length + Math.max(1, Math.min(4, m[3].length || 1));
        const body = [m[4]];
        i++;
        while (i < lines.length) {
          const l = lines[i];
          if (isBlank(l)) {
            if (i + 1 < lines.length && lines[i + 1].startsWith(' '.repeat(indent)) && !isBlank(lines[i + 1])) {
              body.push('');
              i++;
              continue;
            }
            break;
          }
          if (l.startsWith(' '.repeat(Math.min(indent, 2))) && (l.length - l.trimStart().length) >= 2) {
            body.push(l.slice(Math.min(indent, l.length - l.trimStart().length)));
            i++;
            continue;
          }
          if (listRe.test(l) || startsBlock(l)) break;
          body.push(l);
          i++;
        }
        const task = /^\[([ xX])\]\s+/.exec(body[0]);
        if (task) body[0] = body[0].slice(task[0].length);
        items.push({ task: task ? task[1] !== ' ' : null, c: depth < 8 ? parseMarkdown(body.join('\n'), depth + 1) : [{ t: 'p', c: parseInline(body.join(' ')) }] });
        while (i < lines.length && isBlank(lines[i]) && listRe.test(lines[i + 1] ?? '')) i++;
      }
      out.push({ t: 'list', ordered, start, items });
      continue;
    }
    if (line.includes('|') && i + 1 < lines.length && /^ *\|? *:?-+:? *(\| *:?-+:? *)*\|? *$/.test(lines[i + 1]) && lines[i + 1].includes('-')) {
      const head = splitRow(line);
      const align = splitRow(lines[i + 1]).map((a) => (/^:-+:$/.test(a) ? 'center' : /^-+:$/.test(a) ? 'right' : /^:-+$/.test(a) ? 'left' : null));
      i += 2;
      const rows: MdInline[][][] = [];
      while (i < lines.length && !isBlank(lines[i]) && lines[i].includes('|')) rows.push(splitRow(lines[i++]).map(parseInline));
      out.push({ t: 'table', align, head: head.map(parseInline), rows });
      continue;
    }
    const para: string[] = [];
    while (i < lines.length && !isBlank(lines[i]) && (para.length === 0 || !startsBlock(lines[i]))) {
      const setext = para.length > 0 && /^ {0,3}(=+|-+) *$/.exec(lines[i]);
      if (setext) {
        out.push({ t: 'h', level: setext[1][0] === '=' ? 1 : 2, c: parseInline(para.join('\n')) });
        para.length = 0;
        i++;
        break;
      }
      para.push(lines[i++].replace(/^ {0,3}/, ''));
    }
    if (para.length) out.push({ t: 'p', c: parseInline(para.join('\n')) });
  }
  return out;
}

// ── JSON tree ────────────────────────────────────────────────────────────────────────────

export type JsonParse = { ok: true; value: unknown } | { ok: false; error: string };

export function parseJson(text: string): JsonParse {
  try {
    return { ok: true, value: JSON.parse(text.charCodeAt(0) === 0xfeff ? text.slice(1) : text) };
  } catch (e) {
    return { ok: false, error: e instanceof Error ? e.message : String(e) };
  }
}

/** A short label of a JSON value for a collapsed tree node: `{3}`, `[12]`, the value itself. */
export function jsonSummary(v: unknown): string {
  if (Array.isArray(v)) return `[${v.length}]`;
  if (v && typeof v === 'object') return `{${Object.keys(v).length}}`;
  if (typeof v === 'string') return JSON.stringify(v.length > 120 ? `${v.slice(0, 120)}…` : v);
  return String(v);
}
