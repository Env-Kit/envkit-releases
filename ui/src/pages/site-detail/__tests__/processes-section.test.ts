import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import type { SiteDetail } from '@/lib/types';

vi.mock('@/lib/envkit', () => ({ envkit: { site: {}, sitesActions: {} } }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));
vi.mock('react-i18next', async (orig) => ({ ...(await orig<typeof import('react-i18next')>()), useTranslation: () => ({ t: (k: string) => k, i18n: { language: 'en' } }) }));

const { ProcessesSection } = await import('../ProcessesSection');

const TWICE = 'siteDetail.processes.reverbTwice';

function render(reverb: boolean, processes: { command: string; enabled?: boolean }[]) {
  const detail = {
    framework: 'laravel',
    reverb: { enabled: reverb },
    processes: processes.map((p, i) => ({ id: `p${i}`, label: `Process ${i}`, enabled: true, ...p })),
  } as unknown as SiteDetail;
  return renderToStaticMarkup(createElement(ProcessesSection, { name: 'shop', detail, onSaved: () => {} }));
}
const count = (html: string) => html.split(TWICE).length - 1;

// Reverb has its own switch on the site's Reverb tab. The example here started a second one on the same port.
describe('Site → Processes and Reverb', () => {
  it('does not offer Reverb as an example', () => {
    const html = render(false, []);
    expect(html).toContain('php artisan pulse:check');
    expect(html).not.toContain('reverb:start');
  });

  it('warns under a process that starts Reverb a second time', () => {
    expect(count(render(true, [{ command: 'php artisan  reverb:start --port=8081' }, { command: 'npm run dev' }]))).toBe(1);
  });

  it('says nothing when only one of them runs', () => {
    expect(count(render(false, [{ command: 'php artisan reverb:start' }]))).toBe(0);
    expect(count(render(true, [{ command: 'php artisan reverb:start', enabled: false }]))).toBe(0);
    expect(count(render(true, [{ command: 'php artisan reverb:restart' }, { command: 'php artisan queue:work' }]))).toBe(0);
  });
});
