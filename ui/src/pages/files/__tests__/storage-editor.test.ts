import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import { ServiceLogo } from '@/components/ServiceLogo';
import { ChoiceList, radioKeyTarget } from '@/components/ui/form';
import { Field, Input } from '@/components/ui/primitives';
import { ProviderPicker } from '../ProviderPicker';
import { S3_PRESETS, presetLogo, r2Account } from '../s3-presets';
import { hostError, onlyErrors, portError } from '../storage-form';

vi.mock('react-i18next', async (orig) => ({ ...(await orig<typeof import('react-i18next')>()), useTranslation: () => ({ t: (k: string) => k, i18n: { language: 'en' } }) }));

describe('S3 providers', () => {
  it('each has its own mark, only "Other" the neutral icon', () => {
    expect(S3_PRESETS.filter((p) => !p.logo).map((p) => p.id)).toEqual(['custom']);
    const marks = S3_PRESETS.filter((p) => p.logo).map((p) => renderToStaticMarkup(createElement(ServiceLogo, { id: p.logo! })));
    const unknown = renderToStaticMarkup(createElement(ServiceLogo, { id: 'no-such-provider' }));
    expect(new Set(marks).size).toBe(marks.length);
    for (const m of marks) expect(m).not.toBe(unknown);
  });

  it.each(['aws', 'aws-dark', 'google-cloud'])('keeps the bundled mark %s free of scripts, remote files and a background square', (f) => {
    const svg = readFileSync(join(__dirname, `../../../assets/service-logos/${f}.svg`), 'utf8');
    expect(svg).not.toMatch(/<rect|<image/i);
    expect(svg).not.toMatch(/<script|<foreignObject|\bon\w+=|(?:href|src)="(?!#)|url\((?!#)/i);
  });

  it("shows a saved connection's provider", () => {
    expect(presetLogo('wasabi')).toBe('wasabi');
    expect(presetLogo('local-minio')).toBe('minio');
    expect(presetLogo('local-silo')).toBeNull();
    expect(presetLogo(undefined)).toBeNull();
    const html = renderToStaticMarkup(createElement(ProviderPicker, { value: 'b2', onChange: () => {} }));
    expect(html.match(/role="radio"/g)).toHaveLength(S3_PRESETS.length);
    expect(html.match(/aria-checked="true"/g)).toHaveLength(1);
    expect(html).toMatch(/aria-checked="true" tabindex="0" data-value="b2"/i);
  });

  it('signs in to Google Cloud Storage through its S3 endpoint', () => {
    const g = S3_PRESETS.find((p) => p.id === 'gcs')!;
    expect(g.endpoint?.(g.defaultRegion, '')).toBe('storage.googleapis.com');
    expect(g).toMatchObject({ defaultRegion: 'auto', pathStyle: true, keysHint: 'files.store.s3.gcsKeys' });
    expect(presetLogo('gcs')).toBe('google-cloud');
  });

  it("keeps R2's jurisdiction when a connection is edited", () => {
    const id = '0123456789abcdef0123456789abcdef';
    expect(r2Account(`${id}.r2.cloudflarestorage.com`)).toBe(id);
    expect(r2Account(`${id}.eu.r2.cloudflarestorage.com`)).toBe(`${id}.eu`);
    expect(r2Account('s3.example.com')).toBe('');
  });
});

describe('problems next to the fields', () => {
  it('follows the rules envkitd applies', () => {
    expect(hostError('')).toBe('host');
    expect(hostError('ftp.example.com/files')).toBe('hostFormat');
    expect(hostError('my host')).toBe('hostFormat');
    expect(hostError('[::1]')).toBeUndefined();
    expect(portError('')).toBeUndefined();
    expect(portError('0')).toBe('port');
    expect(portError('65536')).toBe('port');
    expect(portError('990')).toBeUndefined();
    expect(onlyErrors({ host: 'host', port: undefined })).toEqual({ host: 'host' });
  });

  it('ties the message to its field', () => {
    const html = renderToStaticMarkup(createElement(Field, { label: 'Host', error: 'Enter the host.', children: createElement(Input, { value: '', readOnly: true }) }));
    const id = /aria-describedby="([^"]+)"/.exec(html)?.[1];
    expect(html).toContain('aria-invalid="true"');
    expect(id && html.includes(`id="${id}"`)).toBe(true);
  });
});

describe('ChoiceList', () => {
  it('is a radio group with one tab stop', () => {
    const html = renderToStaticMarkup(createElement(ChoiceList, { label: 'Security', value: 'b', onChange: () => {}, options: [{ value: 'a', label: 'A', hint: 'about a' }, { value: 'b', label: 'B' }] }));
    expect(html).toContain('role="radiogroup"');
    expect(html.match(/tabindex="0"/gi)).toHaveLength(1);
  });

  it('follows the reading direction', () => {
    expect(radioKeyTarget('ArrowRight', 0, 3, false)).toBe(1);
    expect(radioKeyTarget('ArrowRight', 0, 3, true)).toBe(2);
    expect(radioKeyTarget('ArrowDown', 2, 3, true)).toBe(0);
    expect(radioKeyTarget('Tab', 0, 3, false)).toBeNull();
  });
});
