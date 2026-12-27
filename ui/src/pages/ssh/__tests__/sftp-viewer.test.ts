// Servers → SSH: drag highlights that must clear, the folder that
// reloads when an upload lands in it, and the file viewer (routing by name, image zoom math, the
// hex / CSV / Markdown / JSON readers and how their previews draw).
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import type { SftpListing } from '@shared/ssh';
import {
  canPan,
  chunkPlan,
  clampPan,
  fitScale,
  hasPreview,
  hexDump,
  isByteViewer,
  looksLikePdf,
  mimeFor,
  parseDelimited,
  parseInline,
  parseJson,
  parseMarkdown,
  safeHref,
  sniffDelimiter,
  stepZoom,
  toggleActual,
  tooLargeToView,
  VIEW_LIMITS,
  viewerKind,
  wheelFactor,
  zoomAt,
  type ImageView,
} from '@/lib/file-viewer';
import { finishedUploads, internalDragEnd, landedNames, nativeDragEnds } from '@/lib/sftp';

vi.mock('@/lib/envkit', () => ({ envkit: {} }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));
vi.mock('@/components/ui/OverflowMenu', () => ({ OverflowMenu: () => null }));

const { SftpView } = await import('../SftpPanel');
const { MarkdownPreview, JsonTree, CsvPreview } = await import('../FileViewer');

describe('drag highlights clear', () => {
  it('a Finder drag: leaving the window, cancelling or dropping ends it; moving onto a child does not', () => {
    expect(nativeDragEnds('ek-native-drag-end', null)).toBe(true);
    expect(nativeDragEnds('drop', null)).toBe(true);
    expect(nativeDragEnds('dragend', null)).toBe(true);
    // The bridge's dragleave: related = where the drag went.
    expect(nativeDragEnds('dragleave', null)).toBe(true); // out of the window
    expect(nativeDragEnds('dragleave', false)).toBe(true); // onto something outside the panel
    expect(nativeDragEnds('dragleave', true)).toBe(false); // onto a row of the panel
    expect(nativeDragEnds('dragover', null)).toBe(false);
  });

  it("the panel's own drag: a release drops; Escape, a cancelled pointer, a lost capture, blur or a hidden window cancel", () => {
    expect(internalDragEnd({ type: 'pointerup' })).toBe('drop');
    for (const type of ['pointercancel', 'lostpointercapture', 'blur']) expect(internalDragEnd({ type })).toBe('cancel');
    expect(internalDragEnd({ type: 'keydown', key: 'Escape' })).toBe('cancel');
    expect(internalDragEnd({ type: 'keydown', key: 'a' })).toBeNull();
    expect(internalDragEnd({ type: 'visibilitychange', hidden: true })).toBe('cancel');
    expect(internalDragEnd({ type: 'visibilitychange', hidden: false })).toBeNull();
    expect(internalDragEnd({ type: 'pointermove' })).toBeNull();
  });
});

