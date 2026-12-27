/**
 * Servers → SSH: previews for remote files the editor can't show as text (design S2, opened from
 * the SFTP panel with double-click / Open / Space). Images with zoom, pan and rotate; video and
 * audio in the webview's player; PDF in the webview's own viewer; a font's sample text; an
 * archive's entries (listed on the server, extracted only when asked); the first bytes of any
 * other binary as hex. Markdown, JSON and CSV previews sit beside the editor (FileEditor toggles).
 *
 * Bytes come over sftp.readRange (4 MB per call) into a Blob in this window; nothing is written
 * to disk. An SVG is shown as an <img> from a Blob (scripts in it never run), Markdown is built
 * as React elements (a file's own HTML shows as text), and a link opens in the browser.
 */
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import type { SftpArchive, SftpStat } from '@shared/ssh';
import { Icon } from '@/components/Icon';
import { Markdown } from '@/components/Markdown';
import { Button, IconButton, Spinner } from '@/components/ui/primitives';
import { copyText } from '@/lib/clipboard';
import { envkit } from '@/lib/envkit';
import {
  base64ToBytes,
  canPan,
  CHUNK,
  chunkPlan,
  clampPan,
  fitScale,
  HEX_BYTES,
  hexDump,
  jsonSummary,
  looksLikePdf,
  mimeFor,
  parseDelimited,
  parseJson,
  sniffDelimiter,
  stepZoom,
  toggleActual,
  VIEW_LIMITS,
  wheelFactor,
  zoomAt,
  type ImageView,
  type ViewerKind,
} from '@/lib/file-viewer';
import { formatSize } from '@/lib/ssh';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

type ByteKind = 'image' | 'video' | 'audio' | 'pdf' | 'font';

type Bytes =
  | { status: 'loading'; pct: number }
  | { status: 'ready'; bytes: Uint8Array; size: number }
  | { status: 'large'; size: number }
  | { status: 'unsupported' }
  | { status: 'error'; error: string };

/**
 * A remote file's bytes, read in 4 MB parts (progress while it comes), up to `limit`; `head`
 * reads only the first bytes (the hex view). Old envkitd without readRange: an image still comes
 * over sftp.read (base64, up to 15 MB); anything else is "unsupported".
 */
function useRemoteBytes(tab: string, path: string, limit: number, opts: { head?: number; image?: boolean; onStat?: (s: SftpStat) => void } = {}): Bytes {
  const [state, setState] = useState<Bytes>({ status: 'loading', pct: 0 });
  const { head, image, onStat } = opts;
  const statRef = useRef(onStat);
  statRef.current = onStat;
  useEffect(() => {
    let alive = true;
    const api = envkit.ssh;
    setState({ status: 'loading', pct: 0 });
    void (async () => {
      try {
        if (!api) throw new Error('SSH is not available.');
        if (!api.sftp.readRange || api.sftp.caps?.().readRange === false) {
          if (!image) return alive && setState({ status: 'unsupported' });
          const f = await api.sftp.read(tab, path, true);
          if (!alive) return;
          statRef.current?.(f);
          if (f.tooLarge || !f.b64) return setState({ status: 'large', size: f.size });
          return setState({ status: 'ready', bytes: base64ToBytes(f.b64), size: f.size });
        }
        const first = await api.sftp.readRange(tab, path, 0, head ?? CHUNK);
        if (!alive) return;
        statRef.current?.(first);
        const size = first.size;
        if (head === undefined && size > limit) return setState({ status: 'large', size });
        const firstBytes = base64ToBytes(first.b64);
        if (head !== undefined || first.eof) return setState({ status: 'ready', bytes: firstBytes, size });
        const out = new Uint8Array(size);
        out.set(firstBytes, 0);
        let got = firstBytes.length;
        for (const part of chunkPlan(size).slice(1)) {
          const r = await api.sftp.readRange(tab, path, part.offset, part.length);
          if (!alive) return;
          const b = base64ToBytes(r.b64);
          out.set(b.subarray(0, Math.max(0, size - part.offset)), part.offset);
          got = part.offset + b.length;
          setState({ status: 'loading', pct: Math.min(99, Math.round((got / size) * 100)) });
          if (r.eof || b.length === 0) break;
        }
        setState({ status: 'ready', bytes: got < size ? out.subarray(0, got) : out, size });
      } catch (e) {
        if (alive) setState({ status: 'error', error: errText(e) });
      }
    })();
    return () => {
      alive = false;
    };
  }, [tab, path, limit, head, image]);
  return state;
}

