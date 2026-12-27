/**
 * Servers → SSH split panes: the layout reducer. Pure, so every change is unit-tested
 * (lib/__tests__/ssh-layout.test.ts); envkitd keeps the result (ssh.layout / ssh.setLayout,
 * envkit-core ssh/layout.rs) so it survives a reload and is the same in every window.
 *
 * A group is one strip tab: a binary tree of panes (`{ pane: tab }`), split side by side (`row`)
 * or above each other (`col`), `ratio` being the first side's share. A tab in no group of the doc
 * is a group of its own (`groupsFor`), so the doc only holds what the user arranged.
 *
 * Geometry here is logical (left-to-right); in a right-to-left window the caller mirrors left and
 * right (`mirrorSide`) before asking for a neighbour or a resize.
 */
import type { SshLayoutDoc, SshLayoutGroup, SshLayoutNode } from '@shared/ssh';

/** Panes in one group (envkitd refuses more): readability and one WebGL context each. */
export const MAX_PANES = 6;
export const MIN_RATIO = 0.1;
export const MAX_RATIO = 0.9;
/** One keyboard resize step (a fifth of the default pane). */
export const RESIZE_STEP = 0.05;

export type SplitDir = 'row' | 'col';
export type Side = 'left' | 'right' | 'up' | 'down';
export type Edge = Side | 'swap';
export type NodePath = ('a' | 'b')[];
export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export const emptyLayout = (): SshLayoutDoc => ({
  rev: 0,
  groups: [],
  windows: {},
  titles: {},
});

export function clampRatio(r: number): number {
  return Number.isFinite(r) ? Math.min(MAX_RATIO, Math.max(MIN_RATIO, r)) : 0.5;
}

/** Left and right swapped (a right-to-left window): what the user sees as left is the tree's right. */
export function mirrorSide(side: Side, rtl: boolean): Side {
  if (!rtl) return side;
  return side === 'left' ? 'right' : side === 'right' ? 'left' : side;
}

const isPane = (n: SshLayoutNode): n is { pane: string } => 'pane' in n;

// ── one tree ──────────────────────────────────────────────────────────────────

/** The tabs of a tree, in reading order. */
export function panes(n: SshLayoutNode): string[] {
  return isPane(n) ? [n.pane] : [...panes(n.a), ...panes(n.b)];
}

export function pathOf(n: SshLayoutNode, tab: string): NodePath | null {
  if (isPane(n)) return n.pane === tab ? [] : null;
  const a = pathOf(n.a, tab);
  if (a) return ['a', ...a];
  const b = pathOf(n.b, tab);
  return b ? ['b', ...b] : null;
}

export function nodeAt(n: SshLayoutNode, path: NodePath): SshLayoutNode | null {
  let cur: SshLayoutNode = n;
  for (const step of path) {
    if (isPane(cur)) return null;
    cur = cur[step];
  }
  return cur;
}

function replaceAt(n: SshLayoutNode, path: NodePath, f: (x: SshLayoutNode) => SshLayoutNode): SshLayoutNode {
  if (path.length === 0) return f(n);
  if (isPane(n)) return n;
  const [step, ...rest] = path;
  return { ...n, [step]: replaceAt(n[step], rest, f) };
}

/**
 * `newTab` next to `at`: to its right (`row`) or below it (`col`); `before` puts it left / above.
 * null when the group is full, `at` is not in it or `newTab` already is.
 */
export function split(tree: SshLayoutNode, at: string, dir: SplitDir, newTab: string, before = false): SshLayoutNode | null {
  const all = panes(tree);
  if (all.length >= MAX_PANES || all.includes(newTab)) return null;
  const path = pathOf(tree, at);
  if (!path) return null;
  const fresh: SshLayoutNode = { pane: newTab };
  return replaceAt(tree, path, (old) => (before ? { dir, ratio: 0.5, a: fresh, b: old } : { dir, ratio: 0.5, a: old, b: fresh }));
}

/** The tree without `tab`; its sibling takes the space. null when nothing is left. */
export function close(tree: SshLayoutNode, tab: string): SshLayoutNode | null {
  return prune(tree, (t) => t !== tab);
}

