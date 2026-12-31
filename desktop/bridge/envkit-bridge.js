// window.envkit for the Tauri build (Linux and Windows preview).
//
// The renderer in ui is used unmodified; it expects the EnvKitAPI of
// shared/ipc.ts. This file maps the parts milestones 1–3 port onto envkitd's
// operation registry (via the `envkit_op` Tauri command) and answers the rest:
//   - reads the shell needs to boot get honest empty values (no admin UIs, no
//     updates, no share), so pages render instead of spinning or crashing;
//   - `on*` subscriptions return an unsubscribe function;
//   - every other call rejects with code NOT_AVAILABLE_IN_BUILD, which the
//     renderer shows as a toast ("... is not available in this build").
// Status is pushed by envkitd; the renderer's 4 s statusLive() poll is served
// from a cache that each pushed event invalidates, so polling never reaches the engine.
(() => {
  if (window.envkit) return;
  // Top frame only. WebView2 runs init scripts in every frame (wry: "scripts are always added to
  // subframes"), so a Mail message's sandboxed srcdoc frame (lib/mail-html.ts) got a bridge too: its
  // listen/shell_boot/window_hidden calls came from an opaque origin and each logged "Origin header
  // is not a valid URL" with a 500 on ipc.localhost. The frame stays a plain document.
  if (window.self !== window.top) return;

  // A main window rebuilt after an unload (desktop/src/unload.rs) starts hidden with the page's
  // last snapshot (window.__envkitBoot, read by lib/boot-snapshot.ts): the shell shows it once the
  // page has its real content (no boot splash, no page skeleton), so it never fills in on screen.
  // Polled with timers, not animation frames: a window that is not shown yet may get none.
  if (window.__envkitBoot && window.__TAURI_INTERNALS__) {
    const since = Date.now();
    const ready = () => {
      const main = document.querySelector('main');
      const filled = main && (main.textContent || '').trim().length > 20 && !document.querySelector('[data-page-fallback]');
      if (filled) return void window.__TAURI_INTERNALS__.invoke('shell_main_ready').catch(() => {});
      if (Date.now() - since < 5000) setTimeout(ready, 10);
    };
    setTimeout(ready, 10);
  }

  const NA = 'NOT_AVAILABLE_IN_BUILD';
  // Electron's process.platform, from the webview's user agent (WebView2 / WKWebView / WebKitGTK).
  const PLATFORM = /Windows/.test(navigator.userAgent) ? 'win32' : /Macintosh|Mac OS X/.test(navigator.userAgent) ? 'darwin' : 'linux';
  // What an op the engine doesn't have is called in its message (it was the preview's label).
  const PREVIEW = { win32: 'Windows', darwin: 'macOS', linux: 'Linux' }[PLATFORM];
  // envkitd ids ↔ the renderer's runtime names (status.services) and bundled ids
  // (status.bundledServices). MariaDB is the renderer's 'mysql'.
  const RUNTIME = { nginx: 'nginx', php: 'php-fpm', redis: 'redis', mariadb: 'mysql', postgres: 'postgres', mailpit: 'mailpit' };
  const BUNDLED = { mariadb: 'mysql' };
  const FROM_RUNTIME = { nginx: 'nginx', 'php-fpm': 'php', php: 'php', redis: 'redis', mysql: 'mariadb', mariadb: 'mariadb', postgres: 'postgres', mailpit: 'mailpit' };
  const toId = (runtime) => FROM_RUNTIME[runtime] || runtime;
  // The Databases page's engines → envkitd's.
  const DB_ENGINE = { mysql: 'mariadb', postgres: 'postgres' };

  const tauri = () => window.__TAURI__;
  const invoke = (cmd, args) => tauri().core.invoke(cmd, args);
  const currentWindow = () => tauri().window.getCurrentWindow();

  // Electron moves the window by the header's `-webkit-app-region: drag` (.app-drag); WKWebView and
  // WebView2 ignore that property, so a press on a drag area starts the native move here, and a
  // double-click maximizes/restores as the title bar does. Controls inside it (.app-no-drag,
  // buttons, links, fields, menus) keep their clicks.
  const NO_DRAG = '.app-no-drag, button, a, input, select, textarea, label, [role="button"], [role="menu"], [role="menuitem"], [contenteditable="true"]';
  // (parity/gen.mjs evaluates this file with a bare `window`; the guard keeps that working.)
  if (typeof window.addEventListener === 'function') window.addEventListener('mousedown', (e) => {
    if (e.button !== 0 || !(e.target instanceof Element)) return;
    if (!e.target.closest('.app-drag') || e.target.closest(NO_DRAG)) return;
    e.preventDefault();
    const w = currentWindow();
    (e.detail === 2 ? w.toggleMaximize() : w.startDragging()).catch(() => {});
  });
  const noopSub = () => () => {};
  // WebKitGTK draws a native <select> with the GTK theme, ignoring the renderer's colours: in dark
  // mode it was a white box with light (unreadable) text (Sites → New project → Projects folder,
  // PHP → Settings for). Chromium (Electron, WebView2) styles it from CSS; on Linux the native look
  // is dropped and the chevron drawn here, so the control takes the app's tokens like the others.
  if (PLATFORM === 'linux' && typeof document !== 'undefined' && document.createElement) {
    const css = `select{-webkit-appearance:none;appearance:none;background-image:url("data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='12' height='12' viewBox='0 0 24 24' fill='none' stroke='%238a94a3' stroke-width='2.5' stroke-linecap='round' stroke-linejoin='round'%3E%3Cpath d='m6 9 6 6 6-6'/%3E%3C/svg%3E");background-repeat:no-repeat;background-position:right .6rem center;background-size:12px;padding-inline-end:2rem}[dir=rtl] select{background-position:left .6rem center}select option{background-color:var(--color-popover,#fff);color:var(--color-foreground,#000)}`;
    const addStyle = () => {
      const el = document.createElement('style');
      el.setAttribute('data-envkit', 'linux-select');
      el.textContent = css;
      (document.head || document.documentElement).appendChild(el);
    };
    if (document.head) addStyle();
    else document.addEventListener('DOMContentLoaded', addStyle, { once: true });
  }
  const navListeners = new Set();
  const commandListeners = new Set();

  // Every unported call is recorded: most callers swallow the rejection (a section just stays
  // empty), so the click-through runner reads this list instead of waiting for a toast.
  const naCalls = (window.__ekNotAvailable = []);
  function notAvailable(path) {
    if (naCalls.length < 500) naCalls.push(path);
    const e = new Error(`${path} is not available in this build of EnvKit (${PREVIEW})`);
    e.code = NA;
    return e;
  }
  function toError(e) {
    const err = new Error((e && e.message) || String(e));
    err.code = e && e.code;
    // The seconds envkitd asks to wait before the call is made again.
    if (e && typeof e.retryInS === 'number') err.retryInS = e.retryInS;
    // envkitd sent it to EnvKit's error telemetry: the toast may say so (lib/reported-errors.ts).
    if (e && e.reported === true) err.reported = true;
    return err;
  }

  let registry = null; // Set of op names envkitd reports
  let engine = null; // last `status` from envkitd; null = refetch
  const external = new Set();

  // A site's dev server log: Electron's source id is `dev:<site>`, envkitd's file is
  // `site-<site>.log` (the supervisor unit's log). Log calls translate both ways.
  // The way back never reads the status cache on its own: any change empties it (`changed`),
  // and a list or an append that landed in that gap came back as `site-<site>.log`, an id the
  // page did not ask for (the dev log tab went missing or stopped following). A list passes the
  // status it awaited; an append is matched against the ids the window asked for.
  const DEV_LOG_ID = /^dev:(.+)$/;
  const devLogsAsked = new Set();
  const toLogName = (id) => {
    const m = DEV_LOG_ID.exec(String(id));
    if (m) devLogsAsked.add(m[1]);
    return m ? `site-${m[1]}.log` : id;
  };
  const fromLogName = (name, st) => {
    const m = /^site-(.+)\.log$/.exec(String(name));
    if (!m) return name;
    const isDev = devLogsAsked.has(m[1]) || ((st || engine || {}).sites || []).some((s) => s.name === m[1] && s.command);
    return isDev ? `dev:${m[1]}` : name;
  };
  // A call made while the shell is still on the launch's first connection to envkitd waits for
  // it instead of failing: an update's relaunch finds the previous daemon still stopping its
  // services, and the page's first status/sites/config calls were answered "not connected",
  // which the Dashboard showed as "EnvKit failed to start" for good. The shell marks that refusal `connecting` while the launch may still connect (its
  // first connection is being made, or it dropped in the launch's first seconds: the previous
  // daemon's last second) and stops once it reports a failed start; the call was never sent, so
  // asking again is safe.
  const CONNECT_RETRY_MS = 250;
  async function invokeOp(name, params) {
    for (;;) {
      try {
        return await invoke('envkit_op', { name, params });
      } catch (e) {
        if (!(e && e.code === 'DISCONNECTED' && e.connecting === true)) throw e;
        await new Promise((resolve) => setTimeout(resolve, CONNECT_RETRY_MS));
      }
    }
  }
  async function op(name, params) {
    if (registry && !registry.has(name)) throw notAvailable(name);
    if (name.startsWith('logs.') && params) {
      if (params.name !== undefined) params = { ...params, name: toLogName(params.name) };
      if (Array.isArray(params.names)) params = { ...params, names: params.names.map(toLogName) };
    }
    try {
      return await invokeOp(name, params || {});
    } catch (e) {
      // The click-through runner records every rejected op (most callers swallow them).
      if (typeof window.__ekOnOpReject === 'function') {
        try {
          window.__ekOnOpReject(name, e);
        } catch (_) {}
      }
      throw toError(e);
    }
  }
  const quickFields = []; // an extension's fields of a quick connection (below, before the proxies)
  // A project creation: the site list and status after it, plus the result's own part. Each step
  // reaches site.onCreateProgress as Electron's envkit:sites:createProgress {name, message}.
  const createListeners = new Set();
  async function created(name, params, part) {
    const r = await withProgress(createListeners, name, Object.fromEntries(Object.entries(params).filter(([, v]) => v !== undefined && v !== null && v !== '')), (message) => ({ name: params.name || '', message }));
    const st = await engineStatus();
    if (r && r.cancelled) return { cancelled: true, cleanupErrors: r.cleanupErrors || [], status: uiStatus(st, true) };
    const out = { sites: st.sites.map(uiSite), status: uiStatus(st, true) };
    if (part) out[part] = r[part];
    return out;
  }

  // An import from another stack (Electron returns {...result, status}).
  const migrateListeners = new Set();
  const cmderListeners = new Set();
  const gitListeners = new Set();
  const ghListeners = new Set();
  const buildToolsListeners = new Set();
  const updateListeners = new Set();
  // Every release (never /releases/latest: that is classic): where a by-hand download starts
  // when nothing better is known.
  const LATEST_DOWNLOAD_FALLBACK = 'https://github.com/Env-Kit/envkit-releases/releases';
  // The last update status goes to every onStatus listener (Electron broadcasts each one).
  function updateStatus(st) {
    for (const cb of updateListeners) cb(st);
    return st;
  }
  const nvmListeners = new Set();
  const pmListeners = new Set();
  const composerGlobalListeners = new Set();
  const laravelListeners = new Set();
  const portableListeners = new Set();
  async function nvmResult(name, params) {
    try {
      return { ok: true, output: (await mutate(name, params)).output };
    } catch (e) {
      return { ok: false, output: e && e.message ? e.message : String(e) };
    }
  }
  // Ops whose lines stream: envkitd sends each as a `progress` event with the opId given here,
  // and returns them all with the result too. Lines the events didn't bring (a lagged or
  // late subscription) are delivered from the result, so every listener sees each line once.
  // `shape(message, percent)` turns a line into what the page's listener reads (Electron's
  // payload for that channel); without it listeners get the line itself. A line taken from the
  // result has no percent.
  const liveOps = new Map();
  let opSeq = 0;
  function emitLine(listeners, line, percent, shape) {
    const payload = shape ? shape(line, percent) : line;
    for (const cb of listeners) {
      try {
        cb(payload);
      } catch (_) {}
    }
  }
  async function withProgress(listeners, name, params, shape) {
    // A caller's own opId (a project creation's, which Cancel also names) is kept.
    const opId = (params && typeof params.opId === 'string' && params.opId) || `bridge-${Date.now()}-${++opSeq}`;
    const live = { listeners, count: 0, shape };
    liveOps.set(opId, live);
    try {
      const r = await mutate(name, { ...params, opId });
      for (const line of ((r && r.progress) || []).slice(live.count)) emitLine(listeners, line, undefined, shape);
      return r;
    } finally {
      liveOps.delete(opId);
    }
  }
  function onProgressEvent(p) {
    const live = p && p.opId ? liveOps.get(p.opId) : null;
    if (!live) return;
    live.count += 1;
    emitLine(live.listeners, p.message, p.percent == null ? undefined : p.percent, live.shape);
  }
  // Electron's envkit:install:progress payload. The phase follows the percent (download 0–70,
  // extract 72, configure 92, done 100); a line with none (taken from the result) keeps the last.
  // The bar clears on 'done'/'error': sent after the op when the live lines didn't end on 100,
  // and on a failure, as Electron's handler does.
  // `run(shape)` is the op's withProgress(installListeners, 'op', params, shape) call.
  const installListeners = new Set();
  const mongoInstallListeners = new Set();
  // `cancellable`: services.install, which Stop install ends; a cancelled install reads as
  // Electron's handler shows it ('error' phase "Install cancelled") and is not an error.
  async function installing(serviceId, version, run, cancellable) {
    const st = { phase: 'download', percent: 0, done: false };
    const shape = (message, percent) => {
      if (percent !== undefined) {
        st.percent = percent;
        st.phase = percent >= 100 ? 'done' : percent >= 92 ? 'configure' : percent >= 72 ? 'extract' : 'download';
      }
      if (st.phase === 'done') st.done = true;
      return { serviceId, version: version || '', phase: st.phase, percent: st.percent, message };
    };
    try {
      const r = await run(shape);
      if (!st.done) emitLine(installListeners, 'Installed successfully', 100, shape);
      warnOf(r && r.phpmyadmin);
      return r;
    } catch (e) {
      const message = e && e.message ? e.message : String(e);
      if (cancellable && /cancel/i.test(message)) {
        emitLine(installListeners, 'Install cancelled', undefined, () => ({ serviceId, version: version || '', phase: 'error', percent: 0, message: 'Install cancelled' }));
        return undefined;
      }
      emitLine(installListeners, message, undefined, () => ({ serviceId, version: version || '', phase: 'error', percent: 0, message }));
      throw e;
    }
  }
  const leListeners = new Set();
  const octaneListeners = new Set();
  const reverbListeners = new Set();
  const taskOutputListeners = new Set();
  const applyConfigListeners = new Set();
  const adminUiListeners = new Set();
  const dbImportListeners = new Set();
  const searchListeners = new Set();
  // backup.onProgress: Electron's envkit:backup:progress {site, phase, percent, message}. The
  // phase follows the percent (create: files up to 60, databases 65-90, manifest 95; restore:
  // restore-files 5/40, restore-databases 55-95; done 100).
  const backupListeners = new Set();
  // siteClone.onProgress: {site, message, percent} for each line sites.clone sends.
  const cloneListeners = new Set();
  function backupShape(site, restore) {
    return (message, percent) => {
      let phase;
      if (percent !== undefined && percent >= 100) phase = 'done';
      else if (restore) phase = percent !== undefined && percent >= 55 ? 'restore-databases' : 'restore-files';
      else phase = percent === undefined || percent <= 60 ? 'files' : percent >= 95 ? 'manifest' : 'databases';
      return { site, phase, percent, message };
    };
  }
  async function migrated(name, params) {
    const r = await withProgress(migrateListeners, name, Object.fromEntries(Object.entries(params).filter(([, v]) => v !== undefined)));
    const st = await engineStatus();
    return { ...r, sites: st.sites.map(uiSite), status: uiStatus(st, true) };
  }

  // `engine` caches the last status; a change clears it and bumps the generation, so a status
  // call that started before the change (and answers after it) is returned but never cached.
  let engineGen = 0;
  // A warning on an op's answer (phpMyAdmin's: the files changed but the web server did not
  // reload) goes to the window's toasts, which listen for 'envkit:warning'.
  // `extra`: an app.warning event's data; its key/params (translated text), route and
  // actionKey (a button to that page) and tone go along to the toast.
  function warnOf(r, extra) {
    const w = r && typeof r.warning === 'string' ? r.warning.trim() : '';
    if (w && typeof window !== 'undefined' && typeof window.dispatchEvent === 'function') {
      const x = extra && typeof extra === 'object' ? extra : {};
      window.dispatchEvent(new CustomEvent('envkit:warning', { detail: { message: w, key: x.key, params: x.params, route: x.route, actionKey: x.actionKey, tone: x.tone } }));
    }
    return r;
  }
  async function mutate(name, params) {
    try {
      return await op(name, params);
    } finally {
      engine = null;
      engineGen += 1;
    }
  }
  async function engineStatus() {
    if (engine) return engine;
    const gen = engineGen;
    const st = await op('status');
    if (gen === engineGen) engine = st;
    return st;
  }

  let notifyTimer = null;
  function changed() {
    engine = null;
    engineGen += 1;
    clearTimeout(notifyTimer);
    notifyTimer = setTimeout(() => {
      for (const cb of external) {
        try {
          cb();
        } catch (_) {}
      }
    }, 80);
  }

  // Events envkitd pushes with no op behind them (Electron's webContents.send channels): each
  // type has its listeners, and none of them is a state change (no status refetch).
  const pushListeners = new Map();
  function pushSub(type, cb) {
    if (!pushListeners.has(type)) pushListeners.set(type, new Set());
    pushListeners.get(type).add(cb);
    return () => pushListeners.get(type).delete(cb);
  }
  function onPush(type, data) {
    for (const cb of pushListeners.get(type) || []) {
      try {
        cb(data);
      } catch (_) {}
    }
  }

  // Files dropped on the window. Tauri takes native drops itself (the webview's own drop
  // events carry no file paths), so each one is replayed as a DOM drop at its position, with
  // File objects whose path dialog.pathForFile answers.
  const droppedPaths = new WeakMap();
  function dropPaths(paths, x, y) {
    const files = (paths || []).map((p) => {
      const f = new File([], String(p).split(/[\\/]/).pop() || String(p));
      droppedPaths.set(f, String(p));
      return f;
    });
    let dt;
    try {
      dt = new DataTransfer();
      for (const f of files) dt.items.add(f);
    } catch (_) {
      dt = { files, items: [], types: ['Files'], dropEffect: 'copy', effectAllowed: 'all', getData: () => '', setData: () => {} };
    }
    const at = x == null ? null : document.elementFromPoint(x, y);
    const target = at || document.activeElement || document.body;
    for (const type of ['dragenter', 'dragover', 'drop']) {
      const ev = new Event(type, { bubbles: true, cancelable: true, composed: true });
      Object.defineProperty(ev, 'dataTransfer', { value: dt });
      Object.defineProperty(ev, 'clientX', { value: x ?? 0 });
      Object.defineProperty(ev, 'clientY', { value: y ?? 0 });
      target.dispatchEvent(ev);
    }
  }
  window.__ekDropPaths = dropPaths;
  // Tauri labels the drop position physical pixels, but on macOS wry reports it in points (the
  // NSView's own units, already CSS pixels): dividing by the Retina scale there put every Finder
  // drop at half its coordinates, on the wrong element (dropping files on the
  // SFTP list did nothing). Windows/Linux report real physical pixels.
  const IS_MAC = /Mac/i.test(navigator.platform || navigator.userAgent || '');
  function cssPoint(pos) {
    const p = pos || {};
    if (p.x == null || p.y == null) return null;
    const scale = IS_MAC ? 1 : window.devicePixelRatio || 1;
    return { x: p.x / scale, y: p.y / scale };
  }
  // While a native drag moves over the window, the element under it gets dragenter/dragover (so a
  // drop zone can light up) and dragleave when it moves off or the drag leaves the window.
  let overEl = null;
  function overAt(pt) {
    const el = pt ? document.elementFromPoint(pt.x, pt.y) : null;
    if (el === overEl) {
      if (el) fireDrag(el, 'dragover', pt);
      return;
    }
    // relatedTarget = where the drag went (null: out of the window), so a drop zone can tell
    // a move onto one of its own children from leaving it.
    if (overEl) fireDrag(overEl, 'dragleave', pt, el);
    overEl = el;
    if (el) {
      fireDrag(el, 'dragenter', pt);
      fireDrag(el, 'dragover', pt);
    }
  }
  function fireDrag(el, type, pt, related) {
    let dt;
    try {
      dt = new DataTransfer();
      dt.items.add(new File([], 'drop'));
    } catch (_) {
      dt = { files: [], items: [], types: ['Files'], dropEffect: 'copy', effectAllowed: 'all', getData: () => '', setData: () => {} };
    }
    const ev = new Event(type, { bubbles: true, cancelable: true, composed: true });
    Object.defineProperty(ev, 'dataTransfer', { value: dt });
    Object.defineProperty(ev, 'clientX', { value: pt ? pt.x : 0 });
    Object.defineProperty(ev, 'clientY', { value: pt ? pt.y : 0 });
    Object.defineProperty(ev, 'relatedTarget', { value: related || null });
    el.dispatchEvent(ev);
  }
  // The native drag is over (it left the window, was cancelled, or dropped): every drop zone
  // clears its highlight, whatever element last saw it (a cancelled Finder
  // drag left the SFTP panel lit).
  function dragEnded(reason) {
    try {
      window.dispatchEvent(new CustomEvent('ek-native-drag-end', { detail: { reason } }));
    } catch (_) {}
  }
  function listenDrops() {
    const t = tauri();
    if (!t || !t.event) return setTimeout(listenDrops, 50);
    t.event.listen('tauri://drag-enter', (e) => overAt(cssPoint(e.payload && e.payload.position)));
    t.event.listen('tauri://drag-over', (e) => overAt(cssPoint(e.payload && e.payload.position)));
    t.event.listen('tauri://drag-leave', () => {
      overAt(null);
      dragEnded('leave');
    });
    t.event.listen('tauri://drag-drop', (e) => {
      const pt = cssPoint(e.payload && e.payload.position);
      overEl = null;
      try {
        dropPaths(e.payload && e.payload.paths, pt ? pt.x : null, pt ? pt.y : null);
      } finally {
        dragEnded('drop');
      }
    });
  }
  listenDrops();

  // window.onHidden: the shell's per-window hidden state (Electron's envkit:window:hidden), the
  // last one kept so a subscriber that comes later starts from it.
  const hiddenListeners = new Set();
  let lastHidden = null;
  function setHidden(h) {
    if (typeof h !== 'boolean' || h === lastHidden) return;
    lastHidden = h;
    for (const cb of hiddenListeners) {
      try {
        cb(h);
      } catch (_) {}
    }
  }
  // window.onVibrancy: the main window's glass state (Electron's envkit:window:vibrancy), pushed
  // by the shell whenever it re-decides; the last one is replayed to a later subscriber.
  const vibrancyListeners = new Set();
  let lastVibrancy = null;
  function setVibrancyState(on) {
    if (typeof on !== 'boolean') return;
    lastVibrancy = on;
    for (const cb of vibrancyListeners) {
      try {
        cb(on);
      } catch (_) {}
    }
  }
  // bootstrap.onPhase / onDone: the launch's boot entries ({seq, phase} | {seq, done}) from the
  // shell, kept in order and replayed to a late subscriber.
  const boot = [];
  const phaseListeners = new Set();
  const doneListeners = new Set();
  function bootDeliver(entry, cbs) {
    for (const cb of cbs || [...phaseListeners, ...doneListeners]) {
      try {
        // A service in a phase is an envkitd id; the renderer reads its runtime name.
        if ('phase' in entry && phaseListeners.has(cb)) cb(entry.phase && typeof entry.phase === 'object' && entry.phase.service ? { ...entry.phase, service: RUNTIME[entry.phase.service] || entry.phase.service } : entry.phase);
        else if ('done' in entry && doneListeners.has(cb)) cb(entry.done || undefined);
      } catch (_) {}
    }
  }
  function bootAdd(entry) {
    if (!entry || typeof entry.seq !== 'number' || boot.some((e) => e.seq === entry.seq)) return;
    boot.push(entry);
    boot.sort((a, b) => a.seq - b.seq);
    bootDeliver(entry);
  }
  function listenShell() {
    const t = tauri();
    if (!t || !t.event || !t.window) return setTimeout(listenShell, 50);
    const label = t.window.getCurrentWindow().label;
    t.event.listen('envkit://window-hidden', (e) => {
      const p = e.payload || {};
      if (p.label === label) setHidden(p.hidden);
    });
    invoke('window_hidden').then(setHidden, () => {});
    t.event.listen('envkit://vibrancy', (e) => {
      const p = e.payload || {};
      if (p.label === label) setVibrancyState(p.on);
    });
    t.event.listen('envkit://boot', (e) => bootAdd(e.payload));
    invoke('shell_boot').then((list) => (list || []).forEach(bootAdd), () => {});
  }
  if (typeof window.addEventListener === 'function') listenShell();

  function listen() {
    const t = tauri();
    if (!t || !t.event) return setTimeout(listen, 50);
    t.event.listen('envkit://event', (msg) => {
      const ev = msg.payload || {};
      // A progress line is not a state change: no status refetch for it.
      if (ev.type === 'progress') return onProgressEvent(ev.data);
      // envkit:update:status: every check / download step (envkitd) and an install failure (the window).
      if (ev.type === 'update.status') return updateStatus(ev.data);
      if (ev.type === 'config.changed') {
        engine = null;
        engineGen += 1;
        return onPush(ev.type, ev.data);
      }
      // Something no op returned to the user (a hosts sync that failed behind a site add): a warning toast.
      if (ev.type === 'app.warning') return warnOf({ warning: ev.data && ev.data.message }, ev.data);
      if (typeof ev.type === 'string' && /^(debug|logs|backup|mailpit|aiops|support|announcements|app|share|servers|files)\./.test(ev.type)) return onPush(ev.type, ev.data);
      // A tray shortcut (Settings): Electron's envkit:nav.
      if (ev.type === 'window.navigate') return navListeners.forEach((cb) => cb(ev.data));
      // The macOS menu bar's page commands (app_menu.rs): Find, Paste and Match Style, Refresh, Back, Forward.
      if (ev.type === 'window.command') return commandListeners.forEach((cb) => cb(ev.data));
      if (ev.type === 'connected') {
        loadRegistry();
        // What a site's automatic backup did while the window was not connected is not told again.
        onPush('backup.changed', {});
      }
      changed();
    });
  }
  listen();

  // The op list (what this envkitd can do: the SSH page's Snippets, stats row, file actions…).
  // Asked for on `connected` and by the first feature check that finds none: a window opened
  // later (a torn-off Servers window, a reload) never sees the launch's `connected` event, and
  // every feature check read "off" there (1.0.12-test.3). A list without ops.list in it is not
  // envkitd's answer.
  const REGISTRY_WAIT_MS = 3000;
  let registryLoad = null;
  const capsListeners = new Set();
  function loadRegistry() {
    const p = op('ops.list')
      .then((ops) => {
        if (!Array.isArray(ops) || !ops.some((o) => o && o.name === 'ops.list')) return;
        registry = new Set(ops.map((o) => o && o.name).filter((n) => typeof n === 'string'));
        for (const cb of capsListeners) {
          try {
            cb();
          } catch (_) {}
        }
      })
      .catch(() => {});
    registryLoad = p;
    return p;
  }
  // Resolves once the op list is in (or could not be read, or after a few seconds: a page never
  // waits on it for good).
  function registryReady() {
    if (registry) return Promise.resolve();
    if (!registryLoad) loadRegistry();
    return Promise.race([registryLoad, new Promise((resolve) => setTimeout(resolve, REGISTRY_WAIT_MS))]).then(() => {});
  }
  // A feature check before the list is in: ask for it (once; onCaps tells the page when it lands).
  function knownOps() {
    if (!registry && !registryLoad) loadRegistry();
    return registry;
  }

  // ── shape adapters: envkitd status → what the renderer reads ──────────────
  function uiState(s) {
    if (s === 'running') return 'running';
    if (s === 'starting' || s === 'stopping' || s === 'backoff') return 'starting';
    if (s === 'failed') return 'error';
    return 'stopped';
  }
  const NPM_RUN = /^(?:npm|pnpm|yarn|bun) run (\S+)( -- \S.*)?$/;
  const devServerOf = (s) => {
    const prod = { mode: s.serveModeStored || undefined, build_script: s.buildScript || undefined, start_script: s.startScript || undefined, output_dir: s.outputDir || undefined, prod_port: s.prodPort || undefined };
    // Electron's shape (classic's record, or one set through Site → Run): a turned-off one keeps
    // its port, script and runtime; "on" only where it runs (classic's shouldRunDevServer: a
    // dev server kept on a site switched to PHP or static is not one).
    const cd = s.classicDev;
    if (cd) {
      return {
        enabled: !!cd.enabled && s.devServerActive !== false,
        port: cd.port || undefined,
        script: cd.script || undefined,
        ...(cd.runtime ? { runtime: cd.runtime } : {}),
        ...prod,
      };
    }
    if (s.proxyPort && s.command) return { enabled: true, port: s.proxyPort, ...runsOf(s.command), ...prod };
    const kept = s.savedDev;
    if (kept) return { enabled: false, port: kept.port || undefined, ...runsOf(kept.command), ...prod };
    return s.serveModeStored ? prod : null;
  };
  // The script a command line of this build's own runs, or the command itself where no script name
  // stands for it: naming one, the next save of the form would replace the command.
  const runsOf = (cmd) => {
    // Arguments after ` -- ` stay in the field (Site → Run saves `dev -- --host ::` as
    // `npm run dev -- --host ::`), so saving it again keeps them.
    const m = NPM_RUN.exec(cmd || '');
    return m ? { script: m[1] + (m[2] || '') } : { command: cmd || undefined };
  };
  // The engine's framework.rs NODE_FRAMEWORKS: the sites whose dev server it runs.
  const NODE_FRAMEWORKS = ['nextjs', 'nuxtjs', 'vite', 'angular', 'node', 'laravel-rust', 'laravel-go', 'hyde'];
  const uiSite = (s) => ({
    name: s.name,
    hostname: s.hostname,
    domain: s.domain || undefined,
    aliases: s.aliases || [],
    force_https: typeof s.force_https === 'boolean' ? s.force_https : undefined,
    nginx_extra: s.nginx_extra || undefined,
    proxy_routes: Array.isArray(s.proxy_routes) && s.proxy_routes.length ? s.proxy_routes : undefined,
    log_paths: Array.isArray(s.log_paths) && s.log_paths.length ? s.log_paths : undefined,
    live_reload: s.liveReload || undefined,
    lan_port: s.lanPort || undefined,
    lan_ports: Array.isArray(s.lanPorts) && s.lanPorts.length > 1 ? s.lanPorts : undefined,
    lan_ip: s.lanIp === true || undefined,
    custom_config: s.custom_config || undefined,
    ssl: s.ssl || undefined,
    // Sites → Sort → Recently added (sites.json added_at; absent on older sites).
    added_at: s.added_at || undefined,
    queue_workers: s.queue_workers || [],
    processes: s.processes || [],
    scheduler: s.scheduler || undefined,
    rewrite: s.rewrite || undefined,
    url: s.url,
    framework: s.framework || (s.command ? 'node' : s.proxyPort ? 'proxy' : 'generic'),
    stack: s.stack || undefined,
    nodeStack: s.nodeStack || undefined,
    proxy_port: !s.command && s.proxyPort ? s.proxyPort : undefined,
    root: s.root,
    // Electron's resolveRecordDocRoot: the folder really served (the engine's servedDir: the stored
    // doc_root, else public/ or web/ picked as classic does), never the bare project folder.
    // What the user stored (Site → Settings edits it; empty = picked automatically, doc_root).
    doc_root_custom: s.docRoot || '',
    doc_root: s.servedDir || (s.docRoot ? (/^([a-zA-Z]:)?[\\/]/.test(String(s.docRoot)) ? s.docRoot : PLATFORM === 'win32' ? `${s.root}\\${String(s.docRoot).replace(/\//g, '\\')}` : `${s.root}/${s.docRoot}`) : s.root), // Electron's path.join
    enabled: s.enabled !== false,
    asleep: s.asleep === true || undefined,
    asleep_since: s.asleep_since || undefined,
    // Nothing to serve yet (#268): 'prepare' = linked, never prepared; 'off' = its server is off;
    // 'refused' = its folder can't be a site, and refused_why says so.
    not_ready: s.notReady || undefined,
    refused_why: s.refusedWhy || undefined,
    wake_until: s.wake_until || undefined,
    resleep: s.resleep === true || undefined,
    favorite: s.favorite === true,
    group: s.group || undefined,
    notes: s.notes || undefined,
    sleep_suggest: typeof s.sleep_suggest === 'boolean' ? s.sleep_suggest : undefined,
    php_version: s.php || undefined,
    // Set to a PHP version that isn't installed: it runs on the default PHP.
    php_missing: s.phpMissing === true || undefined,
    dev_server: devServerOf(s) || undefined,
    // Site → Configuration → Use on this computer (#448): the Sites page's "Real domain" badge.
    publicHosts: s.publicHosts === true,
    publicNames: Array.isArray(s.publicNames) ? s.publicNames : [],
    // Saved names under a domain EnvKit itself needs (github.com): never mapped or certified.
    reservedNames: Array.isArray(s.reservedNames) ? s.reservedNames : [],
  });
  const uiDetail = (s) => ({
    ...uiSite(s),
    defaultHostname: s.defaultHostname || s.hostname,
    // Electron: isNode = isNodeFramework(site.framework) (src/engine/orchestrator.ts getSiteDetailByName),
    // so a Node site without a dev command is still a Node site on its own page.
    isNode: ['nextjs', 'nuxtjs', 'vite', 'angular', 'node'].includes(uiSite(s).framework),
    isProxy: !s.command && !!s.proxyPort,
    proxyPort: !s.command && s.proxyPort ? s.proxyPort : null,
    devServer: devServerOf(s),
    lanPorts: s.lanPorts || [],
    lanIp: s.lanIp === true,
    customConfig: s.custom_config === true,
    liveReload: s.liveReload || null,
    liveReloadStatus: s.liveReloadStatus || 'off',
    hasReverb: !!s.hasReverb,
    reverb: s.reverb || null,
    reverbStatus: s.reverbStatus ? { ...s.reverbStatus, state: uiState(s.reverbStatus.state) } : undefined,
    reverbEnvSuggestion: s.reverbEnvSuggestion || null,
    reverbEnvSuggestionText: s.reverbEnvSuggestionText || '',
    hasOctane: !!s.hasOctane,
    octane: s.octane || null,
    octaneStatus: s.octaneStatus ? { ...s.octaneStatus, state: uiState(s.octaneStatus.state) } : undefined,
    octaneServer: s.octaneServer || null,
    lanPortUrls: s.lanPortUrls || [],
    extraUrls: s.extraUrls || [],
    devServerStatus: s.devServer
      ? { name: `site-${s.name}`, state: uiState(s.devServer.state), pid: s.devServer.pid || undefined, message: s.devServer.reason || undefined }
      : undefined,
  });
  // Extra PHP-FPM versions (php-8.3) are pools of the one PHP service, and extra MySQL/MariaDB
  // versions (mysql-10.11.19) instances of the one MySQL service, not services of their own.
  const isPool = (s) => /^(php|mysql)-\d/.test(s.id);
  // Electron's SERVICE_META names and descriptions (src/bundled/catalog-meta.ts), verbatim: the Services
  // cards (Nginx, PHP, not the daemon's unit labels), their search and the service page header show
  // them; tEngine translates the descriptions.
  const SERVICE_META = {
    nginx: ['Nginx', 'Primary web server with SSL vhosts'],
    apache: ['Apache', 'Alternative web server (httpd) — switchable with nginx'],
    caddy: ['Caddy', 'Modern web server with a simple Caddyfile — switchable with nginx'],
    frankenphp: ['FrankenPHP', 'Caddy with PHP built in — one binary serves PHP, no php-fpm; runs Laravel Octane'],
    php: ['PHP', 'PHP runtime — multiple versions side by side (windows.php.net)'],
    mysql: ['MariaDB', 'MySQL-compatible database'],
    postgres: ['PostgreSQL', 'PostgreSQL database server'],
    nodejs: ['Node.js', 'JavaScript runtime (nodejs.org)'],
    go: ['Go', 'Go toolchain (go, gofmt) on your PATH'],
    bun: ['Bun', 'Fast JavaScript runtime, bundler and package manager on your PATH'],
    deno: ['Deno', 'Secure TypeScript and JavaScript runtime on your PATH'],
    rust: ['Rust', 'Rust toolchain (rustc, cargo, clippy, rustfmt) on your PATH'],
    java: ['Java', 'Java Development Kit (Eclipse Temurin) on your PATH'],
    tomcat: ['Tomcat', 'Java servlet container (Apache Tomcat) for WAR files and JSP'],
    redis: ['Redis', 'In-memory cache and queues'],
    memcached: ['Memcached', 'In-memory key-value cache'],
    adminer: ['Adminer', 'Lightweight database manager served by the web server'],
    phpmyadmin: ['phpMyAdmin', 'Web UI for MySQL/MariaDB (requires PHP + Nginx)'],
    mailpit: ['Mailpit', 'Local mail catcher — SMTP server + web inbox for app emails'],
    mongodb: ['MongoDB', 'NoSQL document database server'],
    python: ['Python', 'Python interpreter (embeddable, for tooling/scripts)'],
    meilisearch: ['Meilisearch', 'Fast open-source search engine with an HTTP API + dashboard'],
    minio: ['MinIO', 'S3-compatible object storage server with a web console'],
    mercure: ['Mercure', 'Real-time hub: push updates to browsers over Server-Sent Events'],
    valkey: ['Valkey', 'Redis-compatible key-value store (open-source Redis fork)'],
    typesense: ['Typesense', 'Typo-tolerant search engine with an HTTP API (Laravel Scout driver)'],
    rustfs: ['RustFS', 'S3-compatible object storage written in Rust, with a web console'],
    silo: ['SILO', 'S3-compatible object storage — the maintained MinIO fork, with the full web console'],
    opensearch: ['OpenSearch', 'Search and analytics engine with an Elasticsearch-compatible REST API'],
    rabbitmq: ['RabbitMQ', 'Message broker (AMQP) for queues, with a web management UI'],
    ftp: ['FTP', 'Built-in FTP server for moving files into your sites (FileZilla, WinSCP, Cyberduck…)'],
  };
  const SEP = PLATFORM === 'win32' ? '\\' : '/';
  const joinPath = (root, ...parts) => [String(root || '').replace(/[\\/]+$/, ''), ...parts].join(SEP);
  // a > b for dotted versions (8.4.10 > 8.4.9); a prerelease is below its release, and a
  // version that is not numbers is never "above" (no update offered on a guess).
  // Version order: the same rules as envkitd (installer.rs numeric_key) and the renderer
  // (shared/version-order.ts compareVersions); a vitest runs one table against all of them.
  // Numbers first (trailing zeros ignored), then the stage: an unknown prerelease (-dev) < alpha <
  // beta < RC < final, a -N rebuild above the final; then the suffix's numbers.
  function versionKey(v) {
    const s = String(v).trim().replace(/^[vV]/, '');
    const head = (/^[\d.]*/.exec(s) || [''])[0];
    const rest = s.slice(head.length);
    const nums = (t) => (t.match(/\d+/g) || []).map(Number);
    const main = nums(head);
    while (main.length && main[main.length - 1] === 0) main.pop();
    const r = rest.replace(/^[-._+]+/, '').toLowerCase();
    const starts = (word) => r.startsWith(word) && !/^[a-z]/.test(r.slice(word.length));
    let stage = 0;
    if (r === '' || (rest.startsWith('-') && /^\d+$/.test(r))) stage = 4;
    else if (starts('rc') || starts('c')) stage = 3;
    else if (starts('beta') || starts('b')) stage = 2;
    else if (starts('alpha') || starts('a')) stage = 1;
    return { nums: main, stage, rest: nums(rest) };
  }
  function compareVersionKeys(a, b) {
    const list = (x, y) => {
      for (let i = 0; i < Math.max(x.length, y.length); i += 1) {
        if (i >= x.length) return -1;
        if (i >= y.length) return 1;
        if (x[i] !== y[i]) return x[i] < y[i] ? -1 : 1;
      }
      return 0;
    };
    const [x, y] = [versionKey(a), versionKey(b)];
    return list(x.nums, y.nums) || x.stage - y.stage || list(x.rest, y.rest);
  }
  function versionAbove(a, b) {
    // Not a number on either side (MinIO's 'latest', a dated RELEASE.… name): never an update.
    const numeric = (v) => v !== undefined && v !== null && /^\s*[vV]?\d/.test(String(v));
    if (!numeric(a) || !numeric(b)) return false;
    return compareVersionKeys(a, b) > 0;
  }
  // Version lists for the pickers, newest first by number (the classic app's order: MariaDB 13.0,
  // 12.3, 11.8, 11.4, 10.11, then MySQL 9.7 … 5.7). The catalog lists versions so its LAST entry is
  // the default, not in version order, so reversing it was wrong; the default is preselected
  // through latestVersion instead. A total order: versions first (a release before its
  // prerelease, equal numbers by the full string newest first: 17.2-2 before 17.2-1), then names
  // that are not versions in the order they came.
  function newestFirst(list) {
    const parse = (v) => {
      const m = /^v?(\d+(?:\.\d+)*)(.*)$/.exec(String(v).trim());
      return m ? { nums: m[1].split('.').map(Number), pre: m[2] !== '' } : null;
    };
    return (list || [])
      .map((v, i) => ({ v, i, p: parse(v) }))
      .sort((a, b) => {
        if (!a.p || !b.p) return a.p ? -1 : b.p ? 1 : a.i - b.i;
        for (let k = 0; k < Math.max(a.p.nums.length, b.p.nums.length); k += 1) {
          const d = (b.p.nums[k] || 0) - (a.p.nums[k] || 0);
          if (d !== 0) return d;
        }
        if (a.p.pre !== b.p.pre) return a.p.pre ? 1 : -1;
        return String(b.v).localeCompare(String(a.v), 'en', { numeric: true }) || a.i - b.i;
      })
      .map((x) => x.v);
  }
  // Services whose update stays on the active version's own line (envkitd's patchUpdate).
  const OWN_LINE = ['mariadb', 'postgres', 'php', 'nodejs', 'python', 'java'];
  // The mysql service has two engines under one id: MySQL below 10, MariaDB from 10 on
  // (shared/mysql-engines.ts).
  const mysqlName = (version) => (version && parseInt(version, 10) < 10 ? 'MySQL' : 'MariaDB');
  function uiStatus(st, withVersions) {
    return {
      // As Electron's runtime list: a service with no binary yet is `not_configured`, and an extra
      // PHP version's pool is a per-version entry (kind php-isolated) like a MySQL instance (the
      // tray popover leaves both out; Services shows running ones as "+N" on the card).
      // phpMyAdmin (kind tool) and the language runtimes (kind language: Node.js, Python, Go, Bun, Deno,
      // Rust) have no process: Services cards, not runtime rows.
      services: st.services.filter((s) => s.kind !== 'tool' && s.kind !== 'language').map((s) => ({
        name: RUNTIME[s.id] || s.id,
        state: !s.installed && !isPool(s) && s.kind !== 'mysql-instance' && s.state !== 'running' ? 'not_configured' : uiState(s.state),
        port: s.ports && s.ports.length ? String(s.ports[0]) : undefined,
        pid: s.pid || undefined,
        message: s.reason || undefined,
        ...(s.kind === 'mysql-instance' ? { kind: 'mysql-instance', version: s.version, port: s.port } : {}),
        ...(/^php-\d/.test(s.id) ? { kind: 'php-isolated', version: s.version || s.id.slice(4) } : {}),
      })),
      bundledServices: st.services.filter((s) => !isPool(s)).map((s) => {
        const name = s.id === 'mariadb'
          ? mysqlName(s.installed ? s.activeVersion || s.version : undefined)
          : (!BUNDLED[s.id] && (SERVICE_META[s.id] || [])[0]) || s.label;
        return {
          id: BUNDLED[s.id] || s.id,
          name,
          description: (SERVICE_META[BUNDLED[s.id] || s.id] || [])[1] || '',
          installed: !!s.installed,
          installedVersion: s.activeVersion || s.version || undefined,
          // The system's package manager owns it (Linux's distro PHP-FPM, nginx…): envkitd refuses
          // Update and Uninstall, so Service → Settings doesn't offer them.
          systemPackages: s.systemPackages === true,
          // A version no catalog lists can be typed (Service → Settings → Custom version): envkitd
          // has a URL template for it and takes the checksum from GitHub (remote_catalog.rs).
          typedVersions: s.typedVersions === true,
          // PHP: installed versions, none the default (none could start on this PC).
          ...(s.noDefault === true ? { noDefault: true } : {}),
          // Electron's status.ts: installed, with a record, and the newest version this build
          // offers is above it. A binary EnvKit did not install (no activeVersion) never has one.
          // MySQL/MariaDB: only a newer patch of the active version's own line (envkitd's
          // patchUpdate), which an Update carries the databases to; another line is a switch.
          // PostgreSQL: the same (envkitd's patchUpdate, the newer minor of the active major);
          // a newer major is a guided upgrade on the page (majorUpgrade), not an update dot.
          // PHP, Node.js, Python, Java: a newer build of the default's own line; another line is
          // installed beside it.
          hasUpdate:
            OWN_LINE.includes(s.id)
              ? !!s.installed && !!s.patchUpdate
              : !!s.installed && !!s.activeVersion && !!s.installable && versionAbove(s.installable, s.activeVersion),
          // What an Install offers: the newest version this build can download, never a detected
          // one it can't ("PHP 8.5.10 is not offered in this build").
          latestVersion: (OWN_LINE.includes(s.id) && s.patchUpdate) || s.installable || s.version || undefined,
          ...(s.id === 'postgres' ? { patchUpdate: s.patchUpdate || undefined, majorUpgrade: s.majorUpgrade || undefined } : {}),
          // The version picker (Service → Settings, the PHP versions list): what this build can
          // install, newest first by number (newestFirst); versions on disk are added by the page. Empty, it offered only
          // the installed one (#214: "only one version of PHP").
          ...(withVersions ? { versions: newestFirst(s.installableVersions).map((version) => ({ version, label: `${s.id === 'mariadb' ? mysqlName(version) : name} ${version}` })) } : {}),
        };
      }),
      sites: st.sites.map(uiSite),
      // #234: the web servers that also run on their own ports ({id, label, http, https}).
      extraWebServers: st.extraWebServers || [],
      warnings: Array.isArray(st.warnings) ? st.warnings : [],
      portConflict: null,
      // Electron's getAppPaths (status() replaces these with envkitd's settings.paths): joined with
      // the OS's own separator, and Windows' hosts file there (Settings → Paths showed /etc/hosts).
      ssl: { trusted: !!st.caTrusted, caCertPath: joinPath(st.dataDir, 'certs', 'ca.crt') },
      projectsDir: st.projectsDir || '',
      dataDir: st.dataDir,
      configPath: joinPath(st.dataDir, 'config.toml'),
      logsDir: joinPath(st.dataDir, 'logs'),
      hostsPath: PLATFORM === 'win32' ? 'C:\\Windows\\System32\\drivers\\etc\\hosts' : '/etc/hosts',
    };
  }
  const service = (st, id) => st.services.find((s) => s.id === toId(id));
  const siteOf = async (name) => {
    const s = (await engineStatus()).sites.find((x) => x.name === name);
    if (!s) throw new Error(`Site not found: ${name}`); // Electron's getSiteDetailByName
    return s;
  };
  // Electron's getSiteDetailByName: the site list's fields plus the ones only the Site detail page
  // reads (sites.detailExtra: hasArtisan, envPath, queueWorkers, workersStatus, FrankenPHP worker
  // state, …). Every action that answers { detail } goes through here, or those fields (and the
  // tabs they gate) would vanish after the first click.
  const detailOf = async (name) => {
    const [s, extra] = await Promise.all([siteOf(name), op('sites.detailExtra', { name }).catch(() => ({}))]);
    const out = { ...uiDetail(s) };
    for (const [k, v] of Object.entries(extra || {})) if (v !== null && v !== undefined) out[k] = v;
    const ws = out.workersStatus;
    if (ws && ws.scheduler) out.workersStatus = { ...ws, scheduler: { ...ws.scheduler, state: uiState(ws.scheduler.state) } };
    if ('frankenphpWorkerError' in (extra || {})) out.frankenphpWorkerError = extra.frankenphpWorkerError;
    return out;
  };
  const sitesResult = async () => {
    const st = await engineStatus();
    return { sites: st.sites.map(uiSite), status: uiStatus(st, true) };
  };

  // Connection details the Databases and Services pages show.
  function connections(st) {
    const on = (id) => !!(service(st, id) || {}).installed;
    const mysql = on('mariadb') ? { installed: true, host: '127.0.0.1', port: st.ports.mysql, username: 'root', password: '' } : null;
    const postgres = on('postgres') ? { installed: true, host: '127.0.0.1', port: st.ports.postgres, username: 'postgres', password: '' } : null;
    const redis = on('redis') ? { installed: true, host: '127.0.0.1', port: st.ports.redis, password: '' } : null;
    const env = [
      mysql && `DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=${mysql.port}\nDB_USERNAME=root\nDB_PASSWORD=`,
      redis && `REDIS_HOST=127.0.0.1\nREDIS_PORT=${redis.port}`,
      on('mailpit') && `MAIL_MAILER=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT=${st.ports.mailpit_smtp}`,
    ].filter(Boolean).join('\n\n');
    return { mysql, postgres, mongodb: null, redis, env };
  }
  // Electron's getDatabaseConnections as envkitd ports it (db_connections: the saved root password
  // or phpMyAdmin's login, Redis's password, the commented-out PostgreSQL block); the local shape
  // above only when that op is missing.
  const dbConnections = (st) => (registry && !registry.has('db_connections') ? Promise.resolve(connections(st)) : op('db_connections').catch(() => connections(st)));
  // A database op's server: the engine as envkitd names it, and the extra MySQL/MariaDB version
  // whose page the call comes from (none = the main server).
  const dbOn = (engine, instance) => ({ engine: DB_ENGINE[engine] || engine, instance: instance || undefined });
  async function engineDetails(engine, version) {
    // MongoDB: envkitd lists its databases (db.list); its users aren't listed here.
    if (engine === 'mongodb') {
      try {
        return { engine, databases: await op('db.list', { engine }), users: [] };
      } catch (e) {
        return { engine, databases: [], users: [], error: e.message };
      }
    }
    if (!DB_ENGINE[engine]) return { engine, databases: [], users: [] };
    const on = dbOn(engine, version);
    const { instance } = on;
    try {
      // The accounts feed the Users count on the engine page (a stopped server has none to list).
      const users = await op('db.listUsers', on).then((r) => ((r && r.users) || []).map((u) => ({ name: u.name, detail: u.host || undefined }))).catch(() => []);
      return { engine, instance, databases: await op('db.list', on), users };
    } catch (e) {
      return { engine, instance, databases: [], users: [], error: e.message };
    }
  }

  // ── cron: envkitd jobs ↔ CronJobView ──────────────────────────────────────
  const isoOf = (secs) => (secs ? new Date(secs * 1000).toISOString() : null);
  const cronView = (j) => ({
    id: j.id,
    name: j.name || j.id,
    schedule: j.schedule,
    command: j.command,
    site: j.site || undefined,
    enabled: j.enabled,
    nextRunAt: isoOf(j.next),
    valid: true,
    cwd: j.cwd || undefined,
    // The run recorded on the job in cron.json (also by the Electron app), unless this daemon ran it since.
    lastRunAt: j.last && j.last.at ? new Date(j.last.at).toISOString() : (j.stored && j.stored.lastRunAt) || undefined, // `at` is epoch ms, `next` epoch s
    lastExitCode: j.last ? (j.last.exit ?? null) : j.stored && j.stored.lastStatus ? (j.stored.lastExitCode ?? null) : undefined,
    lastStatus: j.running ? 'running' : j.last ? (j.last.state === 'ok' ? 'ok' : j.last.state === 'skipped' ? 'skipped' : 'fail') : (j.stored && j.stored.lastStatus) || undefined,
    siteState: j.siteState || undefined,
  });
  const cronJob = async (id) => {
    const j = (await op('cron.list')).find((x) => x.id === id);
    if (!j) throw new Error('Cron job not found'); // Electron's cron/manager.ts
    return j;
  };
  const newCronId = (name) =>
    `${(name || 'task').toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 40) || 'task'}-${Date.now().toString(36)}`;

  // ── logs: envkitd's log folder ↔ the Logs page ────────────────────────────
  // Electron's log kinds are the service ids (resolveServiceLogId in engine/logs/resolve-service-log.ts).
  const LOG_KINDS = ['nginx', 'apache', 'caddy', 'frankenphp', 'php', 'mysql', 'postgres', 'redis', 'memcached', 'meilisearch', 'minio', 'mercure', 'valkey', 'typesense', 'rustfs', 'opensearch', 'rabbitmq', 'tomcat', 'silo', 'mongodb', 'mailpit', 'ftp'];
  const logKind = (name) =>
    name.startsWith('mariadb') ? 'mysql' : name.startsWith('site-') ? 'dev' : LOG_KINDS.find((k) => name.startsWith(k)) || 'app';

  // The native Save dialog; under the click-through runner (window.__ekUiPick, ENVKIT_UI_SCRIPT)
  // the plan's `pick` answers instead, as for the open dialogs below.
  async function saveDialog(options) {
    if (typeof window.__ekUiPick === 'function') return window.__ekUiPick('save', options);
    return invoke('plugin:dialog|save', { options });
  }

  // Ports 80/443 need the one-time admin step (a capped nginx copy). Asked right
  // before the first start that needs it, like the Electron app's elevation.
  async function ensureLowPorts() {
    const st = await engineStatus();
    if (st.lowPorts && st.lowPorts.needed && !st.lowPorts.ready) await mutate('ports.enableLow');
  }
  // A linked folder's default site name, as classic names it (resolveExistingProjectPath): the
  // folder's name with only characters outside [\w.-] dropped, so `apps.shop20.webadmin` stays
  // `apps.shop20.webadmin` (not `apps-shop20-webadmin`). Then what envkitd's validate_site_name
  // refuses is trimmed: a leading `-._`, a trailing `-.`, and anything past 63 characters.
  const siteName = (folder) => {
    const base = (folder.split(/[\\/]/).filter(Boolean).pop() || '').replace(/[^\w.-]/g, '');
    const trim = (s) => s.replace(/^[-._]+/, '').replace(/[-.]+$/, '');
    return trim(trim(base).slice(0, 63)) || 'site';
  };

  // ── the ported surface ───────────────────────────────────────────────────
  const api = {
    platform: PLATFORM,

    // The Dashboard's port warning comes with the full status (Electron's status().portConflict).
    status: async () => {
      const ui = uiStatus(await engineStatus(), true);
      const [conflict, paths] = await Promise.all([op('ports.conflict').catch(() => null), op('settings.paths').catch(() => null)]);
      ui.portConflict = conflict;
      if (paths) for (const k of ['dataDir', 'configPath', 'projectsDir', 'logsDir', 'hostsPath']) if (paths[k]) ui[k] = paths[k];
      return ui;
    },
    // Counted (window.__ekStatusLive) so the runner can check that a hidden window's poll paused.
    statusLive: async () => {
      window.__ekStatusLive = (window.__ekStatusLive || 0) + 1;
      return uiStatus(await engineStatus(), false);
    },
    sites: async () => (await engineStatus()).sites.map(uiSite),
    apply: async () => {
      await mutate('apply');
      return api.status();
    },
    reloadAll: async () => {
      await mutate('reloadAll');
      return api.status();
    },
    park: async (directory) => {
      await op('park', { directory: directory == null ? null : String(directory) });
    },
    sitesRemove: async (name) => {
      await mutate('sites.remove', { name });
      const status = await api.status();
      return { sites: (await engineStatus()).sites.map(uiSite), status };
    },
    setTld: async (tld) => {
      await mutate('general.setTld', { tld: String(tld ?? '') });
      return api.status();
    },
    config: async () => {
      const [st, general] = await Promise.all([engineStatus(), op('settings.general')]);
      const row = (id) => st.services.find((s) => s.id === id) || {};
      return {
        general: { reduce_effects: false, ...general, web_server: general.web_server || 'nginx', tld: st.tld, default_serve_mode: st.defaultServeMode || 'dev' },
        services: Object.fromEntries(
          ['nginx', 'apache', 'caddy', 'frankenphp', 'php', 'mysql', 'postgres', 'redis', 'memcached', 'mailpit', 'mongodb', 'meilisearch', 'minio', 'mercure', 'valkey', 'typesense', 'rustfs', 'opensearch', 'rabbitmq', 'tomcat', 'nodejs', 'python', 'rust', 'go', 'bun', 'deno', 'java', 'adminer'].map((k) => [
            k,
            {
              enabled: !(st.servicesOff || []).includes(k),
              ...(k === 'nginx' ? { port: st.ports.http, ssl_port: st.ports.https } : {}),
              ...(k === 'caddy' ? { port: st.ports.caddy_http, ssl_port: st.ports.caddy_https } : {}),
              ...(k === 'apache' ? { port: st.ports.apache_http, ssl_port: st.ports.apache_https } : {}),
              ...(k === 'frankenphp' ? { port: st.ports.frankenphp_http, ssl_port: st.ports.frankenphp_https } : {}),
              // Electron's config: services.mailpit.port (SMTP) and ui_port (src/config/types.ts). The
              // Mailpit pages build their addresses and .env block from these.
              ...(k === 'mailpit' ? { port: st.ports.mailpit_smtp, ui_port: st.ports.mailpit_http } : {}),
              // services.mysql.port / instances and services.postgres.port: the pages read them for
              // the .env block, Adminer and the per-version rows (they showed 3306 / 5432 whatever
              // the server's port was).
              ...(k === 'mysql' ? { port: st.ports.mysql, instances: row('mariadb').instances || {} } : {}),
              ...(k === 'postgres' ? { port: st.ports.postgres } : {}),
            },
          ])
            .concat(Object.entries(st.adminUis || {}))
            // services.silo exists only once SILO does (lib/silo.ts: replaces_minio stops the
            // window offering a MinIO Start that the engine refuses).
            .concat(row('silo').id ? [['silo', { enabled: !(st.servicesOff || []).includes('silo'), replaces_minio: row('silo').replacesMinio === true }]] : []),
        ),
      };
    },
    start: async () => {
      await ensureLowPorts();
      return mutate('services.startAll');
    },
    setWebServer: async (id) => {
      await mutate('services.setWebServer', { server: String(id ?? '') });
      return api.config();
    },
    setExtraWebServer: (id, enabled) => mutate('services.setExtraWebServer', { server: String(id ?? ''), enabled: enabled === true }),
    stop: () => mutate('services.stopAll'),
    // Something outside the window changed engine state: an MCP/CLI op (every envkitd change
    // event), or config.toml / sites.json edited by hand (envkitd's config.changed).
    onExternalChange: (cb) => {
      external.add(cb);
      const off = pushSub('config.changed', () => cb());
      return () => {
        external.delete(cb);
        off();
      };
    },

    service: {
      start: async (runtime) => {
        if (toId(runtime) === 'nginx') await ensureLowPorts();
        // Electron's envkit:service:start rejects when the service doesn't come up
        // (orchestrator.startService throws), so the Dashboard keeps the reason as the row's
        // dismissible error. envkitd answers with the failed status instead (the CLI and MCP
        // read it): turn that into the same rejection.
        const s = await mutate('services.start', { id: toId(runtime) });
        if (s && s.state === 'failed') throw new Error(s.reason || `${toId(runtime)} did not start.`);
        return s;
      },
      stop: (runtime) => mutate('services.stop', { id: toId(runtime) }),
      // As start: a restart that leaves the service down (`failed`) rejects with the reason,
      // instead of resolving as if it had come back.
      restart: async (runtime) => {
        const s = await mutate('services.restart', { id: toId(runtime) });
        if (s && s.state === 'failed') throw new Error(s.reason || `${toId(runtime)} did not start again.`);
        return s;
      },
      usedBy: (runtime) => op('services.usedBy', { id: toId(runtime) }),
      diagnose: (runtime) => op('services.diagnose', { id: toId(runtime) }),
      repair: async (runtime, killConflicting) => {
        const result = await mutate('services.repair', { id: toId(runtime), killConflicting: !!killConflicting });
        return { result, status: await api.status() };
      },
      explain: (runtime, errorText) => op('service.explain', { id: toId(runtime), errorText: String(errorText ?? '') }),
      cmdAutoRunStatus: () => op('service.cmdAutoRunStatus'),
      fixCmdAutoRun: (expect) => mutate('service.fixCmdAutoRun', { expect: Array.isArray(expect) ? expect : [] }),
    },
    frankenphp: {
      extensions: () => op('frankenphp.extensions'),
      setExtensions: (names) => mutate('frankenphp.setExtensions', { names: Array.isArray(names) ? names : null }),
      pecl: () => op('frankenphp.pecl'),
      installPecl: (peclName) => mutate('frankenphp.installPecl', { peclName: String(peclName) }),
    },

    services: {
      movePhpSites: (from, to) => mutate('services.movePhpSites', { from, to }),
      updatePhpPatch: (from, to) => installing('php', to, (shape) => withProgress(installListeners, 'services.updatePhpPatch', { from, to }, shape)),
      carryMysqlData: (from, to) => installing('mysql', to, (shape) => withProgress(installListeners, 'services.carryMysqlData', { from, to }, shape)),
      carryMysqlCheck: (from, to) => op('services.carryMysqlCheck', { from, to }),
      // PostgreSQL (#253): the update of the same major copies the cluster; the major upgrade runs pg_upgrade.
      pgUpgradeCheck: (from, to) => op('services.pgUpgradeCheck', { from, to }),
      pgUpdateMinor: (from, to) => installing('postgres', to, (shape) => withProgress(installListeners, 'services.pgUpdateMinor', { from, to }, shape)),
      pgUpgradeMajor: (from, to) => installing('postgres', to, (shape) => withProgress(installListeners, 'services.pgUpgradeMajor', { from, to }, shape)),
      discardMysqlCarry: () => mutate('services.discardMysqlCarry', {}),
      stopMysqlCarryServer: () => mutate('services.stopMysqlCarryServer', {}),
      onInstallProgress: (cb) => {
        installListeners.add(cb);
        return () => installListeners.delete(cb);
      },
      // What onboarding offers. Present services read as installed (nothing to
      // download); the rest are listed without versions, so the wizard shows them
      // as unavailable instead of offering an install this build can't do.
      catalog: async () => {
        const st = await engineStatus();
        const have = st.services.filter((s) => !isPool(s)).map((s) => {
          // Installable versions only, plus the one on disk when installed (the wizard skips those).
          const v = s.installed ? s.version || '' : '';
          const offered = newestFirst(s.installableVersions);
          const versions = [...new Set([v, ...offered].filter(Boolean))].map((version) => ({ version }));
          return { id: BUNDLED[s.id] || s.id, installed: !!s.installed, latestVersion: s.installable || v, versions };
        });
        const absent = ['mysql', 'postgres', 'mongodb', 'nodejs', 'python', 'rust', 'go', 'bun', 'deno', 'caddy', 'frankenphp', 'mailpit']
          .filter((id) => !have.some((h) => h.id === id))
          .map((id) => ({ id, installed: false, latestVersion: '', versions: [] }));
        return [...have, ...absent];
      },
      // Downloads what envkitd's catalog has (Mailpit); MariaDB and PostgreSQL come
      // from the distribution's packages and only read as installed when present.
      install: async (id, version) => {
        const s = service(await engineStatus(), id);
        if (s && s.installed && !version) return api.status();
        if (s && s.installable) {
          await installing(id, version, (shape) => withProgress(installListeners, 'services.install', version ? { id: s.id, version } : { id: s.id }, shape), true);
          return api.status();
        }
        throw notAvailable(`installing ${id}`);
      },
      // Electron's update: another version is an install of it; the active one again does nothing.
      update: async (id, version) => {
        const s = service(await engineStatus(), FROM_RUNTIME[id] || id);
        await mutate('services.update', { id: (s && s.id) || id, version });
        return api.status();
      },
      downloadSizes: (items) => op('services.downloadSizes', { items }),
      setActive: async (id, version) => {
        const s = service(await engineStatus(), FROM_RUNTIME[id] || id);
        warnOf(await mutate('services.setActive', { id: (s && s.id) || id, version }));
        return api.status();
      },
      uninstall: async (id, version, opts) => {
        const s = service(await engineStatus(), FROM_RUNTIME[id] || id);
        const deleteData = !!(opts && opts.deleteData);
        warnOf(await mutate('services.uninstall', { id: (s && s.id) || id, version: version || null, ...(deleteData ? { deleteData: true } : {}) }));
        return api.status();
      },
      uninstallPlan: async (id, version) => {
        const s = service(await engineStatus(), FROM_RUNTIME[id] || id);
        return op('services.uninstallPlan', { id: (s && s.id) || id, version: version || null });
      },
      killCompeting: () => mutate('services.killCompeting', {}),
      // Electron's cancelInstall: true, also when nothing was installing.
      cancelInstall: (id) => mutate('services.cancelInstall', { id: FROM_RUNTIME[id] || id }),
      refresh: () => op('services.refresh', {}),
      badges: () => op('services.badges', {}),
      pageExtras: async () => {
        const st = await engineStatus();
        return {
          adminUi: await op('adminUi.status'),
          connections: await dbConnections(st),
        };
      },
      // Electron's listInstalledVersions / getServiceVersionInfo, from envkitd's install folders.
      installedVersions: async (id) => {
        const s = service(await engineStatus(), FROM_RUNTIME[id] || id);
        return op('services.installedVersions', { id: (s && s.id) || FROM_RUNTIME[id] || id });
      },
      versionInfo: async (id, version) => {
        const s = service(await engineStatus(), FROM_RUNTIME[id] || id);
        return op('services.versionInfo', { id: (s && s.id) || FROM_RUNTIME[id] || id, version: version || '' });
      },
    },

    redisBrowser: {
      info: () => op('redisBrowser.info'),
      scan: (db, query, cursor) => op('redisBrowser.scan', { db, query: String(query ?? ''), cursor: cursor ?? '0' }),
      get: (db, key) => op('redisBrowser.get', { db, key }),
      set: (db, key, value, mode) => op('redisBrowser.set', { db, key, value, mode }),
      delete: (db, key) => op('redisBrowser.delete', { db, key }),
      expire: (db, key, seconds) => op('redisBrowser.expire', { db, key, seconds: seconds ?? null }),
      flushDb: (db) => op('redisBrowser.flushDb', { db }),
    },
    // MongoDB browser: envkitd speaks the wire protocol itself, so there is no driver module;
    // install only reports done, on its own channel as in Electron.
    mongoBrowser: {
      status: () => op('mongoBrowser.status'),
      install: async () => {
        // Electron's InstallProgressPayload for the driver module ('mongo-driver').
        const shape = (message, percent) => ({ serviceId: 'mongo-driver', version: '', phase: 'done', percent: percent ?? 100, message });
        await withProgress(mongoInstallListeners, 'mongoBrowser.install', {}, shape);
        return null;
      },
      onInstallProgress: (cb) => {
        mongoInstallListeners.add(cb);
        return () => mongoInstallListeners.delete(cb);
      },
      listDatabases: () => op('mongoBrowser.listDatabases'),
      listCollections: (db) => op('mongoBrowser.listCollections', { db }),
      find: (db, coll, filter, skip) => op('mongoBrowser.find', { db, coll, filter: filter ?? null, skip: skip ?? null }),
      count: (db, coll, filter) => op('mongoBrowser.count', { db, coll, filter: filter ?? null }),
      insert: (db, coll, doc) => op('mongoBrowser.insert', { db, coll, doc }),
      replace: (db, coll, id, doc) => op('mongoBrowser.replace', { db, coll, id, doc }),
      update: (db, coll, id, set, unset) => op('mongoBrowser.update', { db, coll, id, set, unset }),
      delete: (db, coll, id) => op('mongoBrowser.delete', { db, coll, id }),
    },
    silo: {
      info: () => op('silo.info'),
      getSettings: () => op('silo.settings'),
      saveSettings: (patch) => mutate('silo.saveSettings', { publicBuckets: (patch && patch.publicBuckets) || [] }),
      // Electron answers the S3SwitchResult; the install steps it may take ride the result here.
      switchToSilo: async () => {
        const { progress, ...r } = await mutate('silo.switchToSilo');
        return r;
      },
      switchToMinio: async () => {
        const { progress, ...r } = await mutate('silo.switchToMinio');
        return r;
      },
    },
    // Electron's minio:settings / minio:saveSettings (the public-bucket list, #50).
    minio: {
      getSettings: () => op('minio.settings'),
      saveSettings: (patch) => mutate('minio.saveSettings', { publicBuckets: (patch && patch.publicBuckets) || [] }),
    },
    // Mercure, Valkey, Typesense and RustFS: their Settings tabs read and write config.toml.
    mercure: {
      getSettings: () => op('mercure.settings'),
      saveSettings: (patch) => mutate('mercure.saveSettings', { patch: patch || {} }),
    },
    valkey: {
      getSettings: () => op('valkey.settings'),
      saveSettings: (patch) => mutate('valkey.saveSettings', { patch: patch || {} }),
    },
    typesense: {
      getSettings: () => op('typesense.settings'),
      saveSettings: (patch) => mutate('typesense.saveSettings', { patch: patch || {} }),
    },
    rustfs: {
      getSettings: () => op('rustfs.settings'),
      saveSettings: (patch) => mutate('rustfs.saveSettings', { patch: patch || {} }),
    },
    // OpenSearch and RabbitMQ (Windows, #106).
    opensearch: {
      getSettings: () => op('opensearch.settings'),
      saveSettings: (patch) => mutate('opensearch.saveSettings', { patch: patch || {} }),
    },
    rabbitmq: {
      getSettings: () => op('rabbitmq.settings'),
      saveSettings: (patch) => mutate('rabbitmq.saveSettings', { patch: patch || {} }),
    },
    tomcat: {
      getSettings: () => op('tomcat.settings'),
      saveSettings: (patch) => mutate('tomcat.saveSettings', { patch: patch || {} }),
    },
    postgres: {
      openConf: async () => { await op('config.open', { kind: 'postgres' }); },
      pgvectorStatus: (version) => op('postgres.pgvectorStatus', { version: String(version || '') }),
      installPgvector: (version, opts) =>
        mutate('postgres.installPgvector', {
          version: String(version || ''),
          ...(opts && opts.addRepository === true ? { addRepository: true } : {}),
        }),
    },
    ftp: {
      getSettings: () => op('ftp.settings'),
      saveSettings: (patch) => mutate('ftp.saveSettings', { patch: patch || {} }),
      addUser: (name, password, home) => mutate('ftp.addUser', { name, password, home: home || '' }),
      setPassword: (name, password) => mutate('ftp.setPassword', { name, password }),
      setHome: (name, home) => mutate('ftp.setHome', { name, home: home || '' }),
      removeUser: (name) => mutate('ftp.removeUser', { name }),
    },
    memcached: {
      getSettings: () => op('memcached.settings'),
      saveSettings: (patch) => mutate('memcached.saveSettings', { patch: patch || {} }),
      stats: () => op('memcached.stats'),
      flush: async () => {
        await mutate('memcached.flush');
      },
    },
    redis: {
      getSettings: () => op('redis.settings'),
      openConf: async () => { await op('config.open', { kind: 'redis' }); },
      saveSettings: (patch) => mutate('redis.saveSettings', { patch: patch || {} }),
      restart: async () => {
        await mutate('redis.restart');
        return api.status();
      },
    },

    sitesActions: {
      // A creation answers {cancelled, cleanupErrors} when sitesActions.cancelCreate(opId) stopped it.
      createNode: (name, framework, targetDir, opId) => created('sites.createNode', { name, framework, targetDir, opId }),
      createCodeIgniter: (name, targetDir, opId) => created('sites.createCodeIgniter', { name, targetDir, opId }, 'codeigniter'),
      prepareCodeIgniter: (name) => mutate('sites.prepareCodeIgniter', { name }),
      createBedrock: (name, targetDir, opId) => created('sites.createBedrock', { name, targetDir, opId }, 'bedrock'),
      prepareBedrock: (name) => mutate('sites.prepareBedrock', { name }),
      createHyde: (name, targetDir, opId) => created('sites.createHyde', { name, targetDir, opId }, 'hyde'),
      prepareHyde: (name) => mutate('sites.prepareHyde', { name }),
      check: (name) => op('sites.check', { name }),
      addStartPage: (name) => mutate('sites.addStartPage', { name }),
      prepareNode: (name) => withProgress(createListeners, 'sites.prepareNode', { name }, (message) => ({ name, message })),
      createFlarum: (name, admin, targetDir, opId) => created('sites.createFlarum', { name, admin, targetDir, opId }, 'forum'),
      createPhpbb: (name, admin, targetDir, opId) => created('sites.createPhpbb', { name, admin, targetDir, opId }, 'forum'),
      createLaravel: (name, starterKit, targetDir, opId) => created('sites.createLaravel', { name, starterKit: starterKit || undefined, targetDir, opId }),
      // One-click Laravel: installs what is missing, configures, migrates and serves; progress
      // lines start with [step:<id>] (shared/laravel-setup.ts).
      laravelCreatePlan: () => op('sites.laravelCreatePlan', {}),
      createLaravelApp: (name, options, targetDir, opId) => {
        const o = options || {};
        return created('sites.createLaravel', { name, starterKit: o.starterKit || undefined, database: o.database || 'mysql', php: o.php || undefined, externalDb: o.externalDb || undefined, targetDir, opId }, 'laravel');
      },
      // Laravel for Rust (beta): the toolchain, Node, Git, the Laravel CLI and the database made
      // ready, laravel new --rust, .env, build, migrate, served by `laravel dev` (shared/laravel-rust.ts).
      laravelRustCreatePlan: () => op('sites.laravelRustCreatePlan', {}),
      createLaravelRust: (name, options, targetDir, opId) => {
        const o = options || {};
        return created('sites.createLaravelRust', { name, database: o.database || 'pgsql', targetDir, opId }, 'laravelRust');
      },
      laravelRustPreparePlan: (name) => op('sites.laravelRustPreparePlan', { name }),
      laravelRustPrepare: (name, answers) => {
        const a = answers || {};
        return withProgress(createListeners, 'sites.laravelRustPrepare', { name, setEnv: !!a.setEnv, migrate: !!a.migrate }, (message) => ({ name, message }));
      },
      laravelRustRun: (name, action) => withProgress(createListeners, 'sites.laravelRustRun', { name, action }, (message) => ({ name, message })),
      // Laravel for Go (beta): Go, Node, Git, the Laravel CLI and the database made ready,
      // laravel new --go, .env, go mod tidy, build, migrate, served by `laravel dev` (shared/laravel-go.ts).
      laravelGoCreatePlan: () => op('sites.laravelGoCreatePlan', {}),
      createLaravelGo: (name, options, targetDir, opId) => {
        const o = options || {};
        return created('sites.createLaravelGo', { name, database: o.database || 'pgsql', targetDir, opId }, 'laravelGo');
      },
      laravelGoPreparePlan: (name) => op('sites.laravelGoPreparePlan', { name }),
      laravelGoPrepare: (name, answers) => {
        const a = answers || {};
        return withProgress(createListeners, 'sites.laravelGoPrepare', { name, setEnv: !!a.setEnv, migrate: !!a.migrate }, (message) => ({ name, message }));
      },
      laravelGoRun: (name, action) => withProgress(createListeners, 'sites.laravelGoRun', { name, action }, (message) => ({ name, message })),
      laravelPreparePlan: (name) => op('sites.laravelPreparePlan', { name }),
      laravelPrepare: (name, answers) => {
        const a = answers || {};
        return withProgress(createListeners, 'sites.laravelPrepare', { name, setEnv: !!a.setEnv, migrate: !!a.migrate }, (message) => ({ name, message }));
      },
      createWordPress: (name, options, targetDir, opId) => {
        const o = options || {};
        return created('sites.createWordPress', { name, dbName: o.dbName || undefined, admin: o.admin || undefined, version: o.version || undefined, tablePrefix: o.tablePrefix || undefined, targetDir, opId }, 'wordpress');
      },
      // New project → WordPress → Version: {pinned, latest, versions[], error?}; offline answers
      // the pinned version only (issue #196).
      wordpressVersions: () => op('wordpress.versions', {}),
      cancelCreate: (opId) => mutate('sites.cancelCreate', { opId }),
      createEmpty: async (name, options) => {
        await mutate('sites.create', { name, starter: options && options.starter === 'php' ? 'php' : undefined });
        const st = await engineStatus();
        return { sites: st.sites.map(uiSite), status: uiStatus(st, true) };
      },
      // Electron's reprovisionSite: the steps after a site is registered, again (configs and the
      // web server's reload, then the hosts names; `apply` also brings the dev servers in line).
      // It was a no-op that answered success, so onboarding's Retry "worked" and changed nothing.
      reprovision: async (name) => {
        if (!(await engineStatus()).sites.some((s) => s.name === name)) throw new Error(`Site not found: ${name}`);
        await mutate('apply');
        const hosts = await mutate('hosts.sync');
        if (hosts && hosts.ok === false) throw new Error(hosts.error || 'Could not write the hosts file');
        const st = await engineStatus();
        return { sites: st.sites.map(uiSite), status: uiStatus(st, true) };
      },
      laragonDir: () => op('sites.laragonDir'),
      laragonRoot: () => op('sites.laragonRoot'),
      inspectProject: (path) => op('projects.inspect', { path }),
      laragonDetect: (rootPath) => op('sites.laragonDetect', rootPath ? { root: rootPath } : {}),
      migrateLaragon: (projectsDir, rootPath, stopServices) => migrated('sites.migrateLaragon', { projectsDir, root: rootPath || undefined, stopServices: stopServices === undefined ? undefined : !!stopServices }),
      herdDetect: () => op('sites.herdDetect'),
      migrateHerd: () => migrated('sites.migrateHerd', {}),
      xamppDetect: (rootPath) => op('sites.xamppDetect', rootPath ? { root: rootPath } : {}),
      migrateXampp: (rootPath, importDatabases) => migrated('sites.migrateXampp', { root: rootPath || undefined, importDatabases: importDatabases === undefined ? undefined : !!importDatabases }),
      wampDetect: (rootPath) => op('sites.wampDetect', rootPath ? { root: rootPath } : {}),
      migrateWamp: (rootPath, importDatabases) => migrated('sites.migrateWamp', { root: rootPath || undefined, importDatabases: importDatabases === undefined ? undefined : !!importDatabases }),
      onMigrateProgress: (cb) => {
        migrateListeners.add(cb);
        return () => migrateListeners.delete(cb);
      },
      linkExisting: async (folder, name) => {
        await mutate('sites.add', { name: name || siteName(folder), root: folder });
        const st = await engineStatus();
        return { sites: st.sites.map(uiSite), status: uiStatus(st, true) };
      },
      remove: async (name) => {
        await mutate('sites.remove', { name });
        return { sites: (await engineStatus()).sites.map(uiSite) };
      },
      setServeMode: async (name, mode) => {
        await mutate('sites.setServeMode', { name, mode });
        return { sites: (await engineStatus()).sites.map(uiSite), status: await api.status() };
      },
      setAllServeMode: async (mode) => {
        const { buildFailed } = await mutate('sites.setAllServeMode', { mode });
        return { sites: (await engineStatus()).sites.map(uiSite), status: await api.status(), buildFailed };
      },
      build: (name) => mutate('sites.build', { name }),
      clearCache: async (name) => {
        await mutate('sites.clearCache', { name });
        return { detail: await api.site.detail(name) };
      },
      setCustomConfig: async (name, enabled) => {
        await mutate('sites.setCustomConfig', { name, enabled: !!enabled });
        return { sites: (await engineStatus()).sites.map(uiSite), status: await api.status() };
      },
      openWebConfig: (name) => op('sites.webConfig', { name }),
      setLanPort: async (name, { ports, ip } = {}) => {
        // What isn't asked for is left out, so the engine leaves it as it is.
        if (ports === undefined && ip === undefined) throw new Error('setLanPort: nothing to change');
        await mutate('sites.setLanPort', { name, ...(ports === undefined ? {} : { ports: ports.map(Number) }), ...(ip === undefined ? {} : { ip: ip === true }) });
        return { sites: (await engineStatus()).sites.map(uiSite), status: await api.status() };
      },
      setLiveReload: async (name, patch) => {
        const p = patch || {};
        const sites = await mutate('sites.setLiveReload', { name, ...(typeof p.enabled === 'boolean' ? { enabled: p.enabled } : {}), ...(typeof p.database === 'boolean' ? { database: p.database } : {}), ...(typeof p.skipAdmin === 'boolean' ? { skipAdmin: p.skipAdmin } : {}) });
        return (Array.isArray(sites) ? sites : (await engineStatus()).sites).map(uiSite);
      },
      setLogPaths: async (name, paths) => {
        await mutate('sites.setLogPaths', { name, paths: Array.isArray(paths) ? paths.map(String) : [] });
        return (await api.logs.list()).filter((l) => l.site === name);
      },
      setProxyRoutes: async (name, routes) => {
        await mutate('sites.setProxyRoutes', { name, routes: Array.isArray(routes) ? routes : [] });
        return { sites: (await engineStatus()).sites.map(uiSite), status: await api.status() };
      },
      setRoot: async (name, root) => {
        await mutate('sites.setRoot', { name, root: String(root ?? '') });
        return { sites: (await engineStatus()).sites.map(uiSite), status: await api.status() };
      },
      deletePlan: (name) => op('sites.deletePlan', { name }),
      deleteCompletely: async (name, opts) => {
        const o = opts || {};
        // background: a big folder is deleted after the answer (an app.warning tells what stayed).
        const r = await mutate('sites.delete', { name, deleteFiles: o.deleteFiles === true, dropDatabases: o.dropDatabases === true, background: true });
        return { ...r, sites: (Array.isArray(r.sites) ? r.sites : (await engineStatus()).sites).map(uiSite) };
      },
      createProxy: async (name, port, domain) => {
        await mutate('sites.createProxy', { name, port: Number(port), domain: domain || null });
        return sitesResult();
      },
      setProxyPort: async (name, port) => {
        await mutate('sites.setProxyPort', { name, port: Number(port) });
        return sitesResult();
      },
      setDocRoot: async (name, docRoot) => {
        // Electron's doc_root is a folder inside the project, relative or absolute.
        const s = await siteOf(name);
        let rel = docRoot || null;
        if (rel && s && (rel === s.root || rel.startsWith(`${s.root}/`) || rel.startsWith(`${s.root}\\`))) rel = rel.slice(s.root.length + 1) || null;
        await mutate('sites.setDocRoot', { name, docRoot: rel });
        return sitesResult();
      },
      setFavorite: async (name, favorite) => {
        await mutate('sites.setMeta', { name, patch: { favorite: !!favorite } });
        return sitesResult();
      },
      createWorktree: async (name, branch, opts) => {
        const r = await mutate('sites.createWorktree', { name, branch, ownDatabase: opts?.ownDatabase || null, replaceDatabase: !!opts?.replaceDatabase });
        return { site: r.site, hostname: r.hostname, ...(r.ownDatabase ? { ownDatabase: r.ownDatabase } : {}), ...(r.replacedSnapshot ? { replacedSnapshot: r.replacedSnapshot } : {}), ...(r.warnings ? { warnings: r.warnings } : {}) };
      },
      cloneGit: async (url, name, targetDir) => {
        await mutate('sites.cloneGit', { url, name: name || null, targetDir: targetDir || null });
        return sitesResult();
      },
      setReverb: async (name, patch) => {
        await mutate('sites.setReverb', { name, patch: patch || {} });
        return sitesResult();
      },
      setOctane: async (name, patch) => {
        await mutate('sites.setOctane', { name, patch: patch || {} });
        return { ...(await sitesResult()), detail: await detailOf(name) };
      },
      setQueueWorkers: async (name, workers) => {
        await mutate('sites.setQueueWorkers', { name, workers: Array.isArray(workers) ? workers : [] });
        return sitesResult();
      },
      setProcesses: async (name, processes) => {
        await mutate('sites.setProcesses', { name, processes: Array.isArray(processes) ? processes : [] });
        return sitesResult();
      },
      setCommandEnv: (name, env) => mutate('sites.setCommandEnv', { name, env: env || {} }),
      setScheduler: async (name, patch) => {
        await mutate('sites.setScheduler', { name, patch: patch || {} });
        return sitesResult();
      },
      setFramework: async (name, framework) => {
        await mutate('sites.setFramework', { name, framework: framework || null });
        return sitesResult();
      },
      setSsl: async (name, patch) => {
        await mutate('sites.setSsl', { name, patch: patch || {} });
        return sitesResult();
      },
      // Electron answers { sites, detail }; each step (a manual DNS-01's TXT record too, while the
      // op waits for it) reaches onLeProgress as { name, message } as it happens.
      issueLetsEncrypt: async (name, opts) => {
        await withProgress(leListeners, 'sites.issueLetsEncrypt', { name, opts: opts || {} }, (message) => ({ name, message }));
        return { sites: (await sitesResult()).sites, detail: await detailOf(name) };
      },
      onLeProgress: (cb) => {
        leListeners.add(cb);
        return () => leListeners.delete(cb);
      },
      setRewrite: async (name, patch) => {
        await mutate('sites.setRewrite', { name, patch: patch || {} });
        return sitesResult();
      },
      setDomain: async (name, domain, aliases, allowPublic) => {
        const params = { name, domain: domain || null, aliases: aliases || [] };
        if (typeof allowPublic === 'boolean') params.allowPublic = allowPublic;
        await mutate('sites.setDomain', params);
        return sitesResult();
      },
      setPublicHosts: async (name, enabled) => {
        await mutate('sites.setPublicHosts', { name, enabled: enabled === true });
        return sitesResult();
      },
      setGroup: async (name, group) => {
        await mutate('sites.setMeta', { name, patch: { group: group || null } });
        return sitesResult();
      },
      setNotes: async (name, notes) => {
        await mutate('sites.setMeta', { name, patch: { notes: notes || null } });
        return sitesResult();
      },
      setSleepSuggest: async (name, enabled) => {
        await mutate('sites.setMeta', { name, patch: { sleep_suggest: !!enabled } });
        return sitesResult();
      },
      renameGroup: async (from, to) => {
        await mutate('sites.renameGroup', { from, to: to || null });
        return sitesResult();
      },
      setEnabled: async (name, enabled) => {
        await mutate('sites.setEnabled', { name, enabled: !!enabled });
        return sitesResult();
      },
      sleep: async (name) => {
        await mutate('sites.sleep', { name });
        return sitesResult();
      },
      wake: async (name, minutes) => {
        await mutate('sites.wake', { name, minutes: minutes === undefined || minutes === null ? null : minutes });
        return sitesResult();
      },
      setPhpVersion: async (name, version) => {
        await mutate('sites.setPhp', { name, version: version || null });
        return sitesResult();
      },
      // Node dev server: Electron's setSiteDevServer patch, as the engine's MCP tool runs it (the
      // framework's own binary with the port, else the script with the package manager; a dev
      // server turned on again keeps its saved port, script and runtime).
      setDevServer: async (name, patch) => {
        await mutate('sites.setDevServerPatch', { name, patch: patch || {} });
        return sitesResult();
      },
      // FrankenPHP worker mode (Electron answers { sites, detail }); null clears file/num.
      setFrankenphpWorker: async (name, patch) => {
        const p = patch || {};
        await mutate('sites.setFrankenphpWorker', {
          name,
          ...(typeof p.enabled === 'boolean' ? { enabled: p.enabled } : {}),
          ...(typeof p.file === 'string' || p.file === null ? { file: p.file } : {}),
          ...(typeof p.num === 'number' || p.num === null ? { num: p.num } : {}),
        });
        return { sites: (await sitesResult()).sites, detail: await detailOf(name) };
      },
      laravelDev: (name) => op('sites.laravelDev', { name }),
      setLaravelDev: async (name, enabled) => {
        const r = await mutate('sites.setLaravelDev', { name, enabled: enabled === true });
        return { state: r.state, sites: (await sitesResult()).sites, detail: await detailOf(name) };
      },
      // Electron's envkit:sites:pickLogFile: an open dialog in the site root, then the picked file
      // as a log path relative to it (refused outside the project); null when cancelled.
      pickLogFile: async (name) => {
        const s = await siteOf(name).catch(() => null);
        if (!s) return null;
        const opts = { name: 'Logs', extensions: ['log', 'txt', 'out', 'err', 'jsonl', 'ndjson'], defaultPath: s.root };
        let picked;
        if (typeof window.__ekUiPick === 'function') picked = await window.__ekUiPick('file', opts);
        else {
          picked = await invoke('plugin:dialog|open', {
            options: { directory: false, multiple: false, defaultPath: s.root, filters: [{ name: 'Logs', extensions: opts.extensions }, { name: 'All files', extensions: ['*'] }] },
          });
        }
        if (typeof picked !== 'string' || !picked) return null;
        return op('sites.logPathFromFile', { name, path: picked });
      },
    },

    // The project's committed envkit.json (Electron's envkit:projectConfig:* handlers).
    projectConfig: {
      plan: (name) => op('projectConfig.plan', { name }),
      // A service install streams its steps; `commands` are the process commands the user confirmed.
      apply: (name, opts) => {
        const list = (key) => (opts && Array.isArray(opts[key]) ? { [key]: opts[key].map(String) } : {});
        return withProgress(applyConfigListeners, 'projectConfig.apply', { name, ...list('items'), ...list('commands') }, (message) => ({ site: name, message }));
      },
      onApplyProgress: (cb) => {
        applyConfigListeners.add(cb);
        return () => applyConfigListeners.delete(cb);
      },
      export: (name, opts) => mutate('projectConfig.export', { name, overwrite: !!(opts && opts.overwrite) }),
      openFile: async (name) => {
        await op('projectConfig.openFile', { name });
      },
      // Output chunks arrive as progress lines of this op; listeners get Electron's
      // envkit:projectConfig:taskOutput payload { site, task, chunk }.
      runTask: (name, task, commands) =>
        withProgress(taskOutputListeners, 'projectConfig.runTask', { name, task, commands: Array.isArray(commands) ? commands.map(String) : [] }, (chunk) => ({ site: name, task, chunk })),
      cancelTask: (name, task) => mutate('projectConfig.cancelTask', { name, task }),
      onTaskOutput: (cb) => {
        taskOutputListeners.add(cb);
        return () => taskOutputListeners.delete(cb);
      },
    },

    site: {
      resolveLog: (name) => op('sites.resolveLog', { name }),
      detail: (name) => detailOf(name),
      reverbStatus: async (name) => {
        const st = await op('sites.reverbStatus', { name });
        return { ...st, state: uiState(st.state), pid: st.pid || undefined, message: st.message || undefined };
      },
      applyReverbEnv: async (name) => {
        const updatedKeys = await mutate('sites.applyReverbEnv', { name });
        return { updatedKeys, detail: await detailOf(name) };
      },
      restartReverb: async (name) => {
        await mutate('sites.restartReverb', { name });
        return { detail: await detailOf(name) };
      },
      // Electron's envkit:sites:reverbProgress: each step and output line, a plain string.
      installReverb: async (name) => {
        await withProgress(reverbListeners, 'sites.installReverb', { name });
        return { detail: await detailOf(name) };
      },
      onReverbProgress: (cb) => {
        reverbListeners.add(cb);
        return () => reverbListeners.delete(cb);
      },
      octaneStatus: async (name) => {
        const st = await op('sites.octaneStatus', { name });
        return { ...st, state: uiState(st.state), pid: st.pid || undefined, message: st.message || undefined };
      },
      restartOctane: async (name) => {
        await mutate('sites.restartOctane', { name });
        return { detail: await detailOf(name) };
      },
      stopOctane: async (name) => {
        await mutate('sites.stopOctane', { name });
        return { detail: await detailOf(name) };
      },
      installOctane: async (name, server) => {
        await withProgress(octaneListeners, 'sites.installOctane', { name, server: server || null });
        return { detail: await detailOf(name) };
      },
      onOctaneProgress: (cb) => {
        octaneListeners.add(cb);
        return () => octaneListeners.delete(cb);
      },
      buildStatus: (name) => op('sites.buildStatus', { name }),
      usage: () => op('sites.usage', {}),
      // sites.icon: a favicon in the project, else its GitHub owner's avatar (fetched by envkitd), else nulls.
      icon: (name) => op('sites.icon', { name }),
      openInExplorer: async (name) => { await op('sites.openInExplorer', { name }); },
      openInEditor: async (name) => { await op('sites.openEditor', { name }); },
      // Electron's getSitesDevStatus (collectSiteDevStatus, engine/site-processes/site-dev-status.ts):
      // {hasScripts, dev} per site with a package.json (proxy sites are left out). A Node site in
      // dev mode gets its managed dev server; another site with a `dev` script gets that script's
      // run. Not ported: the "external" state (a Vite started outside EnvKit, read from public/hot).
      devStatus: async () => {
        const out = {};
        await Promise.all(
          (await engineStatus()).sites.map(async (s) => {
            // A dev server kept on a site switched to PHP or static doesn't run (engine
            // dev_server_port), and turning it on is refused: that site gets its `dev` script.
            const switchedAway = !!s.classicDev && !!s.framework && !NODE_FRAMEWORKS.includes(s.framework);
            const isNode = !!s.command && !switchedAway;
            if (!s.command && s.proxyPort) return;
            const pkg = await op('sites.scripts', { name: s.name }).catch(() => null);
            if (!pkg || !pkg.hasPackageJson) return;
            const scripts = pkg.scripts || [];
            const hasDev = pkg.valid !== false && scripts.some((x) => x.name === 'dev' && x.runnable);
            const kind = s.enabled === false ? null : isNode ? ((s.serveMode || 'dev') === 'dev' ? 'devServer' : null) : hasDev ? 'script' : null;
            const info = { hasScripts: scripts.length > 0, dev: null };
            if (kind === 'devServer') {
              const st = s.devServer || {};
              const state = st.state === 'running' ? 'running' : st.state === 'failed' ? 'failed' : 'stopped';
              info.dev = { kind, state, ...(state === 'failed' && st.reason ? { message: st.reason } : {}) };
            } else if (kind === 'script') {
              const run = ((await op('sites.scriptRuns', { name: s.name }).catch(() => [])) || []).find((r) => r.script === 'dev');
              const state = run && run.state === 'running' ? 'running' : run && run.state === 'failed' ? 'failed' : 'stopped';
              info.dev = { kind, state, ...(state === 'failed' ? { exitCode: run.exitCode ?? null } : {}) };
            }
            out[s.name] = info;
          }),
        );
        return out;
      },
      commandEnv: (name) => op('sites.commandEnv', { name }),
      workersStatus: async (name) => {
        const st = await op('sites.workersStatus', { name });
        return { ...st, scheduler: { ...st.scheduler, state: uiState(st.scheduler.state) } };
      },
      restartQueueWorker: async (name, workerId) => {
        await mutate('sites.restartQueueWorker', { name, workerId });
      },
      restartScheduler: async (name) => {
        await mutate('sites.restartScheduler', { name });
      },
      restartProcess: (name, processId) => mutate('sites.restartProcess', { name, processId }),
      stopProcess: (name, processId) => mutate('sites.stopProcess', { name, processId }),
      startProcess: (name, processId) => mutate('sites.startProcess', { name, processId }),
      artisan: (name, args) => mutate('sites.artisan', { name, args: Array.isArray(args) ? args.map(String) : [] }),
      tinkerEval: (name, code) => mutate('sites.tinkerEval', { name, code: String(code || '') }),
      boostGuidelineStatus: (name) => op('sites.boostGuidelineStatus', { name }),
      addBoostGuideline: (name) => mutate('sites.addBoostGuideline', { name }),
      tinker: async (name) => {
        await op('sites.tinker', { name });
      },
      terminal: async (name) => {
        await op('sites.terminal', { name });
      },
      devTerminal: async (name) => {
        await op('sites.devTerminal', { name });
      },
      runScript: (name, script) => op('sites.runScript', { name, script: String(script) }),
      installDeps: (name) => op('sites.runScript', { name, script: null }),
      gitStatus: (name) => op('sites.gitStatus', { name }),
      gitOverview: (name) => op('sites.gitOverview', { name }),
      // discardFile / deleteGoneBranches / forceDeleteGoneBranch: the op refuses them without
      // payload.confirm. The window asks first (the Discard dialog, the Clean up branches modal and
      // its Delete anyway step), so its calls carry it.
      gitRun: (name, action, payload) =>
        mutate('sites.gitRun', {
          name,
          action,
          payload: ['discardFile', 'deleteGoneBranches', 'forceDeleteGoneBranch'].includes(action) ? { ...(payload || {}), confirm: true } : payload || {},
        }),
      gitPull: (name) => mutate('sites.gitRun', { name, action: 'pull' }),
      gitDiff: (name, file, staged) => op('sites.gitDiff', { name, file, staged: Boolean(staged) }),
      scripts: (name) => op('sites.scripts', { name }),
      startScriptRun: (name, script) => mutate('sites.startScriptRun', { name, script }),
      stopScriptRun: (name, script) => mutate('sites.stopScriptRun', { name, script }),
      scriptRuns: (name) => op('sites.scriptRuns', { name }),
      scriptRunOutput: (name, script) => op('sites.scriptRunOutput', { name, script }),
      clearScriptRun: async (name, script) => {
        await mutate('sites.clearScriptRun', { name, script });
      },
      sslStatus: (name) => op('sites.sslStatus', { name }).then((v) => v || undefined),
      devServerStatus: async (name) => (await detailOf(name)).devServerStatus || null,
      restartDevServer: async (name) => {
        await mutate('sites.restartDevServer', { name });
        return { detail: await detailOf(name) };
      },
      stopDevServer: async (name) => {
        await mutate('sites.stopDevServer', { name });
        return { detail: await detailOf(name) };
      },
      onCreateProgress: (cb) => {
        createListeners.add(cb);
        return () => createListeners.delete(cb);
      },
      // The AI agent picked in AI → Connect, run with no tools and no MCP servers (ai_answer.rs).
      generateCommitMessage: (name) => op('sites.generateCommitMessage', { name }),
      explainLogs: (name, source, lines) => op('sites.explainLogs', { name, source: String(source ?? ''), lines: String(lines ?? '') }),
      envList: (name) => op('sites.envList', { name }),
      envRead: (name, file) => op('sites.envRead', { name, file }),
      envWrite: (name, file, content) => op('sites.envWrite', { name, file, content }),
    },

    databases: {
      setMysqlRootPassword: (password) => mutate('databases.setMysqlRootPassword', { password: typeof password === 'string' ? password : '' }),
      hasMysqlRootPassword: () => op('databases.hasMysqlRootPassword'),
      listClients: () => op('databases.listClients'),
      openClient: async (engine, clientId, database, instance) => {
        await op('databases.openClient', { engine, clientId, database: typeof database === 'string' && database ? database : undefined, instance: instance || undefined });
      },
      // TablePlus is commercial with a protected download: its "install" opens the official
      // page, as Electron's handler does. HeidiSQL is installed by envkitd.
      installClient: async (clientId) => {
        if (clientId === 'tableplus') {
          await invoke('open_external', { url: /Mac/i.test(navigator.userAgent) ? 'https://tableplus.com/' : 'https://tableplus.com/windows' });
          return op('databases.listClients');
        }
        return mutate('databases.installClient', { clientId });
      },
      connections: async () => dbConnections(await engineStatus()),
      engineDetails,
      create: async (engine, name, instance) => {
        await op('db.create', { ...dbOn(engine, instance), name });
        return engineDetails(engine, instance);
      },
      drop: async (engine, name, instance, snapshotFirst) => {
        const done = await op('db.drop', { ...dbOn(engine, instance), name, snapshotFirst });
        return { ...(await engineDetails(engine, instance)), snapshotId: (done && done.snapshotId) || null };
      },
      shell: () => op('databases.shell'),
      overview: () => op('databases.overview'),
      users: async (engine, instance) => (DB_ENGINE[engine] ? op('db.listUsers', dbOn(engine, instance)) : { users: [] }),
      createUser: async (engine, input, instance) => ({ ...(await op('db.createUser', { ...dbOn(engine, instance), input: input || {} })), details: await engineDetails(engine, instance) }),
      updateUser: async (engine, name, patch, instance) => ({ ...(await op('db.updateUser', { ...dbOn(engine, instance), name, patch: patch || {} })), details: await engineDetails(engine, instance) }),
      deleteUser: async (engine, name, instance) => ({ ...(await op('db.deleteUser', { ...dbOn(engine, instance), name })), details: await engineDetails(engine, instance) }),
    },

    dbSnapshots: {
      list: (engine, database, instance) => op('db.snapshots', { ...dbOn(engine, instance), name: database }),
      // Every database with snapshots, also dropped ones (absent from the classic app).
      databases: (engine, instance) => op('db.snapshotDatabases', dbOn(engine, instance)),
      create: (engine, database, instance) => op('db.snapshot', { ...dbOn(engine, instance), name: database }),
      createAll: (engine, opts) => op('db.snapshotAll', { ...dbOn(engine, opts && opts.instance), keep: opts && opts.keep }),
      // Electron answers with the engine's refreshed lists too (DbSnapshotRestoreResult &
      // { details }, shared/ipc.ts); the dialog hands them to the page.
      restore: async (engine, database, id, opts) => ({
        ...(await op('db.restoreSnapshot', { ...dbOn(engine, opts && opts.instance), name: database, id, safetySnapshot: !(opts && opts.safetySnapshot === false) })),
        details: await engineDetails(engine, opts && opts.instance),
      }),
      remove: async (engine, database, id, instance) => {
        await op('db.deleteSnapshot', { ...dbOn(engine, instance), name: database, id });
      },
      openFolder: async (engine, database) => {
        await op('db.openSnapshotsFolder', { engine: DB_ENGINE[engine] || engine, name: database });
      },
    },
    dbExport: {
      // Databases → ⋯ → Export .sql: a save dialog, then the dump to the chosen file.
      run: async (engine, database, instance) => {
        const stamp = new Date().toISOString().replace(/[-:]/g, '').replace('T', '-').slice(0, 15);
        const path = await saveDialog({ defaultPath: `${String(database).replace(/[<>:"/\\|?*\u0000-\u001f]/g, '_')}-${stamp}.sql`, filters: [{ name: 'SQL', extensions: ['sql'] }] });
        if (!path) return { canceled: true };
        return { canceled: false, ...(await op('db.export', { ...dbOn(engine, instance), name: database, path })) };
      },
    },
    dbSchema: {
      // Databases → ⋯ → ER diagram: the structure only, {sql, dialect} (mysql | postgres).
      get: (engine, database, instance) => op('db.schema', { ...dbOn(engine, instance), database }),
      // ER diagram → Open in browser: a one-time link to envkitd's local diagram server
      // (127.0.0.1); the window opens it with shell.openExternal.
      openUrl: (engine, database, theme, instance) => op('db.schemaOpen', { ...dbOn(engine, instance), database, theme }),
    },
    dbImport: {
      // Electron's envkit:dbImport:progress {engine, instance, database, bytes, total, percent}:
      // envkitd sends "Imported <bytes> of <total> bytes" with the whole percent read so far.
      run: async (engine, database, filePath, opts) => {
        const instance = opts && opts.instance ? opts.instance : undefined;
        const shape = (message, percent) => {
          const m = /(\d+) of (\d+) bytes/.exec(String(message)) || [];
          return { engine, instance, database, bytes: Number(m[1]) || 0, total: Number(m[2]) || 0, percent: percent ?? 0 };
        };
        const r = await withProgress(dbImportListeners, 'db.import', { ...dbOn(engine, instance), name: database, path: String(filePath), safetySnapshot: !(opts && opts.safetySnapshot === false) }, shape);
        return { ...r, details: await engineDetails(engine, instance) };
      },
      onProgress: (cb) => {
        dbImportListeners.add(cb);
        return () => dbImportListeners.delete(cb);
      },
    },

    siteClone: {
      plan: (name, opts) =>
        op('sites.clonePlan', { name, newName: (opts && opts.newName) || null, dbName: (opts && opts.dbName) || null, targetDir: (opts && opts.targetDir) || null }),
      clone: (req) =>
        withProgress(
          cloneListeners,
          'sites.clone',
          { name: req.name, newName: req.newName, dbName: req.dbName || null, targetDir: req.targetDir || null, skipUploads: !!req.skipUploads },
          (message, percent) => ({ site: req.name, message, percent }),
        ),
      onProgress: (cb) => {
        cloneListeners.add(cb);
        return () => cloneListeners.delete(cb);
      },
    },

    backup: {
      create: (name, opts) => withProgress(backupListeners, 'backup.create', { name, destDir: (opts && opts.destDir) || null }, backupShape(name, false)),
      list: (name) => op('backup.list', { name }),
      restore: async (name, zipPath, opts) => {
        const r = await withProgress(backupListeners, 'backup.restore', { name, zipPath: String(zipPath), files: !(opts && opts.files === false), databases: !(opts && opts.databases === false) }, backupShape(name, true));
        // One warning each; those with a key are shown in the window's language.
        if (r && Array.isArray(r.warnings)) r.warnings.forEach((w) => warnOf({ warning: w && w.message }, w));
        else warnOf(r);
        return r;
      },
      remove: async (zipPath) => {
        await mutate('backup.remove', { zipPath: String(zipPath) });
      },
      openFolder: async (name) => {
        await op('backup.openFolder', { name });
      },
      database: (name) => op('backup.database', { name }),
      setDatabase: (name, choice) =>
        choice === 'none'
          ? mutate('backup.setDatabase', { name, none: true })
          : mutate('backup.setDatabase', { name, engine: (choice && choice.engine) || null, database: (choice && choice.name) || null }),
      onProgress: (cb) => {
        backupListeners.add(cb);
        return () => backupListeners.delete(cb);
      },
      schedule: (name, opts) => op('backup.schedule', { name, check: Boolean(opts && opts.check) }),
      setSchedule: (name, patch) => mutate('backup.setSchedule', { ...(patch || {}), name }),
      onScheduleChanged: (cb) => pushSub('backup.changed', cb),
    },

    mailpit: {
      list: (opts) => op('mail.list', { query: (opts && opts.query) || null, start: (opts && opts.start) || 0, limit: (opts && opts.limit) || 100 }),
      get: (id) => op('mail.get', { id }),
      headers: (id) => op('mail.headers', { id }),
      markRead: (ids) => op('mail.markRead', { ids: ids || [] }),
      delete: (ids) => op('mail.delete', { ids: ids || [] }),
      ports: async () => {
        const st = await engineStatus();
        return { ui: st.ports.mailpit_http, smtp: st.ports.mailpit_smtp };
      },
      getNotify: () => op('mailpit.getNotify'),
      setNotify: async (on) => {
        await mutate('mailpit.setNotify', { on: Boolean(on) });
      },
      unread: async () => {
        const s = service(await engineStatus(), 'mailpit');
        if (!s || s.state !== 'running') return 0;
        return op('mail.list', { limit: 1 }).then((l) => l.unread || 0, () => 0);
      },
      // The daemon watches the inbox; a notice for new mail is the window's (notify says
      // whether the user wants one), and its click calls mailpit.open so every window hears it.
      onNew: (cb) => pushSub('mailpit.new', cb),
      onStats: (cb) => pushSub('mailpit.stats', cb),
      onOpen: (cb) => pushSub('mailpit.open', cb),
      open: (id) => op('mailpit.open', { id: String(id) }),
    },

    // Settings → Blueprints and Sites → New project → From blueprint… (<data>/blueprints.json).
    blueprints: {
      list: () => op('blueprints.list'),
      add: (input) => mutate('blueprints.add', input || {}),
      update: (input) => mutate('blueprints.update', input || {}),
      remove: async (id) => {
        await mutate('blueprints.remove', { id });
      },
      inspect: (zipPath) => op('blueprints.inspect', { zipPath }),
      createSite: (blueprintId, options, opId) => {
        const o = options || {};
        return created('blueprints.createSite', { blueprintId, name: o.name || '', dbName: o.dbName || undefined, admin: o.admin || undefined, tablePrefix: o.tablePrefix || undefined, opId }, 'blueprint');
      },
    },

    cron: {
      list: async () => (await op('cron.list')).map(cronView),
      save: async (job) => {
        const id = job.id || newCronId(job.name);
        const site = job.site === undefined && job.id ? (await cronJob(job.id)).site : job.site;
        await op('cron.save', { id, name: job.name, schedule: job.schedule, command: job.command, cwd: job.cwd || null, site: site || null, enabled: job.enabled !== false });
        return cronView(await cronJob(id));
      },
      remove: async (id) => {
        await op('cron.remove', { id });
      },
      setEnabled: async (id, enabled) => {
        const j = await cronJob(id);
        await op('cron.save', { id, name: j.name, schedule: j.schedule, command: j.command, cwd: j.cwd || null, site: j.site || null, enabled });
      },
      // Waits for the whole run and rejects with its error, as Electron's envkit:cron:run
      // (src/main/engine-bridge.ts: "a manual run awaits the command's full lifetime").
      run: async (id) => {
        await op('cron.run', { id });
      },
      // <logs>/cron/<id>.log, as Electron's cronTailLog / clearCronLog.
      tailLog: async (id, lines) => op('cron.tailLog', { id, lines: lines || 200 }),
      clearLog: async (id) => {
        await op('cron.clearLog', { id });
      },
    },

    logs: {
      list: async () => {
        // The status this call awaited, not the cache: a change elsewhere empties the cache
        // between the await and the mapping.
        const [rows, st] = await Promise.all([op('logs.list'), engineStatus()]);
        return rows.map((l) => ({
          id: fromLogName(l.name, st),
          label: l.label || l.name.replace(/\.log$/, ''),
          kind: l.kind || logKind(l.name),
          size: l.size,
          path: l.path || joinPath(st.dataDir || '', 'logs', l.name),
          mtime: l.modified,
          ...(l.site ? { site: l.site, pattern: l.pattern, origin: l.origin } : {}),
          ...(l.truncated ? { truncated: true } : {}),
          // A "newest file" source (a daily channel, a custom glob): Electron's `logical`.
          ...(l.logical ? { logical: true } : {}),
        }));
      },
      tail: async (id, lines) => {
        const t = await op('logs.tail', { name: id, lines: lines || 500 });
        return { lines: t.lines, truncated: t.lines.length >= (lines || 500) ? 'lines' : 'none', size: t.size, bytesRead: 0, file: id };
      },
      // Electron's readEntries (log-service.ts), in envkitd: the newest `maxBytes` (2 MB, up to
      // 16 MB for "Load older"), or a window around `anchor` (a link or a whole-file search hit),
      // parsed into entries by the file's format (shared/log-parse.ts, ported as log_parse.rs).
      entries: (id, opts) => {
        const o = opts || {};
        const maxBytes = Number(o.maxBytes) > 0 ? Number(o.maxBytes) : undefined;
        const anchor = o.anchor != null && Number.isFinite(Number(o.anchor)) ? Number(o.anchor) : undefined;
        return op('logs.entries', { name: id, maxBytes, anchor });
      },
      // New text arrives on onAppend (envkitd's logs.append events).
      follow: async (id, fromOffset) => {
        await op('logs.follow', { name: id, fromOffset: typeof fromOffset === 'number' ? fromOffset : undefined });
      },
      unfollow: async (id) => {
        await op('logs.unfollow', { name: id });
      },
      onAppend: (cb) => pushSub('logs.append', (e) => cb(e && e.id ? { ...e, id: fromLogName(e.id, engine) } : e)),
      clear: async (id) => {
        await op('logs.clear', { name: id });
      },
      clearAll: () => op('logs.clearAll'),
      delete: async (id) => {
        await op('logs.delete', { name: id });
      },
      // Whole-file search runs in envkitd; a new search with the same id replaces the old one.
      // Progress lines carry Electron's {scannedBytes, totalBytes, hits} as JSON.
      search: (searchId, ids, request) => {
        const r = request || {};
        const shape = (message) => {
          let p = {};
          try {
            p = JSON.parse(message);
          } catch (_) {}
          return { searchId, scannedBytes: p.scannedBytes || 0, totalBytes: p.totalBytes || 0, hits: p.hits || 0 };
        };
        return withProgress(searchListeners, 'logs.searchFiles', { searchId, names: ids || [], query: String(r.query ?? ''), regex: r.regex === true, caseSensitive: r.caseSensitive === true, maxResults: r.maxResults }, shape);
      },
      cancelSearch: (searchId) => op('logs.cancelSearch', { searchId }),
      readRange: (id, offset, before, after) => {
        const n = (v) => Math.max(0, Math.floor(Number(v) || 0));
        return op('logs.readRange', { name: id, offset: n(offset), before: n(before), after: n(after) });
      },
      saveAs: async (id) => {
        const path = await saveDialog({ defaultPath: id });
        if (!path) return null;
        await op('logs.saveCopy', { name: id, path });
        return path;
      },
      reveal: async (id) => {
        await op('logs.reveal', { name: id });
      },
      onSearchProgress: (cb) => {
        searchListeners.add(cb);
        return () => searchListeners.delete(cb);
      },
      // Electron's resolveServiceLogId (engine/logs/resolve-service-log.ts): the service's own
      // logs (never a site's: a custom source, a site's php_error.log), the error log first, then
      // the access log.
      resolveForService: async (bundledId) => {
        const kind = toId(bundledId) === 'mariadb' ? 'mysql' : toId(bundledId) === 'php' ? 'php' : bundledId;
        const own = (await op('logs.list'))
          .filter((l) => !l.site && !l.name.startsWith('php-project:') && (l.kind || logKind(l.name)) === kind)
          .map((l) => l.name);
        if (!own.length) return null;
        const base = (n) => n.replace(/\.log$/, '');
        for (const suffix of ['error', 'access']) {
          const hit = own.find((n) => new RegExp(`[-_:.]${suffix}$`).test(base(n)));
          if (hit) return hit;
        }
        return own[0];
      },
      // The pop-out log window (Electron's openLogWindow): log.html with this bridge.
      open: (id, label, theme) => invoke('open_log_window', { id: String(id), label: String(label || 'Log'), theme: theme === 'light' ? 'light' : 'dark' }),
    },

    ssl: {
      status: async () => {
        const st = await engineStatus();
        return { trusted: !!st.caTrusted, caCertPath: joinPath(st.dataDir, 'certs', 'ca.crt') };
      },
      // Electron's trustSslCertificate: the running web server picks the chain up (nginx was
      // reloaded, Apache/Caddy/FrankenPHP restarted; here a restart of the active one, #174), and
      // its messages, which tEngine translates.
      trust: async () => {
        const r = await mutate('ca.trust');
        if (!r.system || !r.system.ok) {
          return { ok: false, message: (r.system && r.system.error) || 'Could not verify the CA in Trusted Root. Approve the UAC prompt, click Trust again, then restart your browser.' };
        }
        const st = await engineStatus();
        const web = st.webServer || 'nginx';
        const svc = service(st, web);
        if (svc && svc.state === 'running') await mutate('services.restart', { id: svc.id }).catch(() => {});
        const label = { apache: 'Apache', caddy: 'Caddy', frankenphp: 'FrankenPHP' }[web] || 'Nginx';
        return { ok: true, message: `EnvKit CA is trusted and ${label} is using the full certificate chain. Fully quit and reopen your browser, then open https://your-site.test again.` };
      },
      // Every store answers for itself (system, the user's keychain, NSS): one refusal is a failure.
      untrust: async () => {
        const r = await mutate('ca.untrust');
        const failed = [r.system, r.user, ...(r.nss || [])].filter((s) => s && s.ok === false);
        return { ok: failed.length === 0, message: failed.map((s) => s.error).filter(Boolean).join('\n') };
      },
    },
    ports: {
      get: () => op('ports.get'),
      suggest: (key) => op('ports.suggest', { key }),
      suggestWeb: (id) => op('ports.suggest', { key: id }),
      holder: (port) => op('ports.holder', { port }),
      // Only from a Close button that names the program.
      close: (port, exe, pid) => mutate('ports.close', { port, exe, pid }),
      set: async (patch) => {
        const ports = await mutate('ports.set', { patch: patch || {} });
        return { ports, status: uiStatus(await engineStatus(), true) };
      },
      // Stop it: envkitd stops only a leftover EnvKit process, never a foreign program.
      stopConflict: () => mutate('ports.stopConflict'),
    },
    hosts: {
      status: () => op('hosts.status'),
      sync: async () => {
        const result = await mutate('hosts.sync');
        return { ...result, status: uiStatus(await engineStatus(), true) };
      },
    },
    python: { status: () => op('python.status', {}) },
    // The window passes no pids of its own: the daemon reports itself under 'app'.
    monitor: {
      processes: () => op('monitor.processes', {}),
      endProcess: (pid, started) => mutate('monitor.endProcess', { pid, started: String(started) }),
    },
    // The Debug window: a site's collector events (live on debug.event).
    debug: {
      status: (name) => op('debug.status', { name }),
      setEnabled: async (name, on) => {
        await mutate('debug.setEnabled', { name, on: on === true });
      },
      setPassthrough: async (name, on) => {
        await op('debug.setPassthrough', { name, on: on === true });
      },
      setSlowMs: async (name, ms) => {
        await op('debug.setSlowMs', { name, ms });
      },
      setCaptureWorkers: async (name, on) => {
        await op('debug.setCaptureWorkers', { name, on: on === true });
      },
      installCollector: (name) => op('debug.installCollector', { name }),
      removeCollector: (name) => op('debug.removeCollector', { name }),
      tail: (name, query) => {
        const q = query || {};
        return op('debug.tail', { name, branch: q.branch, type: q.type, limit: q.limit });
      },
      branches: (name) => op('debug.branches', { name }),
      clear: async (name, branch) => {
        await op('debug.clear', { name, branch });
      },
      onEvent: (cb) => pushSub('debug.event', cb),
    },

    // The Dumps page (live rows arrive on debug.onEvent with type 'dump').
    dumps: {
      status: () => op('dumps.status'),
      setGlobal: async (on) => {
        await mutate('dumps.setGlobal', { on: Boolean(on) });
      },
      setSite: async (name, on) => {
        await mutate('dumps.setSite', { name, on: Boolean(on) });
        return (await engineStatus()).sites.map(uiSite);
      },
      tail: (query) => {
        const q = query || {};
        return op('dumps.tail', { site: typeof q.site === 'string' && q.site ? q.site : undefined, limit: typeof q.limit === 'number' ? q.limit : undefined });
      },
      clear: async (site) => {
        await op('dumps.clear', { site: typeof site === 'string' && site ? site : undefined });
      },
    },

    // On-demand Xdebug; the toggle itself is settings.save { general: { xdebug } }.
    xdebug: {
      status: () => op('xdebug.status', {}),
      install: () => mutate('xdebug.install', {}),
    },
    node: {
      siteInfo: (name) => op('node.siteInfo', { name }),
      setSiteVersion: (name, version) => mutate('node.setSiteVersion', { name, version: version || undefined }),
      nvmStatus: () => op('node.nvmStatus'),
      nvmAvailable: () => op('node.nvmAvailable'),
      // {ok, output} like Electron's handlers: a failure is the error's message, never a throw.
      nvmInstall: async (version) => {
        try {
          const r = await withProgress(nvmListeners, 'node.nvmInstall', { version, progress: true });
          return { ok: true, output: r.output };
        } catch (e) {
          return { ok: false, output: e && e.message ? e.message : String(e) };
        }
      },
      nvmUse: (version) => nvmResult('node.nvmUse', { version }),
      nvmUninstall: (version) => nvmResult('node.nvmUninstall', { version }),
      nvmInstallSelf: () => nvmResult('node.nvmInstallSelf', {}),
      onNvmProgress: (cb) => {
        nvmListeners.add(cb);
        return () => nvmListeners.delete(cb);
      },
      pmStatus: () => op('node.pmStatus'),
      pmAddToPath: () => mutate('node.pmAddToPath'),
      // {ok, output} like Electron's handler; pnpm and yarn only.
      pmInstall: async (pm) => {
        try {
          const r = await withProgress(pmListeners, 'node.pmInstall', { pm: String(pm) });
          return { ok: true, output: r.output };
        } catch (e) {
          return { ok: false, output: e && e.message ? e.message : String(e) };
        }
      },
      onPmProgress: (cb) => {
        pmListeners.add(cb);
        return () => pmListeners.delete(cb);
      },
    },
    // The Laravel installer alone (Electron's envkit:laravel:*): its status, and the install with
    // each Composer line to the listeners as Electron's plain message string.
    laravel: {
      status: () => op('laravel.status'),
      install: async () => {
        const r = await withProgress(laravelListeners, 'laravel.install', {});
        const { progress, ...status } = r || {};
        return status;
      },
      onProgress: (cb) => {
        laravelListeners.add(cb);
        return () => laravelListeners.delete(cb);
      },
    },
    composerGlobal: {
      list: () => op('composerGlobal.list'),
      latest: (force) => op('composerGlobal.latest', { force: force === true }),
      // The tool's status; each Composer line reaches listeners as Electron's {id, message}.
      run: async (id, action) => {
        const r = await withProgress(composerGlobalListeners, 'composerGlobal.run', { id, action }, (message) => ({ id, message }));
        const { progress, ...status } = r || {};
        return status;
      },
      onProgress: (cb) => {
        composerGlobalListeners.add(cb);
        return () => composerGlobalListeners.delete(cb);
      },
    },
    // Settings → Export / Import config: the window's file dialog, then the op on that path.
    portable: {
      export: async () => {
        try {
          const stamp = new Date().toISOString().slice(0, 10);
          const path = await saveDialog({ defaultPath: `envkit-config-${stamp}.envkit.json`, filters: [{ name: 'EnvKit config', extensions: ['json'] }] });
          if (!path) return { ok: false, canceled: true };
          // confirm: the path is the one the user just picked in the Save dialog (the op refuses to
          // write outside the home folder without it).
          return await op('portable.export', { path, confirm: true });
        } catch (e) {
          return { ok: false, error: e && e.message ? e.message : String(e) };
        }
      },
      import: async () => {
        // Under the click-through runner the plan answers the dialog (window.__ekUiPick).
        const filters = [{ name: 'EnvKit config', extensions: ['json'] }];
        const picked = typeof window.__ekUiPick === 'function' ? await window.__ekUiPick('file', filters) : await invoke('plugin:dialog|open', { options: { multiple: false, filters } });
        if (!picked || typeof picked !== 'string') return { ok: false, canceled: true };
        try {
          const r = await withProgress(portableListeners, 'portable.import', { path: picked });
          const { progress, ...result } = r || {};
          engine = null;
          return { ok: true, result };
        } catch (e) {
          return { ok: false, error: e && e.message ? e.message : String(e) };
        }
      },
      onImportProgress: (cb) => {
        portableListeners.add(cb);
        return () => portableListeners.delete(cb);
      },
    },
    composer: {
      status: () => op('composer.status'),
      install: () => mutate('composer.install'),
    },
    git: {
      status: () => op('git.status'),
      // Each install step reaches onProgress as Electron's envkit:git:progress line.
      install: async () => {
        const { progress, ...r } = (await withProgress(gitListeners, 'git.install', {})) || {};
        return r;
      },
      onProgress: (cb) => {
        gitListeners.add(cb);
        return () => gitListeners.delete(cb);
      },
      contextMenuStatus: () => op('git.contextMenuStatus'),
      // Windows only (Explorer's context menu); Electron's answer elsewhere is a refusal.
      setContextMenu: (enable) => mutate('git.setContextMenu', { enable: !!enable }),
    },
    // Tools → Git profiles and Site → Git → Identity (#212).
    gitProfiles: {
      list: () => op('gitProfiles.list'),
      save: (profile) => op('gitProfiles.save', { profile }),
      remove: (id) => op('gitProfiles.remove', { id }),
      generateKey: (label, comment) => op('gitProfiles.generateKey', comment ? { label, comment } : { label }),
      siteIdentity: (name) => op('gitProfiles.siteIdentity', { name }),
      applyToSite: (name, id) => op('gitProfiles.applyToSite', { name, id }),
      revertSite: (name) => op('gitProfiles.revertSite', { name }),
      setDefault: (id, confirm) => op('gitProfiles.setDefault', { id, confirm: !!confirm }),
      clearDefault: (confirm) => op('gitProfiles.clearDefault', { confirm: !!confirm }),
    },
    // Tools → Git & CLI in one call; PIE (Tools → PHP).
    cli: { panelStatus: () => op('cli.panelStatus') },
    pie: {
      status: () => op('pie.status'),
      install: () => mutate('pie.install'),
    },
    // Tools → GitHub CLI (Windows): the install's steps on envkit:gh:progress.
    // Tools → Build tools (Laravel for Rust's C toolchain); progress lines carry the
    // Laravel (Rust) checklist's `[step:tools] ` prefix, dropped here.
    buildTools: {
      status: () => op('buildTools.status'),
      install: async () => {
        const { progress, ...r } = (await withProgress(buildToolsListeners, 'buildTools.install', {}, (message) => String(message).replace(/^\[step:[a-z]+\]\s?/, ''))) || {};
        return r;
      },
      onProgress: (cb) => {
        buildToolsListeners.add(cb);
        return () => buildToolsListeners.delete(cb);
      },
    },
    gh: {
      status: () => op('gh.status'),
      // Only on the star card's click (github_star.rs): never starts on its own.
      star: () => op('github.star'),
      install: async () => {
        const { progress, ...r } = (await withProgress(ghListeners, 'gh.install', {})) || {};
        return r;
      },
      onProgress: (cb) => {
        ghListeners.add(cb);
        return () => ghListeners.delete(cb);
      },
    },
    runtime: {
      installAioRuntimes: () => mutate('runtime.installAioRuntimes'),
      // EnvKit's own Visual C++ runtime install on the user's click (a failure naming the runtime).
      installVcRedist: (min) => mutate('runtime.installVcRedist', min ? { min } : {}),
      // EnvKit's own Visual C++ runtime install: its steps, for the progress card.
      onProgress: (cb) => pushSub('app.runtimeProgress', cb),
    },
    // Tools → Terminal (Windows only: the tab isn't offered elsewhere). Electron streams the
    // install's steps on envkit:cmder:progress as plain lines.
    cmder: {
      status: () => op('cmder.status'),
      install: async () => {
        const { progress, ...r } = await withProgress(cmderListeners, 'cmder.install', {});
        return r;
      },
      open: () => op('cmder.open'),
      relink: () => mutate('cmder.relink'),
      // An existing Cmder folder instead of EnvKit's copy (validated by envkitd); unlink only
      // clears the setting.
      link: (path) => mutate('cmder.link', { path }),
      unlink: () => mutate('cmder.unlink'),
      // Opt-in: EnvKit's PATH files in the linked Cmder's config/profile.d (only those files).
      setOwnLaunch: (on) => mutate('cmder.setOwnLaunch', { on: !!on }),
      onProgress: (cb) => {
        cmderListeners.add(cb);
        return () => cmderListeners.delete(cb);
      },
      wtStatus: () => op('cmder.wtStatus'),
      addToWindowsTerminal: () => mutate('cmder.addToWindowsTerminal'),
      listAliases: () => op('cmder.listAliases'),
      saveAlias: (name, command) => mutate('cmder.saveAlias', { name, command }),
      removeAlias: (name) => mutate('cmder.removeAlias', { name }),
    },
    editors: { detect: () => op('editors.detect') },
    // Settings → Startup → Browser: the installed browsers (open_external reads the choice).
    browsers: { list: () => op('browsers.list') },
    // Tools → Terminal on macOS: the installed terminal apps for Site → Terminal.
    terminalApps: { list: () => op('terminal.macApps') },
    dns: {
      status: () => op('dns.status'),
      flush: () => mutate('dns.flush'),
      cleanLeftover: () => mutate('dns.cleanLeftover'),
    },
    // Windows run-as-administrator (Settings → Startup). restartAsUser is a relaunch: this
    // build never elevates itself.
    elevation: {
      status: () => op('elevation.status'),
      setRunAsUser: (on) => mutate('elevation.setRunAsUser', { on: on === true }),
      // Electron's envkit:elevation:restartAsUser: an elevated Windows window restarts as the
      // signed-in user (the shell stops the elevated daemon first); elsewhere a relaunch.
      restartAsUser: () => invoke('elevation_restart_as_user'),
    },
    env: {
      info: () => op('env.info'),
      sync: () => mutate('env.sync'),
      addToPath: (ids) => mutate('env.addToPath', { ids: Array.isArray(ids) ? ids.filter((id) => typeof id === 'string') : [] }),
      restart: (openTerminal) => mutate('env.restart', { openTerminal: openTerminal !== false }),
      machinePath: () => op('env.machinePath'),
      cleanMachinePath: (entries) => mutate('env.cleanMachinePath', { entries: Array.isArray(entries) ? entries.filter((e) => typeof e === 'string') : [] }),
    },
    runtimeTool: {
      info: (id) => op('runtimeTool.info', { id }),
      probe: (id) => op('runtimeTool.probe', { id }),
      setOnPath: (id, onPath) => mutate('runtimeTool.setOnPath', { id, onPath: !!onPath }),
    },

    dialog: {
      // window.__ekUiPick exists only under the click-through runner (ENVKIT_UI_SCRIPT): it answers
      // in place of the native dialog, which a page script cannot drive.
      pickDirectory: async (defaultPath) => {
        if (typeof window.__ekUiPick === 'function') return window.__ekUiPick('directory');
        const picked = await invoke('plugin:dialog|open', { options: { directory: true, multiple: false, defaultPath: typeof defaultPath === 'string' && defaultPath ? defaultPath : undefined } });
        return typeof picked === 'string' ? picked : null;
      },
      // Electron's envkit:dialog:file: one file, optionally filtered by extension.
      pickFile: async (opts) => {
        if (typeof window.__ekUiPick === 'function') return window.__ekUiPick('file', opts);
        const filters = opts && Array.isArray(opts.extensions) ? [{ name: opts.name || 'Files', extensions: opts.extensions }] : undefined;
        const picked = await invoke('plugin:dialog|open', { options: { directory: false, multiple: false, filters } });
        return typeof picked === 'string' ? picked : null;
      },
      // Electron's webUtils.getPathForFile for a dropped file: the webview's File has no path, so
      // a native drop (Tauri's drag-drop event) is replayed as a DOM drop whose Files carry it.
      pathForFile: (file) => (file && droppedPaths.get(file)) || '',
    },
    shell: { openExternal: (url) => invoke('open_external', { url }), readClipboard: () => invoke('clipboard_read_text'), saveClipboardImage: () => invoke('clipboard_save_image') },

    // Boot-time reads with honest empty answers.
    window: {
      // Electron's envkit:window:hidden: main.tsx turns it into document.hidden
      // (lib/window-hidden.ts), so every poll pauses while the window is hidden or minimized.
      onHidden: (cb) => {
        hiddenListeners.add(cb);
        if (lastHidden !== null) queueMicrotask(() => hiddenListeners.has(cb) && cb(lastHidden));
        return () => hiddenListeners.delete(cb);
      },
      // A tray shortcut (Settings), Electron's envkit:nav, and an AI client's open_app (the shell
      // shows the window, this opens the page).
      onNavigate: (cb) => {
        navListeners.add(cb);
        const off = pushSub('app.open', (d) => d && d.route && cb(d.route));
        return () => {
          navListeners.delete(cb);
          off();
        };
      },
      onCommand: (cb) => {
        commandListeners.add(cb);
        return () => commandListeners.delete(cb);
      },
      // Electron's main-initiated reload (a renderer location.reload() was a blocked navigation there).
      reload: () => {
        invoke('window_reload').catch(() => {});
      },
      // The header's own controls on the frameless Windows/Linux window (TitleBar.tsx);
      // close: the shell hides to the tray, as Electron (unless Startup → keep running is off).
      minimize: () => currentWindow().minimize(),
      maximize: () => currentWindow().toggleMaximize(),
      close: () => currentWindow().close(),
      onMaximized: (cb) => {
        const w = currentWindow();
        let last = null;
        const check = () =>
          w.isMaximized().then((m) => {
            if (m !== last) cb((last = m));
          }, () => {});
        check();
        const off = w.onResized(check);
        return () => {
          off.then((f) => f()).catch(() => {});
        };
      },
      // Electron's envkit:window:setTheme (nativeTheme.themeSource): the native windows follow
      // the app's theme; 'system' follows the OS.
      setTheme: (theme) => {
        if (theme === 'light' || theme === 'dark' || theme === 'system') invoke('window_set_theme', { theme }).catch(() => {});
      },
      // The glass window (macOS vibrancy / Windows 11 acrylic, desktop/src/glass.rs): whether
      // the window wears it now; main.tsx mirrors it as html.vibrancy before the first render.
      getVibrancy: () => invoke('window_get_vibrancy').then((on) => on === true, () => false),
      onVibrancy: (cb) => {
        vibrancyListeners.add(cb);
        if (lastVibrancy !== null) queueMicrotask(() => vibrancyListeners.has(cb) && cb(lastVibrancy));
        return () => vibrancyListeners.delete(cb);
      },
      // Quit and start again (settings that apply at launch, a moved data folder): the shell
      // stops the daemon and restarts; under the click-through runner it is recorded instead.
      relaunch: () => invoke('window_relaunch'),
      // Whether this machine can show it at all ({available, reason?, windowsBuild?}): Linux
      // 'platform', Windows below build 22621 'windows-version', the OS asking for solid windows
      // 'reduced-transparency'.
      getGlassSupport: () => invoke('window_glass_support'),
      // The live toggle: answers the resulting state (false on a Windows window created opaque,
      // and the page offers the relaunch, as Electron). Settings persists general.vibrancy itself.
      setVibrancy: (on) => invoke('window_set_vibrancy', { on: on !== false }),
    },
    // The renderer loads community language files through locales.setup() and lets them
    // override built-in strings. Nothing is overridden here: error reports are sent as in
    // Electron (diagnostics.report below), so the toast texts are the renderer's own.
    locales: {
      // <data>/locales: the README and the English template are written, and the user's
      // <code>.json files come back.
      setup: async (en) => op('locales.setup', { en: en && typeof en === 'object' ? en : {} }).catch(() => []),
      openFolder: async () => {
        await op('locales.openFolder');
      },
    },
    // Fire-and-forget, as Electron's send: the daemon keeps only the allow-listed events and
    // values (shared/analytics-events.ts) and sends them with the next heartbeat when sending is on.
    analytics: {
      track: (name, props) => {
        op('analytics.track', { name: typeof name === 'string' ? name : '', props: props && typeof props === 'object' ? props : {} }).catch(() => {});
      },
      setUiLanguage: (code) => {
        op('analytics.setUiLanguage', { code: typeof code === 'string' ? code : '' }).catch(() => {});
      },
    },
    diagnostics: {
      // Fire-and-forget, as Electron's send: the app log, and an error event when sending is on.
      report: (error) => {
        const e = error || {};
        const str = (v) => (typeof v === 'string' ? v : v == null ? undefined : String(v));
        op('diagnostics.report', { source: str(e.source), message: str(e.message), stack: str(e.stack), componentStack: str(e.componentStack), url: str(e.url) }).catch(() => {});
      },
      openLog: async () => {
        await op('diagnostics.openLog');
      },
      logPath: () => op('diagnostics.logPath'),
    },
    // Settings → Updates and the update dialog: envkitd checks the release feed and downloads;
    // the window installs (desktop/src/updater.rs, tauri-plugin-updater). Every status reaches
    // onStatus as Electron's envkit:update:status does (update.status events).
    update: {
      current: () => op('update.current'),
      // A check that can't reach envkitd ends as an error status, never on `checking` for good
      // (the engine failed to start: Settings → Updates spun forever). The engine
      // down is `engineDown`: the page offers "Download the latest version" (below) instead.
      check: async () => {
        updateStatus({ state: 'checking' });
        try {
          return updateStatus(await mutate('update.check'));
        } catch (e) {
          const down = e && e.code === 'DISCONNECTED';
          const message = (e && e.message) || String(e);
          const st = { state: 'error', message, reason: 'unknown', engineDown: down, manual: { releaseUrl: LATEST_DOWNLOAD_FALLBACK } };
          updateStatus(st);
          if (down) return st;
          throw e;
        }
      },
      // "Download the latest version": the window finds the newest release of this app for this
      // OS itself, without envkitd (desktop open_latest_download, envkit-core
      // manual_download.rs), and opens it; { url, version, direct }. Absent in classic.
      openLatestDownload: () => invoke('open_latest_download'),
      download: async () => updateStatus(await mutate('update.download')),
      // Fire-and-forget, as Electron's send: a failure arrives as an error status.
      install: () => {
        invoke('update_install').catch(() => {});
      },
      onStatus: (cb) => {
        updateListeners.add(cb);
        return () => updateListeners.delete(cb);
      },
      // "Switch back to classic EnvKit" (desktop/src/switch.rs). The
      // classic app has no such API, so the shared renderer shows it only here.
      switchBack: {
        status: async () => {
          const [cur, m] = await Promise.all([op('update.current'), op('migration.detect').catch(() => ({}))]);
          return { available: cur.switchBack === true, showNotice: m.adopted === true && m.noticeShown !== true };
        },
        noticeShown: async () => void (await mutate('migration.noticeShown')),
        run: () => invoke('switch_back'),
      },
    },
    // The Polls panel (typed results, never throws, as Electron's handlers).
    polls: {
      list: () => op('polls.list').catch(() => ({ ok: false, reason: 'network' })),
      vote: (id, value) => op('polls.vote', { id: String(id ?? ''), value: Number(value) }).catch(() => ({ ok: false, reason: 'network' })),
      suggest: (input) => op('polls.suggest', { title: String((input && input.title) || ''), body: String((input && input.body) || '') }).catch(() => ({ ok: false, reason: 'network' })),
      mySuggestions: () => op('polls.suggestions').catch(() => ({ ok: false, reason: 'network' })),
    },
    // Servers → SSH (envkit-core ssh/, shared/ssh.ts). Every ssh.* / sftp.* op answers only on
    // the window's own envkitd connection (shell.hello). A tab's terminal stream is its own
    // connection (desktop ssh.rs): output arrives as raw bytes over a Tauri Channel, keystrokes go
    // back in order (each input waits for the one before it). Local paths come only from the OS
    // dialogs and drops, never typed by the page.
    ssh: (() => {
      const str = (v) => String(v ?? '');
      const secretsOf = (x) => {
        const out = {};
        if (x && typeof x.password === 'string' && x.password) out.password = x.password;
        if (x && typeof x.passphrase === 'string' && x.passphrase) out.passphrase = x.passphrase;
        if (x && x.save === true) out.save = true;
        if (x && Number.isInteger(x.hop) && x.hop >= 0) out.hop = x.hop;
        return out;
      };
      const quickOf = (q) => {
        if (!q || typeof q !== 'object') return undefined;
        const out = { host: str(q.host).trim() };
        if (q.port !== undefined && q.port !== null && q.port !== '') out.port = Number(q.port);
        for (const k of ['user', 'auth', 'keyPath', 'name', ...quickFields]) if (typeof q[k] === 'string' && q[k]) out[k] = q[k];
        return out;
      };
      let inputs = Promise.resolve();
      // tab -> the id of this page's attach of it (ssh.rs Attachments), and the attach on its way.
      const sshAttachIds = new Map();
      const sshAttaching = new Map();
      // Input, resize and ack sent before the attach answered wait for its id.
      const sshAttachOf = (t) => (sshAttachIds.has(t) ? Promise.resolve(sshAttachIds.get(t)) : sshAttaching.get(t) || Promise.resolve(0));
      return {
        sessions: () => op('ssh.sessions'),
        saveSession: (session, secrets) => {
          const p = { session: session && typeof session === 'object' ? session : {} };
          for (const k of ['password', 'passphrase']) {
            if (!secrets || !(k in secrets)) continue;
            if (secrets[k] === null) p[k] = null;
            else if (typeof secrets[k] === 'string' && secrets[k]) p[k] = secrets[k];
          }
          return op('ssh.saveSession', p);
        },
        deleteSession: (id) => op('ssh.deleteSession', { id: str(id) }),
        importConfig: () => op('ssh.importConfig'),
        // Without a path: the Open dialog first (canceled: nothing picked). The window calls it
        // again with the returned path for the passphrase or the conflict choice.
        importSessions: async (opts) => {
          const o = opts && typeof opts === 'object' ? opts : {};
          let picked = typeof o.path === 'string' && o.path ? o.path : null;
          if (!picked) {
            // Under the click-through runner the plan answers the dialog (window.__ekUiPick).
            const filters = [{ name: 'EnvKit SSH sessions', extensions: ['json', 'ekx'] }];
            picked = typeof window.__ekUiPick === 'function' ? await window.__ekUiPick('file', filters) : await invoke('plugin:dialog|open', { options: { multiple: false, filters } });
          }
          if (!picked || typeof picked !== 'string') return { added: 0, skipped: 0, canceled: true };
          const p = { path: picked };
          if (typeof o.passphrase === 'string' && o.passphrase) p.passphrase = o.passphrase;
          if (o.onConflict === 'skip' || o.onConflict === 'replace' || o.onConflict === 'copy') p.onConflict = o.onConflict;
          try {
            return { ...(await op('ssh.importSessions', p)), path: picked };
          } catch (e) {
            e.path = picked;
            throw e;
          }
        },
        // A passphrase: the encrypted .ekx (with the secrets / key files when asked); none: plain JSON.
        exportSessions: async (opts) => {
          const o = opts && typeof opts === 'object' ? opts : {};
          const encrypted = typeof o.passphrase === 'string' && o.passphrase.length > 0;
          const path = await saveDialog(encrypted ? { defaultPath: 'envkit-ssh-sessions.ekx', filters: [{ name: 'EnvKit encrypted export', extensions: ['ekx'] }] } : { defaultPath: 'envkit-ssh-sessions.json', filters: [{ name: 'JSON', extensions: ['json'] }] });
          if (typeof path !== 'string' || !path) return { ok: false };
          const p = { path };
          if (encrypted) {
            p.passphrase = o.passphrase;
            p.includeSecrets = o.includeSecrets === true;
            p.includeKeys = o.includeKeys === true;
          }
          return op('ssh.exportSessions', p);
        },
        connect: (input) => {
          const i = input && typeof input === 'object' ? input : {};
          const p = { ...secretsOf(i) };
          if (typeof i.sessionId === 'string' && i.sessionId) p.sessionId = i.sessionId;
          const q = quickOf(i.quick);
          if (q) p.quick = q;
          if (Number.isInteger(i.cols)) p.cols = i.cols;
          if (Number.isInteger(i.rows)) p.rows = i.rows;
          return op('ssh.connect', p);
        },
        reconnect: (tab, secrets) => op('ssh.reconnect', { tab: str(tab), ...secretsOf(secrets) }),
        tabs: () => op('ssh.tabs'),
        close: (tab) => {
          const t = str(tab);
          const id = sshAttachIds.get(t);
          if (id) invoke('ssh_detach', { tab: t, attach: id }).catch(() => {});
          return op('ssh.close', { tab: t });
        },
        answerHostKey: (tab, trust, replace) => op('ssh.hostKeyAnswer', { tab: str(tab), trust: trust === true, replace: replace === true }),
        ping: (tab) => op('ssh.ping', { tab: str(tab) }),
        // The server status row (envkit-core ssh/stats.rs): the window asks while the tab is visible.
        stats: (tab) => op('ssh.stats', { tab: str(tab) }),
        prefs: () => op('ssh.prefs'),
        setPrefs: (prefs) => {
          const p = {};
          if (prefs && typeof prefs.serverStats === 'boolean') p.serverStats = prefs.serverStats;
          return op('ssh.setPrefs', p);
        },
        cd: (tab, path) => op('ssh.cd', { tab: str(tab), path: str(path) }),
        // Split panes (envkit-core ssh/layout.rs): the doc is checked again in the daemon.
        layout: () => op('ssh.layout'),
        setLayout: (doc) => {
          const d = doc && typeof doc === 'object' ? doc : {};
          const obj = (v) => (v && typeof v === 'object' && !Array.isArray(v) ? v : {});
          return op('ssh.setLayout', { rev: Number.isInteger(d.rev) ? d.rev : 0, groups: Array.isArray(d.groups) ? d.groups : [], windows: obj(d.windows), titles: obj(d.titles) });
        },
        onLayout: (cb) => pushSub('servers.sshLayout', cb),
        // A session saved, moved, deleted or imported in any window (or by envkitd itself).
        onSessions: (cb) => pushSub('servers.sshSessions', () => cb()),
        // Torn-off windows (desktop/src/ssh.rs): labels, sizes and places come from the shell.
        window: {
          label: () => {
            try {
              return String(currentWindow().label || 'main');
            } catch (_) {
              return 'main';
            }
          },
          list: () => invoke('ssh_windows').then((l) => (Array.isArray(l) ? l.map(String) : [])),
          open: (theme, at) =>
            invoke('ssh_open_window', { theme: theme === 'light' ? 'light' : 'dark', at: at && Number.isFinite(at.x) && Number.isFinite(at.y) ? [at.x, at.y] : null }).then(String),
          dropAt: () =>
            invoke('ssh_drop_at').then((r) =>
              r && typeof r === 'object' ? { window: typeof r.window === 'string' ? r.window : null, x: Number(r.x), y: Number(r.y) } : null,
            ),
          close: (mode) => invoke('ssh_window_close', { mode: mode === 'close' ? 'close' : 'asking' }).then(() => undefined),
          onWindows: (cb) => pushSub('servers.sshWindows', (d) => cb({ windows: Array.isArray(d && d.windows) ? d.windows.map(String) : [], closed: d && typeof d.closed === 'string' ? d.closed : null })),
          onCloseRequested: (cb) => pushSub('servers.sshCloseRequested', () => cb()),
        },
        publicKey: () => op('ssh.publicKey'),
        // AI tools over MCP (envkit-core ssh/ai.rs): the switches and the audit list are the
        // window's only (ssh.* ops); the tools themselves are MCP's ssh_*.
        aiSettings: () => op('ssh.aiSettings'),
        setAiAccess: (enabled) => op('ssh.setAiAccess', { enabled: enabled === true }),
        aiActivity: (server, limit) => {
          const p = {};
          if (typeof server === 'string' && server) p.server = server;
          if (Number.isInteger(limit) && limit > 0) p.limit = limit;
          return op('ssh.aiActivity', p);
        },
        onAiActivity: (cb) => pushSub('servers.sshAi', cb),
        // Command snippets (envkit-core ssh/snippets.rs): window-only like every ssh.* op.
        // Whether the op list is in yet (caps() reads it), and a promise for it; onCaps fires when
        // it arrives or changes (a reconnect to a newer envkitd).
        capsKnown: () => !!knownOps(),
        capsReady: () => registryReady(),
        onCaps: (cb) => {
          if (typeof cb !== 'function') return () => {};
          capsListeners.add(cb);
          return () => capsListeners.delete(cb);
        },
        caps: () => ({ snippets: !!knownOps() && registry.has('ssh.snippets'), envs: !!registry && registry.has('ssh.saveEnv'), move: !!registry && registry.has('ssh.moveSessions'), stats: !!registry && registry.has('ssh.stats'), layout: !!registry && registry.has('ssh.setLayout'), tunnels: !!registry && registry.has('ssh.tunnels'), windows: true }),
        snippets: () => op('ssh.snippets'),
        saveSnippet: (snippet) => {
          const x = snippet && typeof snippet === 'object' ? snippet : {};
          const sc = x.scope && typeof x.scope === 'object' ? x.scope : { kind: 'global' };
          const scope = sc.kind === 'group' ? { kind: 'group', group: str(sc.group) } : sc.kind === 'session' ? { kind: 'session', sessionId: str(sc.sessionId) } : { kind: 'global' };
          const p = { name: str(x.name), body: str(x.body), scope, run: x.run === true };
          if (typeof x.id === 'string' && x.id) p.id = x.id;
          if (typeof x.description === 'string' && x.description) p.description = x.description;
          return op('ssh.saveSnippet', { snippet: p });
        },
        deleteSnippet: (id) => op('ssh.deleteSnippet', { id: str(id) }),
        // Environment tags (envkit-core ssh/store.rs): custom ones only, the built-ins are fixed.
        saveEnv: (env) => {
          const x = env && typeof env === 'object' ? env : {};
          const p = { name: str(x.name), color: str(x.color), warn: x.warn === true };
          if (typeof x.id === 'string' && x.id) p.id = x.id;
          return op('ssh.saveEnv', { env: p });
        },
        deleteEnv: (id) => op('ssh.deleteEnv', { id: str(id) }),
        // Drag-and-drop and Move to group (envkit-core ssh/store.rs move_sessions): one save.
        moveSessions: (ids, group, opts) => {
          const list = (v) => (Array.isArray(v) ? v.filter((x) => typeof x === 'string' && x) : []);
          const o = opts && typeof opts === 'object' ? opts : {};
          const p = { ids: list(ids), group: typeof group === 'string' && group.trim() ? group : null };
          if (typeof o.beforeId === 'string' && o.beforeId) p.beforeId = o.beforeId;
          const shown = list(o.shown);
          if (shown.length) p.shown = shown;
          return op('ssh.moveSessions', p);
        },
        // Port forwards (envkit-core ssh/tunnels.rs): window-only like every ssh.* op; absent on
        // an envkitd without them.
        tunnels: () => op('ssh.tunnels'),
        saveTunnel: (sessionId, tunnel, opts) => {
          const x = tunnel && typeof tunnel === 'object' ? tunnel : {};
          const kind = x.kind === 'remote' || x.kind === 'dynamic' ? x.kind : 'local';
          const p = { kind, bindPort: Number(x.bindPort) || 0 };
          if (typeof x.id === 'string' && x.id) p.id = x.id;
          if (typeof x.name === 'string' && x.name.trim()) p.name = x.name.trim();
          if (typeof x.bindHost === 'string' && x.bindHost.trim()) p.bindHost = x.bindHost.trim();
          if (kind !== 'dynamic') {
            if (typeof x.targetHost === 'string' && x.targetHost.trim()) p.targetHost = x.targetHost.trim();
            p.targetPort = Number(x.targetPort) || 0;
          }
          const params = { sessionId: str(sessionId), tunnel: p };
          if (opts && opts.allowNonLoopback === true) params.allowNonLoopback = true;
          return op('ssh.saveTunnel', params);
        },
        deleteTunnel: (sessionId, tunnelId) => op('ssh.deleteTunnel', { sessionId: str(sessionId), tunnelId: str(tunnelId) }),
        startTunnel: (sessionId, tunnelId, secrets) => {
          const x = secrets && typeof secrets === 'object' ? secrets : {};
          const p = { sessionId: str(sessionId), tunnelId: str(tunnelId) };
          if (typeof x.password === 'string' && x.password) p.password = x.password;
          if (typeof x.passphrase === 'string' && x.passphrase) p.passphrase = x.passphrase;
          if (x.save === true) p.save = true;
          if (Number.isInteger(x.hop)) p.hop = x.hop;
          return op('ssh.startTunnel', p);
        },
        stopTunnel: (sessionId, tunnelId) => op('ssh.stopTunnel', { sessionId: str(sessionId), tunnelId: str(tunnelId) }),
        tunnelHostKey: (sessionId, trust, replace) => op('ssh.tunnelHostKey', { sessionId: str(sessionId), trust: trust === true, replace: replace === true }),
        attach: (tab, onData, onEvent) => {
          const T = tauri().core;
          const data = new T.Channel();
          data.onmessage = (m) => {
            try {
              onData(m instanceof ArrayBuffer ? new Uint8Array(m) : m instanceof Uint8Array ? m : new Uint8Array(m || []));
            } catch (_) {}
          };
          const events = new T.Channel();
          events.onmessage = (e) => {
            try {
              onEvent(e);
            } catch (_) {}
          };
          // The attach's id: input, resize, ack and detach name it, so a view that unmounts after
          // the tab moved to another window can't touch that window's stream (ssh.rs).
          const t = str(tab);
          const attaching = invoke('ssh_attach', { tab: t, onData: data, onEvent: events }).then((id) => Number(id) || 0);
          sshAttaching.set(t, attaching);
          let mine = 0;
          const ready = attaching.then((id) => {
            mine = id;
            if (sshAttaching.get(t) === attaching) sshAttachIds.set(t, id);
          });
          return {
            ready,
            detach: () =>
              attaching
                .then((id) => {
                  if (sshAttachIds.get(t) === id) sshAttachIds.delete(t);
                  if (sshAttaching.get(t) === attaching) sshAttaching.delete(t);
                  return invoke('ssh_detach', { tab: t, attach: id || mine });
                })
                .catch(() => {}),
          };
        },
        input: (tab, data) => {
          const t = str(tab);
          const d = str(data);
          if (!d) return;
          // A paste goes in pieces of at most 16 KB, each after the one before.
          for (let i = 0; i < d.length; i += 16384) {
            const piece = d.slice(i, i + 16384);
            inputs = inputs.then(() => sshAttachOf(t)).then((id) => invoke('ssh_input', { tab: t, attach: id, data: piece })).catch(() => {});
          }
        },
        resize: (tab, cols, rows) => {
          const t = str(tab);
          sshAttachOf(t)
            .then((id) => invoke('ssh_resize', { tab: t, attach: id, cols: Math.max(2, cols | 0), rows: Math.max(2, rows | 0) }))
            .catch(() => {});
        },
        ack: (tab, bytes) => {
          const t = str(tab);
          sshAttachOf(t)
            .then((id) => invoke('ssh_ack', { tab: t, attach: id, bytes: Math.max(0, bytes | 0) }))
            .catch(() => {});
        },
        pickKeyFile: async () => {
          if (typeof window.__ekUiPick === 'function') return window.__ekUiPick('file');
          const picked = await invoke('plugin:dialog|open', { options: { directory: false, multiple: false } });
          return typeof picked === 'string' ? picked : null;
        },
        sftp: {
          list: (tab, path) => op('sftp.list', path ? { tab: str(tab), path: str(path) } : { tab: str(tab) }),
          mkdir: (tab, dir, name) => op('sftp.mkdir', { tab: str(tab), dir: str(dir), name: str(name) }),
          rename: (tab, from, to) => op('sftp.rename', { tab: str(tab), from: str(from), to: str(to) }),
          remove: (tab, path, typed) => op('sftp.remove', typed ? { tab: str(tab), path: str(path), typed: str(typed) } : { tab: str(tab), path: str(path) }),
          upload: (tab, paths, dir, overwrite) =>
            op('sftp.upload', { tab: str(tab), paths: (Array.isArray(paths) ? paths : []).map(str).filter(Boolean), dir: str(dir), overwrite: overwrite === true }),
          pickUpload: async () => {
            if (typeof window.__ekUiPick === 'function') {
              const p = await window.__ekUiPick('file');
              return p ? [p] : [];
            }
            const picked = await invoke('plugin:dialog|open', { options: { directory: false, multiple: true } });
            return Array.isArray(picked) ? picked.map(String) : typeof picked === 'string' ? [picked] : [];
          },
          download: async (tab, path, name) => {
            const local = await saveDialog({ defaultPath: str(name) || 'download' });
            if (typeof local !== 'string' || !local) return null;
            return op('sftp.download', { tab: str(tab), path: str(path), localPath: local });
          },
          read: (tab, path, image) => op('sftp.read', { tab: str(tab), path: str(path), image: image === true }),
          readRange: (tab, path, offset, length) =>
            op('sftp.readRange', { tab: str(tab), path: str(path), offset: Math.max(0, Math.floor(Number(offset) || 0)), length: Math.max(0, Math.floor(Number(length) || 0)) }),
          archive: (tab, path) => op('sftp.archive', { tab: str(tab), path: str(path) }),
          extract: (tab, path) => op('sftp.extract', { tab: str(tab), path: str(path) }),
          write: (tab, path, text, opts) => {
            const o = opts && typeof opts === 'object' ? opts : {};
            const p = { tab: str(tab), path: str(path), text: typeof text === 'string' ? text : '', force: o.force === true, isNew: o.isNew === true };
            if (typeof o.mtime === 'number') p.mtime = o.mtime;
            if (typeof o.size === 'number') p.size = o.size;
            return op('sftp.write', p);
          },
          newFile: (tab, dir, name) => op('sftp.newFile', { tab: str(tab), dir: str(dir), name: str(name) }),
          duplicate: (tab, path) => op('sftp.duplicate', { tab: str(tab), path: str(path) }),
          // What this envkitd can do (newer ops): the panel hides an action whose op is missing.
          caps: () => {
            const has = (n) => !!knownOps() && registry.has(n);
            return { chmod: has('sftp.chmod'), owners: has('sftp.owners'), copy: has('sftp.copy'), downloadTo: has('sftp.chmod'), readRange: has('sftp.readRange'), archive: has('sftp.archive') };
          },
          chmod: (tab, paths, change) => {
            const c = change && typeof change === 'object' ? change : {};
            const p = { tab: str(tab), paths: (Array.isArray(paths) ? paths : []).map(str).filter(Boolean), recursive: c.recursive === true };
            for (const k of ['mode', 'fileMode', 'dirMode', 'uid', 'gid']) if (typeof c[k] === 'number' && Number.isFinite(c[k])) p[k] = Math.max(0, c[k] | 0);
            return op('sftp.chmod', p);
          },
          owners: (tab) => op('sftp.owners', { tab: str(tab) }),
          copy: (tab, paths, dir) => op('sftp.copy', { tab: str(tab), paths: (Array.isArray(paths) ? paths : []).map(str).filter(Boolean), dir: str(dir) }),
          // Several files/folders: asks for a local folder once, then each one goes into it (a
          // free name there). null when cancelled.
          downloadTo: async (tab, paths) => {
            let dir;
            if (typeof window.__ekUiPick === 'function') dir = await window.__ekUiPick('directory');
            else dir = await invoke('plugin:dialog|open', { options: { directory: true, multiple: false } });
            if (typeof dir !== 'string' || !dir) return null;
            const ids = [];
            const failed = [];
            for (const p of (Array.isArray(paths) ? paths : []).map(str).filter(Boolean)) {
              try {
                const r = await op('sftp.download', { tab: str(tab), path: p, localDir: dir });
                ids.push(...((r && r.ids) || []));
              } catch (e) {
                failed.push({ path: p, error: (e && e.message) || String(e) });
              }
            }
            return { ids, failed, dir };
          },
          transfers: () => op('sftp.transfers'),
          cancel: (id) => op('sftp.cancel', { id: str(id) }),
          pause: (id) => op('sftp.pause', { id: str(id) }),
          resume: (id) => op('sftp.resume', { id: str(id) }),
          retry: (id) => op('sftp.retry', { id: str(id) }),
          clearTransfers: () => op('sftp.clearTransfers'),
        },
      };
    })(),
    // Secrets (envkit-core vault.rs, shared/secrets.ts). Every secrets.* op answers only on
    // the window's own envkitd connection (shell.hello), like ssh.*. Files come from the OS
    // dialogs: a .env to import, where to export it, a backup to write or restore.
    secrets: (() => {
      const str = (v) => String(v ?? '');
      const TYPES = ['kv', 'token', 'db', 'note'];
      const itemOf = (i) => {
        const x = i && typeof i === 'object' ? i : {};
        const out = { name: str(x.name), project: str(x.project), environment: str(x.environment), type: TYPES.includes(x.type) ? x.type : 'kv' };
        if (typeof x.id === 'string' && x.id) out.id = x.id;
        return out;
      };
      const pick = async (filters) => {
        if (typeof window.__ekUiPick === 'function') return window.__ekUiPick('file', filters);
        const picked = await invoke('plugin:dialog|open', { options: { multiple: false, filters } });
        return typeof picked === 'string' && picked ? picked : null;
      };
      const ENV_FILTERS = [{ name: '.env', extensions: ['env', 'local', 'production', 'staging', 'example'] }, { name: 'All files', extensions: ['*'] }];
      const scope = (project, environment) => ({ project: str(project), environment: str(environment) });
      return {
        status: () => op('secrets.status'),
        list: (project) => op('secrets.list', typeof project === 'string' && project ? { project } : {}),
        get: (id) => op('secrets.get', { id: str(id) }),
        set: (item, value) => {
          const p = { item: itemOf(item) };
          if (typeof value === 'string') p.value = value;
          return op('secrets.set', p);
        },
        delete: (id) => op('secrets.delete', { id: str(id) }),
        previewImportEnv: async (project, environment) => {
          const path = await pick(ENV_FILTERS);
          if (!path) return { entries: [], skippedLines: [], added: 0, updated: 0, unchanged: 0, kept: 0, canceled: true };
          const r = await op('secrets.importEnv', { ...scope(project, environment), path });
          return { ...r, path };
        },
        importEnv: (project, environment, path, overwrite, onlySecrets) => op('secrets.importEnv', { ...scope(project, environment), path: str(path), apply: true, overwrite: overwrite !== false, onlySecrets: onlySecrets === true }),
        previewExportEnv: async (project, environment) => {
          const path = await saveDialog({ defaultPath: environment === 'local' ? '.env' : `.env.${str(environment)}` });
          if (typeof path !== 'string' || !path) return { changes: [], invalidNames: [], fileExists: false, written: false, canceled: true };
          return op('secrets.exportEnv', { ...scope(project, environment), path });
        },
        exportEnv: (project, environment, path, mode) => op('secrets.exportEnv', { ...scope(project, environment), path: str(path), mode: mode === 'replace' ? 'replace' : 'merge', apply: true }),
        backup: async (passphrase) => {
          const stamp = new Date().toISOString().slice(0, 10);
          const path = await saveDialog({ defaultPath: `envkit-secrets-${stamp}.ekx`, filters: [{ name: 'EnvKit secrets backup', extensions: ['ekx'] }] });
          if (typeof path !== 'string' || !path) return { ok: false };
          return op('secrets.backup', { path, passphrase: str(passphrase) });
        },
        pickBackup: () => pick([{ name: 'EnvKit secrets backup', extensions: ['ekx'] }]),
        restore: (path, passphrase, onConflict) => op('secrets.restore', { path: str(path), passphrase: str(passphrase), onConflict: onConflict === 'replace' ? 'replace' : 'skip' }),
      };
    })(),
    // Files (envkit-core vfs/ops.rs): this machine | a saved SSH session over SFTP, and the
    // transfer queue. Window-only like ssh.* (the main connection's shell.hello). Absent when the
    // daemon has no Files ops.
    // Tab drags between windows (desktop/src/tab_drag.rs): the ghost window that follows the
    // pointer, the drop marker in the window under it, and what a moving tab carries.
    tabDrag: (() => {
      const label = () => {
        try {
          return String(currentWindow().label || 'main');
        } catch (_) {
          return 'main';
        }
      };
      const text = (v) => String(v ?? '').slice(0, 200);
      const okId = (id) => Number.isSafeInteger(id) && id > 0;
      const initial = window.__envkitCarry && typeof window.__envkitCarry === 'object' ? window.__envkitCarry : {};
      return {
        start: (s) => {
          const x = s && typeof s === 'object' ? s : {};
          return invoke('tab_drag_start', {
            kind: x.kind === 'ssh' ? 'ssh' : 'files',
            name: text(x.name),
            hintNew: text(x.hintNew),
            hintMove: text(x.hintMove),
            theme: x.theme === 'light' ? 'light' : 'dark',
            rtl: x.rtl === true,
          }).then((id) => (okId(id) ? id : null));
        },
        out: (id, out) => (okId(id) ? invoke('tab_drag_out', { id, out: out === true }).then(() => undefined) : Promise.resolve()),
        end: (id) => (okId(id) ? invoke('tab_drag_end', { id }).then(() => undefined) : Promise.resolve()),
        // Every window hears the event: only the one it was sent to shows its marker.
        onOver: (cb) =>
          pushSub('app.tabDragOver', (d) => {
            if (!d || d.to !== label()) return;
            const o = d.over;
            cb(o && typeof o === 'object' && Number.isFinite(o.x) && Number.isFinite(o.y) ? { kind: o.kind === 'ssh' ? 'ssh' : 'files', x: o.x, y: o.y } : null);
          }),
        carry: (key, value) => invoke('tab_carry', { key: String(key ?? ''), value: value === undefined ? null : value }).then(() => undefined),
        onCarry: (cb) =>
          pushSub('app.tabCarry', (d) => {
            if (d && typeof d.key === 'string') cb(d.key, d.value);
          }),
        carried: () => initial,
      };
    })(),
    files: (() => {
      const str = (v) => String(v ?? '');
      const list = (v) => (Array.isArray(v) ? v : []).map(str).filter(Boolean);
      const POLICIES = ['ask', 'overwrite', 'skip', 'rename', 'ifNewer'];
      const policy = (v) => (POLICIES.includes(v) ? v : 'ask');
      const id = (i) => ({ id: str(i) });
      return {
        available: () => !!registry && registry.has('files.list'),
        // Files windows (desktop/src/files_win.rs): a tab dragged out of the strip opens in its
        // own window or joins the one it is let go over. Labels, sizes and places come from the shell.
        window: (() => {
          const label = () => {
            try {
              return String(currentWindow().label || 'main');
            } catch (_) {
              return 'main';
            }
          };
          const tabOf = (t) => ({
            sessionId: str(t && t.sessionId),
            path: t && typeof t.path === 'string' ? t.path : null,
            localPath: t && typeof t.localPath === 'string' ? t.localPath : null,
          });
          return {
            label,
            open: (theme, at, tab) =>
              invoke('files_open_window', {
                theme: theme === 'light' ? 'light' : 'dark',
                at: at && Number.isFinite(at.x) && Number.isFinite(at.y) ? [at.x, at.y] : null,
                tab: tabOf(tab),
              }).then(String),
            dropAt: () =>
              invoke('files_drop_at').then((r) =>
                r && typeof r === 'object' ? { window: typeof r.window === 'string' ? r.window : null, x: Number(r.x), y: Number(r.y) } : null,
              ),
            sendTab: (to, tab) => invoke('files_send_tab', { to: str(to), tab: tabOf(tab) }).then(() => undefined),
            close: () => invoke('files_window_close').then(() => undefined),
            // Every window hears the event: only the one it was sent to opens the tab.
            onTabArrived: (cb) =>
              pushSub('files.tabArrived', (d) => {
                if (d && d.to === label() && d.tab && typeof d.tab.sessionId === 'string') cb(tabOf(d.tab));
              }),
          };
        })(),
        prefs: () => op('files.prefs'),
        setPrefs: (p) => op('files.setPrefs', { concurrency: Math.max(1, Math.min(8, Math.floor(Number(p && p.concurrency) || 3))) }),
        conns: () => op('files.conns'),
        connect: (sessionId, s) => {
          const p = { sessionId: str(sessionId) };
          if (s && typeof s.password === 'string' && s.password) p.password = s.password;
          if (s && typeof s.passphrase === 'string' && s.passphrase) p.passphrase = s.passphrase;
          if (s && s.save === true) p.save = true;
          if (s && Number.isInteger(s.hop)) p.hop = s.hop;
          return op('files.connect', p);
        },
        answerHostKey: (conn, trust, replace) => op('files.answerHostKey', { conn: str(conn), trust: trust === true, replace: replace === true }),
        disconnect: (conn) => op('files.disconnect', { conn: str(conn) }),
        watch: (since) => op('files.watch', { since: Math.max(0, Math.floor(Number(since) || 0)) }),
        roots: () => op('files.roots'),
        list: (conn, path) => op('files.list', path ? { conn: str(conn), path: str(path) } : { conn: str(conn) }),
        search: (where, path, query) => op('files.search', { ...(where && where.tab ? { tab: str(where.tab) } : { conn: str(where && where.conn) }), path: str(path), query: str(query) }),
        searchResults: (i, after) => op('files.searchResults', { id: str(i), after: Math.max(0, Math.floor(Number(after) || 0)) }),
        searchCancel: (i) => op('files.searchCancel', { id: str(i) }),
        mkdir: (conn, dir, name) => op('files.mkdir', { conn: str(conn), dir: str(dir), name: str(name) }),
        rename: (conn, from, to) => op('files.rename', { conn: str(conn), from: str(from), to: str(to) }),
        remove: (conn, paths, o) => {
          const p = { conn: str(conn), paths: list(paths), permanent: !!(o && o.permanent === true) };
          if (o && typeof o.typed === 'string' && o.typed) p.typed = o.typed;
          return op('files.remove', p);
        },
        open: (path, reveal) => op('files.open', { path: str(path), reveal: reveal === true }),
        storage: {
          list: () => op('files.storage.list'),
          save: (conn, o) => {
            const c = conn && typeof conn === 'object' ? conn : {};
            const p = { conn: { ...c, port: Math.max(0, Math.min(65535, Math.floor(Number(c.port) || 0))) } };
            delete p.conn.hasSecret;
            if (o && typeof o.password === 'string' && o.password) p.password = o.password;
            if (o && o.forgetPassword === true) p.forgetPassword = true;
            return op('files.storage.save', p);
          },
          remove: (i) => op('files.storage.remove', id(i)),
          duplicate: (i) => op('files.storage.duplicate', id(i)),
          local: (service) => op('files.storage.local', { service: service === 'silo' ? 'silo' : 'minio' }),
        },
        jobs: () => op('xfer.list'),
        copy: (r) => {
          const x = r && typeof r === 'object' ? r : {};
          const p = { from: str(x.from), paths: list(x.paths), to: str(x.to), dir: str(x.dir), policy: policy(x.policy), move: x.move === true };
          if (x.perItem && typeof x.perItem === 'object') {
            p.perItem = {};
            for (const [k, v] of Object.entries(x.perItem)) p.perItem[str(k)] = policy(v);
          }
          return op('xfer.copy', p);
        },
        pause: (i) => op('xfer.pause', id(i)),
        resume: (i) => op('xfer.resume', id(i)),
        retry: (i) => op('xfer.retry', id(i)),
        cancel: (i) => op('xfer.cancel', id(i)),
        pauseAll: () => op('xfer.pauseAll'),
        resumeAll: () => op('xfer.resumeAll'),
        clear: () => op('xfer.clear'),
      };
    })(),
    feedback: {
      state: () => op('feedback.state'),
      markPrompted: async () => {
        await op('feedback.markPrompted');
      },
      touch: (active) => op('feedback.touch', { active: active === true }),
      markSuccess: async () => {
        await op('feedback.markSuccess');
      },
      snooze: async (days) => {
        await op('feedback.snooze', { days: Math.max(1, Math.round(Number(days) || 14)) });
      },
      send: (input) => op('feedback.send', { rating: Number(input && input.rating) || 0, message: String((input && input.message) || '') }),
      requestFeature: (input) => op('feedback.requestFeature', { title: String((input && input.title) || ''), details: String((input && input.details) || '') }),
      markStarPrompt: async (outcome) => {
        await op('feedback.markStarPrompt', { outcome: String(outcome || '') });
      },
    },
    // EnvKit Supporter (Electron main/supporter.ts): the daemon checks and stores the Ko-fi
    // token (envkit-core supporter.rs); the shell shows the icon (desktop/src/app_icon.rs).
    supporter: {
      status: () => op('supporter.status').catch(() => ({ unlocked: false })),
      verify: (email) => mutate('supporter.verify', { email: String(email || '') }),
    },
    app: {
      setIcon: async (id) => {
        const want = typeof id === 'string' ? id : 'default';
        if (want !== 'default') {
          const st = await op('supporter.status').catch(() => ({ unlocked: false }));
          if (!st || !st.unlocked) return (await op('supporter.icon').catch(() => ({ icon: 'default' }))).icon;
        }
        await mutate('settings.save', { patch: { general: { app_icon: want === 'default' ? null : want } } });
        return invoke('app_set_icon', { id: want });
      },
    },
    support: {
      get: () => op('support.get').catch(() => ({ enabled: false, url: '', goal: 0, raised: 0, currency: 'USD' })),
      onChanged: (cb) => pushSub('support.changed', cb),
    },
    // The banner: each heartbeat's unseen announcements; a window that subscribes after one
    // gets the current list once.
    announcements: {
      onChange: (cb) => {
        const off = pushSub('announcements.changed', cb);
        op('announcements.list')
          .then((list) => Array.isArray(list) && list.length && cb(list))
          .catch(() => {});
        return off;
      },
      markSeen: async (id) => {
        await op('announcements.markSeen', { id: String(id ?? '') });
      },
    },
    lan: {
      info: (siteName) => op('lan.info', { site: siteName || null }),
      exportCa: async (targetPath) => {
        try {
          let dest = typeof targetPath === 'string' ? targetPath.trim() : '';
          if (!dest) {
            dest = await saveDialog({ defaultPath: 'envkit-local-ca.crt', filters: [{ name: 'Certificate', extensions: ['crt', 'pem', 'cer'] }, { name: 'All files', extensions: ['*'] }] });
            if (!dest) return { ok: false, canceled: true };
          }
          return await op('lan.exportCa', { path: dest });
        } catch (e) {
          return { ok: false, error: e && e.message ? e.message : String(e) };
        }
      },
    },
    settings: {
      paths: () => op('settings.paths'),
      // Electron answers the saved config.
      save: async (patch) => {
        await mutate('settings.save', { patch: patch || {} });
        // The shell applies what it owns (login item, Dock icon), as Electron's settings:save.
        await invoke('shell_settings_saved', { general: (patch && patch.general) || null }).catch(() => {});
        return api.config();
      },
      // Electron answers {config, status}: the renderer refreshes from both.
      setProjectsDir: async (dir) => {
        await mutate('settings.setProjectsDir', { dir: dir || null });
        return { config: await api.config(), status: await api.status() };
      },
      listProjectRoots: () => op('settings.listProjectRoots'),
      openPath: async (targetPath) => {
        await op('settings.openPath', { path: targetPath });
      },
      addProjectRoot: async (dir) => {
        await mutate('settings.addProjectRoot', { dir });
        return { config: await api.config(), status: await api.status() };
      },
      removeProjectRoot: async (dir) => {
        await mutate('settings.removeProjectRoot', { dir });
        return { config: await api.config(), status: await api.status() };
      },
      relocateDataDir: (dir) => mutate('settings.relocateDataDir', { dir }),
      useExistingDataDir: (dir) => mutate('settings.useExistingDataDir', { dir }),
    },
    // Share online (share_local.rs): EnvKit Share through the broker's named tunnel, its
    // reserved names, Tools → Sharing, your own domain. Every state change arrives as
    // envkitd's share.changed push (Electron's envkit:share:changed).
    share: {
      check: (name) => op('share.check', { name }),
      start: (name, request) => mutate('share.start', { name, request: request || {} }),
      state: () => op('share.state'),
      resumeNotices: () => op('share.resumeNotices'),
      resumeDismiss: async (name) => {
        await mutate('share.resumeDismiss', { name });
      },
      onChanged: (cb) => pushSub('share.changed', cb),
      stop: async (name) => {
        await mutate('share.stop', { name: name || null });
      },
      claimName: (subdomain) => mutate('share.claimName', { subdomain }),
      listNames: () => op('share.listNames'),
      releaseName: async (subdomain) => {
        await mutate('share.releaseName', { subdomain });
      },
      // The saved share password (share_local.rs).
      getAuth: (name) => op('share.getAuth', { name }),
      ownDomain: {
        status: () => op('share.ownDomain.status'),
        connect: (token) => mutate('share.ownDomain.connect', { token }),
        disconnect: async () => {
          await mutate('share.ownDomain.disconnect');
        },
        zones: () => op('share.ownDomain.zones'),
        retry: () => mutate('share.ownDomain.retry'),
      },
    },
    mysql: {
      getSettings: (version) => op('mysql.settings', { version: version || null }),
      openIni: async (version) => { await op('config.open', { kind: 'mysql', version: version || null }); },
      saveSettings: (patch, version) => mutate('mysql.saveSettings', { patch: patch || {}, version: version || null }),
      restart: async (version) => {
        await mutate('mysql.restart', { version: version || null });
        return api.status();
      },
      startVersion: async (version) => {
        await mutate('mysql.startVersion', { version });
        return api.status();
      },
      stopVersion: async (version) => {
        await mutate('mysql.stopVersion', { version });
        return api.status();
      },
      freshRepairCheck: () => op('mysql.freshRepairCheck'),
      reinitFreshDataDir: () => mutate('mysql.reinitFreshDataDir'),
      reinstallFiles: (version) => installing('mysql', version, (shape) => withProgress(installListeners, 'mysql.reinstallFiles', {}, shape)),
    },
    adminUi: {
      status: () => op('adminUi.status'),
      // Electron streams each step on envkit:adminui:progress as {kind, message}.
      setPgAdmin: async (enabled) => {
        const { progress, ...r } = await withProgress(adminUiListeners, 'adminUi.setPgAdmin', { enabled: !!enabled }, (message) => ({ kind: 'pgadmin', message }));
        return r;
      },
      setMongoExpress: async (enabled) => {
        const { progress, ...r } = await withProgress(adminUiListeners, 'adminUi.setMongoExpress', { enabled: !!enabled }, (message) => ({ kind: 'mongoExpress', message }));
        return r;
      },
      onProgress: (cb) => {
        adminUiListeners.add(cb);
        return () => adminUiListeners.delete(cb);
      },
      // Turning it on when it isn't on disk installs it first; Electron's installBundled reports
      // that as install progress (envkit:install:progress, ending 'done'), which re-reads config.
      setPhpMyAdmin: async (enabled) => {
        const pma = enabled ? ((await engineStatus()).adminUis || {}).phpmyadmin : null;
        if (pma && !pma.path) return warnOf(await installing('phpmyadmin', '', (shape) => withProgress(installListeners, 'adminUi.setPhpMyAdmin', { enabled: true }, shape)));
        // Its warning (PHP / the web server not installed, MySQL not started) is a toast.
        return warnOf(await mutate('adminUi.setPhpMyAdmin', { enabled: !!enabled }));
      },
    },
    phpmyadmin: {
      getSettings: (version) => op('phpmyadmin.settings', { version: version || null }),
      saveSettings: (patch, version) => mutate('phpmyadmin.saveSettings', { patch: patch || {}, version: version || null }),
      openConfig: async (version) => { await op('config.open', { kind: 'phpmyadmin', version: version || null }); },
    },
    nginx: {
      getSettings: () => op('nginx.settings'),
      openConf: async () => { await op('config.open', { kind: 'nginx' }); },
      saveSettings: (patch) => mutate('nginx.saveSettings', { patch: patch || {} }),
      restart: async () => {
        await mutate('nginx.restart');
        return api.status();
      },
    },
    php: {
      versions: async () => (await op('php.versions')).map((v) => v.version),
      defaultVersion: async () => ((await op('php.versions')).find((v) => v.default) || {}).version || '',
      // Linux distribution PHP: the newest is the default and cannot be changed (pin a site instead).
      defaultFixed: async () => (await op('php.versions')).some((v) => v.default_fixed === true),
      setDefault: async (version) => {
        await mutate('php.setDefault', { version });
        return api.status();
      },
      getSettings: (version) => op('php.settings', { version: version || null }),
      cgiWorkers: (version) => op('php.cgiWorkers', { version: version || null }),
      setCgiWorkers: (version, workers) => mutate('php.setCgiWorkers', { version: version || '', workers: workers == null ? null : workers }),
      openIni: async (version) => { await op('config.open', { kind: 'php', version: version || null }); },
      saveSettings: (patch, version) => op('php.saveSettings', { patch: patch || {}, version: version || null }),
      extensions: (version) => op('php.extensions', { version: version || null }),
      setExtension: (name, enabled, version) => op('php.setExtension', { name, enabled: !!enabled, version: version || null }),
      enableRecommended: (version) => op('php.enableRecommended', { version: version || null }),
      // Electron answers the refreshed version's extensions, and {extensions, pecl} after a PECL install.
      refreshBuild: (version) => installing('php', version, (shape) => withProgress(installListeners, 'php.refreshBuild', { version: version || null }, shape)),
      peclInstallable: (version) => op('php.peclInstallable', { version: version || null }),
      installPecl: async (peclName, version) => {
        await mutate('php.installPecl', { name: peclName, version: version || null });
        const v = { version: version || null };
        const [extensions, pecl] = await Promise.all([op('php.extensions', v), op('php.peclInstallable', v)]);
        return { extensions, pecl };
      },
      restart: async () => {
        await mutate('php.restart');
        return api.status();
      },
      startVersion: async (version) => {
        await mutate('php.startVersion', { version });
        return api.status();
      },
      stopVersion: async (version) => {
        await mutate('php.stopVersion', { version });
        return api.status();
      },
    },
    // AI page: the AI Ops bots (Electron's engine/ai-ops, envkitd `aiops.*`). A run's every
    // change arrives as an `aiops.run` event carrying the whole run.
    aiops: {
      agents: (opts) => op('aiops.agents', { fresh: Boolean(opts && opts.fresh) }),
      settings: () => op('aiops.settings'),
      setSettings: (patch) => mutate('aiops.setSettings', { patch: patch || {} }),
      start: (bot, site) => mutate('aiops.start', { bot: String(bot), site: String(site) }),
      cancel: (id) => mutate('aiops.cancel', { id: String(id) }),
      runs: () => op('aiops.runs'),
      run: (id) => op('aiops.run', { id: String(id) }),
      merge: (id) => mutate('aiops.merge', { id: String(id) }),
      discard: (id) => mutate('aiops.discard', { id: String(id) }),
      openWorktree: (id) => op('aiops.openWorktree', { id: String(id) }),
      applyAction: (id, actionId) => mutate('aiops.applyAction', { id: String(id), actionId: String(actionId) }),
      delete: (ids) => mutate('aiops.delete', { ids: (Array.isArray(ids) ? ids : [ids]).map(String) }),
      onRun: (cb) => pushSub('aiops.run', cb),
      onRunsRemoved: (cb) => pushSub('aiops.runsRemoved', (d) => cb((d && d.ids) || [])),
    },
    // EnvKit → AI / the AI page's setup panel: the MCP endpoint and the AI clients.
    mcp: {
      status: () => op('mcp.status'),
      clients: () => op('mcp.clients'),
      agents: () => op('mcp.agents'),
      setEnabled: (enabled) => mutate('mcp.setEnabled', { enabled: Boolean(enabled) }),
      installClaudeCode: () => mutate('mcp.installClaudeCode'),
      installSkill: () => mutate('mcp.installSkill'),
      setupClients: () => mutate('mcp.setupClients'),
    },
    // Electron's envkit:bootstrap:phase / done (the launch splash in lib/store.tsx), for the shell's
    // first connection to envkitd; entries sent before the page subscribed are replayed.
    bootstrap: {
      onPhase: (cb) => {
        phaseListeners.add(cb);
        const sent = boot.slice();
        queueMicrotask(() => sent.forEach((e) => bootDeliver(e, [cb])));
        return () => phaseListeners.delete(cb);
      },
      onDone: (cb) => {
        doneListeners.add(cb);
        const sent = boot.slice();
        queueMicrotask(() => sent.forEach((e) => bootDeliver(e, [cb])));
        return () => doneListeners.delete(cb);
      },
    },
    // The tray popover (tray.html): Electron's envkit:tray:open / hide / quit.
    tray: {
      open: (route) => invoke('tray_open', { route: typeof route === 'string' && route ? route : '/' }),
      hide: () => invoke('tray_hide'),
      quit: () => invoke('tray_quit'),
      // The native tray menu in the page's language (tray.rs; #223).
      setLabels: (labels) => invoke('tray_set_labels', { labels: labels && typeof labels === 'object' ? labels : {} }),
    },
  };

  // An extension's own part of the API (a script that ran before this one, only in a build that has
  // the extension): its namespaces, its calls under `ssh`, and the fields it adds to a quick
  // connection (ssh.connect passes only the ones it knows).
  for (const make of window.__envkitExtensions || []) {
    const part = make({ op, invoke, pushSub });
    Object.assign(api, part.api);
    Object.assign(api.ssh, part.ssh);
    quickFields.push(...(part.sshQuickFields || []));
  }
  delete window.__envkitExtensions;

  // Anything not above: `on*` → no-op subscription, anything else → a callable
  // namespace that rejects with NOT_AVAILABLE_IN_BUILD, at any depth.
  // One proxy per path / per object: the renderer keeps `envkit.x` in hook dependencies
  // (`const api = envkit.ssh`), so a new proxy on every read re-ran those effects on every
  // render (a dialog looped between its loading state and its first screen).
  const missingByPath = new Map();
  function missing(path) {
    let m = missingByPath.get(path);
    if (!m) {
      m = missingProxy(path);
      missingByPath.set(path, m);
    }
    return m;
  }
  function missingProxy(path) {
    const fn = () => Promise.reject(notAvailable(`envkit.${path}`));
    return new Proxy(fn, {
      get(_t, prop) {
        if (typeof prop === 'symbol' || prop === 'then') return undefined;
        if (/^on[A-Z]/.test(prop)) return noopSub;
        return missing(`${path}.${prop}`);
      },
    });
  }
  // Under the click-through runner (it sets window.__ekUiStarted, and loads only with
  // ENVKIT_UI_REPORT), the first call of each api path is written to the report as
  // `api <path>`: the evidence that a plan reached it. One wrapper per path keeps the function's
  // identity stable; the call itself (its arguments, `this` and return value) is unchanged.
  // Without the runner the original function is returned as is.
  const apiSeen = new Set();
  const apiWrapped = new Map();
  function logged(fn, path) {
    if (!window.__ekUiStarted) return fn;
    let w = apiWrapped.get(path);
    if (!w || w.fn !== fn) {
      const f = function (...args) {
        if (!apiSeen.has(path)) {
          apiSeen.add(path);
          try {
            invoke('ui_report', { line: `api ${path}` }).catch(() => {});
          } catch (_) {}
        }
        return fn.apply(this, args);
      };
      w = { fn, f };
      apiWrapped.set(path, w);
    }
    return w.f;
  }
  // One proxy per object: `envkit.ssh` must be the SAME object on every read. A new proxy per
  // read made React see a changed dependency on every render, so an effect with `api` in its deps
  // re-ran forever (over 10,000 requests in minutes, once).
  const wrappedObjs = new WeakMap();
  function wrap(obj, path) {
    const seen = wrappedObjs.get(obj);
    if (seen) return seen;
    const p = new Proxy(obj, {
      get(target, prop) {
        if (typeof prop === 'symbol' || prop === 'then') return target[prop];
        if (prop in target) {
          const v = target[prop];
          const here = path ? `${path}.${prop}` : prop;
          if (typeof v === 'function') return logged(v, here);
          return v && typeof v === 'object' && !Array.isArray(v) ? wrap(v, here) : v;
        }
        if (/^on[A-Z]/.test(prop)) return noopSub;
        return missing(path ? `${path}.${prop}` : prop);
      },
    });
    wrappedObjs.set(obj, p);
    return p;
  }

  Object.defineProperty(window, 'envkit', { value: wrap(api, ''), configurable: false, writable: false });
})();
