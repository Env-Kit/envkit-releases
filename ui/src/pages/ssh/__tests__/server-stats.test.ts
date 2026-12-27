// Servers → SSH → the server status row as drawn (static markup, no i18n bundle: text reads as its keys): every chip
// with an LTR value and a full-text title, warning/danger only on high values with their icon, the overflow on a narrow
// row, and no row (and no ask) when the switch hasn't said on.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';
import type { SshServerStats } from '@shared/ssh';

const stats = vi.fn();
vi.mock('@/lib/envkit', () => ({ envkit: { ssh: { stats, prefs: async () => ({ serverStats: true }), caps: () => ({ snippets: true, stats: true }) } } }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {}, info: () => {} }) }));

const { ServerStats, ServerStatsRow } = await import('../ServerStats');

const GB = 1024 ** 3;
const answer = (p: Partial<Extract<SshServerStats, { os: string | null }>> = {}) =>
  ({
    supported: true,
    os: 'Linux',
    host: 'IH8KagO7uzXv',
    user: 'root',
    cpu: 33.4,
    cpuHistory: [20, 30, 33.4],
    load1: 0.52,
    mem: { used: 4.38 * GB, total: 9.71 * GB },
    swap: { used: 0, total: 2 * GB },
    net: { rx: 50 * 1024, tx: 20 * 1024 },
    uptimeS: 27 * 86400 + 3600,
    disks: [
      { mount: '/', usedPct: 56, usedKb: 27 * 1024 * 1024, sizeKb: 48 * 1024 * 1024 },
      { mount: '/boot/efi', usedPct: 6, usedKb: 6 * 1024, sizeKb: 100 * 1024 },
    ],
    at: 1,
    ...p,
  }) as Extract<SshServerStats, { os: string | null }>;

const row = (s: ReturnType<typeof answer>, width = 0, extra: { stale?: boolean; showDot?: boolean } = {}) =>
  renderToStaticMarkup(createElement(ServerStatsRow, { stats: s, width, stale: extra.stale ?? false, showDot: extra.showDot ?? false }));

describe('server status row', () => {
  it('draws host, CPU with its sparkline, memory, network, uptime, user and each disk', () => {
    const html = row(answer());
    expect(html).toContain('role="group"');
    expect(html).toContain('aria-label="ssh.sys.label"');
    for (const id of ['host', 'cpu', 'ram', 'up', 'down', 'uptime', 'user', 'disk:/', 'disk:/boot/efi']) expect(html).toContain(`data-chip="${id}"`);
    expect(html).toContain('IH8KagO7uzXv');
    expect(html).toContain('33%');
    expect(html).toContain('4.38 / 9.71 GB');
    expect(html).toContain('20.0 KB/s');
    expect(html).toContain('50.0 KB/s');
    expect(html).toContain('/ 56%');
    expect(html).toContain('/boot/efi 6%');
    expect(html).toContain('<polyline');
    // Values read left to right in Arabic and Persian too; no live region (a value every 3 s would be read out).
    expect(html).toContain('dir="ltr"');
    expect(html).not.toContain('aria-live');
    // Nothing is high: no warning colour, no warning icon.
    expect(html).not.toMatch(/ssh-sys-chip (warn|danger)/);
  });

  it('every chip carries its exact value as a title', () => {
    const html = row(answer());
    expect(html).toContain('title="ssh.sys.cpuTitle · ssh.sys.loadTitle"');
    expect(html).toContain('title="ssh.sys.ramTitle · ssh.sys.swapTitle"');
    expect(html).toContain('title="ssh.sys.diskTitle"');
  });

  it('a full disk is danger, busy memory a warning; CPU only when it stays high', () => {
    const html = row(answer({ disks: [{ mount: '/', usedPct: 97, usedKb: 1, sizeKb: 1 }], mem: { used: 8.8 * GB, total: 10 * GB }, cpu: 99, cpuHistory: [5, 5, 5, 5, 99] }));
    expect(html).toMatch(/class="ssh-sys-chip danger"[^>]*data-chip="disk:\/"/);
    expect(html).toMatch(/class="ssh-sys-chip warn"[^>]*data-chip="ram"/);
    expect(html).toMatch(/class="ssh-sys-chip"[^>]*data-chip="cpu"/);
  });

  it('before the first numbers: placeholders, and no host/user chips', () => {
    const html = row(answer({ host: null, user: null, cpu: null, cpuHistory: [], mem: null, net: null, uptimeS: null, disks: null }));
    expect(html).not.toContain('data-chip="host"');
    expect(html).toContain('data-chip="cpu"');
    expect(html.match(/–/g)?.length).toBeGreaterThanOrEqual(4);
    expect(html).toContain('ssh.sys.waiting');
  });

  it('a narrow row keeps CPU and memory and moves the rest into the overflow', () => {
    const html = row(answer(), 360);
    expect(html).toContain('data-chip="cpu"');
    expect(html).toContain('data-chip="ram"');
    expect(html).not.toContain('data-chip="disk:/"');
    expect(html).toContain('ssh-sys-more');
    expect(html).toContain('aria-expanded="false"');
  });
  it('a ~220 px pane: CPU and "+N", RAM in the overflow rather than under the button (1.0.12-test.3)', () => {
    const html = row(answer(), 196);
    expect(html).toContain('data-chip="cpu"');
    expect(html).not.toContain('data-chip="ram"');
    expect(html).not.toContain('data-chip="host"');
    expect(html).toContain('ssh-sys-more');
  });

  it('stale numbers dim; the new dot sits at the start of the row', () => {
    expect(row(answer(), 0, { stale: true })).toContain('class="ssh-sys stale"');
    const html = row(answer(), 0, { showDot: true });
    expect(html.indexOf('nav.newFeature')).toBeLessThan(html.indexOf('data-chip="host"'));
  });

  it('no row and no ask before the switch is known (and never on a first render)', () => {
    const html = renderToStaticMarkup(createElement(ServerStats, { tab: 't1', connected: true }));
    expect(html).toBe('<div class="ssh-sys-slot"></div>');
    expect(stats).not.toHaveBeenCalled();
    expect(renderToStaticMarkup(createElement(ServerStats, { tab: 't1', connected: false }))).toBe('<div class="ssh-sys-slot"></div>');
  });
});