/** Only the tabs `keep` accepts; a split left with one side becomes that side. */
export function prune(tree: SshLayoutNode, keep: (tab: string) => boolean): SshLayoutNode | null {
  if (isPane(tree)) return keep(tree.pane) ? tree : null;
  const a = prune(tree.a, keep);
  const b = prune(tree.b, keep);
  if (a && b) return a === tree.a && b === tree.b ? tree : { ...tree, a, b };
  return a ?? b;
}

/** Two panes trade places (the splits stay as they are). */
export function swap(tree: SshLayoutNode, x: string, y: string): SshLayoutNode {
  if (x === y) return tree;
  const walk = (n: SshLayoutNode): SshLayoutNode => {
    if (isPane(n)) return n.pane === x ? { pane: y } : n.pane === y ? { pane: x } : n;
    return { ...n, a: walk(n.a), b: walk(n.b) };
  };
  return panes(tree).includes(x) && panes(tree).includes(y) ? walk(tree) : tree;
}

/** `newTab` takes the place of `old` (Open session here); unchanged when `old` isn't there or `newTab` already is. */
export function replacePane(tree: SshLayoutNode, old: string, newTab: string): SshLayoutNode {
  const all = panes(tree);
  if (!all.includes(old) || all.includes(newTab)) return tree;
  const walk = (n: SshLayoutNode): SshLayoutNode => (isPane(n) ? (n.pane === old ? { pane: newTab } : n) : { ...n, a: walk(n.a), b: walk(n.b) });
  return walk(tree);
}

const sideSplit = (side: Side): { dir: SplitDir; before: boolean } => ({
  dir: side === 'left' || side === 'right' ? 'row' : 'col',
  before: side === 'left' || side === 'up',
});

/** A pane dropped on another one's edge (split there) or centre (swap). null when it can't be done. */
export function move(tree: SshLayoutNode, tab: string, target: string, edge: Edge): SshLayoutNode | null {
  if (tab === target || !panes(tree).includes(tab) || !panes(tree).includes(target)) return null;
  if (edge === 'swap') return swap(tree, tab, target);
  const rest = close(tree, tab);
  if (!rest) return null;
  const { dir, before } = sideSplit(edge);
  return split(rest, target, dir, tab, before);
}

/** The split at `path` gets a new ratio (clamped 0.1–0.9). */
export function resize(tree: SshLayoutNode, path: NodePath, ratio: number): SshLayoutNode {
  const n = nodeAt(tree, path);
  if (!n || isPane(n)) return tree;
  return replaceAt(tree, path, (x) => ({
    ...(x as Extract<SshLayoutNode, { dir: SplitDir }>),
    ratio: clampRatio(ratio),
  }));
}

/** Every ratio a number in range (a doc from elsewhere). */
export function normalize(tree: SshLayoutNode): SshLayoutNode {
  if (isPane(tree)) return tree;
  return {
    dir: tree.dir === 'col' ? 'col' : 'row',
    ratio: clampRatio(tree.ratio),
    a: normalize(tree.a),
    b: normalize(tree.b),
  };
}

/** The smallest a pane is drawn (px): its header's buttons and a few columns of the terminal. */
export const MIN_PANE_W = 160;
export const MIN_PANE_H = 96;

/** The least room a subtree needs (px) for every pane to keep the minimum. */
function minRoom(n: SshLayoutNode): { w: number; h: number } {
  if (isPane(n)) return { w: MIN_PANE_W, h: MIN_PANE_H };
  const a = minRoom(n.a);
  const b = minRoom(n.b);
  return n.dir === 'row' ? { w: a.w + b.w, h: Math.max(a.h, b.h) } : { w: Math.max(a.w, b.w), h: a.h + b.h };
}

/**
 * The tree as drawn in a `w`×`h` px box: each split's ratio moved just enough that no pane is
 * smaller than MIN_PANE_W × MIN_PANE_H (1.0.12-test.4: a 40 px pane spilled its buttons into the
 * next one). A box too small for all of them shares it by the minimums. The doc keeps the user's
 * ratios, so a window made bigger again gets them back.
 */
export function fitTree(tree: SshLayoutNode, w: number, h: number): SshLayoutNode {
  if (isPane(tree) || !(w > 0) || !(h > 0)) return tree;
  const a = minRoom(tree.a);
  const b = minRoom(tree.b);
  const row = tree.dir === 'row';
  const total = row ? w : h;
  const [na, nb] = row ? [a.w, b.w] : [a.h, b.h];
  const lo = na / total;
  const hi = 1 - nb / total;
  const ratio = lo > hi ? na / (na + nb) : Math.min(hi, Math.max(lo, tree.ratio));
  return {
    ...tree,
    ratio,
    a: fitTree(tree.a, row ? w * ratio : w, row ? h : h * ratio),
    b: fitTree(tree.b, row ? w * (1 - ratio) : w, row ? h : h * (1 - ratio)),
  };
}