/** An object URL for bytes, revoked when they change or the view goes. */
function useBlobUrl(bytes: Uint8Array | null, type: string): string | null {
  const url = useMemo(() => (bytes ? URL.createObjectURL(new Blob([bytes as BlobPart], { type })) : null), [bytes, type]);
  useEffect(() => () => {
    if (url) URL.revokeObjectURL(url);
  }, [url]);
  return url;
}

/** The calm states every preview shares: loading (with a progress), too large, error, unsupported. */
export function ViewerState({ kind, children, onDownload }: { kind: 'loading' | 'large' | 'error' | 'unsupported' | 'media'; children?: ReactNode; onDownload?: () => void }) {
  const { t } = useTranslation();
  if (kind === 'loading') {
    return (
      <div className="ssh-ed-msg" role="status" aria-live="polite">
        <div className="ssh-vw-skel skeleton m-shimmer" aria-hidden />
        <Spinner label={typeof children === 'string' ? children : t('ssh.editor.opening')} />
      </div>
    );
  }
  return (
    <div className="ssh-ed-msg">
      <span className="ssh-empty-ic" aria-hidden>
        <Icon name={kind === 'error' ? 'levelWarning' : 'file'} size={22} />
      </span>
      <p className={cn(kind === 'error' && 'text-danger')}>{children}</p>
      {onDownload && (
        <Button variant="primary" size="sm" onClick={onDownload}>
          <Icon name="download" size={14} />
          {t('ssh.download')}
        </Button>
      )}
    </div>
  );
}

// ── bytes: image / video / audio / PDF / font ────────────────────────────────────────────

export function ByteViewer({ tab, path, name, kind, onDownload, onStat }: { tab: string; path: string; name: string; kind: ByteKind; onDownload: () => void; onStat?: (s: SftpStat) => void }) {
  const { t } = useTranslation();
  const limit = VIEW_LIMITS[kind];
  const b = useRemoteBytes(tab, path, limit, { image: kind === 'image', onStat });
  const ready = b.status === 'ready' ? b.bytes : null;
  const type = mimeFor(name);
  const url = useBlobUrl(kind === 'font' || (kind === 'pdf' && ready && !looksLikePdf(ready)) ? null : ready, type);
  if (b.status === 'loading') return <ViewerState kind="loading">{b.pct > 0 ? t('ssh.viewer.loading', { pct: b.pct }) : t('ssh.editor.opening')}</ViewerState>;
  if (b.status === 'large')
    return (
      <ViewerState kind="large" onDownload={onDownload}>
        {t('ssh.viewer.tooLarge', { size: formatSize(b.size), max: formatSize(limit) })}
      </ViewerState>
    );
  if (b.status === 'unsupported')
    return (
      <ViewerState kind="unsupported" onDownload={onDownload}>
        {t('ssh.viewer.unsupported')}
      </ViewerState>
    );
  if (b.status === 'error')
    return (
      <ViewerState kind="error" onDownload={onDownload}>
        {b.error}
      </ViewerState>
    );
  if (kind === 'font') return <FontView bytes={b.bytes} name={name} />;
  if (kind === 'pdf' && !looksLikePdf(b.bytes))
    return (
      <ViewerState kind="error" onDownload={onDownload}>
        {t('ssh.viewer.notPdf')}
      </ViewerState>
    );
  if (!url) return null;
  if (kind === 'image') return <ImageViewer url={url} name={name} path={path} size={b.size} onDownload={onDownload} />;
  if (kind === 'pdf') return <PdfView url={url} name={name} />;
  return <MediaView url={url} kind={kind} name={name} onDownload={onDownload} />;
}

function MediaView({ url, kind, name, onDownload }: { url: string; kind: 'video' | 'audio'; name: string; onDownload: () => void }) {
  const { t } = useTranslation();
  const [failed, setFailed] = useState(false);
  if (failed)
    return (
      <ViewerState kind="error" onDownload={onDownload}>
        {t('ssh.viewer.mediaError')}
      </ViewerState>
    );
  return (
    <div className={cn('ssh-vw-media', kind)}>
      {kind === 'video' ? (
        <video src={url} controls autoPlay={false} playsInline aria-label={name} onError={() => setFailed(true)} />
      ) : (
        <div className="ssh-vw-audio">
          <span className="ssh-empty-ic" aria-hidden>
            <Icon name="fileMedia" size={22} />
          </span>
          <span className="ssh-trunc ssh-ltr text-sm font-medium">{name}</span>
          <audio src={url} controls aria-label={name} onError={() => setFailed(true)} />
        </div>
      )}
    </div>
  );
}

