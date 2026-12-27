import { describe, expect, it } from 'vitest';
import {
  classifyFirstSiteError,
  firstSiteFailCode,
  firstSiteBaseName,
  firstSiteOptions,
  onboardingDoneRoute,
  pickFreeSiteName,
  planFirstSiteAttempt,
  sameFolder,
  shouldRenameAfterError,
  siteNameFromFolder,
  type FirstSiteAttempt,
  type FirstSitePlan,
  webServerStartFailure,
} from '../first-site';
import type { OnboardingGoal } from '@shared/analytics-events';

const ALL = { php: true, composer: true, mysql: true, node: true };
const NONE = { php: false, composer: false, mysql: false, node: false };
const ids = (goals: OnboardingGoal[], tools = ALL) => firstSiteOptions(goals, tools).map((o) => o.id);

describe('firstSiteOptions', () => {
  it('gives a new Laravel app to who picked Laravel, with the PHP page as the quick option', () => {
    const opts = firstSiteOptions(['laravel'], ALL);
    expect(opts).toEqual([
      { id: 'laravel', recommended: true, slow: true },
      { id: 'php', recommended: false, slow: false },
    ]);
  });

  it('defaults Node to the no-download Node server, with Vite as the slower option', () => {
    expect(firstSiteOptions(['node'], ALL)).toEqual([
      { id: 'node', recommended: true, slow: false },
      { id: 'vite', recommended: false, slow: true },
    ]);
  });

  it('offers WordPress when PHP and MySQL are both there, and only then', () => {
    expect(firstSiteOptions(['wordpress'], ALL)).toEqual([{ id: 'wordpress', recommended: true, slow: true }]);
    expect(ids(['wordpress'], { ...ALL, mysql: false })).toEqual(['html']);
    expect(ids(['wordpress'], { ...ALL, php: false })).toEqual(['html']);
  });

  it('offers no starter for Python alone, Rust/Go, just the tools or no goal', () => {
    expect(ids(['python'])).toEqual([]);
    expect(ids(['rust', 'go'])).toEqual([]);
    expect(ids(['tools'])).toEqual([]);
    expect(ids([])).toEqual([]);
  });

  it('keeps the order of the goals', () => {
    expect(ids(['laravel', 'wordpress', 'node', 'python'])).toEqual(['laravel', 'php', 'wordpress', 'node', 'vite']);
    expect(firstSiteOptions(['laravel', 'node'], ALL).filter((o) => o.recommended)).toHaveLength(1);
  });

  it('leaves out a starter whose runtime the tools step did not install', () => {
    expect(ids(['laravel'], { php: true, composer: false, mysql: false, node: true })).toEqual(['php']);
    expect(ids(['laravel', 'node'], { php: false, composer: false, mysql: false, node: true })).toEqual(['node', 'vite']);
  });

  it('falls back to the HTML page when a web stack has no runnable starter', () => {
    expect(ids(['laravel'], NONE)).toEqual(['html']);
    expect(ids(['node', 'python'], NONE)).toEqual(['html']);
  });
});

describe('firstSiteBaseName', () => {
  it('names the quick PHP and HTML starters hello', () => {
    expect(firstSiteBaseName('php')).toBe('hello');
    expect(firstSiteBaseName('html')).toBe('hello');
    expect(firstSiteBaseName('laravel')).toBe('hello-laravel');
  });
});

describe('pickFreeSiteName', () => {
  it('keeps the base name when it is free', () => {
    expect(pickFreeSiteName('hello', ['shop', 'blog'])).toBe('hello');
  });

  it('counts up from -2 past every taken name, ignoring case', () => {
    expect(pickFreeSiteName('hello', ['hello'])).toBe('hello-2');
    expect(pickFreeSiteName('hello', ['Hello', 'hello-2', 'HELLO-3'])).toBe('hello-4');
  });
});

describe('siteNameFromFolder', () => {
  it('takes the last segment of a Windows or POSIX path, sanitized like the engine', () => {
    expect(siteNameFromFolder('C:\\Users\\me\\Projects\\my shop\\')).toBe('myshop');
    expect(siteNameFromFolder('/Users/me/code/blog.v2')).toBe('blog.v2');
  });

  it('falls back to a usable name when nothing survives sanitizing', () => {
    expect(siteNameFromFolder('/Users/me/مشروع')).toBe('my-site');
  });

  it('drops what a site name cannot start or end with (invalid site name "-be")', () => {
    expect(siteNameFromFolder('C:\\projects\\متجر-be')).toBe('be');
    expect(siteNameFromFolder('C:\\projects\\shop-متجر')).toBe('shop');
    expect(siteNameFromFolder('/Users/me/_shop')).toBe('shop');
    expect(siteNameFromFolder('/Users/me/متجر-')).toBe('my-site');
  });
});