/** Each pane's share of the group, in a unit square (left-to-right). */
export function rects(tree: SshLayoutNode, r: Rect = { x: 0, y: 0, w: 1, h: 1 }, out: Record<string, Rect> = {}): Record<string, Rect> {
  if (isPane(tree)) {
    out[tree.pane] = r;
    return out;
  }
  if (tree.dir === 'row') {
    const w = r.w * tree.ratio;
    rects(tree.a, { ...r, w }, out);
    rects(tree.b, { ...r, x: r.x + w, w: r.w - w }, out);
  } else {
    const h = r.h * tree.ratio;
    rects(tree.a, { ...r, h }, out);
    rects(tree.b, { ...r, y: r.y + h, h: r.h - h }, out);
  }
  return out;
}

const EPS = 1e-6;

/**
 * The pane next to `tab` on that side, by geometry: among the panes touching that edge, the one
 * overlapping most along it (ties: the one nearest the top / left). null at the group's edge.
 */
export function neighbor(tree: SshLayoutNode, tab: string, side: Side): string | null {
  const all = rects(tree);
  const me = all[tab];
  if (!me) return null;
  let best: { tab: string; gap: number; overlap: number; pos: number } | null = null;
  for (const [t, r] of Object.entries(all)) {
    if (t === tab) continue;
    let gap: number;
    let overlap: number;
    let pos: number;
    if (side === 'left' || side === 'right') {
      gap = side === 'right' ? r.x - (me.x + me.w) : me.x - (r.x + r.w);
      overlap = Math.min(me.y + me.h, r.y + r.h) - Math.max(me.y, r.y);
      pos = r.y;
    } else {
      gap = side === 'down' ? r.y - (me.y + me.h) : me.y - (r.y + r.h);
      overlap = Math.min(me.x + me.w, r.x + r.w) - Math.max(me.x, r.x);
      pos = r.x;
    }
    if (gap < -EPS || overlap <= EPS) continue;
    if (!best || gap < best.gap - EPS || (Math.abs(gap - best.gap) <= EPS && (overlap > best.overlap + EPS || (Math.abs(overlap - best.overlap) <= EPS && pos < best.pos)))) {
      best = { tab: t, gap, overlap, pos };
    }
  }
  return best?.tab ?? null;
}

/**
 * Keyboard resize of the focused pane: the nearest split around it on that axis moves its
 * divider toward `side` by `step`. The tree is unchanged when no split runs that way.
 */
export function resizeBy(tree: SshLayoutNode, tab: string, side: Side, step = RESIZE_STEP): SshLayoutNode {
  const path = pathOf(tree, tab);
  if (!path) return tree;
  const want: SplitDir = side === 'left' || side === 'right' ? 'row' : 'col';
  for (let i = path.length - 1; i >= 0; i--) {
    const at = path.slice(0, i);
    const n = nodeAt(tree, at);
    if (n && !isPane(n) && n.dir === want) {
      const delta = side === 'right' || side === 'down' ? step : -step;
      return resize(tree, at, n.ratio + delta);
    }
  }
  return tree;
}

// ── groups and the doc ────────────────────────────────────────────────────────

/** The id of the group a lone tab forms. */
export const soloId = (tab: string) => `g${tab}`;

/** Focus and zoom back on a pane of the group. */
export function settle(g: SshLayoutGroup): SshLayoutGroup {
  const all = panes(g.tree);
  const focus = all.includes(g.focus) ? g.focus : (all[0] ?? '');
  const zoom = g.zoom && all.includes(g.zoom) && all.length > 1 ? g.zoom : null;
  return focus === g.focus && (zoom ?? null) === (g.zoom ?? null) ? g : { ...g, focus, zoom };
}

/**
 * The strip's groups: the doc's, pruned to the open tabs, plus one group per tab in none, in the
 * order of each group's first tab in `order` (the strip's tab order).
 */
