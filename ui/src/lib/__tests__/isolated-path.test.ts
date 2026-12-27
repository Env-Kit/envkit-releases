import fs from 'fs';
import path from 'path';
import { createElement, Fragment } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it } from 'vitest';
import { PATH_SLOT, withIsolatedPath } from '../isolated-path';

const DIR = 'C:\\Users\\me\\AppData\\Local\\envkit\\services\\mongodb\\7.0.16\\data';

describe('withIsolatedPath', () => {
  it('renders the path LTR-isolated and breakable inside an RTL sentence', () => {
    const html = renderToStaticMarkup(
      createElement('p', { dir: 'rtl' }, withIsolatedPath(`يستخدم MongoDB 7.0.16 مجلد بياناته الخاص (${PATH_SLOT})، لذلك…`, DIR)),
    );
    expect(html).toContain(`<bdi dir="ltr"`);
    expect(html).toContain(DIR);
    expect(html).toMatch(/<bdi dir="ltr" class="[^"]*break-all[^"]*">/);
    expect(html).toContain('(<bdi');
    expect(html).not.toContain(PATH_SLOT);
  });

  it('returns the text unchanged when there is no path slot', () => {
    expect(withIsolatedPath('no path here', DIR)).toBe('no path here');
  });

  it('isolates every occurrence', () => {
    const html = renderToStaticMarkup(createElement(Fragment, null, withIsolatedPath(`${PATH_SLOT} and ${PATH_SLOT}`, DIR)));
    expect(html.match(/<bdi/g)).toHaveLength(2);
  });
});

describe('ServiceDetail version switch', () => {
  const src = fs.readFileSync(path.join(__dirname, '..', '..', 'pages', 'ServiceDetail.tsx'), 'utf8');

  it('passes the data folder through the path slot in both the hint and the confirm', () => {
    expect(src).toMatch(/SwitchHint'\), \{[\s\S]{0,160}dir: PATH_SLOT/);
    expect(src).toMatch(/SwitchConfirm'\), \{[\s\S]{0,160}dir: PATH_SLOT/);
    expect(src).not.toMatch(/dir: info\.path \? dataDirOf/);
  });
});
