import { useMemo } from 'react';
import qrcode from 'qrcode-generator';
import { cn } from '@/lib/utils';

/**
 * A QR code as an inline SVG: one path of dark modules in currentColor on a white rounded tile
 * with the 4-module quiet zone, so a phone camera reads it in the dark theme too.
 */
export function QrCode({ value, label, className }: { value: string; label: string; className?: string }) {
  const { size, path } = useMemo(() => {
    const qr = qrcode(0, 'M');
    qr.addData(value);
    qr.make();
    const n = qr.getModuleCount();
    let d = '';
    for (let r = 0; r < n; r++) {
      for (let c = 0; c < n; c++) {
        if (qr.isDark(r, c)) d += `M${c + 4} ${r + 4}h1v1h-1z`;
      }
    }
    return { size: n + 8, path: d };
  }, [value]);

  return (
    <div className={cn('inline-flex rounded-lg border border-border bg-white p-1 text-black', className)}>
      <svg
        role="img"
        aria-label={label}
        viewBox={`0 0 ${size} ${size}`}
        className="size-36"
        shapeRendering="crispEdges"
        data-qr={value}
      >
        <path d={path} fill="currentColor" />
      </svg>
    </div>
  );
}
