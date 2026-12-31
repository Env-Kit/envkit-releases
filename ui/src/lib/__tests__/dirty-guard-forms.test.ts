import { act, createElement, type ComponentType, type ReactNode } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { elementsIn, installMiniDom, MiniElement, propsOf } from './mini-dom';

/**
 * The forms of the service pages and the site page's worker and dev server forms, mounted for real:
 * typed text makes the page ask before it is left, and no answer of the engine takes it away.
 */
type Api = Record<string, Record<string, (...args: never[]) => unknown>>;
const h = vi.hoisted(() => ({
  envkit: { platform: 'win32' } as Record<string, unknown>,
  store: { status: null as unknown, config: null as unknown },
  errors: [] as string[],
  confirm: (async () => false) as () => Promise<boolean>,
  /** The running actions' keys, for a test that needs them; the others see nothing busy. */
  busy: null as Set<string> | null,
}));

installMiniDom();

// Buttons are found by their text key, whichever language is loaded.
vi.mock('react-i18next', async (original) => {
  const api = { t: (key: string) => key, i18n: { language: 'en', dir: () => 'ltr' } };
  return { ...(await original<object>()), useTranslation: () => api, Trans: () => null };
});
vi.mock('@/lib/envkit', () => ({ envkit: h.envkit }));
vi.mock('@/lib/action', () => ({
  useAction: () => ({
    runAction: async (o: { key: string; run: () => Promise<unknown> }) => {
      if (h.busy?.has(o.key)) return;
      h.busy?.add(o.key);
      await o.run().catch((e: unknown) => h.errors.push(String(e)));
      h.busy?.delete(o.key);
    },
    isBusy: (key: string) => h.busy?.has(key) ?? false,
  }),
}));
vi.mock('@/lib/toast', () => {
  const toast = { error: (m: string) => h.errors.push(m), success: () => {}, info: () => {} };
  return { useToast: () => toast };
});
vi.mock('@/lib/use-confirm', () => ({ useConfirm: () => ({ confirm: () => h.confirm(), choose: async () => null, dialog: null }) }));
vi.mock('@/lib/store', async (original) => ({
  ...(await original<object>()),
  useStore: () => ({ ...h.store, refresh: async () => {}, starting: new Set(), rowErrors: new Map(), installProgress: {}, setRowError() {}, clearRowError() {} }),
}));

const { createRoot } = await import('react-dom/client');
const { Link, MemoryRouter, Route, Routes } = await import('react-router-dom');
const { discardUnsavedEdits, hasUnsavedEdits } = await import('../dirty-guard');

let unmount = async () => {};
let root: ReturnType<typeof createRoot>;
let page: MiniElement;

const draw = (component: ComponentType<never>, props: object = {}) =>
  root.render(createElement(MemoryRouter, null, createElement(component as ComponentType, props)));
async function show(component: ComponentType<never>, props?: object): Promise<void> {
  await act(async () => draw(component, props));
}
const byTag = (tag: string) => elementsIn(page).filter((e) => e.tagName === tag);
/** The text boxes, without search and without the file pickers. */
const boxes = () => byTag('INPUT').filter((e) => !['checkbox', 'radio', 'search'].includes(String(propsOf(e).type)));
const text = (i: number) => propsOf(boxes()[i]).value;
async function type(i: number, value: string): Promise<void> {
  await act(async () => (propsOf(boxes()[i]).onChange as (e: object) => void)({ target: { value } }));
}
function button(label: string): Record<string, unknown> {
  const el = byTag('BUTTON').find((b) => b.textContent.includes(label));
  if (!el) throw new Error(`no button "${label}": ${byTag('BUTTON').map((b) => b.textContent).join(' | ')}`);
  return propsOf(el);
}
async function click(label: string): Promise<void> {
  await act(async () => void (button(label).onClick as () => void)());
}

/** An engine that keeps what is saved, and answers a save only when `answer` is called. */
function engine(state: object, get: string, save: string, merge: (state: never, ...args: never[]) => object) {
  let now = state;
  let answer = () => {};
  return {
    api: {
      [get]: async () => structuredClone(now),
      [save]: (...args: never[]) =>
        new Promise((resolve) => {
          answer = () => {
            now = merge(now as never, ...args);
            resolve(structuredClone(now));
          };
        }),
    },
    answer: () => act(async () => answer()),
  };
}
const merged = (s: object, patch: object) => ({ ...s, ...patch });

