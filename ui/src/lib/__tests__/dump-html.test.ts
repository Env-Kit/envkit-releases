import { describe, expect, it } from 'vitest';
import { sanitizeDumpHtml } from '../dump-html';

// Verbatim HtmlDumper output (symfony/var-dumper 7, maxDepth 64) with the
// <script>/<style> header shortened; the body is untouched.
const VAR_DUMPER_HTML =
  '<script> Sfdump = window.Sfdump || (function (doc) { return 1; })(document); </script>' +
  '<style> pre.sf-dump{display:block} pre.sf-dump .sf-dump-str{color:#56DB3A}</style>' +
  '<pre class=sf-dump id=sf-dump-1568906515 data-indent-pad="  "><span class=sf-dump-note>array:2</span> [<samp data-depth=1 class=sf-dump-expanded>\n' +
  '  "<span class=sf-dump-key>x</span>" => <span class=sf-dump-note>Foo</span> {<a class=sf-dump-ref href=#sf-dump-1568906515-ref22 title="2 occurrences">#2</a><samp data-depth=2 id=sf-dump-1568906515-ref22 class=sf-dump-expanded>\n' +
  '    -<span class=sf-dump-private title="Private property defined in class:&#10;`Foo`">b</span>: <span class=sf-dump-num>1</span>\n' +
  '  </samp>}\n' +
  '  "<span class=sf-dump-key>s</span>" => <span class=sf-dump-str title="11 characters">line1<span class="sf-dump-default sf-dump-ns">\\n</span></span>\n' +
  '</samp>]\n' +
  '</pre><script>Sfdump("sf-dump-1568906515")</script>';

describe('sanitizeDumpHtml', () => {
  it("keeps var-dumper's markup, classes, titles and data attributes", () => {
    expect(sanitizeDumpHtml(VAR_DUMPER_HTML)).toBe(
      '<pre class="sf-dump" data-indent-pad="  "><span class="sf-dump-note">array:2</span> [<samp data-depth="1" class="sf-dump-expanded">\n' +
        '  "<span class="sf-dump-key">x</span>" =&gt; <span class="sf-dump-note">Foo</span> {<a class="sf-dump-ref" title="2 occurrences">#2</a><samp data-depth="2" class="sf-dump-expanded">\n' +
        '    -<span class="sf-dump-private" title="Private property defined in class:&#10;`Foo`">b</span>: <span class="sf-dump-num">1</span>\n' +
        '  </samp>}\n' +
        '  "<span class="sf-dump-key">s</span>" =&gt; <span class="sf-dump-str" title="11 characters">line1<span class="sf-dump-default sf-dump-ns">\\n</span></span>\n' +
        '</samp>]\n' +
        '</pre>',
    );
  });

  it('drops event handlers and remote images', () => {
    expect(sanitizeDumpHtml('<img src=x onerror=alert(1)>ok')).toBe('ok');
    expect(sanitizeDumpHtml('<IMG SRC="https://attacker.test/p.png">ok')).toBe('ok');
    expect(sanitizeDumpHtml('<span class=sf-dump-str onclick="alert(1)" OnMouseOver=x>v</span>')).toBe(
      '<span class="sf-dump-str">v</span>',
    );
  });

  it('drops hrefs, inline styles, ids and non-var-dumper classes', () => {
    expect(
      sanitizeDumpHtml(
        '<a class=sf-dump-ref href="javascript:alert(1)" target=_blank>#1</a>' +
          '<span id=envkit style="background:url(https://attacker.test/x)" class="sf-dump-str fixed inset-0 z-50">s</span>',
      ),
    ).toBe('<a class="sf-dump-ref">#1</a><span class="sf-dump-str">s</span>');
  });

  it('drops dangerous elements together with their content', () => {
    const out = sanitizeDumpHtml(
      '<STYLE>@import url(https://attacker.test/a.css)</STYLE>' +
        '<svg onload=alert(1)><script>alert(1)</script></svg>' +
        '<iframe src="https://attacker.test"></iframe>' +
        '<object data=x></object><embed src=x>' +
        '<link rel=stylesheet href=https://attacker.test/b.css><meta http-equiv=refresh content="0;url=https://attacker.test">' +
        '<!-- <script>alert(1)</script> -->' +
        '<ScRiPt src=x></sCrIpT><span class=sf-dump-num>1</span>',
    );
    expect(out).toBe('<span class="sf-dump-num">1</span>');
  });

  it('escapes stray markup characters and quotes inside attribute values', () => {
    expect(sanitizeDumpHtml('a < b > c & d &amp; e')).toBe('a &lt; b &gt; c &amp; d &amp; e');
    expect(sanitizeDumpHtml(`<span title='say "hi" <b>'>x</span>`)).toBe(
      '<span title="say &quot;hi&quot; &lt;b&gt;">x</span>',
    );
  });

  it('never leaks an unterminated tag', () => {
    expect(sanitizeDumpHtml('ok<img src=x onerror="alert(1)')).toBe('ok');
    expect(sanitizeDumpHtml('ok<span title="x>y')).toBe('ok');
  });

  it("keeps an image dump's inline raster data URI and nothing else", () => {
    expect(sanitizeDumpHtml('<img src="data:image/png;base64,iVBORw0KGgo=" onload=x />')).toBe(
      '<img src="data:image/png;base64,iVBORw0KGgo=">',
    );
    expect(sanitizeDumpHtml('<img src="data:image/svg+xml;base64,PHN2Zz4=">')).toBe('');
  });
});
