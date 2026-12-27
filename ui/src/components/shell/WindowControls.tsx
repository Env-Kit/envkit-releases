import { useEffect, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { envkit } from '@/lib/envkit';
import { cn } from '@/lib/utils';

/**
 * Minimize / maximize-restore / close for the frameless Windows and Linux
 * window (Electron's own bar, and Tauri's `decorations(false)`). macOS keeps its
 * real traffic lights and renders nothing here.
 *
 * Modelled on the Windows 11 caption buttons: 46 px wide, full bar height,
 * a quiet hover wash, close turns red with a white glyph. Always on the
 * PHYSICAL right, in RTL too (the caller renders it outside the mirrored row).
 */
export function WindowControls({ className }: { className?: string }) {
  const { t } = useTranslation();
  const [maximized, setMaximized] = useState(false);
  const dpr = useDevicePixelRatio();

  useEffect(() => envkit.window.onMaximized?.(setMaximized), []);

  if (envkit.platform === 'darwin') return null;
  return (
    <div dir="ltr" className={cn('app-no-drag flex h-full shrink-0', className)}>
      <CaptionButton label={t('titlebar.minimize')} onClick={() => envkit.window.minimize()}>
        <Glyph kind="minimize" dpr={dpr} />
      </CaptionButton>
      <CaptionButton
        label={maximized ? t('titlebar.restore') : t('titlebar.maximize')}
        onClick={() => envkit.window.maximize()}
      >
        <Glyph kind={maximized ? 'restore' : 'maximize'} dpr={dpr} />
      </CaptionButton>
      <CaptionButton label={t('titlebar.close')} close onClick={() => envkit.window.close()}>
        <Glyph kind="close" dpr={dpr} />
      </CaptionButton>
    </div>
  );
}

function CaptionButton({
  label,
  onClick,
  close = false,
  children,
}: {
  label: string;
  onClick: () => void;
  close?: boolean;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      title={label}
      aria-label={label}
      onClick={onClick}
      className={cn(
        'flex h-full w-[46px] items-center justify-center text-foreground/80 transition-colors duration-100',
        'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
        close
          ? 'hover:bg-[#c42b1c] hover:text-white active:bg-[#c42b1c]/85 active:text-white/90'
          : 'hover:bg-foreground/[0.07] hover:text-foreground active:bg-foreground/[0.11]',
      )}
    >
      {children}
    </button>
  );
}

/**
 * A 10 px caption glyph drawn on the DEVICE pixel grid: the viewBox is in device
 * pixels and the stroke is a whole number of them, so the lines stay one crisp
 * pixel at 100 %, and crisp (not smeared across two) at 125/150/200 %.
 */
function Glyph({ kind, dpr }: { kind: 'minimize' | 'maximize' | 'restore' | 'close'; dpr: number }) {
  const n = Math.max(10, Math.round(10 * dpr));
  const w = Math.max(1, Math.round(dpr));
  const h = w / 2;
  const css = n / dpr;
  const common = {
    width: css,
    height: css,
    viewBox: `0 0 ${n} ${n}`,
    'aria-hidden': true,
    fill: 'none',
    stroke: 'currentColor',
    strokeWidth: w,
  } as const;
  if (kind === 'minimize') {
    const y = Math.round(n / 2 - w / 2);
    return (
      <svg {...common} shapeRendering="crispEdges">
        <rect x={0} y={y} width={n} height={w} fill="currentColor" stroke="none" />
      </svg>
    );
  }
  if (kind === 'maximize') {
    return (
      <svg {...common} shapeRendering="crispEdges">
        <rect x={h} y={h} width={n - w} height={n - w} />
      </svg>
    );
  }
  if (kind === 'restore') {
    const off = Math.max(2, Math.round(2 * dpr));
    return (
      <svg {...common} shapeRendering="crispEdges">
        <rect x={h} y={off + h} width={n - off - w} height={n - off - w} />
        <path d={`M${off + h} ${off} V${h} H${n - h} V${n - off - h} H${n - off}`} />
      </svg>
    );
  }
  return (
    <svg {...common} shapeRendering="geometricPrecision">
      <path d={`M${h} ${h} L${n - h} ${n - h} M${n - h} ${h} L${h} ${n - h}`} strokeLinecap="square" />
    </svg>
  );
}

/** The current devicePixelRatio, following moves between monitors and zoom changes. */
function useDevicePixelRatio(): number {
  const [dpr, setDpr] = useState(() => (typeof window === 'undefined' ? 1 : window.devicePixelRatio || 1));
  useEffect(() => {
    let mql: MediaQueryList | null = null;
    const listen = () => {
      mql = window.matchMedia(`(resolution: ${window.devicePixelRatio}dppx)`);
      mql.addEventListener('change', onChange, { once: true });
    };
    const onChange = () => {
      setDpr(window.devicePixelRatio || 1);
      listen();
    };
    listen();
    return () => mql?.removeEventListener('change', onChange);
  }, []);
  return dpr;
}
