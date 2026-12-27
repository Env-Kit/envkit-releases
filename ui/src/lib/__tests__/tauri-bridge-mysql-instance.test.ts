// The page of an extra MySQL/MariaDB version (#105) in the Tauri build: every action names that
// version. window.envkit dropped it before, so "drop shop" on MySQL 5.7's page dropped the main
// server's shop.
import { readdirSync, readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import vm from 'node:vm';
import ts from 'typescript';
import { describe, expect, it } from 'vitest';

type Fn = (...args: unknown[]) => Promise<Record<string, unknown>>;
type Api = Record<'databases' | 'dbSnapshots' | 'dbExport' | 'dbSchema' | 'dbImport', Record<string, Fn>>;
type Call = { op: string; params: Record<string, unknown> };

function loadBridge() {
  const src = readFileSync(resolve(__dirname, '../../../../desktop/bridge/envkit-bridge.js'), 'utf8');
  const calls: Call[] = [];
  const saveNames: string[] = [];
  const ctx: Record<string, unknown> = {
    window: {
      __TAURI__: {
        core: {
          invoke: async (cmd: string, args: { name: string; params: Record<string, unknown>; options?: { defaultPath?: string } }) => {
            if (args?.options?.defaultPath) saveNames.push(args.options.defaultPath);
            if (cmd.startsWith('plugin:dialog|')) return 'C:/x/shop.sql';
            if (cmd !== 'envkit_op') return 'C:/x/shop.sql';
            calls.push({ op: args.name, params: args.params });
            if (args.name === 'db.list') return ['shop'];
            if (args.name === 'db.drop') return { dropped: 'shop', snapshotId: args.params.snapshotFirst ? '20261224-101500' : null };
            return args.name === 'db.listUsers' ? { users: [{ name: 'app', host: 'localhost' }] } : { ok: true };
          },
        },
        dialog: { save: async () => 'C:/x/shop.sql' },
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
  return { api: (ctx.window as { __raw: Api }).__raw, calls, saveNames };
}

const V = '5.7.44';
/** Each call the window makes for the extra version, and the op that has to carry it. */
const CALLS: [string, (a: Api) => Promise<unknown>][] = [
  ['db.drop', (a) => a.databases.drop('mysql', 'shop', V)],
  ['db.create', (a) => a.databases.create('mysql', 'shop', V)],
  ['db.listUsers', (a) => a.databases.users('mysql', V)],
  ['db.createUser', (a) => a.databases.createUser('mysql', { name: 'app' }, V)],
  ['db.updateUser', (a) => a.databases.updateUser('mysql', 'app', {}, V)],
  ['db.deleteUser', (a) => a.databases.deleteUser('mysql', 'app', V)],
  ['databases.openClient', (a) => a.databases.openClient('mysql', 'tableplus', 'shop', V)],
  ['db.snapshotDatabases', (a) => a.dbSnapshots.databases('mysql', V)],
  ['db.snapshots', (a) => a.dbSnapshots.list('mysql', 'shop', V)],
  ['db.snapshot', (a) => a.dbSnapshots.create('mysql', 'shop', V)],
  ['db.snapshotAll', (a) => a.dbSnapshots.createAll('mysql', { instance: V, keep: 14 })],
  ['db.restoreSnapshot', (a) => a.dbSnapshots.restore('mysql', 'shop', '20260101-000000', { instance: V, safetySnapshot: true })],
  ['db.deleteSnapshot', (a) => a.dbSnapshots.remove('mysql', 'shop', '20260101-000000', V)],
  ['db.export', (a) => a.dbExport.run('mysql', 'shop', V)],
  ['db.schema', (a) => a.dbSchema.get('mysql', 'shop', V)],
  ['db.schemaOpen', (a) => a.dbSchema.openUrl('mysql', 'shop', 'dark', V)],
  ['db.import', (a) => a.dbImport.run('mysql', 'shop', 'C:/x/shop.sql', { instance: V, safetySnapshot: true })],
];

describe('tauri bridge: an extra MySQL version', () => {
  it.each(CALLS)('%s names the version, and so does everything it reads afterwards', async (op, run) => {
    const { api, calls } = loadBridge();
    await run(api);
    expect(calls.map((c) => c.op)).toContain(op);
    for (const c of calls) expect(c.params, c.op).toMatchObject({ instance: V });
  });

  it('answers with lists marked as that version, so they never land on the main server', async () => {
    const { api } = loadBridge();
    expect(await api.databases.drop('mysql', 'shop', V)).toMatchObject({ engine: 'mysql', instance: V, databases: ['shop'] });
    expect((await api.databases.engineDetails('mysql', V)).instance).toBe(V);
    expect((await api.databases.engineDetails('mysql')).instance).toBeUndefined();
  });

  it('suggests an export file name every system can write, whatever the database is called', async () => {
    const { api, calls, saveNames } = loadBridge();
    for (const name of ['my-shop', 'a/b\\c:d', 'متجر', '..', 'x"<>|?*']) await api.dbExport.run('mysql', name);
    expect(saveNames.map((n) => n.replace(/-\d{8}-\d{6}\.sql$/, ''))).toEqual(['my-shop', 'a_b_c_d', 'متجر', '..', 'x______']);
    expect(calls.map((c) => c.params.name)).toEqual(['my-shop', 'a/b\\c:d', 'متجر', '..', 'x"<>|?*']);
  });

  it('says whether a snapshot comes before the drop, and hands its id on', async () => {
    const { api, calls } = loadBridge();
    expect(await api.databases.drop('mysql', 'shop', V, true)).toMatchObject({ databases: ['shop'], snapshotId: '20261224-101500' });
    expect((await api.databases.drop('mysql', 'shop', V, false)).snapshotId).toBeNull();
    expect(calls.find((c) => c.op === 'db.drop')?.params).toMatchObject({ name: 'shop', instance: V, snapshotFirst: true });
  });

  it('names none for the main server', async () => {
    const { api, calls } = loadBridge();
    await api.databases.drop('mysql', 'shop');
    await api.databases.openClient('mysql', 'tableplus', 'shop');
    for (const c of calls) expect(c.params.instance, c.op).toBeUndefined();
  });
});

describe('the Databases page', () => {
  // These act on no server, or on the main one alone.
  const FREE = ['listClients', 'installClient', 'setMysqlRootPassword', 'hasMysqlRootPassword', 'openFolder', 'onProgress', 'shell'];

  it('passes the version in every database call', () => {
    const base = resolve(__dirname, '../..');
    const files = [
      ...readdirSync(resolve(base, 'pages/databases')).filter((f) => /\.tsx?$/.test(f)).map((f) => `pages/databases/${f}`),
      ...readdirSync(resolve(base, 'components')).filter((f) => /^(Db|Erd).*\.tsx$/.test(f)).map((f) => `components/${f}`),
    ];
    const missing: string[] = [];
    let seen = 0;
    for (const file of files) {
      const text = readFileSync(resolve(base, file), 'utf8');
      const source = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);
      const visit = (node: ts.Node): void => {
        if (ts.isCallExpression(node)) {
          const m = /^envkit\s*\.\s*(databases|dbSnapshots|dbExport|dbImport|dbSchema)\??\s*\.\s*(\w+)$/.exec(node.expression.getText(source));
          if (m && !FREE.includes(m[2])) {
            seen += 1;
            if (!node.arguments.some((a) => /\binstance\b/.test(a.getText(source)))) missing.push(`${file}: ${node.getText(source).slice(0, 90)}`);
          }
        }
        ts.forEachChild(node, visit);
      };
      visit(source);
    }
    expect(seen).toBeGreaterThan(12);
    expect(missing).toEqual([]);
  });
});