function PdfView({ url, name }: { url: string; name: string }) {
  const { t } = useTranslation();
  return (
    <div className="ssh-vw-pdf">
      <iframe src={url} title={name} />
      <p className="ssh-vw-hint">{t('ssh.viewer.pdfHint')}</p>
    </div>
  );
}

let fontSeq = 0;
function FontView({ bytes, name }: { bytes: Uint8Array; name: string }) {
  const { t } = useTranslation();
  const [family, setFamily] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    const fam = `ek-font-preview-${++fontSeq}`;
    let face: FontFace | null = null;
    let alive = true;
    try {
      // From the bytes themselves (no URL): nothing for the page's font-src to allow.
      face = new FontFace(fam, bytes.slice().buffer as ArrayBuffer);
      void face.load().then(
        (f) => {
          if (!alive) return;
          document.fonts.add(f);
          setFamily(fam);
        },
        () => alive && setFailed(true),
      );
    } catch {
      setFailed(true);
    }
    return () => {
      alive = false;
      if (face) document.fonts.delete(face);
    };
  }, [bytes]);
  if (failed) return <ViewerState kind="error">{t('ssh.viewer.fontError')}</ViewerState>;
  if (!family) return <ViewerState kind="loading" />;
  const sample = t('ssh.viewer.fontSample');
  return (
    <div className="ssh-vw-font" style={{ fontFamily: `"${family}", system-ui` }}>
      <p className="ssh-vw-font-name" style={{ fontFamily: 'inherit' }}>
        {name}
      </p>
      {[56, 36, 24, 16, 12].map((px) => (
        <p key={px} style={{ fontSize: px }} dir="auto">
          <span className="ssh-vw-font-px" aria-hidden>
            {px}
          </span>
          {sample}
        </p>
      ))}
      <p style={{ fontSize: 22 }} dir="ltr">
        ABCDEFGHIJKLMNOPQRSTUVWXYZ
        <br />
        abcdefghijklmnopqrstuvwxyz
        <br />
        0123456789 !?&amp;@#%(){}[]
      </p>
    </div>
  );
}

// ── image ────────────────────────────────────────────────────────────────────────────────

const START: ImageView = { mode: 'fit', scale: 1, x: 0, y: 0, rot: 0 };

/**
 * The image viewer: fits the window, zooms with the buttons, Cmd/Ctrl +/−, Cmd/Ctrl+wheel or a
 * trackpad pinch (around the pointer), Cmd/Ctrl+0 or a double-click toggle fit ↔ 100 %, a drag
 * pans a zoomed image, R rotates. A checkerboard shows through transparent pixels.
 */
