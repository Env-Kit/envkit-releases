import { describe, expect, it } from 'vitest';
import {
  isManagedPhpIniKey,
  mergeProjectConfigs,
  parseProjectConfig,
  projectConfigReferenceErrors,
  serializeProjectConfig,
  type ProjectConfig,
} from '../project-config';

const FULL_EXAMPLE = {
  $schema: 'https://envkit.net/schema/envkit.json',
  schema: 1,
  name: 'shop',
  php: '8.3',
  node: '22',
  web_server: 'nginx',
  domain: 'shop.test',
  aliases: ['admin.shop.test', '*.shop.test'],
  databases: [
    { engine: 'mysql', name: 'shop' },
    { engine: 'postgres', name: 'analytics' },
  ],
  scheduler: true,
  queue_workers: [
    {
      label: 'emails',
      enabled: true,
      connection: 'redis',
      queue: 'emails,default',
      tries: 3,
      timeout: 60,
      sleep: 3,
      memory: 128,
      maxJobs: 500,
      processes: 2,
      extraArgs: '--backoff=10',
    },
  ],
  processes: [
    {
      label: 'vite',
      command: 'npm run dev',
      enabled: true,
      cwd: 'frontend',
      restart: 'on-failure',
      env: { NODE_ENV: 'development' },
    },
  ],
};

const errorsOf = (doc: unknown): string[] => {
  const r = parseProjectConfig(JSON.stringify(doc));
  return r.ok ? [] : r.errors;
};

describe('parseProjectConfig', () => {
  it('accepts a file using every key and returns the typed config ($schema dropped)', () => {
    const r = parseProjectConfig(JSON.stringify(FULL_EXAMPLE));
    expect(r.ok).toBe(true);
    if (!r.ok) return;
    const { $schema: _ignored, ...expected } = FULL_EXAMPLE;
    expect(r.config).toEqual(expected);
  });

  it('reports invalid JSON as a single error', () => {
    const r = parseProjectConfig('{ "schema": 1,');
    expect(r.ok).toBe(false);
    if (r.ok) return;
    expect(r.errors).toHaveLength(1);
    expect(r.errors[0]).toMatch(/^envkit\.json is not valid JSON: /);
  });

  it('accepts a UTF-8 BOM before the JSON', () => {
    expect(parseProjectConfig('﻿{"schema":1}').ok).toBe(true);
  });

  it('requires an integer schema', () => {
    expect(errorsOf({})).toEqual(['schema: required (use 1, or 2 when "php" lists extensions or ini)']);
    expect(errorsOf({ schema: 1.5 })).toEqual(['schema: expected an integer, got 1.5']);
  });

  it('refuses a file written for a newer schema with that one error', () => {
    expect(errorsOf({ schema: 4, futureKey: true })).toEqual([
      'schema: this file needs a newer EnvKit (schema 4)',
    ]);
  });

  it('rejects unknown keys at the top level and inside entries, with their path', () => {
    expect(errorsOf({ schema: 1, unknownKey: 1 })).toEqual(['unknownKey: unknown field']);
    expect(errorsOf({ schema: 1, queue_workers: [{ label: 'a', tries_count: 3 }] })).toEqual([
      'queue_workers[0].tries_count: unknown field',
    ]);
  });

  it('accepts a queue worker mode of work or listen and rejects anything else', () => {
    const r = parseProjectConfig(JSON.stringify({ schema: 1, queue_workers: [{ label: 'a', mode: 'listen' }] }));
    expect(r.ok && r.config.queue_workers?.[0]?.mode).toBe('listen');
    expect(errorsOf({ schema: 1, queue_workers: [{ label: 'a', mode: 'horizon' }] })).toEqual([
      'queue_workers[0].mode: expected "work" | "listen", got "horizon"',
    ]);
  });

  it('collects every wrong type in one result', () => {
    expect(errorsOf({ schema: 1, php: 8.3, aliases: 'a.test', scheduler: 'yes' })).toEqual([
      'php: expected a string, got 8.3',
      'aliases: expected an array, got "a.test"',
      'scheduler: expected true or false, got "yes"',
    ]);
  });

  it('accepts php specs with 1-3 numeric parts only', () => {
    for (const php of ['8', '8.3', '8.3.30']) expect(errorsOf({ schema: 1, php })).toEqual([]);
    expect(errorsOf({ schema: 1, php: 'v8.3' })).toEqual([
      'php: expected a version like "8.3" or "8.3.30", got "v8.3"',
    ]);
    expect(errorsOf({ schema: 1, php: '8.3.x' })).toHaveLength(1);
  });

  it('keeps the primary domain strict but allows a single-level wildcard alias', () => {
    expect(errorsOf({ schema: 1, domain: '*.shop.test' })).toEqual([
      'domain: invalid hostname "*.shop.test"',
    ]);
    expect(errorsOf({ schema: 1, aliases: ['*.shop.test'] })).toEqual([]);
    expect(errorsOf({ schema: 1, aliases: ['*.*.x'] })).toEqual(['aliases[0]: invalid hostname "*.*.x"']);
  });

  it('validates database engines, names and duplicates', () => {
    expect(errorsOf({ schema: 1, databases: [{ engine: 'sqlite', name: 'x' }] })).toEqual([
      'databases[0].engine: expected "mysql" | "postgres" | "mongodb", got "sqlite"',
    ]);
    expect(errorsOf({ schema: 1, databases: [{ engine: 'mysql', name: 'my db' }] })).toHaveLength(1);
    expect(
      errorsOf({
        schema: 1,
        databases: [
          { engine: 'mysql', name: 'shop' },
          { engine: 'mysql', name: 'shop' },
          { engine: 'postgres', name: 'shop' },
        ],
      }),
    ).toEqual(['databases[1]: duplicate database "shop" for mysql']);
  });

  it('rejects duplicate worker labels regardless of case', () => {
    expect(errorsOf({ schema: 1, queue_workers: [{ label: 'Emails' }, { label: 'emails' }] })).toEqual([
      'queue_workers[1].label: duplicate queue worker label "emails"',
    ]);
  });

  it('validates process command, restart, cwd and env', () => {
    const bad = errorsOf({
      schema: 1,
      processes: [
        { label: 'a', command: 'npm run\ndev' },
        { label: 'b', command: 'x', restart: 'sometimes' },
        { label: 'c', command: 'x', cwd: '../x' },
        { label: 'd', command: 'x', env: { PORT: 3000 } },
      ],
    });
    expect(bad).toEqual([
      'processes[0].command: must not contain newlines',
      'processes[1].restart: expected "always" | "on-failure" | "never", got "sometimes"',
      'processes[2].cwd: must stay inside the project root',
      'processes[3].env.PORT: expected a string, got 3000',
    ]);
  });
});

