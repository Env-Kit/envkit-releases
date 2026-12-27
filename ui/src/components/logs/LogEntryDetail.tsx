import { useMemo, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { IconButton } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { formatBytes } from '@/lib/log-lines';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';
import { entryDetails, type LogFormat, type ParsedEntry, type StackFrame } from '@shared/log-parse';
import { copyText } from '@/lib/clipboard';

const hasValue = (v: unknown) =>
  v !== null && v !== undefined && !(Array.isArray(v) && v.length === 0) && !(typeof v === 'object' && !Array.isArray(v) && Object.keys(v as object).length === 0);

/** Frames grouped so consecutive vendor frames fold into one row. */
function groupFrames(frames: StackFrame[]): Array<{ vendor: false; frame: StackFrame } | { vendor: true; frames: StackFrame[] }> {
  const out: Array<{ vendor: false; frame: StackFrame } | { vendor: true; frames: StackFrame[] }> = [];
  for (const f of frames) {
    const last = out[out.length - 1];
    if (f.vendor) {
      if (last && last.vendor) last.frames.push(f);
      else out.push({ vendor: true, frames: [f] });
    } else out.push({ vendor: false, frame: f });
  }
  return out;
}

/**
 * One entry, expanded: exception + where it was thrown, the full message, the
 * stack (app frames emphasised, runs of vendor frames folded behind a
 * toggle), the JSON context pretty-printed and collapsible, or an access-log
 * request's fields. Text stays LTR in both reading directions.
 */
export function LogEntryDetail({
  entry,
  format,
  onCopyLink,
  id,
}: {
  entry: ParsedEntry;
  format: LogFormat;
  onCopyLink?: () => void;
  id: string;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const [showVendor, setShowVendor] = useState(false);
  const d = useMemo(() => entryDetails(entry, format), [entry, format]);
  const vendorCount = d.stack?.filter((f) => f.vendor).length ?? 0;

  const copy = async (text: string, done: string) => {
    // A refused clipboard (window not focused) has nothing to do: stay quiet.
    if (await copyText(text)) toast.success(done);
  };

  const a = entry.access;
  const showRaw = !a && !d.stack && entry.lines > 1 && d.message.split('\n').length < entry.lines && !hasValue(d.context);

  return (
    <div id={id} className="flex flex-col gap-3 border-t border-border/60 bg-background/60 px-4 py-3">
      <div className="flex flex-wrap items-center gap-2">
        {d.exception && (
          <span dir="ltr" className="min-w-0 truncate font-mono text-xs font-semibold text-foreground" title={d.exception}>
            {d.exception}
          </span>
        )}
        {d.location && (
          <span dir="ltr" className="min-w-0 truncate font-mono text-2xs text-text-muted" title={d.location}>
            {d.location}
          </span>
        )}
        <span className="ms-auto flex items-center gap-1">
          <IconButton size="xs" label={t('logs.v2.copyEntry')} onClick={() => void copy(entry.text, t('logs.v2.entryCopied'))}>
            <Icon name="copy" size={13} aria-hidden />
          </IconButton>
          {d.stack && (
            <IconButton size="xs" label={t('logs.v2.copyStack')} onClick={() => void copy(d.stack!.map((f) => f.text).join('\n'), t('logs.v2.stackCopied'))}>
              <Icon name="layers" size={13} aria-hidden />
            </IconButton>
          )}
          {onCopyLink && (
            <IconButton size="xs" label={t('logs.v2.copyLink')} onClick={onCopyLink}>
              <Icon name="link" size={13} aria-hidden />
            </IconButton>
          )}
        </span>
      </div>

      {a ? (
        <dl className="grid grid-cols-[max-content_minmax(0,1fr)] gap-x-4 gap-y-1 text-xs">
          {(
            [
              [t('logs.v2.col.status'), String(a.status)],
              [t('logs.v2.col.method'), a.method],
              [t('logs.v2.col.path'), a.path],
              [t('logs.v2.protocol'), a.protocol],
              [t('logs.v2.client'), a.ip],
              [t('logs.v2.col.size'), a.bytes === null ? null : formatBytes(a.bytes)],
              [t('logs.v2.col.duration'), a.durationMs === null ? null : `${a.durationMs} ms`],
              [t('logs.v2.referer'), a.referer],
              [t('logs.v2.agent'), a.agent],
            ] as const
          )
            .filter(([, v]) => v)
            .map(([k, v]) => (
              <div key={k} className="contents">
                <dt className="text-text-muted">{k}</dt>
                <dd dir="ltr" className="min-w-0 text-start font-mono text-text-secondary [overflow-wrap:anywhere]">
                  {v}
                </dd>
              </div>
            ))}
        </dl>
      ) : (
        <pre dir="ltr" className="max-h-64 overflow-auto whitespace-pre-wrap text-start font-mono text-xs leading-5 text-foreground [overflow-wrap:anywhere]">
          {showRaw ? entry.text : d.message || entry.message}
        </pre>
      )}

      {d.stack && (
        <section aria-label={t('logs.v2.stack')} className="flex flex-col gap-1">
          <div className="flex items-center gap-2">
            <h4 className="text-xs font-medium text-text-secondary">{t('logs.v2.stack')}</h4>
            <span className="text-2xs tabular-nums text-text-muted">{d.stack.length}</span>
            {vendorCount > 0 && (
              <button
                type="button"
                aria-pressed={showVendor}
                onClick={() => setShowVendor((v) => !v)}
                className="ms-auto rounded-md px-2 py-0.5 text-2xs font-medium text-text-secondary ring-1 ring-inset ring-border transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
              >
                {showVendor ? t('logs.v2.hideVendor') : t('logs.v2.showVendor', { count: vendorCount })}
              </button>
            )}
          </div>
          <ol dir="ltr" className="flex flex-col overflow-hidden rounded-md bg-surface/40 py-1 text-start font-mono text-2xs leading-5 ring-1 ring-inset ring-border">
            {groupFrames(d.stack).map((g, i) =>
              g.vendor && !showVendor ? (
                <li key={`v${i}`} className="px-3 text-text-muted/80">
                  <button
                    type="button"
                    onClick={() => setShowVendor(true)}
                    className="rounded px-1 italic hover:text-text-secondary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
                  >
                    {t('logs.v2.vendorFolded', { count: g.frames.length })}
                  </button>
                </li>
              ) : g.vendor ? (
                g.frames.map((f) => (
                  <li key={f.text} className="px-3 text-text-muted [overflow-wrap:anywhere]">
                    {f.text}
                  </li>
                ))
              ) : (
                <li key={g.frame.text} className="border-s-2 border-primary/60 bg-primary/[0.05] px-3 [overflow-wrap:anywhere]">
                  <span className="text-text-muted">{g.frame.n} </span>
                  {g.frame.file ? (
                    <>
                      <span className="font-semibold text-foreground">{g.frame.file}</span>
                      {g.frame.line !== null && <span className="text-foreground">:{g.frame.line}</span>}
                      {g.frame.call && <span className="text-text-secondary"> {g.frame.call}</span>}
                    </>
                  ) : (
                    <span className="text-text-secondary">{g.frame.text.replace(/^#\d+ /, '')}</span>
                  )}
                </li>
              ),
            )}
          </ol>
          {d.stackNotes.length > 0 && (
            <pre dir="ltr" className="whitespace-pre-wrap text-start font-mono text-2xs text-text-muted [overflow-wrap:anywhere]">
              {d.stackNotes.join('\n')}
            </pre>
          )}
        </section>
      )}

      {hasValue(d.context) && <JsonBlock title={t('logs.v2.context')} value={d.context} />}
      {hasValue(d.extra) && <JsonBlock title={t('logs.v2.extra')} value={d.extra} />}
    </div>
  );
}

function JsonBlock({ title, value }: { title: string; value: unknown }) {
  const text = useMemo(() => JSON.stringify(value, null, 2), [value]);
  const long = text.split('\n').length > 40;
  return (
    <details open={!long} className="group rounded-md bg-surface/40 ring-1 ring-inset ring-border">
      <summary className="flex cursor-pointer select-none items-center gap-2 px-3 py-1.5 text-xs font-medium text-text-secondary hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60">
        <Icon name="chevronDown" size={12} className={cn('shrink-0 transition-transform', '-rotate-90 group-open:rotate-0 rtl:rotate-90 rtl:group-open:rotate-0')} aria-hidden />
        {title}
      </summary>
      <pre dir="ltr" className="max-h-80 overflow-auto px-3 pb-2 text-start font-mono text-2xs leading-5 text-text-secondary">
        {text}
      </pre>
    </details>
  );
}