describe('an upload lands in the folder shown', () => {
  it('names the rows it landed under: the file, or the folder of this one it is in', () => {
    expect(landedNames('/srv/www', ['/srv/www/logo.png', '/srv/www/assets/a/b.css', '/srv/www/assets/c.js', '/srv/other/x', '/srv/www'])).toEqual(['logo.png', 'assets']);
    expect(landedNames('/', ['/etc/hosts', '/a.txt'])).toEqual(['etc', 'a.txt']);
    expect(landedNames('/srv/www/', ['/srv/www/x'])).toEqual(['x']);
    expect(landedNames(null, ['/srv/www/x'])).toEqual([]);
    // A sibling whose name starts the same is not inside.
    expect(landedNames('/srv/www', ['/srv/www2/x'])).toEqual([]);
  });

  it('only uploads that just turned done count (not ones done before, downloads or failures)', () => {
    const before = new Map([
      ['a', 'running'],
      ['b', 'done'],
    ]);
    const now = [
      { id: 'a', direction: 'up', state: 'done', remote: '/srv/a.png' },
      { id: 'b', direction: 'up', state: 'done', remote: '/srv/b.png' },
      { id: 'c', direction: 'down', state: 'done', remote: '/srv/c.png' },
      { id: 'd', direction: 'up', state: 'failed', remote: '/srv/d.png' },
      { id: 'e', direction: 'up', state: 'done', remote: '/srv/e.png' },
    ];
    expect(finishedUploads(before, now)).toEqual(['/srv/a.png', '/srv/e.png']);
  });

  it('flashes the rows that arrived', () => {
    const listing: SftpListing = { path: '/srv', home: '/root', truncated: false, entries: [{ name: 'logo.png', kind: 'file', size: 10, mtime: 1, perm: 0o644 }, { name: 'old.txt', kind: 'file', size: 1, mtime: 1, perm: 0o644 }] };
    const noop = () => {};
    const html = renderToStaticMarkup(
      createElement(SftpView, {
        listing,
        loading: false,
        error: null,
        following: false,
        canFollow: true,
        showHidden: false,
        dropActive: false,
        dropTarget: null,
        lang: 'en',
        onNavigate: noop,
        onUp: noop,
        onRefresh: noop,
        onToggleFollow: noop,
        onOpen: noop,
        menuItems: [],
        onUploadClick: noop,
        dropHandlers: { onDragOver: noop, onDragLeave: noop, onDrop: noop },
        onRowDragOver: noop,
        flashNames: new Set(['logo.png']),
      }),
    );
    expect(html).toMatch(/class="ssh-frow flash"[^>]*data-name="logo.png"|data-name="logo.png"[^>]*class="ssh-frow flash"/);
    expect(html).not.toMatch(/data-name="old.txt"[^>]*class="[^"]*flash/);
  });
});

describe('the viewer a file opens in', () => {
  it('routes by extension', () => {
    for (const n of ['a.png', 'b.JPG', 'c.jpeg', 'd.gif', 'e.webp', 'f.svg', 'g.bmp', 'h.ico', 'i.avif']) expect(viewerKind(n)).toBe('image');
    for (const n of ['a.mp4', 'b.webm', 'c.mov']) expect(viewerKind(n)).toBe('video');
    for (const n of ['a.mp3', 'b.wav', 'c.ogg', 'd.m4a']) expect(viewerKind(n)).toBe('audio');
    expect(viewerKind('doc.pdf')).toBe('pdf');
    for (const n of ['a.ttf', 'b.otf', 'c.woff2']) expect(viewerKind(n)).toBe('font');
    for (const n of ['a.zip', 'b.tar', 'c.tar.gz', 'd.tgz', 'e.gz']) expect(viewerKind(n)).toBe('archive');
    expect(viewerKind('README.md')).toBe('markdown');
    expect(viewerKind('composer.json')).toBe('json');
    expect(viewerKind('data.csv')).toBe('csv');
    expect(viewerKind('data.tsv')).toBe('csv');
    for (const n of ['index.php', 'nginx.conf', '.env', 'Makefile', 'blob.bin']) expect(viewerKind(n)).toBe('text');
    expect(isByteViewer('image') && isByteViewer('pdf') && !isByteViewer('archive') && !isByteViewer('json')).toBe(true);
    expect(hasPreview('markdown') && hasPreview('csv') && !hasPreview('text')).toBe(true);
    expect(mimeFor('x.svg')).toBe('image/svg+xml');
    expect(mimeFor('x.mov')).toBe('video/quicktime');
  });

  it('caps what loads into the window, and reads it in 4 MB parts', () => {
    expect(tooLargeToView('image', VIEW_LIMITS.image)).toBe(false);
    expect(tooLargeToView('image', VIEW_LIMITS.image + 1)).toBe(true);
    expect(tooLargeToView('archive', 1e12)).toBe(false);
    const MB = 1024 * 1024;
    expect(chunkPlan(9 * MB)).toEqual([
      { offset: 0, length: 4 * MB },
      { offset: 4 * MB, length: 4 * MB },
      { offset: 8 * MB, length: MB },
    ]);
    expect(chunkPlan(0)).toEqual([]);
  });

  it('hands only a real PDF to the PDF viewer', () => {
    expect(looksLikePdf(new TextEncoder().encode('%PDF-1.7\n'))).toBe(true);
    expect(looksLikePdf(new TextEncoder().encode('<html>'))).toBe(false);
  });
});