describe('serializeProjectConfig', () => {
  it('writes keys in a fixed order with a trailing newline, omitting empties', () => {
    const config: ProjectConfig = {
      processes: [],
      scheduler: true,
      aliases: [],
      domain: 'shop.test',
      php: '8.3',
      schema: 1,
      databases: [{ name: 'shop', engine: 'mysql' }],
    };
    expect(serializeProjectConfig(config)).toBe(
      [
        '{',
        '  "schema": 1,',
        '  "php": "8.3",',
        '  "domain": "shop.test",',
        '  "databases": [',
        '    {',
        '      "engine": "mysql",',
        '      "name": "shop"',
        '    }',
        '  ],',
        '  "scheduler": true',
        '}',
        '',
      ].join('\n'),
    );
  });

  it('round-trips through parseProjectConfig, including a 64-character worker label', () => {
    const { $schema: _ignored, ...rest } = FULL_EXAMPLE;
    const config = {
      ...rest,
      queue_workers: [{ ...rest.queue_workers[0], label: `w${'x'.repeat(63)}` }],
    } as ProjectConfig;
    const r = parseProjectConfig(serializeProjectConfig(config));
    expect(r).toEqual({ ok: true, config });
  });
});

describe('php extensions and ini (schema 2)', () => {
  it('reads the object form into version, extensions and ini', () => {
    const r = parseProjectConfig(
      JSON.stringify({
        schema: 2,
        php: {
          version: '8.3',
          extensions: ['intl', 'PDO_PGSQL', 'intl'],
          ini: { memory_limit: '512M', display_errors: false, max_execution_time: 120 },
        },
      }),
    );
    expect(r).toEqual({
      ok: true,
      config: {
        schema: 2,
        php: '8.3',
        php_extensions: ['intl', 'pdo_pgsql'],
        php_ini: { memory_limit: '512M', display_errors: 'Off', max_execution_time: '120' },
      },
    });
  });

  it('still accepts the plain string form under schema 1 and 2', () => {
    expect(parseProjectConfig(JSON.stringify({ schema: 1, php: '8.3' }))).toEqual({
      ok: true,
      config: { schema: 1, php: '8.3' },
    });
    expect(parseProjectConfig(JSON.stringify({ schema: 2, php: '8.3' }))).toEqual({
      ok: true,
      config: { schema: 2, php: '8.3' },
    });
  });

  it('asks for schema 2 before accepting the object form', () => {
    expect(errorsOf({ schema: 1, php: { version: '8.3' } })).toEqual([
      'php: the object form (version, extensions, ini) needs "schema": 2',
    ]);
  });

  it('rejects bad extension names, ini names and values, and unknown php keys', () => {
    expect(
      errorsOf({
        schema: 2,
        php: {
          versions: '8.3',
          extensions: ['in tl', 7],
          ini: { 'bad key': '1', memory_limit: '', upload: { a: 1 }, 'x.y': 'a\nb', upload2: '2', UPLOAD2: '3' },
        },
      }),
    ).toEqual([
      'php.versions: unknown field',
      'php.extensions[0]: invalid extension name "in tl" (letters, digits and _, as in "pdo_mysql")',
      'php.extensions[1]: expected a string, got 7',
      'php.ini.bad key: invalid php.ini setting name "bad key"',
      'php.ini.memory_limit: must not be empty',
      'php.ini.upload: expected a string, number or true/false, got an object',
      'php.ini.x.y: must not contain newlines',
      'php.ini.UPLOAD2: duplicate php.ini setting "UPLOAD2"',
    ]);
  });

  it('marks the keys EnvKit writes itself as managed', () => {
    for (const key of ['auto_prepend_file', 'OPCACHE.FILE_CACHE', 'extension', 'xdebug.mode', 'curl.cainfo']) {
      expect(isManagedPhpIniKey(key), key).toBe(true);
    }
    expect(isManagedPhpIniKey('memory_limit')).toBe(false);
    expect(isManagedPhpIniKey('opcache.enable')).toBe(false);
  });

  it('serializes extensions/ini as the object form with schema 2, and a bare version as a string', () => {
    const config: ProjectConfig = {
      schema: 1,
      php: '8.3',
      php_extensions: ['intl'],
      php_ini: { memory_limit: '512M' },
    };
    const text = serializeProjectConfig(config);
    expect(JSON.parse(text)).toEqual({
      schema: 2,
      php: { version: '8.3', extensions: ['intl'], ini: { memory_limit: '512M' } },
    });
    expect(parseProjectConfig(text)).toEqual({ ok: true, config: { ...config, schema: 2 } });
    expect(JSON.parse(serializeProjectConfig({ schema: 1, php: '8.3' }))).toEqual({ schema: 1, php: '8.3' });
  });
});

