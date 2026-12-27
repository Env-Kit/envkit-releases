// Servers → a session → Port forwarding, rendered to static markup with fixed data (no i18n
// bundle: text reads as its keys) and its helpers: what a tunnel does in one line, and which
// listen addresses count as "this computer only".
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import type { SshSession, SshTunnel } from '@shared/ssh';

vi.mock('@/lib/envkit', () => ({ envkit: { ssh: {} } }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));
vi.mock('@/components/ui/OverflowMenu', () => ({ OverflowMenu: () => null }));
vi.mock('@/components/ui/Modal', () => ({ Modal: ({ title, children }: { title: string; children: unknown }) => createElement('section', { 'aria-label': title }, children as never) }));

const { Route, TunnelsDialog, isLoopback, routeText } = await import('../TunnelsDialog');

const t = (k: string, o?: Record<string, unknown>) => (o ? `${k} ${JSON.stringify(o)}` : k);

const session = (tunnels: SshTunnel[]): SshSession => ({
  id: 's1',
  name: 'web',
  host: '10.0.0.4',
  port: 22,
  user: 'root',
  auth: 'password',
  favorite: false,
  followCwd: true,
  shellIntegration: true,
  hasPassword: true,
  hasPassphrase: false,
  aiAllowed: false,
  tunnels,
});

describe('port forwarding dialog', () => {
  it('counts only loopback addresses as this computer only', () => {
    for (const h of ['127.0.0.1', 'localhost', '::1', '[::1]', '127.0.0.9', '']) expect(isLoopback(h)).toBe(true);
    for (const h of ['0.0.0.0', '::', '192.168.1.5']) expect(isLoopback(h)).toBe(false);
  });

  it('says what each kind of tunnel does', () => {
    expect(routeText(t, { id: 'a', kind: 'local', bindHost: '127.0.0.1', bindPort: 15432, targetHost: 'db', targetPort: 5432 })).toBe('ssh.tunnels.route.local {"bind":"127.0.0.1:15432","target":"db:5432"}');
    expect(routeText(t, { id: 'b', kind: 'remote', bindHost: '::1', bindPort: 9000, targetPort: 3000 })).toBe('ssh.tunnels.route.remote {"bind":"[::1]:9000","target":"127.0.0.1:3000"}');
    expect(routeText(t, { id: 'c', kind: 'dynamic', bindHost: '127.0.0.1', bindPort: 1080 })).toBe('ssh.tunnels.route.dynamic {"bind":"127.0.0.1:1080"}');
  });

  // Manual test of 1.0.14, Arabic: "Office server" was cut to "…ffice server".
  it('isolates the name and every address, so Arabic cuts and orders them right', () => {
    const x: SshTunnel = { id: 'a', kind: 'local', name: 'Office server', bindHost: '127.0.0.1', bindPort: 18080, targetHost: 'db', targetPort: 5432 };
    const html = renderToStaticMarkup(createElement(TunnelsDialog, { session: session([x]), onClose: () => {}, onChanged: () => {} }));
    expect(html).toMatch(/<div dir="auto"[^>]*>Office server</);
    const route = renderToStaticMarkup(createElement(Route, { x, text: '127.0.0.1:18080 هنا ← db:5432 من جهة الخادم' }));
    expect(route).toContain('><bdi dir="ltr">127.0.0.1:18080</bdi> هنا ← <bdi dir="ltr">db:5432</bdi> من جهة الخادم<');
    // The sentence around them follows the window, not a left-to-right box.
    expect(html).not.toContain('ssh-ltr');
  });

  it('lists the saved tunnels, stopped, and marks one open to the network', () => {
    const html = renderToStaticMarkup(
      createElement(TunnelsDialog, {
        session: session([
          { id: 'a', kind: 'local', name: 'Office DB', bindHost: '127.0.0.1', bindPort: 15432, targetHost: '127.0.0.1', targetPort: 5432 },
          { id: 'b', kind: 'dynamic', bindHost: '0.0.0.0', bindPort: 1080 },
        ]),
        onClose: () => {},
        onChanged: () => {},
      }),
    );
    expect(html).toContain('Office DB');
    expect(html.match(/ssh\.tunnels\.status\.stopped/g)?.length).toBe(2);
    expect(html.match(/ssh\.tunnels\.openBadge/g)?.length).toBe(1);
    expect(html).toContain('ssh.tunnels.start');
  });

  it('shows the empty state with Add tunnel when nothing is saved', () => {
    const html = renderToStaticMarkup(createElement(TunnelsDialog, { session: session([]), onClose: () => {}, onChanged: () => {} }));
    expect(html).toContain('ssh.tunnels.emptyTitle');
    expect(html).toContain('ssh.tunnels.add');
  });
});
