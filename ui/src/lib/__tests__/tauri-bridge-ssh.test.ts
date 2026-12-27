// The Tauri build's window.envkit.ssh (desktop/bridge/envkit-bridge.js): ops carry only their
// known params, secrets go only where they belong, keystrokes reach the shell in order (a long
// paste in 16 KB pieces), and a cancelled Save dialog downloads nothing.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import { describe, expect, it } from 'vitest';
import type { SshAPI } from '@shared/ssh';

function loadBridge(answer: (name: string, params: Record<string, unknown>) => unknown, save: () => unknown = () => null, pick?: (kind: string) => Promise<string | null>) {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const ops: { name: string; params: Record<string, unknown> }[] = [];
  const cmds: { cmd: string; args: Record<string, unknown> }[] = [];
  const ctx: Record<string, unknown> = {
    window: {
      ...(pick ? { __ekUiPick: pick } : {}),
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: Record<string, unknown>) => {
            if (cmd === 'envkit_op') {
              ops.push({ name: args.name as string, params: args.params as Record<string, unknown> });
              return answer(args.name as string, args.params as Record<string, unknown>);
            }
            if (cmd === 'plugin:dialog|save') return save();
            cmds.push({ cmd, args });
            // An input that resolves later than the next one is sent: order must still hold.
            if (cmd === 'ssh_input') await new Promise((r) => setImmediate(r));
            return null;
          },
        },
      },
    },
    navigator: { userAgent: 'node' },
    localStorage: { setItem() {}, getItem() { return null; } },
    console,
    setTimeout: () => 0,
    clearTimeout: () => {},
    TextEncoder,
    TextDecoder,
    URL,
    Promise,
    Date,
  };
  vm.createContext(ctx);
  vm.runInContext(src.replace("value: wrap(api, '')", "value: (window.__raw = api, wrap(api, ''))"), ctx);
  return { api: (ctx.window as { __raw: { ssh: SshAPI } }).__raw.ssh, ops, cmds };
}

const flush = () => new Promise((r) => setTimeout(r, 20));