describe('classifyFirstSiteError', () => {
  it('spots a name clash so the wizard can retry under the next name', () => {
    expect(classifyFirstSiteError('A folder named "hello" already exists in your projects directory.')).toBe('exists');
    expect(classifyFirstSiteError('A site named "hello" is already registered')).toBe('exists');
  });

  it('spots a missing runtime before anything else', () => {
    expect(classifyFirstSiteError('Composer is not installed yet — install it from Settings')).toBe('runtime');
    expect(classifyFirstSiteError('No Node.js runtime found — install a Node version')).toBe('runtime');
  });

  it('spots a busy web port', () => {
    expect(classifyFirstSiteError('listen EADDRINUSE: address already in use 0.0.0.0:443')).toBe('port');
    expect(classifyFirstSiteError('nginx: bind() to 0.0.0.0:80 failed')).toBe('port');
    expect(classifyFirstSiteError('upstream 127.0.0.1:8080 refused')).not.toBe('port');
  });

  it('spots a certificate problem', () => {
    expect(classifyFirstSiteError('The EnvKit CA is not trusted')).toBe('cert');
    expect(classifyFirstSiteError('Could not write the certificate for hello.test')).toBe('cert');
  });

  it('spots a web server that will not run', () => {
    expect(classifyFirstSiteError('Install a web server first — open Services')).toBe('webserver');
    expect(classifyFirstSiteError('nginx exited with code 1')).toBe('webserver');
  });

  it('spots a network failure', () => {
    expect(classifyFirstSiteError('getaddrinfo ENOTFOUND registry.npmjs.org')).toBe('network');
  });

  it('leaves anything else as unknown', () => {
    expect(classifyFirstSiteError('Something odd happened')).toBe('unknown');
    expect(classifyFirstSiteError('')).toBe('unknown');
  });
});

describe('onboardingDoneRoute', () => {
  it('opens the new site after a fresh start that made one', () => {
    expect(onboardingDoneRoute('fresh', 'hello')).toBe('/sites/hello');
    expect(onboardingDoneRoute('fresh', 'hello-2')).toBe('/sites/hello-2');
  });

  it('opens the Sites list otherwise', () => {
    expect(onboardingDoneRoute('fresh', null)).toBe('/sites');
    expect(onboardingDoneRoute('backup', null)).toBe('/sites');
    for (const path of ['laragon', 'herd', 'xampp', 'wamp'] as const) {
      expect(onboardingDoneRoute(path, null)).toBe('/sites');
      expect(onboardingDoneRoute(path, 'shop')).toBe('/sites');
    }
  });
});

describe('sameFolder', () => {
  it('ignores separator style and trailing slashes', () => {
    expect(sameFolder('C:\\Users\\me\\app\\', 'C:/Users/me/app', false)).toBe(true);
    expect(sameFolder('/Users/me/app/', '/Users/me/app', false)).toBe(true);
  });
  it('compares case only when the filesystem is case-sensitive', () => {
    expect(sameFolder('/Users/me/App', '/users/me/app', true)).toBe(true);
    expect(sameFolder('/Users/me/App', '/users/me/app', false)).toBe(false);
  });
  it('does not treat a parent or sibling as the same folder', () => {
    expect(sameFolder('/Users/me/app', '/Users/me/app-2', true)).toBe(false);
    expect(sameFolder('/Users/me', '/Users/me/app', true)).toBe(false);
  });
});