beforeEach(() => {
  h.errors.length = 0;
  h.busy = null;
  h.store.status = null;
  page = new MiniElement('div');
  root = createRoot(page as unknown as HTMLElement);
  unmount = () => act(async () => root.unmount());
});
afterEach(async () => {
  await unmount();
  discardUnsavedEdits();
  for (const k of Object.keys(h.envkit)) if (k !== 'platform') delete h.envkit[k];
});

const ftpSettings = { port: 2121, passiveStart: 50000, passiveEnd: 50100, root: '', ftps: true, enabled: false, allowLan: false };
const quick = (label: string) => ({ save: label, get: 'getSettings', put: 'saveSettings', props: { version: '1.2.3' } });

/** `box`: the setting typed into first. `next`: two other values for it. */
const FORMS: Record<
  string,
  { load: () => Promise<ComponentType<never>>; ns: string; state: object; save: string; get?: string; put?: string; props?: object; box?: number; next?: [string, string]; merge?: (s: never, ...a: never[]) => object; api?: Api[string] }
> = {
  Redis: {
    load: async () => (await import('@/pages/service/RedisSettings')).RedisSettings,
    ns: 'redis',
    state: { port: 6379, password: '', maxmemory: '', maxmemoryPolicy: '', appendonly: false, aclSupported: true },
    save: 'saveAndRestart',
  },
  FTP: {
    load: async () => (await import('@/pages/service/FtpSettings')).FtpSettings,
    ns: 'ftp',
    state: { settings: ftpSettings, status: {}, hosts: [], users: [], projectsDir: 'C:/p', rootResolved: 'C:/p' },
    save: 'svcForms.ftp.save',
    box: 3,
    merge: (s: { settings: object }, patch: object) => ({ ...s, settings: { ...s.settings, ...patch } }),
  },
  Memcached: {
    load: async () => (await import('@/pages/service/MemcachedSettings')).MemcachedSettings,
    ns: 'memcached',
    state: { port: 11211, memoryMb: 64, maxConnections: 1024 },
    save: 'saveAndRestart',
  },
  Mercure: {
    load: async () => (await import('@/pages/service/MercureSettings')).MercureSettings,
    ns: 'mercure',
    state: { port: 3010, url: 'u', publicUrl: 'p', jwtSecret: 's' },
    save: 'saveAndRestart',
  },
  Valkey: {
    load: async () => (await import('@/pages/service/ValkeySettings')).ValkeySettings,
    ns: 'valkey',
    state: { port: 6380, host: '127.0.0.1' },
    save: 'valkey.save',
  },
  Typesense: {
    load: async () => (await import('@/pages/service/TypesenseSettings')).TypesenseSettings,
    ns: 'typesense',
    state: { port: 8108, peeringPort: 8107, host: '127.0.0.1', apiKey: 'k' },
    save: 'typesense.save',
  },
  RustFS: {
    load: async () => (await import('@/pages/service/RustfsSettings')).RustfsSettings,
    ns: 'rustfs',
    state: { port: 9000, consolePort: 9001, bucket: 'shop', endpoint: '', accessKey: '', secretKey: '', env: '' },
    save: 'rustfs.save',
  },
  OpenSearch: {
    load: async () => (await import('@/pages/service/OpensearchSettings')).OpensearchSettings,
    ns: 'opensearch',
    state: { port: 9200, transportPort: 9300, heapMb: 512, lan: false, lanAccess: true, url: '', env: '' },
    save: 'opensearch.save',
  },
  RabbitMQ: {
    load: async () => (await import('@/pages/service/RabbitmqSettings')).RabbitmqSettings,
    ns: 'rabbitmq',
    state: { port: 5672, managementPort: 15672, user: '', password: '', vhost: '/', env: '' },
    save: 'rabbitmq.save',
  },
  Tomcat: {
    load: async () => (await import('@/pages/service/TomcatSettings')).TomcatSettings,
    ns: 'tomcat',
    state: { port: 8080, heapMb: 512, java: '', javaVersions: [], javaActive: '21', javaRunsOn: '21', runningPort: null, url: '', webapps: '', env: '' },
    save: 'tomcat.save',
  },
  nginx: {
    load: async () => (await import('@/pages/service/NginxSettings')).NginxSettings,
    ns: 'nginx',
    state: { port: 80, ssl_port: 443, settings: {}, configPath: '', httpConfPath: '' },
    ...quick('nginx.saveLabel'),
  },
  phpMyAdmin: {
    load: async () => (await import('@/pages/service/PmaSettings')).PmaSettings,
    ns: 'phpmyadmin',
    state: { hostname: 'pma.test', url: '', settings: {}, configPath: '' },
    ...quick('pma.saveLabel'),
    next: ['db.test', 'db2.test'],
  },
  MySQL: {
    load: async () => (await import('@/pages/service/MysqlSettings')).MysqlSettings,
    ns: 'mysql',
    state: { port: 3306, settings: {}, iniPath: '' },
    ...quick('mysql.saveLabel'),
    props: { version: '11.4.1', active: false },
  },
  PHP: {
    load: async () => (await import('@/pages/service/PhpSettings')).PhpSettings,
    ns: 'php',
    state: { settings: { memory_limit: '128M' }, iniPath: '' },
    ...quick('svcForms.php.saveLabel'),
    next: ['256M', '512M'],
    api: { cgiWorkers: async () => ({ applies: false }) },
  },
  'PHP request workers': {
    load: async () => (await import('@/pages/service/PhpSettings')).PhpSettings,
    ns: 'php',
    state: { applies: true, custom: true, workers: 5, default: 4, min: 1, max: 64, version: '8.4.1', sites: [] },
    save: 'php.cgiWorkersSave',
    get: 'cgiWorkers',
    put: 'setCgiWorkers',
    props: { version: '8.4.1' },
    next: ['6', '7'],
    merge: (s: object, _v: string, workers: number) => ({ ...s, workers, custom: true }),
    api: { getSettings: async () => null },
  },
};

