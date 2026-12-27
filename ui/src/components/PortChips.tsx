import { Icon } from '@/components/Icon';

/** "80 · SSL 443" / ":3306" / "8025 · SMTP 1025" → one chip per port, its role named when there is one. */
export function PortChips({ port }: { port: string | null }) {
  if (!port) return <span className="text-xs text-text-muted">—</span>;
  const parts = port.split(' · ').map((part) => {
    const m = /^(?:([A-Za-z]+)\s+)?:?(\d+)$/.exec(part.trim());
    return m ? { label: m[1], num: m[2] } : { label: undefined, num: part.trim() };
  });
  return (
    <span dir="ltr" className="inline-flex flex-wrap items-center gap-1.5">
      {parts.map((p) => (
        <span
          key={`${p.label ?? ''}${p.num}`}
          className="inline-flex items-center gap-1 rounded-md bg-background/60 px-1.5 py-0.5 text-xs ring-1 ring-inset ring-border"
        >
          {p.label === 'SSL' ? (
            <Icon name="shield" size={11} className="text-success" aria-label="SSL" role="img" aria-hidden={false} />
          ) : (
            p.label && <span className="text-text-muted">{p.label}</span>
          )}
          <span className="font-mono tabular-nums text-foreground">{p.num}</span>
        </span>
      ))}
    </span>
  );
}

