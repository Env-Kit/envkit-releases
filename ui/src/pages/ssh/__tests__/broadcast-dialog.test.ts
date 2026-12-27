// 1.0.12-test.6: two panes on the same session read the same in the broadcast picker, and the
// production confirm said "Include them" for one pane.
import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import type { SshTabView } from '@shared/ssh';

vi.mock('@/lib/envkit', () => ({ envkit: {} }));
vi.mock('@/components/ui/Modal', () => ({ Modal: (p: { children: ReactNode }) => p.children }));
vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (k: string, o?: Record<string, unknown>) => (o ? `${k}${JSON.stringify(o)}` : k) }) }));

const { BroadcastDialog } = await import('../BroadcastDialog');
const { default: en } = await import('@/lib/locales/en');

const pane = (tab: string, user: string): SshTabView => ({ tab, sessionId: 's', name: 'web', host: '10.0.0.5', port: 22, user, auth: 'envkit', follow: false, integration: false, state: { phase: 'connected' } as SshTabView['state'], cwd: null, hostKey: null, cols: 80, rows: 24, home: null });

describe('broadcast picker', () => {
  it('tells two panes of the same session apart: pane number and user@host', () => {
    const rows = [
      { view: pane('t1', 'deploy'), title: 'web', env: null },
      { view: pane('t2', 'root'), title: 'web', env: null },
    ];
    const html = renderToStaticMarkup(createElement(BroadcastDialog, { rows, current: null, onStart: () => {}, onClose: () => {} }));
    expect(html).toContain('ssh.broadcast.paneN{&quot;n&quot;:1}');
    expect(html).toContain('ssh.broadcast.paneN{&quot;n&quot;:2}');
    expect(html).toContain('deploy@10.0.0.5:22');
    expect(html).toContain('root@10.0.0.5:22');
  });

  it('the production confirm counts the panes', () => {
    const b = (en as { translation: { ssh: { broadcast: Record<string, string> } } }).translation.ssh.broadcast;
    expect(b.prodConfirm_one).toBe('Include it');
    expect(b.prodConfirm_other).toBe('Include them');
  });
});