describe.each(Object.entries(FORMS))('Services: the %s form', (_name, f) => {
  const at = f.box ?? 0;
  const [first, second] = f.next ?? ['4001', '4002'];
  let server: ReturnType<typeof engine>;
  let component: ComponentType<never>;
  const open = async () => {
    server = engine(f.state, f.get ?? 'getSettings', f.put ?? 'saveSettings', f.merge ?? merged);
    h.envkit[f.ns] = { ...server.api, ...f.api };
    if (f.ns === 'memcached') h.envkit.php = { extensions: async () => null };
    component = await f.load();
    await show(component, f.props);
  };

  it('asks for text in any box, not once it is the saved text again', async () => {
    await open();
    expect(boxes().length).toBeGreaterThan(at);
    expect(hasUnsavedEdits()).toBe(false);
    for (let i = 0; i < boxes().length; i++) {
      const was = String(text(i));
      await type(i, '77');
      expect([i, hasUnsavedEdits()]).toEqual([i, true]);
      await type(i, was);
      expect([i, hasUnsavedEdits()]).toEqual([i, false]);
    }
  });

  it('asks nothing after a save, and keeps text typed while the save ran', async () => {
    await open();
    await type(at, first);
    await click(f.save);
    expect(hasUnsavedEdits()).toBe(true);
    await type(at, second);
    await server.answer();
    expect(h.errors).toEqual([]);
    expect(text(at)).toBe(second);
    expect(hasUnsavedEdits()).toBe(true);
    await click(f.save);
    await server.answer();
    expect(text(at)).toBe(second);
    expect(hasUnsavedEdits()).toBe(false);
  });

  it('a status poll leaves the text and the question alone', async () => {
    await open();
    const poll = async (state: string) => {
      h.store.status = { services: [{ name: f.ns, state, port: '1' }], sites: [] };
      await show(component, f.props);
    };
    await poll('running');
    expect(hasUnsavedEdits()).toBe(false);
    await type(at, first);
    await poll('stopped');
    expect(text(at)).toBe(first);
    expect(hasUnsavedEdits()).toBe(true);
  });
});