export function ImageViewer({ url, name, path, size, onDownload }: { url: string; name: string; path: string; size: number; onDownload: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const box = useRef<HTMLDivElement>(null);
  const [nat, setNat] = useState<{ w: number; h: number } | null>(null);
  const [boxSize, setBoxSize] = useState({ w: 0, h: 0 });
  const [view, setViewState] = useState<ImageView>(START);
  const viewRef = useRef(view);
  const [smooth, setSmooth] = useState(false);
  const [broken, setBroken] = useState(false);
  const [panning, setPanning] = useState(false);
  const fit = nat ? fitScale(nat.w, nat.h, boxSize.w, boxSize.h, view.rot) : 1;
  const shown: ImageView = view.mode === 'fit' ? { ...view, scale: fit, x: 0, y: 0 } : view;
  const shownRef = useRef(shown);
  shownRef.current = shown;
  const natRef = useRef(nat);
  natRef.current = nat;
  const boxRef = useRef(boxSize);
  boxRef.current = boxSize;

  const setView = useCallback((next: ImageView, animate: boolean) => {
    const n = natRef.current;
    const b = boxRef.current;
    const v = n && next.mode === 'free' ? clampPan(next, n.w, n.h, b.w, b.h) : next;
    viewRef.current = v;
    setSmooth(animate);
    setViewState(v);
  }, []);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setBoxSize({ w: el.clientWidth, h: el.clientHeight });
    measure();
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const centreOf = (clientX: number, clientY: number) => {
    const r = box.current?.getBoundingClientRect();
    return r ? { x: clientX - (r.left + r.width / 2), y: clientY - (r.top + r.height / 2) } : { x: 0, y: 0 };
  };

  const zoomBy = useCallback(
    (dir: 1 | -1) => {
      const cur = shownRef.current;
      setView(zoomAt(cur, stepZoom(cur.scale, dir)), true);
    },
    [setView],
  );
  const toggleFit = useCallback(() => setView(toggleActual(shownRef.current, fitScale(natRef.current?.w ?? 1, natRef.current?.h ?? 1, boxRef.current.w, boxRef.current.h, shownRef.current.rot)), true), [setView]);
  const rotate = useCallback(() => {
    const cur = shownRef.current;
    setView({ ...cur, rot: (cur.rot + 1) % 4, x: 0, y: 0 }, true);
  }, [setView]);

  // The wheel and a trackpad pinch: passive listeners can't stop the page from zooming/scrolling.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      const cur = shownRef.current;
      if (e.ctrlKey || e.metaKey) {
        e.preventDefault();
        const p = centreOf(e.clientX, e.clientY);
        setView(zoomAt(cur, cur.scale * wheelFactor(e.deltaY), p.x, p.y), false);
        return;
      }
      const n = natRef.current;
      if (n && canPan(cur, n.w, n.h, boxRef.current.w, boxRef.current.h)) {
        e.preventDefault();
        setView({ ...cur, mode: 'free', x: cur.x - e.deltaX, y: cur.y - e.deltaY }, false);
      }
    };
    // WebKit (the macOS window) reports a pinch as gesture events with a scale since its start.
    let base = 1;
    const onGestureStart = (e: Event) => {
      e.preventDefault();
      base = shownRef.current.scale;
    };
    const onGestureChange = (e: Event) => {
      e.preventDefault();
      const g = e as Event & { scale?: number; clientX?: number; clientY?: number };
      const p = centreOf(g.clientX ?? 0, g.clientY ?? 0);
      setView(zoomAt(shownRef.current, base * (g.scale ?? 1), g.clientX === undefined ? 0 : p.x, g.clientY === undefined ? 0 : p.y), false);
    };
    el.addEventListener('wheel', onWheel, { passive: false });
    el.addEventListener('gesturestart', onGestureStart as EventListener, { passive: false } as AddEventListenerOptions);
    el.addEventListener('gesturechange', onGestureChange as EventListener, { passive: false } as AddEventListenerOptions);
    return () => {
      el.removeEventListener('wheel', onWheel);
      el.removeEventListener('gesturestart', onGestureStart as EventListener);
      el.removeEventListener('gesturechange', onGestureChange as EventListener);
    };
  }, [setView]);

  const onKeyDown = (e: React.KeyboardEvent) => {
    const mod = e.metaKey || e.ctrlKey;
    if ((mod && (e.key === '=' || e.key === '+')) || (!mod && e.key === '+')) {
      e.preventDefault();
      zoomBy(1);
    } else if (e.key === '-' || e.key === '_') {
      e.preventDefault();
      zoomBy(-1);
    } else if (e.key === '0') {
      e.preventDefault();
      toggleFit();
    } else if (!mod && (e.key === 'r' || e.key === 'R')) {
      e.preventDefault();
      rotate();
    } else if (!mod && shownRef.current.mode === 'free' && ['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(e.key)) {
      e.preventDefault();
      const d = e.shiftKey ? 120 : 40;
      const cur = shownRef.current;
      const dx = e.key === 'ArrowLeft' ? d : e.key === 'ArrowRight' ? -d : 0;
      const dy = e.key === 'ArrowUp' ? d : e.key === 'ArrowDown' ? -d : 0;
      setView({ ...cur, x: cur.x + dx, y: cur.y + dy }, true);
    }
  };

  const onPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    const n = natRef.current;
    if (e.button !== 0 || !n || !canPan(shownRef.current, n.w, n.h, boxRef.current.w, boxRef.current.h)) return;
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    const start = { x: e.clientX, y: e.clientY, v: shownRef.current };
    setPanning(true);
    const move = (m: PointerEvent) => setView({ ...start.v, mode: 'free', x: start.v.x + m.clientX - start.x, y: start.v.y + m.clientY - start.y }, false);
    const up = () => {
      setPanning(false);
      el.removeEventListener('pointermove', move);
      el.removeEventListener('pointerup', up);
      el.removeEventListener('pointercancel', up);
      el.removeEventListener('lostpointercapture', up);
    };
    el.addEventListener('pointermove', move);
    el.addEventListener('pointerup', up);
    el.addEventListener('pointercancel', up);
    el.addEventListener('lostpointercapture', up);
  };

  const pct = Math.round(shown.scale * 100);
  const pannable = nat ? canPan(shown, nat.w, nat.h, boxSize.w, boxSize.h) : false;
  return (
    <div className="ssh-vw-img">
      <div
        ref={box}
        className={cn('ssh-vw-stage', pannable && 'pan', panning && 'panning')}
        tabIndex={0}
        role="img"
        aria-label={nat ? `${name}, ${t('ssh.viewer.dims', { w: nat.w, h: nat.h })}` : name}
        autoFocus
        onKeyDown={onKeyDown}
        onPointerDown={onPointerDown}
        onDoubleClick={(e) => {
          const p = centreOf(e.clientX, e.clientY);
          const cur = shownRef.current;
          setView(cur.mode === 'fit' && fit < 1 ? zoomAt(cur, 1, p.x, p.y) : toggleActual(cur, fit), true);
        }}
      >
        {broken ? (
          <ViewerState kind="error" onDownload={onDownload}>
            {t('ssh.viewer.imageError')}
          </ViewerState>
        ) : (
          <img
            src={url}
            alt={name}
            draggable={false}
            width={nat?.w}
            height={nat?.h}
            className={cn(smooth && 'smooth', shown.scale >= 4 && 'pixels', !nat && 'pending')}
            style={{ transform: `translate(-50%, -50%) translate(${shown.x}px, ${shown.y}px) rotate(${shown.rot * 90}deg) scale(${shown.scale})` }}
            onLoad={(e) => {
              const im = e.currentTarget;
              // An SVG without a size reports 0: give it a box to draw in.
              setNat({ w: im.naturalWidth || 512, h: im.naturalHeight || 512 });
            }}
            onError={() => setBroken(true)}
          />
        )}
      </div>
      <div className="ssh-vw-bar" role="toolbar" aria-label={t('ssh.viewer.tools')}>
        <span className="ssh-vw-info tabular-nums" dir="ltr">
          {nat ? `${nat.w} × ${nat.h}` : ''}
          {nat ? ' · ' : ''}
          {formatSize(size)}
        </span>
        <span className="grow" />
        <IconButton size="xs" label={t('ssh.viewer.zoomOut')} title={`${t('ssh.viewer.zoomOut')} (${envkit.platform === 'darwin' ? '⌘' : 'Ctrl+'}−)`} onClick={() => zoomBy(-1)}>
          <Icon name="zoomOut" size={15} />
        </IconButton>
        <button type="button" className="ssh-vw-pct tabular-nums" onClick={toggleFit} title={shown.mode === 'fit' ? t('ssh.viewer.actual') : t('ssh.viewer.fit')} aria-label={t('ssh.viewer.zoomLevel', { pct })}>
          {pct}%
        </button>
        <IconButton size="xs" label={t('ssh.viewer.zoomIn')} title={`${t('ssh.viewer.zoomIn')} (${envkit.platform === 'darwin' ? '⌘' : 'Ctrl+'}+)`} onClick={() => zoomBy(1)}>
          <Icon name="zoomIn" size={15} />
        </IconButton>
        <IconButton size="xs" label={t('ssh.viewer.fit')} onClick={() => setView({ ...shownRef.current, mode: 'fit', x: 0, y: 0 }, true)} disabled={shown.mode === 'fit'}>
          <Icon name="fitScreen" size={15} />
        </IconButton>
        <IconButton size="xs" label={t('ssh.viewer.rotate')} title={`${t('ssh.viewer.rotate')} (R)`} onClick={rotate}>
          <Icon name="rotate" size={15} />
        </IconButton>
        <span className="ssh-vw-sep" aria-hidden />
        <IconButton size="xs" label={t('ssh.copyPath')} onClick={() => void copyText(path).then((ok) => ok && toast.success(t('ssh.copied')))}>
          <Icon name="copy" size={15} />
        </IconButton>
        <IconButton size="xs" label={t('ssh.download')} onClick={onDownload}>
          <Icon name="download" size={15} />
        </IconButton>
      </div>
    </div>
  );
}