describe('planFirstSiteAttempt', () => {
  const php: FirstSiteAttempt = { kind: 'starter', starter: 'php' };
  const site = (name: string, root = `/p/${name}`) => ({ name, root });
  const opts = { failed: null, caseInsensitivePaths: true };

  it('creates a fresh starter with auto-rename on', () => {
    expect(planFirstSiteAttempt(php, [site('hello')], opts)).toEqual({
      action: 'create',
      base: 'hello',
      autoRename: true,
    });
  });

  it('reuses the site a failed attempt registered instead of making hello-2', () => {
    const plan = planFirstSiteAttempt(php, [site('hello')], {
      ...opts,
      failed: { attempt: php, name: 'hello' },
    });
    expect(plan).toEqual({ action: 'existing', name: 'hello', reprovision: true });
  });

  it('matches the failed name case-insensitively and returns the registered casing', () => {
    const plan = planFirstSiteAttempt(php, [site('Hello-2')], {
      ...opts,
      failed: { attempt: php, name: 'hello-2' },
    });
    expect(plan).toEqual({ action: 'existing', name: 'Hello-2', reprovision: true });
  });

  it('creates again when the failed attempt never registered its site (failed before registering)', () => {
    const plan = planFirstSiteAttempt(php, [], { ...opts, failed: { attempt: php, name: 'hello' } });
    expect(plan).toEqual({ action: 'create', base: 'hello', autoRename: true });
  });

  it('ignores a failure from a different starter', () => {
    const plan = planFirstSiteAttempt({ kind: 'starter', starter: 'node' }, [site('hello')], {
      ...opts,
      failed: { attempt: php, name: 'hello' },
    });
    expect(plan).toEqual({ action: 'create', base: 'hello-node', autoRename: true });
  });

  it('never auto-renames a linked folder', () => {
    const link: FirstSiteAttempt = { kind: 'link', folder: '/code/my app' };
    expect(planFirstSiteAttempt(link, [site('myapp', '/elsewhere/myapp')], opts)).toEqual({
      action: 'create',
      base: 'myapp',
      autoRename: false,
    });
  });

  it('finishes with the site when the picked folder is already linked (no reprovision on a fresh pick)', () => {
    const link: FirstSiteAttempt = { kind: 'link', folder: 'C:\\code\\Shop\\' };
    const plan = planFirstSiteAttempt(link, [site('shop-site', 'c:\\code\\shop')], opts);
    expect(plan).toEqual({ action: 'existing', name: 'shop-site', reprovision: false });
  });

  it('re-provisions a linked folder on retry after the link registered it', () => {
    const link: FirstSiteAttempt = { kind: 'link', folder: '/code/shop' };
    const plan = planFirstSiteAttempt(link, [site('shop', '/code/shop/')], {
      caseInsensitivePaths: false,
      failed: { attempt: { kind: 'link', folder: '/code/shop/' }, name: 'shop' },
    });
    expect(plan).toEqual({ action: 'existing', name: 'shop', reprovision: true });
  });

  it('retries only the project when its site was already finished', () => {
    const link: FirstSiteAttempt = { kind: 'link', folder: '/code/shop' };
    const plan = planFirstSiteAttempt(link, [site('shop', '/code/shop')], {
      caseInsensitivePaths: false,
      failed: { attempt: link, name: 'shop', preparing: true },
    });
    expect(plan).toEqual({ action: 'existing', name: 'shop', reprovision: false });
  });
});

describe('shouldRenameAfterError', () => {
  const fresh: FirstSitePlan = { action: 'create', base: 'hello', autoRename: true };
  const link: FirstSitePlan = { action: 'create', base: 'shop', autoRename: false };
  const existing: FirstSitePlan = { action: 'existing', name: 'hello', reprovision: true };

  it('renames a fresh starter on a name clash', () => {
    expect(shouldRenameAfterError(fresh, 'exists', 0)).toBe(true);
  });
  it('never renames after a failure that can follow registration', () => {
    for (const kind of ['port', 'cert', 'webserver', 'network', 'runtime', 'unknown'] as const) {
      expect(shouldRenameAfterError(fresh, kind, 0)).toBe(false);
    }
  });
  it('never renames a linked folder or a reused site', () => {
    expect(shouldRenameAfterError(link, 'exists', 0)).toBe(false);
    expect(shouldRenameAfterError(existing, 'exists', 0)).toBe(false);
  });
  it('stops after the rename cap', () => {
    expect(shouldRenameAfterError(fresh, 'exists', 7)).toBe(true);
    expect(shouldRenameAfterError(fresh, 'exists', 8)).toBe(false);
  });
});

describe('the Rust engine wording and the failure code', () => {
  it('classifies the Rust engine network errors', () => {
    expect(classifyFirstSiteError('error sending request for url (https://x): dns error: failed to lookup address')).toBe('network');
    expect(classifyFirstSiteError('tcp connect error: No connection could be made because the target machine actively refused it. (os error 10061)')).toBe('network');
  });
  it('sends a message-free code instead of "unknown"', () => {
    expect(firstSiteFailCode('Hostname app.test is already used by site "app"')).toBe('exists');
    expect(firstSiteFailCode('composer create-project laravel/laravel failed')).toBe('composer');
    expect(firstSiteFailCode('could not create C:\\Users\\me\\Sites\\app: Access is denied. (os error 5)')).toBe('permission');
    expect(firstSiteFailCode('rename failed (os error 32)')).toBe('os_error_32');
    expect(firstSiteFailCode('something else entirely')).toBe('unknown');
  });
});

describe('webServerStartFailure', () => {
  const web = ['nginx', 'caddy'];
  it('reports the web server that did not start, not other services', () => {
    const reason = 'port 8080 is in use by pid 1';
    expect(webServerStartFailure([{ id: 'nginx', state: 'failed', reason }, { id: 'php', state: 'running' }], web)).toBe(reason);
    expect(classifyFirstSiteError(reason)).toBe('port');
    expect(webServerStartFailure([{ id: 'nginx', state: 'running' }, { id: 'redis', state: 'failed', reason: 'x' }], web)).toBeNull();
    expect(webServerStartFailure(null, web)).toBeNull();
  });
});
