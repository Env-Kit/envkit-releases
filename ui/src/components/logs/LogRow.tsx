import { memo } from 'react';
import { splitTimestamp, tokenizeLogText, type LogLevel, type LogTokenKind } from '@/lib/log-lines';
import { stripAnsi } from '@shared/log-parse';
import { cn } from '@/lib/utils';

const TOKEN_CLASS: Record<LogTokenKind, string> = {
  'level-error': 'font-semibold text-danger',
  'level-warn': 'font-semibold text-warning',
  'level-info': 'font-medium text-accent',
  'level-debug': 'text-text-muted',
  pid: 'text-text-muted',
  string: 'text-accent/85',
  key: 'text-text-muted',
  text: '',
};

/** Wrap each case-insensitive occurrence of `q` in a highlight. */
export function highlight(text: string, q: string) {
  if (!q) return text;
  const out: React.ReactNode[] = [];
  const lower = text.toLowerCase();
  let from = 0;
  for (let at = lower.indexOf(q); at >= 0; at = lower.indexOf(q, from)) {
    if (at > from) out.push(text.slice(from, at));
    out.push(
      <mark key={at} className="rounded-sm bg-warning/30 text-foreground">
        {text.slice(at, at + q.length)}
      </mark>,
    );
    from = at + q.length;
  }
  if (from < text.length) out.push(text.slice(from));
  return out;
}

/**
 * One log line: number gutter, dimmed timestamp, syntax-coloured tokens and a
 * severity tint. memo'd so a live append renders only the new rows. (Not
 * content-visibility: its estimated row heights broke pinning to the newest
 * wrapped line and left the view blank.)
 */
export const LogRow = memo(function LogRow({
  n,
  text,
  level,
  q,
  cont = false,
  tag,
  highlighted = false,
}: {
  n: number;
  text: string;
  level: LogLevel | null;
  q: string;
  /** A continuation of the entry above (stack frame); indented under its head line. */
  cont?: boolean;
  /**
   * Combined view (#143): the file this row came from, shown in the gutter
   * instead of the line number. `tone` is a text colour class.
   */
  tag?: { label: string; title: string; tone: string };
  /** A search hit the view jumped to. */
  highlighted?: boolean;
}) {
  const clean = stripAnsi(text);
  const ts = splitTimestamp(clean);
  const rest = ts ? ts[1] : clean;
  return (
    <div
      data-pin-anchor={n}
      className={cn(
        'group grid gap-3 px-3 hover:bg-surface/70',
        tag ? 'grid-cols-[7rem_minmax(0,1fr)]' : 'grid-cols-[3.25rem_minmax(0,1fr)]',
        level === 'error' && 'bg-danger/[0.07] hover:bg-danger/[0.12]',
        level === 'warn' && 'bg-warning/[0.06] hover:bg-warning/[0.11]',
        highlighted && 'bg-primary/[0.12] ring-1 ring-inset ring-primary/40',
      )}
    >
      {tag ? (
        <span title={tag.title} className={cn('flex min-w-0 select-none items-center gap-1.5 py-px font-sans text-2xs', cont ? 'opacity-0' : tag.tone)}>
          <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-current" />
          <span className="truncate">{tag.label}</span>
        </span>
      ) : (
        <span aria-hidden className="select-none py-px text-end tabular-nums text-text-muted/60 group-hover:text-text-muted">
          {n}
        </span>
      )}
      <span
        className={cn(
          'whitespace-pre-wrap py-px [overflow-wrap:anywhere]',
          cont && 'border-s border-border/70 ps-3',
          level === 'error' ? 'text-foreground' : 'text-text-secondary',
        )}
      >
        {ts && <span className="text-text-muted">{highlight(ts[0], q)}</span>}
        {rest
          ? tokenizeLogText(rest).map((tok, i) =>
              tok.kind === 'text' ? (
                <span key={i}>{highlight(tok.text, q)}</span>
              ) : (
                <span key={i} className={TOKEN_CLASS[tok.kind]}>
                  {highlight(tok.text, q)}
                </span>
              ),
            )
          : !ts && '\u00a0'}
      </span>
    </div>
  );
});

/**
 * A continuity notice inside the log (#143): the file was replaced, truncated,
 * removed, a newer daily file took over, or a catch-up skipped bytes.
 */
export function LogMarkerRow({ text, n }: { text: string; n?: number }) {
  return (
    <div role="note" data-pin-anchor={n} className="grid grid-cols-[3.25rem_minmax(0,1fr)] gap-3 px-3 py-1">
      <span aria-hidden className="select-none text-end text-text-muted/60">⋯</span>
      <span className="flex items-center gap-2 font-sans text-2xs text-text-muted before:h-px before:w-3 before:shrink-0 before:bg-border after:h-px after:flex-1 after:bg-border">
        {text}
      </span>
    </div>
  );
}
