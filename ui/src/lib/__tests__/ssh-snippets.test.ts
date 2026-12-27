import { describe, expect, it } from 'vitest';
import type { SshSnippet } from '@shared/ssh';
import { expandSnippet, needsConfirm, onSnippetRequest, parseSnippet, pickerAction, requestSnippetPicker, searchSnippets, snippetFields, snippetPickerKeys, snippetsFor, takeSnippetRequest, type SnippetContext } from '../ssh-snippets';

const ctx: SnippetContext = { host: '10.0.0.5', user: 'deploy', port: 2222, session: 'Shop prod', cwd: '/srv/shop', home: '/home/deploy' };

describe('parseSnippet', () => {
  it('finds each variable once, in order, with its default', () => {
    expect(parseSnippet('tail -n {{lines:100}} {{file}} && echo {{file}} {{ lines }}')).toEqual([{ name: 'lines', def: '100' }, { name: 'file' }]);
  });

  it('takes a default given on a later use', () => {
    expect(parseSnippet('{{a}} {{a:x}}')).toEqual([{ name: 'a', def: 'x' }]);
  });

  it('keeps an empty default and skips escaped and malformed braces', () => {
    expect(parseSnippet('{{a:}} \\{{b}} {{1x}} {{c d}} {{e')).toEqual([{ name: 'a', def: '' }]);
  });
});

describe('expandSnippet', () => {
  it('fills values, built-ins and defaults', () => {
    expect(expandSnippet('ssh {{user}}@{{host}} -p {{port}} # {{session}}: tail -n {{lines:50}} {{file}}', { file: 'app.log' }, ctx)).toBe('ssh deploy@10.0.0.5 -p 2222 # Shop prod: tail -n 50 app.log');
  });

  it('a value given wins over the built-in and the default', () => {
    expect(expandSnippet('cd {{cwd}} {{n:1}}', { cwd: '/tmp', n: '2' }, ctx)).toBe('cd /tmp 2');
  });

  it('an emptied field stays empty (not the default)', () => {
    expect(expandSnippet('ls {{dir:/var}}', { dir: '' })).toBe('ls ');
  });

  it('repeats a variable everywhere it appears', () => {
    expect(expandSnippet('cp {{f}} {{f}}.bak', { f: 'a.conf' })).toBe('cp a.conf a.conf.bak');
  });

  it('turns \\{{ into a literal {{ and leaves other braces alone', () => {
    expect(expandSnippet("docker ps --format '\\{{.Names}}' {{x}} }} {", { x: 'y' })).toBe("docker ps --format '{{.Names}}' y }} {");
  });

  it('normalizes CRLF and drops trailing line ends', () => {
    expect(expandSnippet('a\r\nb\rc\r\n\r\n', {})).toBe('a\nb\nc');
  });

  it('an unknown variable with no value is empty', () => {
    expect(expandSnippet('echo [{{nope}}]', {})).toBe('echo []');
  });
});

describe('snippetFields', () => {
  it('asks only what the tab cannot fill', () => {
    expect(snippetFields('cd {{cwd}} && {{cmd:ls}} {{host}}', ctx)).toEqual([{ name: 'cmd', value: 'ls', builtin: false }]);
  });

  it('asks for cwd and home when the tab does not know them', () => {
    expect(snippetFields('cd {{cwd}} {{home}}', { ...ctx, cwd: null, home: null })).toEqual([
      { name: 'cwd', value: '', builtin: true },
      { name: 'home', value: '', builtin: true },
    ]);
  });
});

describe('needsConfirm / pickerAction', () => {
  it('confirms only a multi-line Run', () => {
    expect(needsConfirm('a\nb', true)).toBe(true);
    expect(needsConfirm('a\nb', false)).toBe(false);
    expect(needsConfirm('a', true)).toBe(false);
    // Trailing line ends are dropped before: a one-liner with a newline is still one line.
    expect(needsConfirm(expandSnippet('uptime\n', {}), true)).toBe(false);
  });

  it('a production-like environment tag confirms every Run, never an Insert', () => {
    expect(needsConfirm('uptime', true, true)).toBe(true);
    expect(needsConfirm('a\nb', true, true)).toBe(true);
    expect(needsConfirm('uptime', false, true)).toBe(false);
    expect(needsConfirm('uptime', true, false)).toBe(false);
  });

  it('the run flag swaps Enter and Ctrl+Enter', () => {
    expect(pickerAction(false, false)).toBe('insert');
    expect(pickerAction(false, true)).toBe('run');
    expect(pickerAction(true, false)).toBe('run');
    expect(pickerAction(true, true)).toBe('insert');
  });
});

const snip = (id: string, name: string, scope: SshSnippet['scope'], body = 'ls', description?: string): SshSnippet => ({ id, name, body, scope, run: false, updated: 0, ...(description ? { description } : {}) });

describe('snippetsFor / searchSnippets', () => {
  const all = [
    snip('1', 'zeta', { kind: 'global' }),
    snip('2', 'Alpha', { kind: 'global' }),
    snip('3', 'group one', { kind: 'group', group: 'Prod' }),
    snip('4', 'other group', { kind: 'group', group: 'Dev' }),
    snip('5', 'mine', { kind: 'session', sessionId: 's1' }),
    snip('6', 'theirs', { kind: 'session', sessionId: 's2' }),
  ];

  it('orders session > group > global, A to Z within each', () => {
    expect(snippetsFor(all, { sessionId: 's1', group: 'Prod' }).map((s) => s.id)).toEqual(['5', '3', '2', '1']);
  });

  it('a quick-connect tab (no session, no group) gets only the global ones', () => {
    expect(snippetsFor(all, { sessionId: null, group: null }).map((s) => s.id)).toEqual(['2', '1']);
  });

  it('searches name, description and body, every word', () => {
    const list = [snip('a', 'Restart nginx', { kind: 'global' }, 'systemctl restart nginx'), snip('b', 'Disk', { kind: 'global' }, 'df -h', 'free space')];
    expect(searchSnippets(list, 'restart NGINX').map((s) => s.id)).toEqual(['a']);
    expect(searchSnippets(list, 'space').map((s) => s.id)).toEqual(['b']);
    expect(searchSnippets(list, 'df nginx')).toEqual([]);
    expect(searchSnippets(list, '  ')).toHaveLength(2);
  });
});

describe('the tab menu request', () => {
  it('is taken once, and listeners hear it', () => {
    const heard: string[] = [];
    const off = onSnippetRequest((t) => heard.push(t));
    requestSnippetPicker('t1');
    off();
    requestSnippetPicker('t2');
    expect(heard).toEqual(['t1']);
    expect(takeSnippetRequest('t1')).toBe(true);
    expect(takeSnippetRequest('t1')).toBe(false);
    expect(takeSnippetRequest('t2')).toBe(true);
  });
});

describe('snippetPickerKeys', () => {
  it('names Cmd on a Mac and Ctrl elsewhere', () => {
    expect(snippetPickerKeys(true, 'en')).toBe('Cmd+Shift+P');
    expect(snippetPickerKeys(false, 'en')).toBe('Ctrl+Shift+P');
    expect(snippetPickerKeys(false, 'de')).toBe('Strg+Umschalt+P');
  });
});