describe('envkit.local.json', () => {
  const local = (doc: unknown) => parseProjectConfig(JSON.stringify(doc), { local: true });

  it('may leave schema out and names itself in errors', () => {
    expect(local({ php: { ini: { memory_limit: '1G' } } })).toEqual({
      ok: true,
      config: { schema: 3, php_ini: { memory_limit: '1G' } },
    });
    expect(parseProjectConfig('{', { local: true })).toMatchObject({
      ok: false,
      errors: [expect.stringMatching(/^envkit\.local\.json is not valid JSON/)],
    });
  });

  it('merges over envkit.json with local precedence and reports the keys it decided', () => {
    const base: ProjectConfig = {
      schema: 1,
      php: '8.3',
      domain: 'shop.test',
      aliases: ['a.shop.test'],
      databases: [{ engine: 'mysql', name: 'shop' }],
      php_extensions: ['intl'],
      php_ini: { memory_limit: '256M', 'date.timezone': 'UTC' },
      queue_workers: [{ label: 'emails', queue: 'emails', tries: 3 }],
      processes: [{ label: 'vite', command: 'npm run dev', env: { A: '1', B: '2' } }],
    };
    const over: ProjectConfig = {
      schema: 2,
      php: '8.4',
      aliases: ['a.shop.test', 'b.shop.test'],
      databases: [
        { engine: 'mysql', name: 'shop' },
        { engine: 'postgres', name: 'logs' },
      ],
      php_extensions: ['intl', 'redis'],
      php_ini: { MEMORY_LIMIT: '1G' },
      queue_workers: [{ label: 'EMAILS', enabled: false }],
      processes: [
        { label: 'reverb', command: 'php artisan reverb:start' },
        { label: 'vite', command: 'npm run dev', env: { B: 'x' } },
      ],
    };
    const { config, localKeys } = mergeProjectConfigs(base, over);
    expect(config).toEqual({
      schema: 2,
      php: '8.4',
      domain: 'shop.test',
      aliases: ['a.shop.test', 'b.shop.test'],
      databases: [
        { engine: 'mysql', name: 'shop' },
        { engine: 'postgres', name: 'logs' },
      ],
      php_extensions: ['intl', 'redis'],
      php_ini: { memory_limit: '1G', 'date.timezone': 'UTC' },
      queue_workers: [{ label: 'emails', queue: 'emails', tries: 3, enabled: false }],
      processes: [
        { label: 'vite', command: 'npm run dev', env: { A: '1', B: 'x' } },
        { label: 'reverb', command: 'php artisan reverb:start' },
      ],
    });
    expect([...localKeys].sort()).toEqual(
      [
        'php',
        'aliases',
        'alias:b.shop.test',
        'database:postgres:logs',
        'php_extension:redis',
        'php_ini:memory_limit',
        'queue_worker:emails',
        'process:vite',
        'process:reverb',
      ].sort(),
    );
  });

  it('leaves the shared config untouched when the local file adds nothing', () => {
    const base: ProjectConfig = { schema: 1, php: '8.3', aliases: ['a.test'] };
    const { config, localKeys } = mergeProjectConfigs(base, { schema: 2, aliases: ['a.test'] });
    expect(config).toEqual({ ...base, schema: 2 });
    expect(localKeys.size).toBe(0);
  });
});