export function groupsFor(doc: SshLayoutDoc, order: string[]): SshLayoutGroup[] {
  const live = new Set(order);
  const placed = new Set<string>();
  const out: SshLayoutGroup[] = [];
  for (const g of doc.groups) {
    const tree = prune(g.tree, (t) => live.has(t) && !placed.has(t));
    if (!tree) continue;
    for (const t of panes(tree)) placed.add(t);
    out.push(settle(tree === g.tree ? g : { ...g, tree }));
  }
  for (const t of order) if (!placed.has(t)) out.push({ id: soloId(t), tree: { pane: t }, focus: t });
  const first = (g: SshLayoutGroup) => Math.min(...panes(g.tree).map((t) => order.indexOf(t)));
  return out.sort((x, y) => first(x) - first(y));
}

export function groupOf(groups: SshLayoutGroup[], tab: string): SshLayoutGroup | null {
  return groups.find((g) => panes(g.tree).includes(tab)) ?? null;
}

/** Only what the user arranged: one-pane groups that no window holds are left out. */
export function compact(doc: SshLayoutDoc): SshLayoutDoc {
  const inWindow = new Set(Object.values(doc.windows).flat());
  const groups = doc.groups.filter((g) => !('pane' in g.tree) || inWindow.has(g.id));
  return groups.length === doc.groups.length ? doc : { ...doc, groups };
}

/** The doc with group `g` in place of the one with its id (added when new; null removes `id`). */
export function putGroup(doc: SshLayoutDoc, id: string, g: SshLayoutGroup | null): SshLayoutDoc {
  const i = doc.groups.findIndex((x) => x.id === id);
  const groups = [...doc.groups];
  if (i >= 0) {
    if (g) groups[i] = g;
    else groups.splice(i, 1);
  } else if (g) groups.push(g);
  const windows =
    g || i < 0
      ? doc.windows
      : Object.fromEntries(
          Object.entries(doc.windows)
            .map(([k, v]) => [k, v.filter((x) => x !== id)])
            .filter(([, v]) => v.length > 0),
        );
  return compact({ ...doc, groups, windows });
}

/** A change to the group holding `tab` (null: the doc unchanged). */
function editGroupOf(doc: SshLayoutDoc, order: string[], tab: string, f: (g: SshLayoutGroup) => SshLayoutGroup | null | undefined): SshLayoutDoc | null {
  const g = groupOf(groupsFor(doc, order), tab);
  if (!g) return null;
  const next = f(g);
  if (next === undefined) return null;
  return putGroup(doc, g.id, next && settle(next));
}

/** Splits the pane of `at` and puts `newTab` (just opened, so not in `order` yet) there, focused. null when full. */
export function splitTab(doc: SshLayoutDoc, order: string[], at: string, dir: SplitDir, newTab: string, before = false): SshLayoutDoc | null {
  return editGroupOf(doc, order, at, (g) => {
    const tree = split(g.tree, at, dir, newTab, before);
    return tree ? { ...g, tree, focus: newTab, zoom: null } : undefined;
  });
}

/** `newTab` (just opened) takes the place of `old` in its group, focused; `old`'s name goes. */
export function replaceTab(doc: SshLayoutDoc, order: string[], old: string, newTab: string): SshLayoutDoc | null {
  const next = editGroupOf(doc, order, old, (g) => {
    const tree = replacePane(g.tree, old, newTab);
    return tree === g.tree ? undefined : { ...g, tree, focus: newTab, zoom: g.zoom === old ? newTab : g.zoom };
  });
  if (!next) return null;
  const titles = { ...next.titles };
  delete titles[old];
  return { ...next, titles };
}

/** Whether the group of `tab` has room for another pane. */
export function canSplit(doc: SshLayoutDoc, order: string[], tab: string): boolean {
  const g = groupOf(groupsFor(doc, order), tab);
  return !!g && panes(g.tree).length < MAX_PANES;
}

/** `tab` leaves its group (its tab is closing); the sibling takes the space. */
export function removeTab(doc: SshLayoutDoc, order: string[], tab: string): SshLayoutDoc {
  const titles = { ...doc.titles };
  delete titles[tab];
  const next = editGroupOf(doc, order, tab, (g) => {
    const tree = close(g.tree, tab);
    return tree ? { ...g, tree } : null;
  });
  return { ...(next ?? doc), titles };
}

