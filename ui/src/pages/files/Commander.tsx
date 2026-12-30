/**
 * Files → one connection's files: the server alone across the page, or (Show this computer) this
 * computer on the left and the server on the right (paths stay left to right in every language).
 * Alone, Upload / Download ask the OS for the files and the folder. Copy / move between the sides go through the transfer queue
 * (xfer.copy; existing names are asked first), everything else is a direct files.* op. A server
 * tagged like production asks before every write and wants its name typed before a delete.
 */
import { lazy, Suspense, useCallback, useEffect, useId, useReducer, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { FilesConnView, FilesEntry, FilesRoots, FilesSearchHit, FilesSource, XferCopyRequest, XferCopyResult, XferJob } from '@shared/files';
import type { SshEnvTag } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { Dropdown } from '@/components/ui/Dropdown';
import { OverflowMenu } from '@/components/ui/OverflowMenu';
import type { ColumnPrefs } from '@/lib/file-columns';
import { Modal } from '@/components/ui/Modal';
import { NameToType } from '@/components/ui/NameToType';
import { Button, IconButton, Input, Spinner } from '@/components/ui/primitives';
import { copyText } from '@/lib/clipboard';
import type { ContextAction } from '@/lib/context-actions';
import { envkit } from '@/lib/envkit';
import {
  addBookmark,
  answerConflict,
  baseAny,
  binContext,
  commanderReducer,
  conflictPolicy,
  conflictsDone,
  emptyPane,
  filesShortcut,
  isBucketList,
  isWithin,
  joinAny,
  LOCAL,
  other,
  paneSeqs,
  parentAny,
  selectedPaths,
  startConflicts,
  touchedFolders,
  type Bookmark,
  type CommanderState,
  type ConflictChoice,
  type ConflictState,
  type FilesCommand,
  type Side,
} from '@/lib/files';
import { fileDate } from '@/components/files/FileList';
import { formatOctal } from '@/lib/sftp';
import { entryIsDir, formatSize, permString } from '@/lib/ssh';
import { useToast } from '@/lib/toast';
import { useConfirm } from '@/lib/use-confirm';
import { cn } from '@/lib/utils';
import { EnvChip } from '../ssh/EnvTags';
import { ConflictDialog } from './ConflictDialog';
import { ConnectState } from './ConnectCards';
import { recallCommander, rememberCommander } from './files-memo';
import { Pane } from './Pane';

const FileEditor = lazy(() => import('../ssh/FileEditor'));

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));
const errCode = (e: unknown) => (e && typeof e === 'object' && 'code' in e ? String((e as { code?: unknown }).code ?? '') : '');

export interface CommanderProps {
  /** The server or storage on the right (null: this computer on both sides). */
  source: FilesSource | null;
  view: FilesConnView | null;
  env: SshEnvTag | null;
  roots: FilesRoots | null;
  jobs: XferJob[];
  /** Where the server side starts (else its home). */
  startPath: string | null;
  bookmarks: Bookmark[];
  onBookmarks: (b: Bookmark[]) => void;
  /** This computer's pane next to the server (always, without a server). */
  showLocal: boolean;
  columns: ColumnPrefs;
  onColumns: (next: ColumnPrefs) => void;
  onJobsChanged: () => void;
  onQueueOpen: () => void;
  /** Keeps the panes (folders, listings, selection) while the page is away (files-memo.ts). */
  memoKey?: string;
}

interface Prompt {
  kind: 'rename' | 'mkdir';
  side: Side;
  value: string;
  from?: string;
  error?: string;
}

interface DeleteAsk {
  side: Side;
  paths: string[];
  permanent: boolean;
  /** The word to type (the server's name, or the protected folder's path). */
  typed: string | null;
  error?: string;
}