describe('tasks and hooks (schema 3)', () => {
  const parse = (doc: object) => parseProjectConfig(JSON.stringify({ schema: 3, ...doc }));
  const errors = (doc: object) => {
    const r = parse(doc);
    return r.ok ? [] : r.errors;
  };

  it('accepts a command, a list, or the object form, normalized and in file order', () => {
    const r = parse({
      tasks: {
        setup: { description: 'Install and migrate', commands: ['composer install', 'php artisan migrate'], cwd: 'app', timeout: 900 },
        assets: 'npm run build',
        check: ['php -v', 'node -v'],
      },
      hooks: { 'post-setup': ['setup', 'assets', 'setup'] },
    });
    expect(r).toEqual({
      ok: true,
      config: {
        schema: 3,
        tasks: [
          { name: 'setup', description: 'Install and migrate', commands: ['composer install', 'php artisan migrate'], cwd: 'app', timeout: 900 },
          { name: 'assets', commands: ['npm run build'] },
          { name: 'check', commands: ['php -v', 'node -v'] },
        ],
        hooks: { 'post-setup': ['setup', 'assets'] },
      },
    });
  });

  it('needs schema 3, so an older file never half-reads them', () => {
    expect(parseProjectConfig(JSON.stringify({ schema: 2, tasks: { a: 'x' }, hooks: {} }))).toEqual({
      ok: false,
      errors: ['tasks: needs "schema": 3', 'hooks: needs "schema": 3'],
    });
  });

  it('reports every wrong key and type with its path', () => {
    expect(
      errors({
        tasks: {
          'Bad Name': 'x',
          empty: [],
          multi: 'a\nb',
          typed: 42,
          obj: { commands: ['ok'], cwd: '../outside', timeout: 0, shell: 'bash', description: '' },
          nocmd: { description: 'nothing to run' },
        },
      }),
    ).toEqual([
      'tasks.Bad Name: invalid task name "Bad Name" — use lowercase letters, digits, - and _ (at most 40)',
      'tasks.empty: must list at least one command',
      'tasks.multi: must not contain newlines (list each command separately)',
      'tasks.typed: expected a command string or an array of them, got 42',
      'tasks.obj.shell: unknown field',
      'tasks.obj.description: must not be empty',
      'tasks.obj.cwd: must stay inside the project root',
      'tasks.obj.timeout: must be between 1 and 86400',
      'tasks.nocmd.commands: required',
    ]);
  });

  it('only supports post-setup, says so for the other lifecycle names, and checks hook targets', () => {
    expect(errors({ tasks: { setup: 'x' }, hooks: { 'pre-start': ['setup'], weird: [] } })).toEqual([
      'hooks.pre-start: not supported yet (supported: "post-setup") — run the task by hand instead',
      'hooks.weird: unknown hook (supported: "post-setup")',
    ]);
    expect(errors({ tasks: { setup: 'x' }, hooks: { 'post-setup': ['seed'] } })).toEqual([
      'hooks.post-setup[0]: no task named "seed" in "tasks"',
    ]);
  });

  it('envkit.local.json: a local hook may name a shared task; tasks merge by name, hooks per hook', () => {
    const base = parse({ tasks: { setup: 'composer install' } });
    const local = parseProjectConfig(JSON.stringify({ hooks: { 'post-setup': ['setup'] }, tasks: { seed: 'php artisan db:seed' } }), {
      local: true,
    });
    expect(base.ok && local.ok).toBe(true);
    if (!base.ok || !local.ok) return;
    const { config, localKeys } = mergeProjectConfigs(base.config, local.config);
    expect(projectConfigReferenceErrors(config)).toEqual([]);
    expect(config.tasks?.map((t) => t.name)).toEqual(['setup', 'seed']);
    expect(config.hooks).toEqual({ 'post-setup': ['setup'] });
    expect([...localKeys].sort()).toEqual(['hook:post-setup', 'task:seed']);
  });

  it('serializes tasks back as schema 3 and round-trips', () => {
    const config: ProjectConfig = {
      schema: 1,
      php: '8.3',
      tasks: [{ name: 'setup', commands: ['composer install'], timeout: 60 }],
      hooks: { 'post-setup': ['setup'] },
    };
    const text = serializeProjectConfig(config);
    expect(JSON.parse(text)).toEqual({
      schema: 3,
      php: '8.3',
      tasks: { setup: { commands: ['composer install'], timeout: 60 } },
      hooks: { 'post-setup': ['setup'] },
    });
    expect(parseProjectConfig(text)).toEqual({ ok: true, config: { ...config, schema: 3 } });
  });
});