describe('Services: forms that add something', () => {
  it('FTP: a new user half typed asks; once added it does not, and the next name stays', async () => {
    const { FtpSettings } = await import('@/pages/service/FtpSettings');
    let answer = () => {};
    h.envkit.ftp = {
      getSettings: async () => FORMS.FTP.state,
      addUser: (name: string) => new Promise((resolve) => (answer = () => resolve([{ name, home: '' }]))),
    };
    await show(FtpSettings);
    await type(0, 'mona');
    await type(1, 'pw');
    expect(hasUnsavedEdits()).toBe(true);
    const form = byTag('FORM')[0];
    await act(async () => (propsOf(form).onSubmit as (e: object) => void)({ preventDefault() {} }));
    await type(0, 'sara');
    await act(async () => answer());
    expect([text(0), text(1), hasUnsavedEdits()]).toEqual(['sara', '', true]);
    await type(0, '');
    expect(hasUnsavedEdits()).toBe(false);
  });

  it('MinIO: a bucket name half typed asks', async () => {
    const { MinioSettings } = await import('@/pages/service/MinioSettings');
    h.envkit.minio = { getSettings: async () => ({ port: 9000, consolePort: 9001, accessKey: '', secretKey: '', publicBuckets: [] }) };
    h.envkit.silo = { info: async () => null };
    await show(MinioSettings);
    expect(hasUnsavedEdits()).toBe(false);
    await type(0, 'shop');
    expect(hasUnsavedEdits()).toBe(true);
  });

  it('MySQL: a root password half typed asks', async () => {
    const { MysqlRootPasswordForm } = await import('@/pages/databases/MysqlRootPasswordForm');
    h.envkit.databases = { hasMysqlRootPassword: async () => false, setMysqlRootPassword: async () => ({ saved: true }) };
    await show(MysqlRootPasswordForm);
    await type(0, 'secret');
    expect(hasUnsavedEdits()).toBe(true);
    await act(async () => (propsOf(byTag('FORM')[0]).onSubmit as (e: object) => void)({ preventDefault() {} }));
    expect([text(0), hasUnsavedEdits()]).toEqual(['', false]);
  });

  it('FrankenPHP: an extension switched but not saved asks, and installing another keeps the switch', async () => {
    const { FrankenphpSettings } = await import('@/pages/service/FrankenphpSettings');
    let enabled = ['curl'];
    const setExtensions = vi.fn(async () => {});
    h.envkit.frankenphp = {
      extensions: async () => ({ available: ['curl', 'gd'], enabled, builtin: [], usingDefaults: false }),
      pecl: async () => ({ build: { version: '8.5', variantKey: 'ts' }, packages: [{ peclName: 'redis', iniName: 'redis', label: '', dllPresent: false }] }),
      installPecl: async () => void (enabled = ['curl', 'redis']),
      setExtensions,
    };
    await show(FrankenphpSettings);
    const gd = () => byTag('INPUT')[1];
    const flip = (on: boolean) => act(async () => (propsOf(gd()).onChange as (e: object) => void)({ target: { checked: on } }));
    await flip(true);
    expect(hasUnsavedEdits()).toBe(true);
    await flip(false);
    expect(hasUnsavedEdits()).toBe(false);
    await flip(true);
    await click('svcForms.php.installPkg');
    expect([propsOf(gd()).checked, hasUnsavedEdits()]).toEqual([true, true]);
    await click('svcForms.frankenphp.save');
    expect(setExtensions).toHaveBeenCalledWith(['curl', 'gd', 'redis']);
  });
});