export function Commander(p: CommanderProps) {
  const { t, i18n } = useTranslation();
  const toast = useToast();
  const { confirm, dialog } = useConfirm();
  const api = envkit.files!;
  const mac = envkit.platform === 'darwin';
  const bin = binContext(envkit.platform);
  // The server side's connection id (envkit-core ssh/headless.rs: `ssh:<session id>`), known
  // before files.conns has answered.
  const remote = p.source?.conn ?? null;
  // Storage (FTP, S3) has no editor or viewer: a file opens by downloading it.
  const sshRemote = !!p.source?.ssh;
  const ready = !remote || p.view?.state.phase === 'connected';
  const init = (): CommanderState => ({ panes: [emptyPane(LOCAL), emptyPane(remote ?? LOCAL)], active: remote ? 1 : 0 });
  // Back from another page: the panes as they were (refreshed below), else fresh.
  const kept = useRef<CommanderState | undefined>(undefined);
  const [st, dispatch] = useReducer(commanderReducer, undefined, () => {
    kept.current = p.memoKey ? recallCommander(p.memoKey) : undefined;
    return kept.current ?? init();
  });
  const stRef = useRef(st);
  stRef.current = st;
  useEffect(() => {
    if (p.memoKey) rememberCommander(p.memoKey, st);
  }, [p.memoKey, st]);
  // Starts from the panes' seq: a kept pane (back from another page) keeps its own count.
  const seqs = useRef<[number, number]>(paneSeqs(st));
  const [prompt, setPrompt] = useState<Prompt | null>(null);
  const [del, setDel] = useState<DeleteAsk | null>(null);
  const [delTyped, setDelTyped] = useState('');
  const [props, setProps] = useState<{ side: Side; entry: FilesEntry; path: string } | null>(null);
  const [conflict, setConflict] = useState<{ req: XferCopyRequest; state: ConflictState } | null>(null);
  const [editor, setEditor] = useState<{ path: string; edit: boolean } | null>(null);
  const [drag, setDrag] = useState<{ count: number; x: number; y: number; side: Side; over: { side: Side; dir: string } | null } | null>(null);
  const [marks, setMarks] = useState(false);
  const [signals, setSignals] = useState<{ path: [number, number]; filter: [number, number] }>({ path: [0, 0], filter: [0, 0] });
  const prod = !!p.env?.warn;
  // The server alone (no local pane): copies to this computer go through a folder picker.
  const single = !!remote && !p.showLocal;
  const uid = useId().replace(/:/g, '');
  useEffect(() => {
    if (single && st.active === 0) dispatch({ type: 'activate', side: 1 });
  }, [single, st.active]);
  const name = (side: Side) => (st.panes[side].conn === LOCAL ? t('files.thisComputer') : (p.source?.name ?? ''));

  // ── loading ──
  const load = useCallback(
    async (side: Side, path: string | null, keep = false, connOverride?: string) => {
      const conn = connOverride ?? stRef.current.panes[side].conn;
      if (!conn) return;
      dispatch({ type: 'navigate', side, path });
      const seq = ++seqs.current[side];
      try {
        const listing = await api.list(conn, path);
        dispatch({ type: 'loaded', side, seq, listing, keep });
        return seq === seqs.current[side];
      } catch (e) {
        dispatch({ type: 'failed', side, seq, error: errText(e) });
      }
      return false;
    },
    [api],
  );
  const refresh = (side: Side) => load(side, stRef.current.panes[side].listing?.path ?? stRef.current.panes[side].path, true);

  // Kept panes: list their folders again in the background (the server's once it is signed in).
  const again = (side: Side) => {
    const pane = stRef.current.panes[side];
    if (pane.listing) void load(side, pane.path ?? pane.listing.path, true);
  };
  useEffect(() => {
    if (!kept.current) return;
    again(0);
    if (!remote) again(1);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  // This computer: its home at the start.
  useEffect(() => {
    if (p.roots && !stRef.current.panes[0].listing && !stRef.current.panes[0].loading) void load(0, p.roots.home);
    if (!remote && p.roots && !stRef.current.panes[1].listing && !stRef.current.panes[1].loading) void load(1, p.roots.home);
  }, [p.roots, remote, load]);
  // The server: once signed in, its start folder (or home).
  useEffect(() => {
    if (!remote || !ready) return;
    const pane = stRef.current.panes[1];
    if (pane.conn !== remote) {
      dispatch({ type: 'conn', side: 1, conn: remote });
      seqs.current[1]++;
    }
    if (!pane.listing || pane.conn !== remote) void load(1, pane.conn === remote && pane.path ? pane.path : (p.startPath ?? p.view?.home ?? null), false, remote);
    else if (kept.current) again(1);
    kept.current = undefined;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [remote, ready]);

  // A finished job changed a folder shown: list it again (the selection stays).
  const seenDone = useRef<Set<string> | null>(null);
  useEffect(() => {
    const done = p.jobs.filter((j) => j.state === 'done' || j.state === 'failed' || j.state === 'skipped');
    if (seenDone.current === null) {
      seenDone.current = new Set(done.map((j) => j.id));
      return;
    }
    const fresh = done.filter((j) => !seenDone.current!.has(j.id));
    for (const j of fresh) seenDone.current.add(j.id);
    if (!fresh.length) return;
    const dirs = touchedFolders(fresh);
    for (const side of [0, 1] as Side[]) {
      const pane = stRef.current.panes[side];
      const here = pane.listing?.path;
      if (here && dirs.some((d) => d.conn === pane.conn && (d.dir === here || isWithin(here, d.dir)))) void refresh(side);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [p.jobs]);

  // ── the production guard ──
  const guardWrite = async (side: Side, what: string) => {
    if (!prod || st.panes[side].conn === LOCAL) return true;
    return confirm({ title: t('files.prod.title', { name: p.source?.name ?? '' }), message: what, confirmLabel: t('files.prod.go'), variant: 'danger' });
  };

  // ── copy / move ──
  const report = (r: XferCopyResult, move: boolean) => {
    if (r.failed?.length) toast.error(r.failed.map((f) => `${baseAny(f.path)}: ${f.error}`).join('\n'));
    if (r.ids.length) {
      p.onJobsChanged();
      p.onQueueOpen();
    }
    if (r.moved || (move && !r.ids.length)) {
      void refresh(0);
      void refresh(1);
    }
  };
  const transfer = async (from: Side, paths: string[], to: Side, dir: string, move: boolean) => {
    if (!paths.length) return;
    const fromConn = st.panes[from].conn!;
    const toConn = st.panes[to].conn!;
    if (paths.some((x) => fromConn === toConn && (x === dir || isWithin(x, dir)))) {
      toast.error(t('files.intoItself'));
      return;
    }
    if (fromConn === toConn && paths.every((x) => parentAny(x) === dir)) return;
    const n = paths.length === 1 ? baseAny(paths[0]) : t('files.nItems', { count: paths.length });
    if (!(await guardWrite(to, move ? t('files.prod.move', { what: n, dir }) : t('files.prod.copy', { what: n, dir })))) return;
    if (move && !(await guardWrite(from, t('files.prod.moveOut', { what: n })))) return;
    const req: XferCopyRequest = { from: fromConn, paths, to: toConn, dir, policy: 'ask', move };
    try {
      const r = await api.copy(req);
      if (r.conflicts?.length) {
        setConflict({ req, state: startConflicts(r.conflicts) });
        return;
      }
      report(r, move);
    } catch (e) {
      toast.error(errText(e));
    }
  };
  const answer = async (choice: ConflictChoice, all: boolean) => {
    if (!conflict) return;
    const next = answerConflict(conflict.state, choice, all);
    if (!conflictsDone(next)) {
      setConflict({ ...conflict, state: next });
      return;
    }
    setConflict(null);
    const { policy, perItem } = conflictPolicy(next);
    try {
      report(await api.copy({ ...conflict.req, policy, perItem }), !!conflict.req.move);
    } catch (e) {
      toast.error(errText(e));
    }
  };
  // ── upload / download through the OS's dialogs ──
  const DOWNLOAD_DIR = 'envkit.files.downloadDir';
  const download = async (paths: string[]) => {
    if (!paths.length || !ready) return;
    let last: string | undefined;
    try {
      last = localStorage.getItem(DOWNLOAD_DIR) ?? undefined;
    } catch {
      /* none remembered */
    }
    const dir = await envkit.dialog.pickDirectory(last ?? p.roots?.home);
    if (!dir) return;
    try {
      localStorage.setItem(DOWNLOAD_DIR, dir);
    } catch {
      /* next time asks from the home again */
    }
    await transfer(1, paths, 0, dir, false);
  };
  const upload = async (folder: boolean) => {
    const here = st.panes[1].listing?.path;
    if (!here || !ready) return;
    let paths: string[] = [];
    if (folder) {
      const dir = await envkit.dialog.pickDirectory(p.roots?.home);
      if (dir) paths = [dir];
    } else paths = (await envkit.ssh?.sftp.pickUpload().catch(() => [] as string[])) ?? [];
    if (paths.length) onOsDrop(1, paths, here);
  };

  const copyOver = (side: Side, move: boolean) => {
    if (single) {
      if (side === 1 && !move) void download(selectedPaths(st.panes[1]));
      return;
    }
    const to = other(side);
    const dir = st.panes[to].listing?.path;
    if (!dir || !ready) return;
    void transfer(side, selectedPaths(st.panes[side]), to, dir, move);
  };

  // ── row drags between and inside the panes ──
  const onDragRows = (side: Side, names: string[], x: number, y: number) => {
    const here = st.panes[side].listing?.path;
    if (!here) return;
    const paths = names.map((n) => joinAny(here, n));
    const at = (cx: number, cy: number) => {
      const el = document.elementFromPoint(cx, cy);
      const pane = el?.closest<HTMLElement>('[data-pane]');
      const dir = el?.closest<HTMLElement>('[data-dropdir]')?.dataset.dropdir;
      if (!pane || !dir) return null;
      const to = Number(pane.dataset.pane) as Side;
      if (to === side && (paths.includes(dir) || paths.some((x) => isWithin(x, dir)) || dir === here)) return null;
      return { side: to, dir };
    };
    setDrag({ count: names.length, x, y, side, over: at(x, y) });
    const onMove = (m: PointerEvent) => setDrag({ count: names.length, x: m.clientX, y: m.clientY, side, over: at(m.clientX, m.clientY) });
    const end = (e: Event) => {
      const how = e.type === 'pointerup' ? 'drop' : e.type === 'keydown' ? ((e as KeyboardEvent).key === 'Escape' ? 'cancel' : null) : 'cancel';
      if (!how) return;
      window.removeEventListener('pointermove', onMove);
      window.removeEventListener('pointerup', end);
      window.removeEventListener('pointercancel', end);
      window.removeEventListener('keydown', end, true);
      window.removeEventListener('blur', end);
      setDrag(null);
      if (how !== 'drop') return;
      const u = e as PointerEvent;
      const target = at(u.clientX, u.clientY);
      if (!target) return;
      // Inside one side a drag moves (as in Finder / Explorer); across, it copies (Shift: moves).
      const move = target.side === side || u.shiftKey;
      void transfer(side, paths, target.side, target.dir, move);
    };
    window.addEventListener('pointermove', onMove);
    window.addEventListener('pointerup', end);
    window.addEventListener('pointercancel', end);
    window.addEventListener('keydown', end, true);
    window.addEventListener('blur', end);
  };

  const onOsDrop = (side: Side, paths: string[], dir: string | null) => {
    const to = dir ?? st.panes[side].listing?.path;
    if (!to) return;
    const req: XferCopyRequest = { from: LOCAL, paths, to: st.panes[side].conn!, dir: to, policy: 'ask' };
    void (async () => {
      const n = paths.length === 1 ? baseAny(paths[0]) : t('files.nItems', { count: paths.length });
      if (!(await guardWrite(side, t('files.prod.copy', { what: n, dir: to })))) return;
      try {
        const r = await api.copy(req);
        if (r.conflicts?.length) setConflict({ req, state: startConflicts(r.conflicts) });
        else report(r, false);
      } catch (e) {
        toast.error(errText(e));
      }
    })();
  };

  // ── open / edit ──
  const open = (side: Side, e: FilesEntry, edit = false) => {
    const here = st.panes[side].listing?.path;
    if (!here) return;
    const path = joinAny(here, e.name);
    if (entryIsDir(e) && !edit) {
      void load(side, path);
      return;
    }
    if (entryIsDir(e)) return;
    if (st.panes[side].conn === LOCAL) void api.open(path).catch((err) => toast.error(errText(err)));
    else if (sshRemote) setEditor({ path, edit });
    else if (edit) toast.info(t('files.store.noEditor'));
    else if (single) void download([path]);
    else {
      const dir = st.panes[0].listing?.path;
      if (dir) void transfer(side, [path], 0, dir, false);
    }
  };

  /** A search result: into the folder, or to the file in its folder, selected. */
  const goTo = async (side: Side, h: FilesSearchHit) => {
    const dir = h.targetDir ? h.path : parentAny(h.path);
    if (!dir || !(await load(side, dir))) return;
    let row = '';
    if (!h.targetDir) {
      // Nothing may hide the row it goes to.
      dispatch({ type: 'filter', side, filter: null });
      if (h.name.startsWith('.')) dispatch({ type: 'hidden', side, show: true });
      row = ` [data-name="${CSS.escape(h.name)}"]`;
    }
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        const el = document.querySelector<HTMLElement>(`#${uid}-list-${side}${row}`);
        el?.focus({ preventScroll: true });
        if (row && !el) toast.info(t('files.search.notListed', { name: h.name }));
        else if (row) {
          // Only a row that is there: Delete and the others act on what is selected.
          dispatch({ type: 'select', side, sel: { items: new Set([h.name]), anchor: h.name, focus: h.name } });
          el?.scrollIntoView({ block: 'nearest' });
        }
      }),
    );
  };

  // ── rename / new folder / delete ──
  const submitPrompt = async () => {
    if (!prompt) return;
    const conn = st.panes[prompt.side].conn!;
    const here = st.panes[prompt.side].listing?.path;
    const v = prompt.value.trim();
    if (!v || !here) return;
    if (/[\\/]/.test(v) || v === '.' || v === '..') {
      setPrompt({ ...prompt, error: t('files.badName') });
      return;
    }
    try {
      if (prompt.kind === 'mkdir') await api.mkdir(conn, here, v);
      else if (prompt.from && v !== baseAny(prompt.from)) await api.rename(conn, prompt.from, joinAny(here, v));
      setPrompt(null);
      void refresh(prompt.side);
    } catch (e) {
      setPrompt({ ...prompt, error: errText(e) });
    }
  };
  const askRename = async (side: Side, entry?: FilesEntry) => {
    const here = st.panes[side].listing?.path;
    const e = entry ?? st.panes[side].listing?.entries.find((x) => x.name === st.panes[side].sel.focus);
    if (!here || !e) return;
    if (!(await guardWrite(side, t('files.prod.rename', { what: e.name })))) return;
    setPrompt({ kind: 'rename', side, value: e.name, from: joinAny(here, e.name) });
  };
  // At an S3 connection's top level a new folder is a bucket.
  const bucketList = (side: Side) => isBucketList(st.panes[side].conn, st.panes[side].listing?.path);
  const newFolderLabel = (side: Side) => (bucketList(side) ? t('files.menu.newBucket') : t('files.menu.newFolder'));
  const askMkdir = async (side: Side) => {
    if (!st.panes[side].listing) return;
    if (!(await guardWrite(side, t('files.prod.mkdir', { dir: st.panes[side].listing!.path })))) return;
    setPrompt({ kind: 'mkdir', side, value: '' });
  };
  const askDelete = (side: Side, permanent: boolean) => {
    const paths = selectedPaths(st.panes[side]);
    if (!paths.length) return;
    const isLocal = st.panes[side].conn === LOCAL;
    setDelTyped('');
    setDel({ side, paths, permanent: isLocal ? permanent : true, typed: !isLocal && prod ? (p.source?.name ?? '') : null });
  };
  const doDelete = async () => {
    if (!del) return;
    const conn = st.panes[del.side].conn!;
    const typedPath = del.typed && del.paths.length === 1 && del.typed === del.paths[0] ? delTyped : undefined;
    try {
      const r = await api.remove(conn, del.paths, { permanent: del.permanent, typed: typedPath });
      if (r.failed.length) toast.error(r.failed.map((f) => `${baseAny(f.path)}: ${f.error}`).join('\n'));
      setDel(null);
      void refresh(del.side);
    } catch (e) {
      if (errCode(e) === 'PROTECTED' && del.paths.length === 1 && del.typed !== del.paths[0]) {
        setDelTyped('');
        setDel({ ...del, typed: del.paths[0], error: errText(e) });
      } else setDel({ ...del, error: errText(e) });
    }
  };

  // ── bookmarks ──
  const where = (side: Side) => (st.panes[side].conn === LOCAL ? LOCAL : (p.source?.key ?? ''));
  const bookmarkHere = (side: Side) => {
    const path = st.panes[side].listing?.path;
    if (!path) return;
    p.onBookmarks(addBookmark(p.bookmarks, { where: where(side), path }));
    toast.success(t('files.bookmarked', { path }));
  };
  const myMarks = p.bookmarks.filter((b) => b.where === LOCAL || b.where === p.source?.key);

  // ── commands ──
  const run = (side: Side, cmd: FilesCommand, entry?: FilesEntry) => {
    const pane = st.panes[side];
    switch (cmd) {
      case 'open':
        if (entry) open(side, entry);
        return;
      case 'edit':
        if (entry && !entryIsDir(entry)) open(side, entry, true);
        return;
      case 'copy':
        return copyOver(side, false);
      case 'move':
        return copyOver(side, true);
      case 'rename':
        return void askRename(side, entry);
      case 'newFolder':
        return void askMkdir(side);
      case 'delete':
        return askDelete(side, false);
      case 'deletePermanent':
        return askDelete(side, true);
      case 'refresh':
        return void refresh(side);
      case 'hidden':
        return dispatch({ type: 'hidden', side, show: !pane.showHidden });
      case 'switchPane': {
        if (single) return;
        const to = other(side);
        dispatch({ type: 'activate', side: to });
        document.querySelector<HTMLElement>(`#${uid}-list-${to} [tabindex="0"], #${uid}-list-${to}`)?.focus();
        return;
      }
      case 'bookmark':
        return bookmarkHere(side);
      case 'bookmarks':
        return setMarks(true);
      case 'properties': {
        const e = entry ?? pane.listing?.entries.find((x) => x.name === pane.sel.focus);
        if (e && pane.listing) setProps({ side, entry: e, path: joinAny(pane.listing.path, e.name) });
        return;
      }
      case 'copyPath': {
        const paths = selectedPaths(pane);
        const text = paths.length ? paths.join('\n') : (pane.listing?.path ?? '');
        void copyText(text).then((ok) => ok && toast.success(t('files.pathCopied')));
        return;
      }
      case 'path':
        return setSignals((s) => ({ ...s, path: side === 0 ? [s.path[0] + 1, s.path[1]] : [s.path[0], s.path[1] + 1] }));
      case 'filter':
        return setSignals((s) => ({ ...s, filter: side === 0 ? [s.filter[0] + 1, s.filter[1]] : [s.filter[0], s.filter[1] + 1] }));
    }
  };

  const rowActions = (side: Side) => (e: FilesEntry): ContextAction[] => {
    const isLocal = st.panes[side].conn === LOCAL;
    const dir = entryIsDir(e);
    const here = st.panes[side].listing?.path ?? '';
    const toName = name(other(side));
    const list: ContextAction[] = [
      { id: 'open', label: t('files.menu.open'), icon: dir ? 'folder' : 'file', shortcut: 'Enter', onSelect: () => open(side, e) },
      ...(!dir ? [{ id: 'edit', label: t('files.menu.edit'), icon: 'edit' as const, shortcut: filesShortcut('edit', mac), onSelect: () => open(side, e, true) }] : []),
      ...(isLocal ? [{ id: 'reveal', label: t('files.menu.reveal'), icon: 'external' as const, onSelect: () => void api.open(joinAny(here, e.name), true).catch((err) => toast.error(errText(err))) }] : []),
      ...(single
        ? [{ id: 'download', label: t('files.download'), icon: 'download' as const, shortcut: filesShortcut('copy', mac), separatorBefore: true, disabled: !ready, onSelect: () => copyOver(side, false) }]
        : [
            { id: 'copy', label: t('files.menu.copyTo', { name: toName }), icon: 'copy' as const, shortcut: filesShortcut('copy', mac), separatorBefore: true, disabled: !ready, onSelect: () => copyOver(side, false) },
            { id: 'move', label: t('files.menu.moveTo', { name: toName }), icon: 'scissors' as const, shortcut: filesShortcut('move', mac), disabled: !ready, onSelect: () => copyOver(side, true) },
          ]),
      { id: 'rename', label: t('files.menu.rename'), icon: 'edit', shortcut: filesShortcut('rename', mac), separatorBefore: true, onSelect: () => void askRename(side, e) },
      { id: 'mkdir', label: newFolderLabel(side), icon: 'folderPlus', shortcut: filesShortcut('newFolder', mac), onSelect: () => void askMkdir(side) },
      { id: 'copyPath', label: t('files.menu.copyPath'), icon: 'clipboard', shortcut: filesShortcut('copyPath', mac), onSelect: () => run(side, 'copyPath') },
      { id: 'props', label: t('files.menu.properties'), icon: 'levelInfo', shortcut: filesShortcut('properties', mac), onSelect: () => run(side, 'properties', e) },
      { id: 'delete', label: isLocal ? t('files.menu.trash', { context: bin }) : t('files.menu.delete'), icon: 'trash', danger: true, separatorBefore: true, shortcut: filesShortcut('delete', mac), onSelect: () => askDelete(side, false) },
      ...(isLocal ? [{ id: 'deleteNow', label: t('files.menu.deletePermanent'), icon: 'trash' as const, danger: true, shortcut: filesShortcut('deletePermanent', mac), onSelect: () => askDelete(side, true) }] : []),
    ];
    return list;
  };
  const listActions = (side: Side) => (): ContextAction[] => [
    ...(side === 1 && remote ? [{ id: 'upload', label: t('files.uploadFiles'), icon: 'upload' as const, disabled: !ready, onSelect: () => void upload(false) }] : []),
    { id: 'mkdir', label: newFolderLabel(side), icon: 'folderPlus', shortcut: filesShortcut('newFolder', mac), onSelect: () => void askMkdir(side) },
    { id: 'refresh', label: t('files.refresh'), icon: 'refresh', shortcut: filesShortcut('refresh', mac), onSelect: () => void refresh(side) },
    { id: 'bookmark', label: t('files.menu.bookmark'), icon: 'star', shortcut: filesShortcut('bookmark', mac), onSelect: () => bookmarkHere(side) },
    { id: 'copyPath', label: t('files.menu.copyPath'), icon: 'clipboard', onSelect: () => run(side, 'copyPath') },
  ];

  const whereLocal = (
    <span className="fv-whereline">
      <span className="fv-where-ic" aria-hidden>
        <Icon name="monitor" size={15} />
      </span>
      <span className="fv-where-name">{t('files.thisComputer')}</span>
      {p.roots && p.roots.roots.length > 1 && (
        <Dropdown
          controlSize="sm"
          dir="ltr"
          className="fv-drive"
          ariaLabel={t('files.drive')}
          placeholder={t('files.drive')}
          value={p.roots.roots.find((r) => st.panes[0].listing?.path.startsWith(r.path))?.path ?? ''}
          options={p.roots.roots.map((r) => ({ value: r.path, label: r.name }))}
          onChange={(v) => void load(0, v)}
        />
      )}
    </span>
  );
  const whereRemote = (
    <span className="fv-whereline">
      <span className="fv-where-ic" aria-hidden>
        <Icon name={p.source?.icon ?? 'server'} size={15} />
      </span>
      <span className="ssh-trunc fv-where-name">{p.source?.name}</span>
      {p.env && <EnvChip env={p.env} />}
      {p.source?.sub && (
        <span className="ssh-trunc fv-where-sub" dir="ltr">
          {p.source.sub}
        </span>
      )}
      {p.source?.insecure && <span className="fv-where-plain">{t('files.store.plainChip')}</span>}
      {p.view && p.view.via.length > 0 && <span className="fv-where-via">{t('ssh.jump.via', { name: p.view.via.join(' → ') })}</span>}
    </span>
  );
  const selRemote = st.panes[1].sel.items.size > 0;
  const remoteTools = remote ? (
    <>
      <OverflowMenu
        size="sm"
        className="fv-upload"
        label={t('files.upload')}
        triggerText={t('files.upload')}
        triggerIcon="upload"
        disabled={!ready || !st.panes[1].listing}
        items={[
          { id: 'files', label: t('files.uploadFiles'), icon: 'file', onSelect: () => void upload(false) },
          { id: 'folder', label: t('files.uploadFolder'), icon: 'folder', onSelect: () => void upload(true) },
        ]}
      />
      <Button
        size="sm"
        variant="ghost"
        className="fv-toolbtn"
        disabled={!ready || !selRemote}
        onClick={() => void download(selectedPaths(st.panes[1]))}
        // Named also when a narrow pane hides the text (files.css).
        aria-label={t('files.download')}
        title={selRemote ? undefined : t('files.downloadHint')}
      >
        <Icon name="download" size={14} />
        <span className="fv-toollabel">{t('files.download')}</span>
      </Button>
      <span className="fv-sep" aria-hidden />
    </>
  ) : undefined;

  const moveTarget = (side: Side) => (drag?.over?.side === side ? drag.over.dir : null);
  const pane = (side: Side) => {
    const isRemote = side === 1 && !!remote;
    return (
      <Pane
        side={side}
        pane={st.panes[side]}
        active={st.active === side}
        mac={mac}
        label={name(side)}
        where={isRemote ? whereRemote : whereLocal}
        tools={isRemote ? remoteTools : undefined}
        columns={p.columns}
        onColumns={p.onColumns}
        idPrefix={uid}
        scrollKey={p.memoKey ? `${p.memoKey}:${side}` : undefined}
        cover={
          isRemote && !ready ? (
            p.view ? (
              <ConnectState view={p.view} localService={p.source?.localService} />
            ) : (
              <div className="fv-pane-msg" role="status">
                <Spinner />
                <p className="m-0 text-text-secondary">{t('files.connecting', { name: p.source?.name ?? '' })}</p>
              </div>
            )
          ) : undefined
        }
        moveTarget={moveTarget(side)}
        dispatch={dispatch}
        onCommand={(cmd, e) => run(side, cmd, e)}
        onOpen={(e) => open(side, e)}
        onNavigate={(path) => void load(side, path)}
        onGo={(h) => void goTo(side, h)}
        rowActions={rowActions(side)}
        listActions={listActions(side)}
        onDragRows={(names, x, y) => onDragRows(side, names, x, y)}
        onOsDrop={(paths, dir) => onOsDrop(side, paths, dir)}
        editPathSignal={signals.path[side]}
        filterSignal={signals.filter[side]}
        lang={i18n.language}
      />
    );
  };

  const delName = del ? (del.paths.length === 1 ? baseAny(del.paths[0]) : t('files.nItems', { count: del.paths.length })) : '';
  const delLocal = del ? st.panes[del.side].conn === LOCAL : false;
  return (
    <div className="fv-commander">
      <div className={cn('fv-panes', single && 'single')}>
        {!single && pane(0)}
        {pane(1)}
      </div>
      {drag && (
        <div className="fv-dragchip" style={{ left: drag.x + 12, top: drag.y + 12 }} aria-hidden>
          <Icon name={drag.over && drag.over.side !== drag.side ? 'copy' : 'scissors'} size={12} />
          {t('files.nItems', { count: drag.count })}
        </div>
      )}
      {conflict && <ConflictDialog key={conflict.state.index} state={conflict.state} lang={i18n.language} onAnswer={(c, all) => void answer(c, all)} onCancel={() => setConflict(null)} />}
      {prompt && (
        <Modal open onClose={() => setPrompt(null)} title={prompt.kind === 'mkdir' ? (bucketList(prompt.side) ? t('files.newBucketTitle') : t('files.newFolderTitle')) : t('files.renameTitle')} className="max-w-md">
          <form
            className="flex flex-col gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              void submitPrompt();
            }}
          >
            <Input
              autoFocus
              dir="ltr"
              aria-label={t('files.nameLabel')}
              value={prompt.value}
              onFocus={(e) => {
                const v = e.target.value;
                const dot = v.lastIndexOf('.');
                e.target.setSelectionRange(0, prompt.kind === 'rename' && dot > 0 ? dot : v.length);
              }}
              onChange={(e) => setPrompt({ ...prompt, value: e.target.value, error: undefined })}
              aria-invalid={!!prompt.error}
            />
            {prompt.error && <p className="m-0 text-sm text-danger">{prompt.error}</p>}
            {prod && st.panes[prompt.side].conn !== LOCAL && <p className="m-0 text-xs text-danger">{t('files.prod.note', { name: p.source?.name ?? '' })}</p>}
            <div className="flex flex-wrap justify-end gap-2">
              <Button variant="ghost" onClick={() => setPrompt(null)}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="primary" disabled={!prompt.value.trim()}>
                {prompt.kind === 'mkdir' ? t('files.create') : t('files.menu.rename')}
              </Button>
            </div>
          </form>
        </Modal>
      )}
      {del && (
        <Modal open onClose={() => setDel(null)} title={delLocal && !del.permanent ? t('files.del.trashTitle', { context: bin }) : t('files.del.title')} className="max-w-md" guardChanges={false}>
          <form
            className="flex flex-col gap-3"
            onSubmit={(e) => {
              e.preventDefault();
              if (!del.typed || delTyped.trim() === del.typed) void doDelete();
            }}
          >
            <p className="m-0 text-sm">{delLocal && !del.permanent ? t('files.del.trashBody', { what: delName, count: del.paths.length, context: bin }) : delLocal ? t('files.del.permanentBody', { what: delName, count: del.paths.length }) : t('files.del.remoteBody', { what: delName, count: del.paths.length, name: p.source?.name ?? '' })}</p>
            {del.typed && (
              <>
                {del.typed === del.paths[0] && del.paths.length === 1 ? (
                  <p className="m-0 text-sm text-danger">{t('files.del.typePath')}</p>
                ) : (
                  <NameToType id="delete-server-name" className="text-sm text-danger" name={del.typed} text={(slot) => t('files.del.typeName', { name: slot })} />
                )}
                <Input autoFocus dir="ltr" aria-label={t('files.del.typeLabel')} value={delTyped} onChange={(e) => setDelTyped(e.target.value)} placeholder={del.typed} />
              </>
            )}
            {del.error && <p className="m-0 text-sm text-danger">{del.error}</p>}
            <div className="flex flex-wrap justify-end gap-2">
              <Button variant="ghost" onClick={() => setDel(null)}>
                {t('common.cancel')}
              </Button>
              <Button type="submit" variant="danger" disabled={!!del.typed && delTyped.trim() !== del.typed}>
                {delLocal && !del.permanent ? t('files.menu.trash', { context: bin }) : t('files.menu.delete')}
              </Button>
            </div>
          </form>
        </Modal>
      )}
      {props && (
        <Modal open onClose={() => setProps(null)} title={t('files.props.title')} className="max-w-md" guardChanges={false}>
          <dl className="fv-props">
            <dt>{t('ssh.col.name')}</dt>
            <dd dir="ltr">{props.entry.name}</dd>
            <dt>{t('files.props.where')}</dt>
            <dd dir="ltr">{props.path}</dd>
            <dt>{t('files.props.kind')}</dt>
            <dd>{props.entry.kind === 'link' ? t('files.props.link', { target: props.entry.target ?? '' }) : entryIsDir(props.entry) ? t('files.props.folder') : t('files.props.file')}</dd>
            {!entryIsDir(props.entry) && (
              <>
                <dt>{t('ssh.col.size')}</dt>
                <dd dir="ltr">{formatSize(props.entry.size)}</dd>
              </>
            )}
            <dt>{t('ssh.col.modified')}</dt>
            <dd>{fileDate(props.entry.mtime, i18n.language) || '—'}</dd>
            {typeof props.entry.perm === 'number' && (
              <>
                <dt>{t('ssh.colPerms')}</dt>
                <dd dir="ltr">
                  {permString(props.entry.perm)} {formatOctal(props.entry.perm)}
                </dd>
              </>
            )}
            {(props.entry.owner || typeof props.entry.uid === 'number') && (
              <>
                <dt>{t('files.props.owner')}</dt>
                <dd dir="ltr">{[props.entry.owner ?? props.entry.uid, props.entry.group ?? props.entry.gid].filter((x) => x !== undefined && x !== null).join(':')}</dd>
              </>
            )}
          </dl>
          <div className="mt-4 flex justify-end">
            <Button variant="ghost" onClick={() => void copyText(props.path).then((ok) => ok && toast.success(t('files.pathCopied')))}>
              <Icon name="clipboard" size={14} />
              {t('files.menu.copyPath')}
            </Button>
          </div>
        </Modal>
      )}
      {marks && (
        <Modal open onClose={() => setMarks(false)} title={t('files.bookmarks')} className="max-w-md" guardChanges={false}>
          {myMarks.length === 0 ? (
            <p className="m-0 text-sm text-text-secondary">{t('files.noBookmarks', { key: filesShortcut('bookmark', mac) })}</p>
          ) : (
            <ul className="fv-marklist">
              {myMarks.map((b) => {
                const side: Side = b.where === LOCAL ? 0 : 1;
                return (
                  <li key={`${b.where}\n${b.path}`}>
                    <button
                      type="button"
                      className="fv-mark"
                      onClick={() => {
                        setMarks(false);
                        void load(side, b.path);
                      }}
                    >
                      <Icon name={b.where === LOCAL ? 'monitor' : 'server'} size={14} aria-hidden />
                      <span className="ssh-trunc" dir="ltr">
                        {b.path}
                      </span>
                    </button>
                    <IconButton size="sm" label={t('files.removeBookmark')} onClick={() => p.onBookmarks(p.bookmarks.filter((x) => !(x.where === b.where && x.path === b.path)))}>
                      <Icon name="dismiss" size={12} />
                    </IconButton>
                  </li>
                );
              })}
            </ul>
          )}
        </Modal>
      )}
      {editor && remote && sshRemote && (
        <div className="fv-editor">
          <Suspense fallback={null}>
            <FileEditor
              tab={remote}
              path={editor.path}
              edit={editor.edit}
              onClose={() => setEditor(null)}
              onDownload={() => {
                const dir = st.panes[0].listing?.path;
                if (single) void download([editor.path]);
                else if (dir) void transfer(1, [editor.path], 0, dir, false);
              }}
              onSaved={() => void refresh(1)}
            />
          </Suspense>
        </div>
      )}
      {dialog}
    </div>
  );
}