describe('envkit.json "logs" (#143)', () => {
  it('accepts relative log files/globs and round-trips them', () => {
    const r = parseProjectConfig(JSON.stringify({ schema: 3, logs: ['var/log/*.log', './logs/app.txt'] }));
    expect(r).toEqual({ ok: true, config: { schema: 3, logs: ['var/log/*.log', 'logs/app.txt'] } });
    if (!r.ok) return;
    const written = JSON.parse(serializeProjectConfig(r.config));
    expect(written.logs).toEqual(['var/log/*.log', 'logs/app.txt']);
    expect(written.schema).toBe(3);
  });

  it('needs schema 3, like tasks, and an export with logs is written as schema 3', () => {
    expect(parseProjectConfig(JSON.stringify({ schema: 2, logs: ['a.log'] }))).toEqual({
      ok: false,
      errors: ['logs: needs "schema": 3'],
    });
    const text = serializeProjectConfig({ schema: 1, logs: ['a.log'] });
    expect(JSON.parse(text).schema).toBe(3);
    expect(parseProjectConfig(text).ok).toBe(true);
  });

  it('refuses a path outside the project or a non-log file name, naming the row', () => {
    const r = parseProjectConfig(JSON.stringify({ schema: 3, logs: ['ok.log', '../../.ssh/id_rsa.log'] }));
    expect(r.ok).toBe(false);
    if (r.ok) return;
    expect(r.errors[0]).toMatch(/^logs\[1\]/);
    const env = parseProjectConfig(JSON.stringify({ schema: 3, logs: ['.env'] }));
    expect(env.ok).toBe(false);
  });

  it('envkit.local.json adds its own log paths', () => {
    const { config } = mergeProjectConfigs({ schema: 1, logs: ['a.log'] }, { schema: 1, logs: ['b.log', 'a.log'] });
    expect(config.logs).toEqual(['a.log', 'b.log']);
  });
});