describe('tauri bridge: ssh', () => {
  it('maps calls to the window-only ops', async () => {
    const b = loadBridge(() => ({ ok: true }));
    await b.api.sessions();
    await b.api.connect({ sessionId: 's1', cols: 120, rows: 30, password: 'pw', save: true });
    await b.api.connect({ quick: { host: ' 10.0.0.5 ', port: 2222, user: 'deploy', auth: 'agent' } });
    await b.api.answerHostKey('t1', true);
    await b.api.sftp.list('t1');
    await b.api.sftp.list('t1', '/srv');
    await b.api.sftp.remove('t1', '/srv/x');
    await b.api.sftp.upload('t1', ['C:/a.txt', ''], '/srv', false);
    expect(b.ops.map((o) => o.name)).toEqual(['ssh.sessions', 'ssh.connect', 'ssh.connect', 'ssh.hostKeyAnswer', 'sftp.list', 'sftp.list', 'sftp.remove', 'sftp.upload']);
    expect(b.ops[1].params).toEqual({ sessionId: 's1', cols: 120, rows: 30, password: 'pw', save: true });
    expect(b.ops[2].params).toEqual({ quick: { host: '10.0.0.5', port: 2222, user: 'deploy', auth: 'agent' } });
    expect(b.ops[3].params).toEqual({ tab: 't1', trust: true, replace: false });
    expect(b.ops[4].params).toEqual({ tab: 't1' });
    expect(b.ops[6].params).toEqual({ tab: 't1', path: '/srv/x' });
    expect(b.ops[7].params).toEqual({ tab: 't1', paths: ['C:/a.txt'], dir: '/srv', overwrite: false });
  });

  it('sends the hop a password is for (jump hosts), and only a whole hop number', async () => {
    const b = loadBridge(() => ({ ok: true }));
    await b.api.reconnect('t1', { password: 'pw', hop: 0, save: true });
    await b.api.reconnect('t1', { password: 'pw', hop: 1.5 } as never);
    await b.api.reconnect('t1', { passphrase: 'pp', hop: -1 });
    await b.api.connect({ sessionId: 's1', password: 'pw', hop: 2 });
    expect(b.ops.map((o) => o.params)).toEqual([
      { tab: 't1', password: 'pw', save: true, hop: 0 },
      { tab: 't1', password: 'pw' },
      { tab: 't1', passphrase: 'pp' },
      { sessionId: 's1', password: 'pw', hop: 2 },
    ]);
  });

  it('maps the AI access switches and the activity list to window-only ops', async () => {
    const b = loadBridge(() => ({ enabled: true, mcpEnabled: true, entries: [] }));
    await b.api.aiSettings();
    await b.api.setAiAccess(true);
    await b.api.setAiAccess('yes' as unknown as boolean);
    await b.api.aiActivity('s1', 50);
    await b.api.aiActivity();
    await b.api.publicKey!();
    expect(b.ops.map((o) => o.name)).toEqual(['ssh.aiSettings', 'ssh.setAiAccess', 'ssh.setAiAccess', 'ssh.aiActivity', 'ssh.aiActivity', 'ssh.publicKey']);
    expect(b.ops[1].params).toEqual({ enabled: true });
    // Only a real true turns it on.
    expect(b.ops[2].params).toEqual({ enabled: false });
    expect(b.ops[3].params).toEqual({ server: 's1', limit: 50 });
    expect(b.ops[4].params).toEqual({});
  });

  it('reads and saves files for the editor (the conflict check travels with the save)', async () => {
    const b = loadBridge(() => ({ ok: true }));
    await b.api.sftp.read('t1', '/srv/index.php');
    await b.api.sftp.read('t1', '/srv/logo.png', true);
    await b.api.sftp.write('t1', '/srv/index.php', 'hello', { mtime: 1700000000, size: 12 });
    await b.api.sftp.write('t1', '/srv/index.php', 'x', { mtime: null, force: true });
    await b.api.sftp.newFile('t1', '/srv', 'a.txt');
    await b.api.sftp.duplicate('t1', '/srv/a.txt');
    expect(b.ops.map((o) => o.name)).toEqual(['sftp.read', 'sftp.read', 'sftp.write', 'sftp.write', 'sftp.newFile', 'sftp.duplicate']);
    expect(b.ops[0].params).toEqual({ tab: 't1', path: '/srv/index.php', image: false });
    expect(b.ops[1].params).toEqual({ tab: 't1', path: '/srv/logo.png', image: true });
    expect(b.ops[2].params).toEqual({ tab: 't1', path: '/srv/index.php', text: 'hello', force: false, isNew: false, mtime: 1700000000, size: 12 });
    expect(b.ops[3].params).toEqual({ tab: 't1', path: '/srv/index.php', text: 'x', force: true, isNew: false });
    expect(b.ops[4].params).toEqual({ tab: 't1', dir: '/srv', name: 'a.txt' });
  });

  it('changes permissions, copies and asks for owners with only the known params', async () => {
    const b = loadBridge(() => ({ changed: 1, skipped: 0, failed: [], failedCount: 0, truncated: false, paths: [] }));
    // No registry from envkitd yet: nothing newer is offered (the check asks for it; this answer is not one).
    expect(b.api.sftp.caps?.()).toEqual({ chmod: false, owners: false, copy: false, downloadTo: false, readRange: false, archive: false });
    expect(b.ops.shift()?.name).toBe('ops.list');
    await b.api.sftp.chmod?.('t1', ['/srv/a', '', '/srv/b'], { mode: 0o755, recursive: true, fileMode: 0o644, dirMode: 0o755, uid: 33 });
    await b.api.sftp.chmod?.('t1', ['/srv/a'], { gid: 0, mode: Number.NaN } as never);
    await b.api.sftp.owners?.('t1');
    await b.api.sftp.copy?.('t1', ['/srv/a', '/srv/b'], '/srv/c');
    expect(b.ops.map((o) => o.name)).toEqual(['sftp.chmod', 'sftp.chmod', 'sftp.owners', 'sftp.copy']);
    expect(b.ops[0].params).toEqual({ tab: 't1', paths: ['/srv/a', '/srv/b'], recursive: true, mode: 0o755, fileMode: 0o644, dirMode: 0o755, uid: 33 });
    expect(b.ops[1].params).toEqual({ tab: 't1', paths: ['/srv/a'], recursive: false, gid: 0 });
    expect(b.ops[3].params).toEqual({ tab: 't1', paths: ['/srv/a', '/srv/b'], dir: '/srv/c' });
  });

  it("the file viewer's byte reads and archive ops carry only their known params", async () => {
    const b = loadBridge(() => ({}));
    await b.api.sftp.readRange?.('t1', '/srv/a.png', 4.7, -3);
    await b.api.sftp.readRange?.('t1', '/srv/a.png', 'x' as never, 4194304);
    await b.api.sftp.archive?.('t1', '/srv/a.zip');
    await b.api.sftp.extract?.('t1', '/srv/a.zip');
    expect(b.ops).toEqual([
      { name: 'sftp.readRange', params: { tab: 't1', path: '/srv/a.png', offset: 4, length: 0 } },
      { name: 'sftp.readRange', params: { tab: 't1', path: '/srv/a.png', offset: 0, length: 4194304 } },
      { name: 'sftp.archive', params: { tab: 't1', path: '/srv/a.zip' } },
      { name: 'sftp.extract', params: { tab: 't1', path: '/srv/a.zip' } },
    ]);
  });

  it('downloads several items into one picked folder, each on its own', async () => {
    const none = loadBridge(() => ({ ids: ['x'] }), undefined, async () => null);
    expect(await none.api.sftp.downloadTo?.('t1', ['/srv/a'])).toBeNull();
    expect(none.ops).toEqual([]);
    const b = loadBridge((_, p) => (p.path === '/srv/bad' ? Promise.reject(new Error('nope')) : { ids: [`id-${String(p.path)}`] }), undefined, async () => 'D:/dl');
    const r = await b.api.sftp.downloadTo?.('t1', ['/srv/a', '/srv/bad', '/srv/dir']);
    expect(r).toEqual({ ids: ['id-/srv/a', 'id-/srv/dir'], failed: [{ path: '/srv/bad', error: 'nope' }], dir: 'D:/dl' });
    expect(b.ops[0].params).toEqual({ tab: 't1', path: '/srv/a', localDir: 'D:/dl' });
  });

  it('maps the command snippets to window-only ops with only the known fields', async () => {
    const b = loadBridge(() => ({ snippets: [] }));
    await b.api.snippets!();
    await b.api.saveSnippet!({ id: 'n1', name: 'Tail', body: 'tail -f {{file}}', description: 'Follow', scope: { kind: 'session', sessionId: 's1' }, run: true, extra: 'x' } as never);
    await b.api.saveSnippet!({ name: 'Disk', body: 'df -h', scope: { kind: 'group', group: 'Prod' }, run: 'yes' } as never);
    await b.api.saveSnippet!({ name: 'Up', body: 'uptime', scope: { kind: 'nowhere' }, run: false } as never);
    await b.api.deleteSnippet!('n1');
    expect(b.ops.map((o) => o.name)).toEqual(['ssh.snippets', 'ssh.saveSnippet', 'ssh.saveSnippet', 'ssh.saveSnippet', 'ssh.deleteSnippet']);
    expect(b.ops[1].params).toEqual({ snippet: { id: 'n1', name: 'Tail', body: 'tail -f {{file}}', description: 'Follow', scope: { kind: 'session', sessionId: 's1' }, run: true } });
    expect(b.ops[2].params).toEqual({ snippet: { name: 'Disk', body: 'df -h', scope: { kind: 'group', group: 'Prod' }, run: false } });
    expect(b.ops[3].params).toEqual({ snippet: { name: 'Up', body: 'uptime', scope: { kind: 'global' }, run: false } });
    expect(b.ops[4].params).toEqual({ id: 'n1' });
    // No registry yet: an older envkitd may not have the ops.
    expect(b.api.caps!()).toEqual({ snippets: false, envs: false, move: false, stats: false, layout: false, tunnels: false, windows: true });
  });

  it('maps port forwards to window-only ops with only the known fields', async () => {
    const b = loadBridge(() => ({ ok: true }));
    await b.api.tunnels!();
    await b.api.saveTunnel!('s1', { kind: 'local', name: ' DB ', bindPort: 15432, targetHost: ' db ', targetPort: 5432, extra: 1 } as never);
    await b.api.saveTunnel!('s1', { id: 't1', kind: 'dynamic', bindHost: '0.0.0.0', bindPort: 1080, targetHost: 'x', targetPort: 1 }, { allowNonLoopback: true });
    await b.api.startTunnel!('s1', 't1', { password: 'pw', save: true, hop: 0, other: 1 } as never);
    await b.api.stopTunnel!('s1', 't1');
    await b.api.tunnelHostKey!('s1', true);
    await b.api.deleteTunnel!('s1', 't1');
    expect(b.ops.map((o) => o.name)).toEqual(['ssh.tunnels', 'ssh.saveTunnel', 'ssh.saveTunnel', 'ssh.startTunnel', 'ssh.stopTunnel', 'ssh.tunnelHostKey', 'ssh.deleteTunnel']);
    expect(b.ops[1].params).toEqual({ sessionId: 's1', tunnel: { kind: 'local', name: 'DB', bindPort: 15432, targetHost: 'db', targetPort: 5432 } });
    // A SOCKS tunnel has no target.
    expect(b.ops[2].params).toEqual({ sessionId: 's1', tunnel: { id: 't1', kind: 'dynamic', bindHost: '0.0.0.0', bindPort: 1080 }, allowNonLoopback: true });
    expect(b.ops[3].params).toEqual({ sessionId: 's1', tunnelId: 't1', password: 'pw', save: true, hop: 0 });
    expect(b.ops[5].params).toEqual({ sessionId: 's1', trust: true, replace: false });
  });

  it('maps the server status row to window-only ops with only the known fields', async () => {
    const b = loadBridge(() => ({ serverStats: true }));
    await b.api.stats!('t1');
    await b.api.prefs!();
    await b.api.setPrefs!({ serverStats: false, extra: 1 } as never);
    await b.api.setPrefs!({ serverStats: 'no' } as never);
    expect(b.ops.map((o) => o.name)).toEqual(['ssh.stats', 'ssh.prefs', 'ssh.setPrefs', 'ssh.setPrefs']);
    expect(b.ops[0].params).toEqual({ tab: 't1' });
    expect(b.ops[2].params).toEqual({ serverStats: false });
    expect(b.ops[3].params).toEqual({});
  });

  it('maps the tab layout to window-only ops with only the known fields', async () => {
    const b = loadBridge(() => ({ rev: 1 }));
    await b.api.layout!();
    const tree = { dir: 'row', ratio: 0.5, a: { pane: 't1' }, b: { pane: 't2' } };
    await b.api.setLayout!({ rev: 3, groups: [{ id: 'g1', tree, focus: 't1' }], windows: { 'ssh-2': ['g1'] }, titles: { t1: 'api' }, extra: 1 } as never);
    await b.api.setLayout!({ rev: '3', groups: 'x', windows: [], titles: null } as never);
    expect(b.ops.map((o) => o.name)).toEqual(['ssh.layout', 'ssh.setLayout', 'ssh.setLayout']);
    expect(b.ops[1].params).toEqual({ rev: 3, groups: [{ id: 'g1', tree, focus: 't1' }], windows: { 'ssh-2': ['g1'] }, titles: { t1: 'api' } });
    expect(b.ops[2].params).toEqual({ rev: 0, groups: [], windows: {}, titles: {} });
  });

  it('maps the environment tags to window-only ops with only the known fields', async () => {
    const b = loadBridge(() => ({}));
    await b.api.saveEnv!({ id: 'e1', name: 'QA', color: '#ff8800', warn: true, builtin: true, extra: 1 } as never);
    await b.api.saveEnv!({ name: 'Demo', color: 'teal', warn: 'yes' } as never);
    await b.api.deleteEnv!('e1');
    expect(b.ops.map((o) => o.name)).toEqual(['ssh.saveEnv', 'ssh.saveEnv', 'ssh.deleteEnv']);
    expect(b.ops[0].params).toEqual({ env: { id: 'e1', name: 'QA', color: '#ff8800', warn: true } });
    expect(b.ops[1].params).toEqual({ env: { name: 'Demo', color: 'teal', warn: false } });
    expect(b.ops[2].params).toEqual({ id: 'e1' });
  });

  it('maps a drag or Move to group to one ssh.moveSessions with only the known fields', async () => {
    const b = loadBridge(() => ({ moved: 1 }));
    await b.api.moveSessions!(['s1', '', 5 as never], 'Work', { beforeId: 's2', shown: ['s3', 's2'], extra: 1 } as never);
    await b.api.moveSessions!(['s1'], null);
    await b.api.moveSessions!(['s1'], '  ', { beforeId: null });
    expect(b.ops.map((o) => o.name)).toEqual(['ssh.moveSessions', 'ssh.moveSessions', 'ssh.moveSessions']);
    expect(b.ops[0].params).toEqual({ ids: ['s1'], group: 'Work', beforeId: 's2', shown: ['s3', 's2'] });
    expect(b.ops[1].params).toEqual({ ids: ['s1'], group: null });
    expect(b.ops[2].params).toEqual({ ids: ['s1'], group: null });
  });

  it('saves secrets only when given, null forgets', async () => {
    const b = loadBridge(() => ({}));
    await b.api.saveSession({ host: 'h' });
    await b.api.saveSession({ host: 'h' }, { password: 'pw' });
    await b.api.saveSession({ host: 'h' }, { password: null, passphrase: '' });
    expect(b.ops.map((o) => o.params)).toEqual([{ session: { host: 'h' } }, { session: { host: 'h' }, password: 'pw' }, { session: { host: 'h' }, password: null }]);
  });

  it('sends keystrokes in order and a long paste in pieces', async () => {
    const b = loadBridge(() => ({}));
    b.api.input('t1', 'l');
    b.api.input('t1', 's');
    b.api.input('t1', '\r');
    b.api.input('t1', 'x'.repeat(40000));
    b.api.input('t1', '');
    await flush();
    const inputs = b.cmds.filter((c) => c.cmd === 'ssh_input').map((c) => c.args.data as string);
    expect(inputs.slice(0, 3)).toEqual(['l', 's', '\r']);
    expect(inputs.slice(3).map((s) => s.length)).toEqual([16384, 16384, 7232]);
  });

  it('downloads nothing when the Save dialog is cancelled', async () => {
    const b = loadBridge(() => ({ ids: ['x1'] }));
    expect(await b.api.sftp.download('t1', '/srv/a.tar.gz', 'a.tar.gz')).toBeNull();
    expect(b.ops).toEqual([]);
    const ok = loadBridge(() => ({ ids: ['x1'] }), () => 'C:\\Users\\me\\a.tar.gz');
    expect(await ok.api.sftp.download('t1', '/srv/a.tar.gz', 'a.tar.gz')).toEqual({ ids: ['x1'] });
    expect(ok.ops[0].params).toEqual({ tab: 't1', path: '/srv/a.tar.gz', localPath: 'C:\\Users\\me\\a.tar.gz' });
  });
});
