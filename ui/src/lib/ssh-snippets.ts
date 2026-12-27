/**
 * Servers → terminal → Snippets (Ctrl+Shift+P): the pure part, unit-tested in
 * lib/__tests__/ssh-snippets.test.ts. The snippets themselves are stored by envkitd
 * (envkit-core ssh/snippets.rs); this file reads their variables, fills them in and picks which
 * snippets a tab offers.
 *
 * Variables: `{{name}}` asks for a value, `{{name:default}}` starts with one, `\{{` is a literal
 * `{{`. Built-ins are filled from the tab: host, user, port, session (its name), cwd (the folder
 * the terminal reported) and home; cwd/home are asked like any other when the tab doesn't know
 * them. Values go in as typed (no shell quoting): the preview shows the exact text.
 */
import type { SshSnippet, SshSnippetScope } from '@shared/ssh';

export const BUILTIN_VARS = ['host', 'user', 'port', 'session', 'cwd', 'home'] as const;
export type BuiltinVar = (typeof BUILTIN_VARS)[number];

export interface SnippetVar {
  name: string;
  /** The first `{{name:default}}` given for it. */
  def?: string;
}

type Part = { text: string } | { name: string; def?: string };

// `\{{` (literal) or `{{ name }}` / `{{ name:default }}` on one line.
const TOKEN = /\\\{\{|\{\{\s*([A-Za-z_][A-Za-z0-9_-]*)\s*(?::([^}\n]*))?\}\}/g;

function parts(body: string): Part[] {
  const out: Part[] = [];
  let last = 0;
  for (const m of body.matchAll(TOKEN)) {
    const at = m.index ?? 0;
    if (at > last) out.push({ text: body.slice(last, at) });
    if (m[0] === '\\{{') out.push({ text: '{{' });
    else out.push(m[2] === undefined ? { name: m[1] } : { name: m[1], def: m[2] });
    last = at + m[0].length;
  }
  if (last < body.length) out.push({ text: body.slice(last) });
  return out;
}

/** The variables of a snippet, each once, in the order they first appear. */
export function parseSnippet(body: string): SnippetVar[] {
  const seen = new Map<string, SnippetVar>();
  for (const p of parts(body)) {
    if (!('name' in p)) continue;
    const cur = seen.get(p.name);
    if (!cur) seen.set(p.name, p.def === undefined ? { name: p.name } : { name: p.name, def: p.def });
    else if (cur.def === undefined && p.def !== undefined) cur.def = p.def;
  }
  return [...seen.values()];
}

/** What a tab knows for the built-in variables (null: unknown, so it is asked). */
export interface SnippetContext {
  host: string;
  user: string;
  port: number;
  session: string;
  cwd: string | null;
  home: string | null;
}

export function builtinValues(ctx: SnippetContext): Partial<Record<BuiltinVar, string>> {
  const v: Partial<Record<BuiltinVar, string>> = { host: ctx.host, user: ctx.user, port: String(ctx.port), session: ctx.session };
  if (ctx.cwd) v.cwd = ctx.cwd;
  if (ctx.home) v.home = ctx.home;
  return v;
}

/** The fields the picker asks for: every variable the tab can't fill, with its starting value. */
export function snippetFields(body: string, ctx: SnippetContext): { name: string; value: string; builtin: boolean }[] {
  const known = builtinValues(ctx);
  return parseSnippet(body)
    .filter((v) => known[v.name as BuiltinVar] === undefined)
    .map((v) => ({ name: v.name, value: v.def ?? '', builtin: (BUILTIN_VARS as readonly string[]).includes(v.name) }));
}

/**
 * The text a snippet types: variables replaced (a value given, else the built-in, else its
 * default, else empty), Windows line ends made `\n`, and the trailing line ends dropped (Run
 * presses Enter itself).
 */
export function expandSnippet(body: string, values: Record<string, string>, ctx?: SnippetContext): string {
  const known = ctx ? builtinValues(ctx) : {};
  const text = parts(body)
    .map((p) => ('text' in p ? p.text : values[p.name] ?? known[p.name as BuiltinVar] ?? p.def ?? ''))
    .join('');
  return text.replace(/\r\n?/g, '\n').replace(/\n+$/, '');
}

/** A Run asks first when it has more than one line (each line would run) or when the tab's
 * environment tag is treated like production (`warn`), even for one line. Insert never asks. */
export function needsConfirm(text: string, run: boolean, warn = false): boolean {
  return run && (warn || text.includes('\n'));
}

const RANK: Record<SshSnippetScope['kind'], number> = { session: 0, group: 1, global: 2 };

/** The snippets a tab offers: its session's, its group's, then the global ones (A–Z in each). */
export function snippetsFor(all: readonly SshSnippet[], tab: { sessionId: string | null; group: string | null }): SshSnippet[] {
  return all
    .filter((s) => s.scope.kind === 'global' || (s.scope.kind === 'group' && !!tab.group && s.scope.group === tab.group) || (s.scope.kind === 'session' && !!tab.sessionId && s.scope.sessionId === tab.sessionId))
    .sort((a, b) => RANK[a.scope.kind] - RANK[b.scope.kind] || a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }));
}

/** The picker's search: name, description and body, every word must match. */
export function searchSnippets(list: readonly SshSnippet[], q: string): SshSnippet[] {
  const words = q.toLowerCase().split(/\s+/).filter(Boolean);
  if (!words.length) return [...list];
  return list.filter((s) => {
    const hay = `${s.name}\n${s.description ?? ''}\n${s.body}`.toLowerCase();
    return words.every((w) => hay.includes(w));
  });
}

/** What Enter and Ctrl+Enter do for a snippet: the `run` flag swaps them. */
export function pickerAction(run: boolean, ctrl: boolean): 'insert' | 'run' {
  return run !== ctrl ? 'run' : 'insert';
}

// The tab menu's "Snippets…": the tab comes to the front and its view opens the picker.
const pending = new Set<string>();
const listeners = new Set<(tab: string) => void>();

export function requestSnippetPicker(tab: string): void {
  pending.add(tab);
  for (const l of listeners) l(tab);
}

/** True once per request for this tab. */
export function takeSnippetRequest(tab: string): boolean {
  return pending.delete(tab);
}

export function onSnippetRequest(cb: (tab: string) => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

/** The picker's shortcut as the empty list names it: Cmd+Shift+P on a Mac, Ctrl+Shift+P elsewhere
 * (Strg+Umschalt+P in German). */
export function snippetPickerKeys(mac: boolean, lang: string): string {
  if (mac) return 'Cmd+Shift+P';
  return lang.startsWith('de') ? 'Strg+Umschalt+P' : 'Ctrl+Shift+P';
}