describe('the service page', () => {
  const open = async (id: string) => {
    const { ServiceDetail } = await import('@/pages/ServiceDetail');
    h.envkit.services = { installedVersions: async () => ['8.0.1'], versionInfo: async () => ({ installed: true, active: true, path: '' }), pageExtras: async () => ({ connections: {} }) };
    h.envkit.redis = { getSettings: async () => FORMS.Redis.state };
    h.store.status = {
      services: [{ name: id, state: 'running', port: '1' }],
      bundledServices: [{ id, name: id, description: '', installed: true, installedVersion: '8.0.1', latestVersion: '8.0.1', versions: [{ version: '8.0.1' }] }],
      sites: [],
    };
    await act(async () =>
      root.render(
        createElement(
          MemoryRouter,
          { initialEntries: [`/services/${id}`] },
          createElement(Routes, null, createElement(Route, { path: '/services/:id', element: createElement(ServiceDetail) })),
        ),
      ),
    );
  };

  it('asks before the Versions tab takes a changed form: Cancel keeps the text, Discard drops it', async () => {
    await open('redis');
    const port = () => boxes().findIndex((b) => propsOf(b).inputMode === 'numeric');
    const asked = vi.fn(async () => false);
    h.confirm = asked;

    await click('serviceDetail.tabVersions');
    await click('serviceDetail.settings');
    expect(asked).not.toHaveBeenCalled();

    await type(port(), '6400');
    await click('serviceDetail.tabVersions');
    expect(asked).toHaveBeenCalledTimes(1);
    expect(text(port())).toBe('6400');

    h.confirm = async () => true;
    await click('serviceDetail.tabVersions');
    expect(port()).toBe(-1);
    expect(hasUnsavedEdits()).toBe(false);
    await click('serviceDetail.settings');
    expect(text(port())).toBe('6379');
  });

  it('PHP: the php.ini form keeps its text while the Extensions tab is open', async () => {
    const { PhpSettings } = await import('@/pages/service/PhpSettings');
    h.envkit.php = {
      getSettings: async () => FORMS.PHP.state,
      cgiWorkers: async () => ({ applies: false }),
      extensions: async () => null,
      peclInstallable: async () => null,
    };
    await show(PhpSettings, { version: '8.4.1' });
    await type(0, '256M');
    await click('svcForms.php.tabExtensions');
    expect(hasUnsavedEdits()).toBe(true);
    await click('svcForms.php.tabIni');
    expect(text(0)).toBe('256M');
    // Another version is another form.
    await show(PhpSettings, { version: '8.3.1' });
    expect([text(0), hasUnsavedEdits()]).toEqual(['128M', false]);
  });
});

describe('a link to another page', () => {
  it('asks: Cancel stays with the text, Discard goes; without typed text it just goes', async () => {
    const { LeaveGuard } = await import('@/components/LeaveGuard');
    const { ValkeySettings } = await import('@/pages/service/ValkeySettings');
    h.envkit.valkey = { getSettings: async () => FORMS.Valkey.state };
    const at = (path: string, element: ReactNode) => createElement(Route, { path, element });
    await act(async () =>
      root.render(
        createElement(
          MemoryRouter,
          { initialEntries: ['/services/valkey'] },
          createElement(
            LeaveGuard,
            null,
            createElement(Link, { to: '/sites' }, 'Sites'),
            createElement(Link, { to: '/services/valkey' }, 'Valkey'),
            createElement(Routes, null, at('/services/valkey', createElement(ValkeySettings)), at('/sites', 'the sites')),
          ),
        ),
      ),
    );
    const follow = (n: number) =>
      act(async () => (propsOf(byTag('A')[n]).onClick as (e: object) => void)({ button: 0, preventDefault() {} }));
    const asked = vi.fn(async () => false);
    h.confirm = asked;
    await type(0, '6400');
    await follow(0);
    expect([asked.mock.calls.length, text(0)]).toEqual([1, '6400']);
    h.confirm = async () => true;
    await follow(0);
    expect(page.textContent).toContain('the sites');

    h.confirm = asked;
    await follow(1);
    expect(text(0)).toBe('6380');
    await follow(0);
    expect(page.textContent).toContain('the sites');
    expect(asked).toHaveBeenCalledTimes(1);
  });
});