describe('image zoom math', () => {
  const v0: ImageView = { mode: 'fit', scale: 1, x: 0, y: 0, rot: 0 };

  it('fits the image (rotated too), never above 100 %', () => {
    expect(fitScale(2000, 1000, 1000, 1000)).toBe(0.5);
    expect(fitScale(2000, 1000, 1000, 1000, 1)).toBe(0.5);
    expect(fitScale(1000, 2000, 1000, 500, 1)).toBe(0.5);
    expect(fitScale(100, 50, 1000, 1000)).toBe(1);
    expect(fitScale(0, 0, 100, 100)).toBe(1);
  });

  it('steps through the zoom levels both ways and stops at the ends', () => {
    expect(stepZoom(1, 1)).toBe(1.25);
    expect(stepZoom(1, -1)).toBe(0.75);
    expect(stepZoom(0.6, 1)).toBe(0.67);
    expect(stepZoom(32, 1)).toBe(32);
    expect(stepZoom(0.05, -1)).toBe(0.05);
  });

  it('keeps the point under the pointer where it is', () => {
    const v = zoomAt({ ...v0, scale: 1 }, 2, 100, 50);
    expect(v).toMatchObject({ mode: 'free', scale: 2, x: -100, y: -50 });
    // The image point under the pointer: (p - offset) / scale, the same before and after.
    expect((100 - v.x) / v.scale).toBe(100);
    expect(zoomAt(v0, 1000).scale).toBe(32);
    expect(zoomAt(v0, 0).scale).toBe(0.05);
  });

  it('a wheel delta zooms in and out by the same factor', () => {
    expect(wheelFactor(-10)).toBeGreaterThan(1);
    expect(wheelFactor(10) * wheelFactor(-10)).toBeCloseTo(1, 10);
  });

  it('pans only as far as the image is larger than the box; a smaller side stays centred', () => {
    const big = clampPan({ ...v0, mode: 'free', scale: 2, x: 5000, y: -5000 }, 1000, 400, 1000, 1000);
    expect(big.x).toBe(500);
    expect(big.y).toBe(0);
    expect(canPan({ ...v0, scale: 2 }, 1000, 400, 1000, 1000)).toBe(true);
    expect(canPan({ ...v0, scale: 1 }, 1000, 400, 1000, 1000)).toBe(false);
    // Rotated a quarter: width and height swap.
    expect(clampPan({ ...v0, mode: 'free', scale: 2, rot: 1, x: 5000, y: 5000 }, 1000, 400, 1000, 1000)).toMatchObject({ x: 0, y: 500 });
  });

  it('Cmd/Ctrl+0 toggles fit and 100 %', () => {
    const atFit = { ...v0, scale: 0.4 };
    const actual = toggleActual(atFit, 0.4);
    expect(actual).toMatchObject({ mode: 'free', scale: 1, x: 0, y: 0 });
    expect(toggleActual(actual, 0.4)).toMatchObject({ mode: 'fit', scale: 0.4 });
    expect(toggleActual({ ...v0, mode: 'free', scale: 3, x: 40 }, 0.4)).toMatchObject({ mode: 'fit', x: 0 });
  });
});