export function focusTab(doc: SshLayoutDoc, order: string[], tab: string): SshLayoutDoc | null {
  return editGroupOf(doc, order, tab, (g) => (g.focus === tab ? undefined : { ...g, focus: tab }));
}

/** Zoom on `tab` (focused), or back to all panes. */
export function toggleZoom(doc: SshLayoutDoc, order: string[], tab: string): SshLayoutDoc | null {
  return editGroupOf(doc, order, tab, (g) => (panes(g.tree).length < 2 ? undefined : { ...g, focus: tab, zoom: g.zoom === tab ? null : tab }));
}

/** The group's split at `path` gets `ratio`. */
export function resizeGroup(doc: SshLayoutDoc, groupId: string, path: NodePath, ratio: number): SshLayoutDoc | null {
  const g = doc.groups.find((x) => x.id === groupId);
  if (!g) return null;
  const tree = resize(g.tree, path, ratio);
  return tree === g.tree ? null : putGroup(doc, g.id, { ...g, tree });
}

/** Keyboard resize from the focused pane. */
export function resizeTab(doc: SshLayoutDoc, order: string[], tab: string, side: Side): SshLayoutDoc | null {
  return editGroupOf(doc, order, tab, (g) => {
    const tree = resizeBy(g.tree, tab, side);
    return tree === g.tree ? undefined : { ...g, tree };
  });
}

/** The pane in that direction gets the focus; null at the edge. */
export function focusNeighbor(doc: SshLayoutDoc, order: string[], tab: string, side: Side): { doc: SshLayoutDoc; tab: string } | null {
  const g = groupOf(groupsFor(doc, order), tab);
  if (!g || g.zoom) return null;
  const next = neighbor(g.tree, tab, side);
  if (!next) return null;
  return { doc: putGroup(doc, g.id, { ...g, focus: next }), tab: next };
}

/** A name of the user's for a tab (empty: the session's name again). */
export function setTitle(doc: SshLayoutDoc, tab: string, title: string): SshLayoutDoc {
  const titles = { ...doc.titles };
  const v = title.trim();
  if (v) titles[tab] = v;
  else delete titles[tab];
  return { ...doc, titles };
}

// ── drag to split (P3): a strip tab or a pane header dropped on a pane ───────

/**
 * What `tab` may do on pane `target`: split it on an edge and/or swap with it. A tab of the same
 * group moves inside the tree; a strip tab of another group joins only when it is a single pane
 * (a split group stays whole) and the target group has room.
 */
export function canDropTab(doc: SshLayoutDoc, order: string[], tab: string, target: string): { edges: boolean; swap: boolean } {
  const none = { edges: false, swap: false };
  if (tab === target) return none;
  const groups = groupsFor(doc, order);
  const from = groupOf(groups, tab);
  const to = groupOf(groups, target);
  if (!from || !to) return none;
  if (from.id === to.id) return { edges: true, swap: true };
  if (panes(from.tree).length !== 1) return none;
  return { edges: panes(to.tree).length < MAX_PANES, swap: true };
}

/**
 * `tab` dropped on `target`'s edge (a split there) or centre (`swap`). Across groups, a swap puts
 * `tab` in the pane and `target` becomes a strip tab of its own. The dropped tab gets the focus.
 * null when it can't be done (canDropTab).
 */
export function dropTab(doc: SshLayoutDoc, order: string[], tab: string, target: string, edge: Edge): SshLayoutDoc | null {
  const ok = canDropTab(doc, order, tab, target);
  if (edge === 'swap' ? !ok.swap : !ok.edges) return null;
  const groups = groupsFor(doc, order);
  const from = groupOf(groups, tab)!;
  const to = groupOf(groups, target)!;
  if (from.id === to.id) {
    const tree = move(to.tree, tab, target, edge);
    return tree ? putGroup(doc, to.id, settle({ ...to, tree, focus: tab, zoom: null })) : null;
  }
  let tree: SshLayoutNode | null;
  if (edge === 'swap') tree = replacePane(to.tree, target, tab);
  else {
    const { dir, before } = sideSplit(edge);
    tree = split(to.tree, target, dir, tab, before);
  }
  if (!tree) return null;
  // The dragged tab's own one-pane group goes (it may be in the doc when a window holds it).
  const rest = putGroup(doc, from.id, null);
  return putGroup(rest, to.id, settle({ ...to, tree, focus: tab, zoom: null }));
}