// ── hex ──────────────────────────────────────────────────────────────────────────────────

export function HexView({ tab, path, onDownload }: { tab: string; path: string; onDownload: () => void }) {
  const { t } = useTranslation();
  const b = useRemoteBytes(tab, path, HEX_BYTES, { head: HEX_BYTES });
  if (b.status === 'loading') return <ViewerState kind="loading" />;
  if (b.status !== 'ready')
    return (
      <ViewerState kind={b.status === 'error' ? 'error' : 'unsupported'} onDownload={onDownload}>
        {b.status === 'error' ? b.error : t('ssh.editor.binary')}
      </ViewerState>
    );
  const lines = hexDump(b.bytes);
  return (
    <div className="ssh-vw-hex">
      <div className="ssh-vw-hexhead">
        <span>{b.size > b.bytes.length ? t('ssh.viewer.hexNote', { shown: formatSize(b.bytes.length), size: formatSize(b.size) }) : t('ssh.viewer.hexAll', { size: formatSize(b.size) })}</span>
        <Button size="sm" onClick={onDownload}>
          <Icon name="download" size={14} />
          {t('ssh.download')}
        </Button>
      </div>
      <pre dir="ltr" aria-label={t('ssh.viewer.hexLabel')}>{lines.join('\n')}</pre>
    </div>
  );
}

