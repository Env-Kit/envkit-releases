/**
 * Servers → SSH: one tab's terminal (xterm.js 6, loaded with this chunk only). The tab lives in
 * envkitd; this view attaches to its stream (the scrollback first, then live output) and detaches
 * when it goes away. Drawn bytes are acknowledged to the daemon (its flow control), so a flood of
 * output never piles up in the page.
 *
 * Keys (lib/terminal-keys.ts): everything goes to the shell (Ctrl+A/E/R/W/U/K/L/D/Z/B, Alt+…,
 * F-keys) and nothing to the app or the webview, except copy (Ctrl+C with a selection,
 * Ctrl+Shift+C; Cmd+C on a Mac), paste (Ctrl+V, Ctrl+Shift+V, Shift+Insert; Cmd+V), find
 * (Ctrl+Shift+F; Cmd+F), the snippet picker (Ctrl+Shift+P; Cmd+Shift+P) and the tab keys
 * (Ctrl+Tab, Ctrl+Shift+T / W), and the split-pane keys (Ctrl+Shift+D / E / Arrow / Enter; Cmd+D…).
 * Ctrl+C without a selection
 * is the shell's interrupt. Right-click copies a selection, or pastes when there is none. A link
 * opens with Ctrl+click (Cmd+click). A paste of several lines asks first.
 *
 * Broadcast input (lib/ssh-broadcast.ts, Ctrl+Shift+B / Cmd+Shift+B): what the user types or
 * pastes here is also sent to the other receiving panes, by the same ssh.input as typing. Only
 * the user's own input: xterm's answers to the program (cursor, focus and mouse reports) stay here.
 */
import { useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { Terminal as XTerm } from '@xterm/xterm';
import type { SearchAddon } from '@xterm/addon-search';
import type { SshStreamEvent } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { Button, IconButton, Input } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { isSoftwareRenderer } from '@/lib/gpu';
import { copyText } from '@/lib/clipboard';
import { uploadPastedImage } from '@/lib/ssh-paste-image';
import { macControlSequence, opensTerminalLink, paneCommand, routeTerminalKey, terminalRightClick, type PaneCommand } from '@/lib/terminal-keys';
import { terminalLinkTarget, urlAtColumn } from '@/lib/terminal-link';
import { altScreenWheel } from '@/lib/terminal-wheel';
import { sshTabs } from '@/lib/ssh';
import { createUserGate, forTarget, isMultiLine, sshBroadcast } from '@/lib/ssh-broadcast';
import { createTermCache, type CachedSession } from './term-cache';
import { terminalTheme } from '@/lib/terminal-theme';

const MONO = 'ui-monospace, SFMono-Regular, Menlo, Consolas, "Liberation Mono", monospace';
const ACK_EVERY = 64 * 1024;

const themeFor = (dark: boolean) => terminalTheme(dark);

const isDark = () => document.documentElement.classList.contains('dark');
const isMac = () => /Macintosh|Mac OS X/.test(navigator.userAgent);

/** What the tab view can do with its terminal once it is attached. */
export interface TerminalHandle {
  focus: () => void;
  /** Types text as a paste (bracketed when the shell asked for it), without the several-lines
   * question: the caller already asked (the snippet picker). Line ends become Enter. */
  paste: (text: string) => void;
  /** Raw input to the shell (Enter is '\r'). */
  send: (data: string) => void;
}

/** What a mounted view gives its tab's kept terminal (term-cache.ts): where its asks and events go. */
interface TermView {
  onEvent: (ev: SshStreamEvent) => void;
  onReady: (h: TerminalHandle) => void;
  onFocus: () => void;
  onPane: (cmd: PaneCommand) => void;
  onSnippets: () => void;
  onBroadcast: () => void;
  find: () => void;
  pasteAsk: (text: string) => void;
  linkAsk: (url: string) => void;
  imageNote: (note: { busy: boolean; text: string } | null) => void;
  t: (key: string, opts?: Record<string, unknown>) => string;
  focused: () => boolean;
}

interface TermSession extends CachedSession<TermView> {
  readonly term: XTerm;
  readonly search: SearchAddon;
  /** Types text as the user's paste (so a broadcast sends it on too). */
  paste: (text: string) => void;
}

/** Whether a tab's session is connected now (a broadcast never types into one that isn't). */
const isConnected = (tab: string) => sshTabs.get().tabs.some((x) => x.tab === tab && x.state.phase === 'connected');

/** Events kept for the next view while none shows the tab (a long transfer: its last states matter). */
const KEEP_EVENTS = 200;

/** The open tabs' terminals, kept while each tab is open (term-cache.ts). */
const terms = createTermCache<TermView, TermSession>();
// A tab that is no longer open (closed here, or gone from envkitd) takes its parked terminal with
// it; one still on screen goes when its view unmounts.
sshTabs.subscribe(() => terms.prune(sshTabs.get().tabs.map((x) => x.tab)));

/** The tab's terminal: xterm opened into `el` (kept by term-cache.ts), attached to the tab's stream. */
async function openSession(api: NonNullable<typeof envkit.ssh>, tab: string, el: HTMLElement): Promise<TermSession> {
  let bound: TermView | null = null;
  const view = () => bound;
  const t = (k: string, o?: Record<string, unknown>) => bound?.t(k, o) ?? k;
  let disposed = false;
  let dead = false;
  let detach: (() => void) | null = null;
  let handle: TerminalHandle | null = null;
  const cleanups: (() => void)[] = [];
  const kept: SshStreamEvent[] = [];
  const emit = (ev: SshStreamEvent) => {
    // The stream ended here (another window took the tab, a reload): the next view attaches again.
    if (ev.type === 'detached') dead = true;
    if (bound) bound.onEvent(ev);
    else {
      kept.push(ev);
      if (kept.length > KEEP_EVENTS) kept.shift();
    }
  };
  let term: XTerm | null = null;
  let search: SearchAddon | null = null;
  // Whether onData is the user's own key, text input or paste (see onData below).
  const user = createUserGate((fn) => {
    const id = window.setTimeout(fn, 0);
    return () => window.clearTimeout(id);
  });
  const asUser = (fn: () => void) => user.run(fn);
  /** Broadcast: the user's input here goes to the other receiving panes too (lib/ssh-broadcast.ts). */
  const mirror = (data: string) => {
    for (const to of sshBroadcast.mirrorOf(tab, isConnected)) {
      api.input(to, forTarget(data, !!terms.session(to)?.term.modes.bracketedPasteMode));
    }
  };
  const session: TermSession = {
    get term() {
      return term!;
    },
    get search() {
      return search!;
    },
    get dead() {
      return dead;
    },
    paste(text) {
      const x = term;
      if (x) asUser(() => x.paste(text));
    },
    bind(v) {
      bound = v;
      if (!v) return;
      for (const ev of kept.splice(0)) v.onEvent(ev);
      if (handle) v.onReady(handle);
    },
    dispose() {
      if (disposed) return;
      disposed = true;
      bound = null;
      detach?.();
      for (const c of cleanups) c();
      term?.dispose();
    },
  };
    const [{ Terminal }, { FitAddon }, { SearchAddon }, { WebLinksAddon }, { Unicode11Addon }] = await Promise.all([
      import('@xterm/xterm'),
      import('@xterm/addon-fit'),
      import('@xterm/addon-search'),
      import('@xterm/addon-web-links'),
      import('@xterm/addon-unicode11'),
    ]);
    let openedAt = 0;
    let modHeld: (ev: MouseEvent) => boolean = (ev) => opensTerminalLink(ev, isMac());
    term = new Terminal({ fontFamily: MONO, fontSize: 13, lineHeight: 1.2, cursorBlink: true, scrollback: 10000, allowProposedApi: true, theme: themeFor(isDark()), macOptionIsMeta: true, rightClickSelectsWord: false,
      // Without a handler xterm asks with window.confirm, which the dialog plugin turns into
      // a refused IPC call (and an always-true Promise).
      // Like plain URLs: Ctrl+click (Cmd+click on a Mac) only, then the ask (its text may
      // point elsewhere).
      linkHandler: {
        activate: (e, uri) => {
          // The Ctrl+click listener below already opened the URL drawn there.
          if (!modHeld(e) || Date.now() - openedAt < 500) return;
          const url = terminalLinkTarget(uri);
          if (url) view()?.linkAsk(url);
        },
        hover: () => {
          el.title = t(isMac() ? 'ssh.linkHintMac' : 'ssh.linkHint');
        },
        leave: () => {
          el.title = '';
        },
      },
    });
    const fit = new FitAddon();
    search = new SearchAddon();
    term.loadAddon(fit);
    term.loadAddon(search);
    // A link opens with Ctrl+click (Cmd+click on a Mac) in the system browser (the mouseup
    // listener after term.open); a plain click still selects. The addon only underlines a link
    // and says so on hover: it opens nothing, so a link never opens twice.
    const mac = isMac();
    term.loadAddon(
      new WebLinksAddon(
        () => {},
        {
          hover: () => {
            el.title = t(mac ? 'ssh.linkHintMac' : 'ssh.linkHint');
          },
          leave: () => {
            el.removeAttribute('title');
          },
        },
      ),
    );
    const uni = new Unicode11Addon();
    term.loadAddon(uni);
    term.unicode.activeVersion = '11';
    term.open(el);
    // Wheel on the alternate screen (nano, less, man): arrow keys, as Terminal.app / iTerm2 do
    // (lib/terminal-wheel.ts). Capture phase on the pane, before xterm's own wheel handling.
    let wheelCarry = 0;
    const onWheel = (ev: WheelEvent) => {
      const x = term;
      if (!x) return;
      const r = altScreenWheel(
        ev,
        {
          alternate: x.buffer.active.type === 'alternate',
          mouseTracking: x.modes.mouseTrackingMode !== 'none',
          appCursor: x.modes.applicationCursorKeysMode,
          rows: x.rows,
          cellHeight: el.clientHeight && x.rows ? el.clientHeight / x.rows : 16,
        },
        wheelCarry,
      );
      if (!r) return;
      wheelCarry = r.carry;
      ev.preventDefault();
      ev.stopPropagation();
      if (r.data) x.input(r.data, true);
    };
    el.addEventListener('wheel', onWheel, { capture: true, passive: false });
    cleanups.push(() => el.removeEventListener('wheel', onWheel, true));
    // Ctrl+click reads the URL under the pointer from the buffer itself: xterm's own link
    // activation needs a hover it detected first, and gets none while a program (tmux, vim)
    // tracks the mouse. Capture phase, so it runs before xterm's handlers.
    // Ctrl (Cmd) as the keyboard reported it. Over Remote Desktop the mouse events can carry
    // ctrlKey=false while Ctrl is down (for example keydown Control, then a click
    // with ctrl=false), so a press counts too. Held for at most 10 s, in case its keyup is lost.
    let modDownAt = 0;
    const modKey = mac ? 'Meta' : 'Control';
    // Some remote-desktop clients send Ctrl only AFTER the click (for example
    // mousedown/mouseup with ctrl=false, then keydown+keyup Control). A Ctrl press right after a
    // plain click on a URL (nothing selected) opens that URL.
    let lastPlain: { url: string; at: number } | null = null;
    const onModKey = (e: KeyboardEvent) => {
      if (e.key !== modKey) return;
      modDownAt = e.type === 'keydown' ? Date.now() : 0;
      if (e.type === 'keydown' && !e.repeat && lastPlain && Date.now() - lastPlain.at < 800 && !term.hasSelection()) {
        const { url } = lastPlain;
        lastPlain = null;
        openedAt = Date.now();
        void envkit.shell.openExternal(url).catch(() => {});
      }
    };
    const onBlurMod = () => {
      modDownAt = 0;
    };
    window.addEventListener('keydown', onModKey, true);
    window.addEventListener('keyup', onModKey, true);
    window.addEventListener('blur', onBlurMod);
    cleanups.push(() => {
      window.removeEventListener('keydown', onModKey, true);
      window.removeEventListener('keyup', onModKey, true);
      window.removeEventListener('blur', onBlurMod);
    });
    modHeld = (ev) => opensTerminalLink(ev, mac) || (modDownAt > 0 && Date.now() - modDownAt < 10_000);
    const urlUnder = (ev: MouseEvent): string | null => {
      const screen = el.querySelector('.xterm-screen');
      if (!screen) return null;
      const r = screen.getBoundingClientRect();
      const col = Math.floor(((ev.clientX - r.left) / r.width) * term.cols);
      const row = Math.floor(((ev.clientY - r.top) / r.height) * term.rows);
      if (col < 0 || row < 0 || col >= term.cols || row >= term.rows) return null;
      const buf = term.buffer.active;
      // A URL may run over wrapped rows: join the whole logical line.
      let start = buf.viewportY + row;
      while (start > 0 && buf.getLine(start)?.isWrapped) start--;
      let text = '';
      for (let y = start; y === start || buf.getLine(y)?.isWrapped; y++) {
        const line = buf.getLine(y);
        if (!line) break;
        text += line.translateToString(false);
      }
      return urlAtColumn(text, (buf.viewportY + row - start) * term.cols + col);
    };
    const onLinkClick = (ev: MouseEvent) => {
      if (ev.button !== 0) return;
      if (!modHeld(ev)) {
        const url = urlUnder(ev);
        lastPlain = url ? { url, at: Date.now() } : null;
        return;
      }
      const url = urlUnder(ev);
      if (!url) return;
      lastPlain = null;
      ev.preventDefault();
      ev.stopPropagation();
      openedAt = Date.now();
      void envkit.shell.openExternal(url).catch(() => {});
    };
    el.addEventListener('mouseup', onLinkClick, true);
    cleanups.push(() => el.removeEventListener('mouseup', onLinkClick, true));
    // WebGL only on a real GPU (lib/gpu.ts); the DOM renderer otherwise, and after a lost context.
    if (!isSoftwareRenderer()) {
      try {
        const { WebglAddon } = await import('@xterm/addon-webgl');
        if (!disposed) {
          const gl = new WebglAddon();
          gl.onContextLoss(() => gl.dispose());
          term.loadAddon(gl);
        }
      } catch {
        /* the DOM renderer stays */
      }
    }
    const doFit = () => {
      if (el.clientWidth > 0 && el.clientHeight > 0) {
        try {
          fit.fit();
        } catch {
          /* not laid out yet */
        }
      }
    };
    doFit();

    // Keys: the shell gets them, nothing else does (lib/terminal-keys.ts).
    // Through the shell first: WebView2 refuses navigator.clipboard.readText() ("Read permission
    // denied"), which made right-click and Ctrl+V paste nothing.
    // No text but a screenshot: it goes up to the server and its path is typed (pasteImage).
    const readClipboard = () =>
      void (envkit.shell.readClipboard ? envkit.shell.readClipboard() : navigator.clipboard.readText())
        .catch(() => navigator.clipboard.readText())
        .catch(() => '')
        .then((text) => (text ? paste(text) : pasteImage()))
        .catch(() => {});
    const pasteImage = async () => {
      const local = envkit.shell.saveClipboardImage ? await envkit.shell.saveClipboardImage().catch(() => null) : null;
      if (!local || disposed) return;
      view()?.imageNote({ busy: true, text: t('ssh.pasteImageUploading') });
      try {
        const remote = await uploadPastedImage(api.sftp, tab, local);
        if (disposed) return;
        view()?.imageNote(null);
        asUser(() => term.paste(remote));
        term.focus();
      } catch (e) {
        if (!disposed) view()?.imageNote({ busy: false, text: t('ssh.pasteImageFailed', { error: e instanceof Error ? e.message : String(e) }) });
      }
    };
    const copySelection = () => {
      void copyText(term.getSelection());
      term.clearSelection();
    };
    term.attachCustomKeyEventHandler((e) => {
      const action = routeTerminalKey(e, { mac, hasSelection: term.hasSelection() });
      // macOS: a Control chord goes to the shell as its control byte, sent here from the physical
      // key (macControlSequence). xterm's own mapping reads keyCode, which WKWebView can report
      // as one it drops; nothing else (a menu, the webview's editing commands) may take it.
      const ctl = mac && action === 'shell' ? macControlSequence(e) : null;
      if (ctl !== null) {
        e.preventDefault();
        e.stopPropagation();
        if (e.type === 'keydown') {
          if (term.hasSelection()) term.clearSelection();
          term.input(ctl, true);
        }
        return false;
      }
      if (action === 'shell') {
        // xterm sends it; no app shortcut (Ctrl+B file panel, Alt+1…9) may act on it too.
        if (e.type === 'keydown') e.stopPropagation();
        return true;
      }
      // Not for xterm. 'app' keys go on to the window's own listeners (tab keys).
      if (action === 'app') return false;
      e.preventDefault();
      e.stopPropagation();
      if (e.type !== 'keydown') return false;
      if (action === 'copy') {
        if (term.hasSelection()) copySelection();
      } else if (action === 'paste') readClipboard();
      else if (action === 'find') view()?.find();
      else if (action === 'clear') term.clear();
      else if (action === 'snippets') view()?.onSnippets();
      else if (action === 'broadcast') view()?.onBroadcast();
      else if (action === 'pane') {
        const cmd = paneCommand(e, mac);
        if (cmd) view()?.onPane(cmd);
      }
      return false;
    });
    // Right-click: copy the selection, or paste when there is none. Never a menu.
    const onContextMenu = (ev: MouseEvent) => {
      ev.preventDefault();
      ev.stopPropagation();
      if (terminalRightClick(term.hasSelection()) === 'copy') copySelection();
      else readClipboard();
      term.focus();
    };
    el.addEventListener('contextmenu', onContextMenu, true);
    cleanups.push(() => el.removeEventListener('contextmenu', onContextMenu, true));
    const paste = (text: string) => {
      if (!text) return;
      if (isMultiLine(text)) view()?.pasteAsk(text);
      else asUser(() => term.paste(text));
    };

    // A key, typed text (IME, dead keys) or a paste event: xterm turns it into onData in the same
    // event, so the flag set here (capture, before xterm's own listeners) marks it as the user's.
    // Cleared after the event; xterm's answers to the program come from writes, never in it.
    const markUser = () => user.mark();
    const USER_EVENTS = ['keydown', 'keypress', 'beforeinput', 'input', 'compositionend', 'paste'] as const;
    for (const type of USER_EVENTS) el.addEventListener(type, markUser, true);
    cleanups.push(() => {
      for (const type of USER_EVENTS) el.removeEventListener(type, markUser, true);
      user.dispose();
    });
    term.onData((d) => {
      api.input(tab, d);
      if (user.active) mirror(d);
    });
    // A divider drag resizes the pane many times a second: the server hears the last size only
    // (no SIGWINCH storm for vim / htop).
    let resizeTimer: number | undefined;
    term.onResize(({ cols, rows }) => {
      window.clearTimeout(resizeTimer);
      resizeTimer = window.setTimeout(() => api.resize(tab, cols, rows), 80);
    });
    cleanups.push(() => window.clearTimeout(resizeTimer));
    // One fit per frame at most, whatever the observer reports.
    let fitFrame = 0;
    const ro = new ResizeObserver(() => {
      if (fitFrame) return;
      fitFrame = requestAnimationFrame(() => {
        fitFrame = 0;
        doFit();
      });
    });
    ro.observe(el);
    cleanups.push(() => {
      ro.disconnect();
      cancelAnimationFrame(fitFrame);
    });
    const onTermFocus = () => view()?.onFocus();
    term.textarea?.addEventListener('focus', onTermFocus);
    cleanups.push(() => term.textarea?.removeEventListener('focus', onTermFocus));
    const mo = new MutationObserver(() => {
      term.options.theme = themeFor(isDark());
    });
    // A supporter theme switch changes the colours too (html[data-supporter-theme]).
    mo.observe(document.documentElement, { attributes: true, attributeFilter: ['class', 'data-supporter-theme'] });
    cleanups.push(() => mo.disconnect());

    // The stream: bytes into the terminal, acknowledged once drawn.
    let unacked = 0;
    let ackTimer: number | undefined;
    const flushAck = () => {
      window.clearTimeout(ackTimer);
      ackTimer = undefined;
      if (unacked > 0) {
        api.ack(tab, unacked);
        unacked = 0;
      }
    };
    const att = api.attach(
      tab,
      (bytes) => {
        term.write(bytes, () => {
          unacked += bytes.length;
          if (unacked >= ACK_EVERY) flushAck();
          else if (ackTimer === undefined) ackTimer = window.setTimeout(flushAck, 100);
        });
      },
      (ev) => emit(ev),
    );
    detach = att.detach;
    cleanups.push(() => window.clearTimeout(ackTimer));
    try {
      await att.ready;
    } catch (e) {
      emit({ type: 'state', state: { phase: 'failed', reason: e instanceof Error ? e.message : String((e as { message?: string })?.message ?? e) } });
      dead = true;
      return session;
    }
    // The scrollback is raw bytes: a full-screen program (vim, htop) repaints only on a size
    // change, so a 1-column nudge first, then the real size (also when it didn't change).
    if (term.cols > 2) api.resize(tab, term.cols - 1, term.rows);
    api.resize(tab, term.cols, term.rows);
    handle = {
      focus: () => term.focus(),
      paste: (text) => asUser(() => term.paste(text)),
      send: (data) => {
        api.input(tab, data);
        mirror(data);
      },
    };
    const v = view();
    if (v) {
      v.onReady(handle);
      if (v.focused()) term.focus();
    }
    return session;
}

export function TerminalPane({
  tab,
  onEvent,
  onReady,
  onSnippets,
  onBroadcast,
  broadcasting = 0,
  focused = true,
  onFocus,
  onPane,
}: {
  tab: string;
  onEvent: (ev: SshStreamEvent) => void;
  onReady?: (api: TerminalHandle) => void;
  onSnippets?: () => void;
  /** The pane with the keyboard (split panes: only one takes the focus when it mounts). */
  focused?: boolean;
  /** The terminal got the keyboard (a click in it, Tab). */
  onFocus?: () => void;
  /** A split-pane shortcut typed in this terminal. */
  onPane?: (cmd: PaneCommand) => void;
  /** Ctrl+Shift+B (Cmd+Shift+B) typed in this terminal: broadcast input on / off. */
  onBroadcast?: () => void;
  /** Broadcast input: how many panes a paste here goes to (0: this pane only). */
  broadcasting?: number;
}) {
  const { t } = useTranslation();
  const tRef = useRef(t);
  tRef.current = t;
  const host = useRef<HTMLDivElement>(null);
  const eventRef = useRef(onEvent);
  eventRef.current = onEvent;
  const snippetsRef = useRef(onSnippets);
  snippetsRef.current = onSnippets;
  const broadcastRef = useRef(onBroadcast);
  broadcastRef.current = onBroadcast;
  const focusedRef = useRef(focused);
  focusedRef.current = focused;
  const onFocusRef = useRef(onFocus);
  onFocusRef.current = onFocus;
  const onPaneRef = useRef(onPane);
  onPaneRef.current = onPane;
  const onReadyRef = useRef(onReady);
  onReadyRef.current = onReady;
  const searchRef = useRef<SearchAddon | null>(null);
  const termRef = useRef<XTerm | null>(null);
  const [finding, setFinding] = useState(false);
  const [query, setQuery] = useState('');
  const [pasteAsk, setPasteAsk] = useState<string | null>(null);
  // A pasted screenshot on its way to the server, or why it didn't get there.
  const [imageNote, setImageNote] = useState<{ busy: boolean; text: string } | null>(null);
  // An OSC 8 link in the output: its text can hide where it goes, so it is asked here.
  const [linkAsk, setLinkAsk] = useState<string | null>(null);
  const api = envkit.ssh;

  useEffect(() => {
    if (!api || !host.current) return;
    const view: TermView = {
      onEvent: (ev) => eventRef.current(ev),
      onReady: (h) => onReadyRef.current?.(h),
      onFocus: () => onFocusRef.current?.(),
      onPane: (cmd) => onPaneRef.current?.(cmd),
      onSnippets: () => snippetsRef.current?.(),
      onBroadcast: () => broadcastRef.current?.(),
      find: () => setFinding(true),
      pasteAsk: (text) => setPasteAsk(text),
      linkAsk: (url) => setLinkAsk(url),
      imageNote: (note) => setImageNote(note),
      t: (k, o) => String(tRef.current(k, o)),
      focused: () => focusedRef.current,
    };
    let gone = false;
    terms.mount(tab, host.current, view, (el) =>
      openSession(api, tab, el).then((s) => {
        if (!gone) {
          termRef.current = s.term;
          searchRef.current = s.search;
        }
        return s;
      }),
    );
    // A kept terminal: its xterm is there at once, nothing is replayed.
    const kept = terms.session(tab);
    if (kept) {
      termRef.current = kept.term;
      searchRef.current = kept.search;
    }
    return () => {
      gone = true;
      terms.unmount(tab, view);
      // Closed while on screen: nothing will show it again.
      if (!sshTabs.get().tabs.some((x) => x.tab === tab)) terms.dispose(tab);
      termRef.current = null;
      searchRef.current = null;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tab]);

  // The pane that becomes the focused one takes the keyboard (the others keep a hollow cursor).
  useEffect(() => {
    if (focused && termRef.current && !termRef.current.element?.contains(document.activeElement)) termRef.current.focus();
  }, [focused]);

  const find = (back = false) => {
    const s = searchRef.current;
    if (!s || !query) return;
    if (back) s.findPrevious(query);
    else s.findNext(query);
  };

  return (
    <>
      <div ref={host} className="ssh-term" dir="ltr" aria-label={t('ssh.terminalLabel')} />
      {finding && (
        <div className="ssh-search" role="search">
          <Input
            autoFocus
            controlSize="sm"
            value={query}
            placeholder={t('ssh.find')}
            aria-label={t('ssh.find')}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') find(e.shiftKey);
              if (e.key === 'Escape') {
                setFinding(false);
                termRef.current?.focus();
              }
            }}
          />
          <IconButton size="xs" label={t('ssh.findPrev')} onClick={() => find(true)}>
            <Icon name="arrowUp" size={14} />
          </IconButton>
          <IconButton size="xs" label={t('ssh.close')} onClick={() => setFinding(false)}>
            <Icon name="dismiss" size={14} />
          </IconButton>
        </div>
      )}
      {imageNote && (
        <div className="ssh-search" role="status" aria-live="polite">
          <span className="px-1 text-xs">{imageNote.text}</span>
          {!imageNote.busy && (
            <IconButton size="xs" label={t('ssh.close')} onClick={() => setImageNote(null)}>
              <Icon name="dismiss" size={14} />
            </IconButton>
          )}
        </div>
      )}
      {pasteAsk !== null && (
        <div className="ssh-overlay" role="dialog" aria-modal="true" aria-label={t('ssh.pasteTitle')}>
          <div className="ssh-card">
            <h3>{t('ssh.pasteTitle')}</h3>
            <p>{t('ssh.pasteBody', { count: pasteAsk.split(/\r?\n/).length })}</p>
            {broadcasting > 1 && <p className="ssh-bcast-note">{t('ssh.broadcast.pasteNote', { count: broadcasting })}</p>}
            <pre className="ssh-fp m-0 max-h-40 overflow-auto whitespace-pre-wrap">{pasteAsk.slice(0, 2000)}</pre>
            <div className="flex flex-wrap justify-end gap-2">
              <Button size="sm" onClick={() => setPasteAsk(null)}>
                {t('ssh.cancel')}
              </Button>
              <Button
                size="sm"
                variant="primary"
                onClick={() => {
                  terms.session(tab)?.paste(pasteAsk);
                  setPasteAsk(null);
                  termRef.current?.focus();
                }}
              >
                {t('ssh.pasteConfirm')}
              </Button>
            </div>
          </div>
        </div>
      )}
      {linkAsk !== null && (
        <div className="ssh-overlay" role="dialog" aria-modal="true" aria-label={t('ssh.linkTitle')}>
          <div className="ssh-card">
            <h3>{t('ssh.linkTitle')}</h3>
            <p>{t('ssh.linkBody')}</p>
            <pre className="ssh-fp m-0 max-h-40 overflow-auto whitespace-pre-wrap break-all">{linkAsk}</pre>
            <div className="flex flex-wrap justify-end gap-2">
              <Button
                size="sm"
                onClick={() => {
                  setLinkAsk(null);
                  termRef.current?.focus();
                }}
              >
                {t('ssh.cancel')}
              </Button>
              <Button
                size="sm"
                variant="primary"
                onClick={() => {
                  void envkit.shell.openExternal(linkAsk).catch(() => {});
                  setLinkAsk(null);
                  termRef.current?.focus();
                }}
              >
                {t('ssh.linkOpen')}
              </Button>
            </div>
          </div>
        </div>
      )}
    </>
  );
}