describe('the site page', () => {
  /** Mounts a section on a site whose saved values `put` changes when the engine answers. */
  const open = async (component: ComponentType<never>, call: string, detail: Record<string, unknown>, put: (patch: never) => object) => {
    let now = detail;
    let answer = (_error?: string) => {};
    const render = () => draw(component, { name: 'shop', detail: structuredClone(now), isLaravel: false, onSaved: render });
    const poll = () => act(async () => render());
    const send = vi.fn(
      (_name: string, patch: never) =>
        new Promise<void>((resolve, reject) => {
          answer = (error) => {
            now = { ...now, ...put(patch) };
            if (error) reject(new Error(error));
            else resolve();
          };
        }),
    );
    h.envkit.sitesActions = { [call]: send };
    await poll();
    return { send, poll, answer: (error?: string) => act(async () => answer(error)) };
  };

  it('FrankenPHP worker: asks for typed text, not after a save, and keeps text typed right after Save', async () => {
    const { FrankenphpWorkerSection } = await import('@/pages/site-detail/FrankenphpWorkerSection');
    const site = await open(
      FrankenphpWorkerSection as ComponentType<never>,
      'setFrankenphpWorker',
      { frankenphpWorker: { enabled: true, file: 'public/a.php', num: 2 } },
      (patch: object) => ({ frankenphpWorker: { enabled: true, ...patch } }),
    );
    for (const [i, was] of [[0, 'public/a.php'], [1, '2']] as const) {
      await type(i, '7');
      expect(hasUnsavedEdits()).toBe(true);
      await site.poll();
      expect([text(i), hasUnsavedEdits()]).toEqual(['7', true]);
      await type(i, was);
      expect(hasUnsavedEdits()).toBe(false);
    }
    await type(0, 'public/b.php');
    await click('frankenphpWorker.save');
    await type(0, 'public/bc.php');
    await site.answer();
    expect([text(0), hasUnsavedEdits()]).toEqual(['public/bc.php', true]);
    await click('frankenphpWorker.save');
    await site.answer();
    expect([text(0), hasUnsavedEdits()]).toEqual(['public/bc.php', false]);
  });

  it('FrankenPHP worker: one that was saved but did not boot shows as failed, with nothing left to save', async () => {
    const { FrankenphpWorkerSection } = await import('@/pages/site-detail/FrankenphpWorkerSection');
    const site = await open(
      FrankenphpWorkerSection as ComponentType<never>,
      'setFrankenphpWorker',
      { frankenphpWorker: { enabled: true, num: 2 }, frankenphpWorkerActive: true },
      (patch: object) => ({ frankenphpWorker: { enabled: true, ...patch }, frankenphpWorkerActive: false, frankenphpWorkerError: 'it threw' }),
    );
    const failed = () => elementsIn(page).some((e) => propsOf(e).children === 'it threw');
    await type(1, '3');
    await click('frankenphpWorker.save');
    expect(failed()).toBe(false);
    await site.answer('it threw');
    expect([text(1), hasUnsavedEdits(), failed(), h.errors.splice(0)]).toEqual(['3', false, true, ['Error: it threw']]);
  });

  it('dev server: a port that is none is refused, not taken for "pick one"', async () => {
    const { DevServerSection } = await import('@/pages/SiteDetail');
    const site = await open(
      DevServerSection as ComponentType<never>,
      'setDevServer',
      { url: 'https://shop.test', devServer: { enabled: true, port: 3000, script: 'dev', runtime: 'node' } },
      (patch: object) => ({ devServer: { enabled: true, ...patch } }),
    );
    for (const wrong of ['abc', '70000', '0', '80', '3000.5']) {
      await type(0, wrong);
      await click('siteDetail.ds.saveRestart');
      expect([wrong, h.errors.pop()]).toEqual([wrong, 'siteDetail.ds.portInvalid']);
      expect([text(0), hasUnsavedEdits()]).toEqual([wrong, true]);
    }
    expect(site.send).not.toHaveBeenCalled();

    await type(0, '4000');
    await click('siteDetail.ds.saveRestart');
    await type(0, '4001');
    await site.answer();
    expect([text(0), hasUnsavedEdits()]).toEqual(['4001', true]);
    // Empty stays "pick one for me".
    await type(0, '');
    await click('siteDetail.ds.saveRestart');
    await site.answer();
    expect(site.send).toHaveBeenLastCalledWith('shop', { enabled: true, port: null, script: 'dev', runtime: 'node' });
    expect(hasUnsavedEdits()).toBe(false);
    expect(h.errors).toEqual([]);
  });

  it('dev server: its own command line is shown, and a new port alone names no script', async () => {
    const { DevServerSection } = await import('@/pages/SiteDetail');
    const site = await open(
      DevServerSection as ComponentType<never>,
      'setDevServer',
      { url: 'https://shop.test', devServer: { enabled: true, port: 3000, command: './serve.sh' } },
      (patch: { port: number }) => ({ devServer: { enabled: true, port: patch.port, command: './serve.sh' } }),
    );
    const preview = () => byTag('CODE').map((e) => e.textContent);
    expect([text(1), propsOf(boxes()[1]).placeholder, preview()]).toEqual(['', './serve.sh', ['./serve.sh']]);
    await type(0, '4000');
    await click('siteDetail.ds.saveRestart');
    await site.answer();
    expect(site.send).toHaveBeenLastCalledWith('shop', { enabled: true, port: 4000, script: '', runtime: 'node' });
    expect(hasUnsavedEdits()).toBe(false);
    await type(1, 'watch');
    expect(preview()).toEqual(['npm run watch']);
  });

  it('dev server: while it starts, Stop is there and another Save & restart goes to the engine', async () => {
    const { DevServerSection } = await import('@/pages/SiteDetail');
    const site = await open(
      DevServerSection as ComponentType<never>,
      'setDevServer',
      { url: 'https://shop.test', devServer: { enabled: true, port: 3000, script: 'dev', runtime: 'node' }, devServerStatus: { name: 'site-shop', state: 'stopped' } },
      (patch: object) => ({ devServer: { enabled: true, ...patch } }),
    );
    h.busy = new Set();
    const stop = vi.fn(async () => ({}));
    h.envkit.site = { stopDevServer: stop };
    expect(() => button('siteDetail.stop')).toThrow();
    await type(0, '4000');
    await click('siteDetail.ds.saveRestart');
    await site.poll();
    await type(0, '4001');
    await click('siteDetail.ds.saveRestart');
    expect(site.send.mock.calls.map(([, patch]) => (patch as { port: number }).port)).toEqual([4000, 4001]);
    await site.poll();
    await click('siteDetail.stop');
    expect(stop).toHaveBeenCalledWith('shop');
  });

  it('dev server: a port saved before the page knows it was turned on does not keep it from being turned off', async () => {
    const { DevServerSection } = await import('@/pages/SiteDetail');
    let devServer = { enabled: false, port: 3000, script: 'dev', runtime: 'node' };
    // No save answers: each start is still under way.
    const send = vi.fn((_name: string, _patch: object) => new Promise<void>(() => {}));
    h.envkit.sitesActions = { setDevServer: send };
    const render = () => act(async () => draw(DevServerSection as ComponentType<never>, { name: 'shop', detail: { url: 'https://shop.test', devServer }, onSaved: () => {} }));
    const turn = (checked: boolean) =>
      act(async () => {
        (propsOf(byTag('INPUT').find((e) => propsOf(e).type === 'checkbox')!).onChange as (e: object) => void)({ target: { checked } });
      });
    h.busy = new Set();
    await render();
    await turn(true);
    await render();
    await type(0, '4000');
    await click('siteDetail.ds.save');
    devServer = { ...devServer, enabled: true, port: 4000 };
    await render();
    await turn(false);
    expect(send.mock.calls.map(([, patch]) => patch)).toMatchObject([{ enabled: true }, { port: 4000 }, { enabled: false }]);
  });

  it('dev server: an older save that ends late does not take newer text for saved', async () => {
    const { DevServerSection } = await import('@/pages/SiteDetail');
    let devServer = { enabled: true, port: 3000, script: 'dev', runtime: 'node' };
    const answers: (() => void)[] = [];
    // The engine keeps the last save from the moment it was asked, and answers when told.
    h.envkit.sitesActions = {
      setDevServer: (_name: string, patch: object) => {
        devServer = { ...devServer, ...patch };
        return new Promise<void>((resolve) => answers.push(resolve));
      },
    };
    const render = () => draw(DevServerSection as ComponentType<never>, { name: 'shop', detail: { url: 'https://shop.test', devServer }, onSaved: render });
    h.busy = new Set();
    await act(async () => render());
    await type(0, '4000');
    await click('siteDetail.ds.saveRestart');
    await act(async () => render());
    await type(0, '4001');
    await click('siteDetail.ds.saveRestart');
    await act(async () => answers[1]());
    expect([text(0), hasUnsavedEdits()]).toEqual(['4001', false]);
    await type(0, '4000');
    expect(hasUnsavedEdits()).toBe(true);
    await act(async () => answers[0]());
    expect([devServer.port, text(0), hasUnsavedEdits()]).toEqual([4001, '4000', true]);
  });
});