// ── archive ──────────────────────────────────────────────────────────────────────────────

export function ArchiveView({ tab, path, name, onDownload, onChanged }: { tab: string; path: string; name: string; onDownload: () => void; onChanged: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const [list, setList] = useState<SftpArchive | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [ask, setAsk] = useState(false);
  const [busy, setBusy] = useState(false);
  const api = envkit.ssh;
  const supported = !!api?.sftp.archive && api.sftp.caps?.().archive !== false;
  const dir = path.slice(0, Math.max(1, path.lastIndexOf('/')));
  useEffect(() => {
    if (!supported || !api?.sftp.archive) return;
    let alive = true;
    api.sftp.archive(tab, path).then(
      (l) => alive && setList(l),
      (e) => alive && setError(errText(e)),
    );
    return () => {
      alive = false;
    };
  }, [api, tab, path, supported]);
  const extract = async () => {
    if (!api?.sftp.extract) return;
    setBusy(true);
    try {
      const r = await api.sftp.extract(tab, path);
      setAsk(false);
      if (r.ok) toast.success(t('ssh.viewer.extracted', { dir: r.dir }));
      else toast.error(t('ssh.viewer.extractPartly', { error: r.output.split('\n').find((l) => l.trim()) ?? '' }), { reported: false });
      onChanged();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };
  if (!supported)
    return (
      <ViewerState kind="unsupported" onDownload={onDownload}>
        {t('ssh.viewer.unsupported')}
      </ViewerState>
    );
  if (error)
    return (
      <ViewerState kind="error" onDownload={onDownload}>
        {error}
      </ViewerState>
    );
  if (!list) return <ViewerState kind="loading" />;
  const files = list.entries.filter((e) => !e.dir).length;
  const total = list.entries.reduce((n, e) => n + (e.size ?? 0), 0);
  return (
    <div className="ssh-vw-arch">
      <div className="ssh-vw-hexhead">
        <span>
          {t('ssh.items', { count: list.entries.length })}
          {files !== list.entries.length ? ` · ${t('ssh.viewer.files', { count: files })}` : ''}
          {total > 0 ? ` · ${formatSize(total)}` : ''}
        </span>
        <Button size="sm" variant="primary" onClick={() => setAsk(true)} disabled={!api?.sftp.extract}>
          <Icon name="fileArchive" size={14} />
          {t('ssh.viewer.extract')}
        </Button>
      </div>
      <div className="ssh-vw-archlist" role="list" aria-label={name}>
        {list.entries.map((e) => (
          <div key={e.name} role="listitem" className="ssh-vw-archrow">
            <Icon name={e.dir ? 'folder' : 'file'} size={14} className="shrink-0 text-text-muted" />
            <span className="ssh-trunc ssh-ltr ssh-mono">{e.name}</span>
            <span className="ssh-vw-archsz tabular-nums">{e.dir || e.size === null ? '' : formatSize(e.size)}</span>
          </div>
        ))}
        {list.entries.length === 0 && <p className="ssh-sftp-msg m-0">{t('ssh.viewer.empty')}</p>}
        {list.truncated && <p className="ssh-sftp-msg m-0">{t('ssh.viewer.archiveTruncated')}</p>}
      </div>
      {ask && (
        <div className="ssh-overlay" role="alertdialog" aria-modal="true" aria-labelledby={`x-${tab}`}>
          <div className="ssh-card">
            <div className="ssh-card-head">
              <span className="ssh-card-ic" aria-hidden>
                <Icon name="fileArchive" size={18} />
              </span>
              <h3 id={`x-${tab}`}>{t('ssh.viewer.extractTitle', { name })}</h3>
            </div>
            <p>{t('ssh.viewer.extractBody', { dir })}</p>
            <div className="flex flex-wrap justify-end gap-2">
              <Button autoFocus onClick={() => setAsk(false)}>
                {t('ssh.cancel')}
              </Button>
              <Button variant="primary" busy={busy} onClick={() => void extract()}>
                {t('ssh.viewer.extract')}
              </Button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}

// ── Markdown / JSON / CSV previews ───────────────────────────────────────────────────────

export function MarkdownPreview({ text }: { text: string }) {
  const { t } = useTranslation();
  return <Markdown text={text} empty={<p className="text-text-muted">{t('ssh.viewer.empty')}</p>} />;
}

const MAX_CHILDREN = 500;

function JsonNode({ k, v, depth }: { k: string | null; v: unknown; depth: number }) {
  const key = k !== null ? <span className="jk">{k}</span> : null;
  if (v && typeof v === 'object') {
    const entries: [string, unknown][] = Array.isArray(v) ? v.map((x, i) => [String(i), x]) : Object.entries(v as Record<string, unknown>);
    return (
      <details open={depth < 2} className="jn">
        <summary>
          {key}
          {key && <span className="jp">: </span>}
          <span className="js">{jsonSummary(v)}</span>
        </summary>
        <div className="jc">
          {entries.slice(0, MAX_CHILDREN).map(([ck, cv]) => (
            <JsonNode key={ck} k={ck} v={cv} depth={depth + 1} />
          ))}
          {entries.length > MAX_CHILDREN && <div className="jm">+{entries.length - MAX_CHILDREN}</div>}
        </div>
      </details>
    );
  }
  const cls = v === null ? 'jnull' : typeof v === 'string' ? 'jstr' : typeof v === 'number' ? 'jnum' : 'jbool';
  return (
    <div className="jl">
      {key}
      {key && <span className="jp">: </span>}
      <span className={cls}>{jsonSummary(v)}</span>
    </div>
  );
}

export function JsonTree({ text }: { text: string }) {
  const { t } = useTranslation();
  const r = useMemo(() => parseJson(text), [text]);
  if (!r.ok) return <ViewerState kind="error">{t('ssh.viewer.invalidJson', { error: r.error })}</ViewerState>;
  return (
    <div className="ssh-json" dir="ltr">
      <JsonNode k={null} v={r.value} depth={0} />
    </div>
  );
}

const MAX_ROWS = 500;

export function CsvPreview({ name, text }: { name: string; text: string }) {
  const { t } = useTranslation();
  const { rows, more } = useMemo(() => parseDelimited(text, sniffDelimiter(name, text), MAX_ROWS), [name, text]);
  if (!rows.length) return <ViewerState kind="unsupported">{t('ssh.viewer.empty')}</ViewerState>;
  const [head, ...body] = rows;
  const cols = Math.max(...rows.map((r) => r.length));
  return (
    <div className="ssh-csv">
      <table dir="auto">
        <thead>
          <tr>
            <th className="n" aria-hidden />
            {Array.from({ length: cols }, (_, i) => (
              <th key={i}>{head[i] ?? ''}</th>
            ))}
          </tr>
        </thead>
        <tbody>
          {body.map((r, i) => (
            <tr key={i}>
              <td className="n tabular-nums" aria-hidden>
                {i + 1}
              </td>
              {Array.from({ length: cols }, (_, j) => (
                <td key={j}>{r[j] ?? ''}</td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
      {more && <p className="ssh-vw-hint">{t('ssh.viewer.csvMore', { count: MAX_ROWS })}</p>}
    </div>
  );
}

export type { ViewerKind };