/** `tab` leaves its split and becomes a strip tab of its own (its name stays). null when it is alone already. */
export function detachTab(doc: SshLayoutDoc, order: string[], tab: string): SshLayoutDoc | null {
  return editGroupOf(doc, order, tab, (g) => {
    if (panes(g.tree).length < 2) return undefined;
    const tree = close(g.tree, tab);
    return tree ? { ...g, tree, zoom: g.zoom === tab ? null : g.zoom } : undefined;
  });
}

/** The keyboard path of a centre drop: `tab` trades places with the next pane in reading order. */
export function swapNext(doc: SshLayoutDoc, order: string[], tab: string): SshLayoutDoc | null {
  return editGroupOf(doc, order, tab, (g) => {
    const all = panes(g.tree);
    if (all.length < 2) return undefined;
    const other = all[(all.indexOf(tab) + 1) % all.length];
    return { ...g, tree: swap(g.tree, tab, other), focus: tab };
  });
}

// ── windows (tear-off, plan §3): which window shows which group ──────────────

/** The main window's label. */
export const MAIN_WINDOW = 'main';

/**
 * The groups window `label` shows: a torn-off window its own list; main every group not placed in
 * a window that is open (`live`), so a crashed or closed window never hides a session.
 */
export function groupsInWindow(doc: SshLayoutDoc, groups: SshLayoutGroup[], label: string, live: ReadonlySet<string>): SshLayoutGroup[] {
  if (label !== MAIN_WINDOW) {
    // In the order they came to this window: a tab moved in goes after the ones already there
    // (by open order, one opened earlier jumped to the front).
    const mine = doc.windows[label] ?? [];
    return groups.filter((g) => mine.includes(g.id)).sort((x, y) => mine.indexOf(x.id) - mine.indexOf(y.id));
  }
  const elsewhere = new Set(Object.entries(doc.windows).flatMap(([l, ids]) => (live.has(l) ? ids : [])));
  return groups.filter((g) => !elsewhere.has(g.id));
}

/** The window showing `tab`'s group (MAIN_WINDOW when none of the open ones does). */
export function windowOf(doc: SshLayoutDoc, groups: SshLayoutGroup[], tab: string, live: ReadonlySet<string>): string {
  const g = groupOf(groups, tab);
  if (!g) return MAIN_WINDOW;
  for (const [l, ids] of Object.entries(doc.windows)) if (live.has(l) && ids.includes(g.id)) return l;
  return MAIN_WINDOW;
}

/** `tab`'s group moves to window `label` (MAIN_WINDOW: back to main). null when it is there already. */
export function placeGroup(doc: SshLayoutDoc, order: string[], tab: string, label: string): SshLayoutDoc | null {
  const g = groupOf(groupsFor(doc, order), tab);
  if (!g) return null;
  const already = label === MAIN_WINDOW ? !Object.values(doc.windows).some((ids) => ids.includes(g.id)) : (doc.windows[label] ?? []).includes(g.id);
  if (already) return null;
  const windows: Record<string, string[]> = {};
  for (const [l, ids] of Object.entries(doc.windows)) {
    const rest = ids.filter((id) => id !== g.id);
    if (rest.length) windows[l] = rest;
  }
  if (label !== MAIN_WINDOW) windows[label] = [...(windows[label] ?? []), g.id];
  // A lone tab's group is written into the doc while a window holds it.
  const groups = doc.groups.some((x) => x.id === g.id) ? doc.groups : [...doc.groups, g];
  return compact({ ...doc, groups, windows });
}

/** Windows that are not open any more give their groups back to main. null when nothing changes. */
export function pruneWindows(doc: SshLayoutDoc, live: Iterable<string>): SshLayoutDoc | null {
  const keep = new Set(live);
  const gone = Object.keys(doc.windows).filter((l) => !keep.has(l));
  if (!gone.length) return null;
  const windows = Object.fromEntries(Object.entries(doc.windows).filter(([l]) => keep.has(l)));
  return compact({ ...doc, windows });
}

/** A torn-off window's tabs close or go back to main: `label` leaves the doc. */
export function dropWindow(doc: SshLayoutDoc, label: string): SshLayoutDoc | null {
  if (!(label in doc.windows)) return null;
  const windows = { ...doc.windows };
  delete windows[label];
  return compact({ ...doc, windows });
}