describe('the previews', () => {
  it('a hex dump: offset, two halves of hex, printable characters', () => {
    const lines = hexDump(new TextEncoder().encode('Hello world\n\0\x01ABCDE'));
    expect(lines[0]).toBe('00000000  48 65 6c 6c 6f 20 77 6f  72 6c 64 0a 00 01 41 42  |Hello world...AB|');
    expect(lines[1].startsWith('00000010  43 44 45')).toBe(true);
    expect(lines[1].endsWith('|CDE|')).toBe(true);
  });

  it('CSV / TSV: quotes, doubled quotes, newlines in quotes, CRLF, a row cap', () => {
    expect(parseDelimited('a,"b,c","say ""hi"""\r\n1,"x\ny",3\n', ',').rows).toEqual([
      ['a', 'b,c', 'say "hi"'],
      ['1', 'x\ny', '3'],
    ]);
    const many = Array.from({ length: 10 }, (_, i) => `r${i}`).join('\n');
    expect(parseDelimited(many, ',', 3)).toEqual({ rows: [['r0'], ['r1'], ['r2']], more: true });
    expect(sniffDelimiter('x.tsv', 'a,b')).toBe('\t');
    expect(sniffDelimiter('x.csv', 'a;b;c\n1;2;3')).toBe(';');
    expect(sniffDelimiter('x.csv', 'a,b\n')).toBe(',');
  });

  it('Markdown: blocks and inlines, only web/mail links kept', () => {
    const md = parseMarkdown('# Title\n\nSome **bold** and `code` and [site](https://envkit.net).\n\n- [x] done\n- todo\n  - nested\n\n```php\n<?php echo 1;\n```\n\n> quoted\n\n| a | b |\n|:--|--:|\n| 1 | 2 |\n\n---\n1. one\n2. two');
    expect(md.map((b) => b.t)).toEqual(['h', 'p', 'list', 'code', 'quote', 'table', 'hr', 'list']);
    const list = md[2] as Extract<(typeof md)[number], { t: 'list' }>;
    expect(list.items[0].task).toBe(true);
    expect(list.items[1].c.some((b) => b.t === 'list')).toBe(true);
    expect(md[3]).toEqual({ t: 'code', lang: 'php', v: '<?php echo 1;' });
    const table = md[5] as Extract<(typeof md)[number], { t: 'table' }>;
    expect(table.align).toEqual(['left', 'right']);
    expect((md[7] as Extract<(typeof md)[number], { t: 'list' }>).ordered).toBe(true);
    expect(safeHref('javascript:alert(1)')).toBeNull();
    expect(safeHref('data:text/html,x')).toBeNull();
    expect(safeHref('mailto:a@b.c')).toBe('mailto:a@b.c');
    expect(parseInline('[x](javascript:alert(1))')[0]).toMatchObject({ t: 'link', href: null });
    expect(parseInline('see https://envkit.net.')).toEqual([{ t: 'text', v: 'see ' }, { t: 'link', href: 'https://envkit.net', c: [{ t: 'text', v: 'https://envkit.net' }] }, { t: 'text', v: '.' }]);
  });

  it("Markdown draws a file's own HTML as text and never loads its images", () => {
    const html = renderToStaticMarkup(createElement(MarkdownPreview, { text: '<script>alert(1)</script>\n\n<img src=x onerror=alert(1)>\n\n![logo](https://example.com/logo.png)\n\n[bad](javascript:alert(1))' }));
    expect(html).not.toContain('<script');
    expect(html).not.toContain('<img');
    expect(html).toContain('&lt;script&gt;');
    expect(html).not.toContain('javascript:');
    expect(html).toContain('href="https://example.com/logo.png"');
  });

  it('JSON: a tree, or why it is not valid', () => {
    expect(parseJson('﻿{"a":1}')).toEqual({ ok: true, value: { a: 1 } });
    expect(parseJson('{').ok).toBe(false);
    const html = renderToStaticMarkup(createElement(JsonTree, { text: '{"name":"envkit","tags":["a","b"],"n":1,"ok":true,"x":null}' }));
    expect(html).toContain('<span class="jk">name</span>');
    expect(html).toContain('[2]');
    expect(html).toContain('class="jnum">1<');
    const bad = renderToStaticMarkup(createElement(JsonTree, { text: '{oops' }));
    expect(bad).toContain('ssh.viewer.invalidJson');
  });

  it('CSV: a table with the first row as its header', () => {
    const html = renderToStaticMarkup(createElement(CsvPreview, { name: 'x.csv', text: 'id,name\n1,<b>a</b>\n' }));
    expect(html).toContain('<th>id</th><th>name</th>');
    expect(html).toContain('&lt;b&gt;a&lt;/b&gt;');
  });
});
