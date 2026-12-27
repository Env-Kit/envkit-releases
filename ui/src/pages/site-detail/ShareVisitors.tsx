import { useEffect, useId, useRef, type ReactElement, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Checkbox, Collapse, Hint, NewDot, ProgressBar, Spinner } from '@/components/ui/primitives';
import { CopyButton } from '@/components/ui/CopyButton';
import { Icon, type IconName } from '@/components/Icon';
import { ALLOW_DEBUG, ALLOW_VITE, TOOL_RISK, WARNING_IDS, canHideErrors, seesMore, sharesDevServer, shownWarnings } from '@/lib/share-visitors';
import { useSeenFeature } from '@/lib/seen-feature';
import { cn } from '@/lib/utils';
import type { ShareCheck } from '@shared/ipc';

const K = 'siteDetail.share.visitors';

/** Rebuilds the shared containers' cache: the debug-free one is only made once. */
const SYMFONY_CLEAR = 'php bin/console cache:clear';

/** The build's day and time in the app's language. */
export function buildDate(at: number, lang: string): string {
  return new Intl.DateTimeFormat(lang, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(at));
}

/** A command, on its own line: left to right in every language, and long ones wrap. */
function Command({ children, copy }: { children: string; copy?: boolean }) {
  const { t } = useTranslation();
  return (
    <div dir="ltr" className="flex items-center gap-1.5 rounded-md border border-border bg-background/60 py-1 pe-1 ps-2.5">
      <code className="selectable min-w-0 flex-1 py-1 text-start font-mono text-xs text-foreground [overflow-wrap:anywhere]">{children}</code>
      {copy && <CopyButton value={children} label={t('common.copy')} />}
    </div>
  );
}

/** One line with an icon in front: a warning, a note. The icon is never the only sign. */
function Line({ icon, tone, children }: { icon: IconName; tone: string; children: ReactNode }) {
  return (
    <div className="flex items-start gap-2 text-sm text-text-secondary">
      <Icon name={icon} size={15} className={cn('mt-0.5 shrink-0', tone)} aria-hidden />
      <div className="flex min-w-0 flex-1 flex-col items-start gap-2 [overflow-wrap:anywhere]">{children}</div>
    </div>
  );
}

function Tick({
  id,
  label,
  path,
  hint,
  risk,
  checked,
  onChange,
}: {
  id: string;
  label: string;
  path?: string;
  hint?: string;
  /** Shown while ticked: what opening it hands to a visitor. */
  risk?: string;
  checked: boolean;
  onChange: (id: string, on: boolean) => void;
}) {
  const base = useId();
  const more = hint ?? (checked ? risk : undefined);
  return (
    <li className="flex flex-col">
      <label className="-mx-2 flex cursor-pointer items-start gap-2.5 rounded-md px-2 py-1.5 text-sm text-foreground hover:bg-surface">
        <Checkbox className="mt-0.5" checked={checked} onChange={(e) => onChange(id, e.target.checked)} aria-describedby={more ? `${base}-more` : undefined} />
        <span className="flex min-w-0 flex-1 flex-wrap items-baseline gap-x-2 [overflow-wrap:anywhere]">
          <span className="min-w-0">{label}</span>
          {path && (
            <span dir="ltr" className="min-w-0 font-mono text-xs text-text-muted">
              {path}
            </span>
          )}
        </span>
      </label>
      {hint && (
        <p id={`${base}-more`} className="ps-[1.625rem] text-xs text-text-secondary">
          {hint}
        </p>
      )}
      {!hint && risk && (
        <p id={`${base}-more`} role="status" className="ps-[1.625rem] text-xs font-medium text-danger empty:hidden">
          {checked ? risk : ''}
        </p>
      )}
    </li>
  );
}

/** The names of what visitors may open, for a sentence. */
export function useOpenNames(check: ShareCheck | null, allow: string[]): string[] {
  const { t } = useTranslation();
  return allow.map((id) =>
    id === ALLOW_DEBUG
      ? t(`${K}.debugName`)
      : id === ALLOW_VITE
        ? t(sharesDevServer(check) ? `${K}.viteFilesName` : `${K}.viteName`)
        : (check?.tools.find((x) => x.id === id)?.label ?? id),
  );
}

const listOf = (names: string[], lang: string) => new Intl.ListFormat(lang, { type: 'conjunction' }).format(names);

const ROW = 'flex min-h-[3.75rem] w-full items-center gap-3 px-3 py-2.5 text-start';

/** The row before (or without) an answer. As high as the row it turns into, so nothing jumps. */
export function VisitorsPending({ failed, onRetry }: { failed: boolean; onRetry: () => void }) {
  const { t } = useTranslation();
  return (
    <div className="rounded-lg border border-border bg-surface/40">
      <div className={ROW} role="status">
        <Icon name={failed ? 'levelWarning' : 'shield'} size={16} className={cn('shrink-0', failed ? 'text-warning' : 'text-text-muted')} aria-hidden />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="text-sm font-medium text-foreground">{t(`${K}.title`)}</span>
          <span className="text-xs text-text-secondary">{t(failed ? `${K}.failed` : `${K}.looking`)}</span>
        </span>
        {failed ? (
          <Button size="sm" onClick={onRetry}>
            {t(`${K}.checkAgain`)}
          </Button>
        ) : (
          <Spinner className="shrink-0 text-text-muted" />
        )}
      </div>
    </div>
  );
}

/**
 * "What visitors can open": closed by default, and closed it already says what is open. A tick is
 * the only way a developer page gets out.
 */
export function VisitorTools({
  check,
  allow,
  locked = false,
  onChange,
  open,
  onToggle,
}: {
  check: ShareCheck;
  allow: string[];
  /** The share asks for a password. */
  locked?: boolean;
  onChange: (allow: string[]) => void;
  open: boolean;
  onToggle: () => void;
}): ReactElement {
  const { t, i18n } = useTranslation();
  const bodyId = useId();
  const fresh = useSeenFeature('feat-share-tools'); // 1.0.16
  // In the order of the list, so the sentence in the closed row reads like it.
  const order = [...check.tools.map((x) => x.id), ALLOW_DEBUG, ALLOW_VITE];
  const set = (id: string, on: boolean) => onChange(order.filter((x) => (x === id ? on : allow.includes(x))));
  const names = useOpenNames(check, allow);
  const partly = check.warnings.includes('tool_path');
  const more = seesMore(shownWarnings(check.warnings, allow, locked));
  const found = check.tools.filter((x) => x.found);
  const others = check.tools.filter((x) => !x.found);
  const devServer = sharesDevServer(check);
  // One that was opened before stays in sight, or nobody could close it again.
  const showDebug = canHideErrors(check) || allow.includes(ALLOW_DEBUG);
  const showVite = check.vite || allow.includes(ALLOW_VITE);
  const ticks = (tools: ShareCheck['tools']) => (
    <ul className="flex flex-col">
      {tools.map((x) => (
        <Tick key={x.id} id={x.id} label={x.label} path={x.path} risk={TOOL_RISK[x.id] && t(TOOL_RISK[x.id])} checked={allow.includes(x.id)} onChange={set} />
      ))}
    </ul>
  );
  return (
    <div className="rounded-lg border border-border bg-surface/40">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={bodyId}
        onClick={() => {
          fresh.markSeen();
          onToggle();
        }}
        className={cn(ROW, 'rounded-lg transition-colors hover:bg-surface focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60')}
      >
        <Icon name={names.length || more ? 'levelWarning' : 'shield'} size={16} className={cn('shrink-0', names.length || more ? 'text-warning' : 'text-text-muted')} aria-hidden />
        <span className="flex min-w-0 flex-1 flex-col gap-0.5">
          <span className="text-sm font-medium text-foreground">
            {t(`${K}.title`)}
            {!fresh.seen && <NewDot className="ms-2 align-middle" title={t('nav.newFeature')} />}
          </span>
          <span className="text-xs text-text-secondary [overflow-wrap:anywhere]">
            {names.length ? t(`${K}.open`, { list: listOf(names, i18n.language) }) : t(partly ? `${K}.notAll` : more ? `${K}.seeBelow` : `${K}.hidden`)}
          </span>
        </span>
        <Icon name="chevronDown" size={14} className={cn('shrink-0 text-text-muted transition-transform duration-200 motion-reduce:transition-none', open && 'rotate-180')} aria-hidden />
      </button>
      <div id={bodyId}>
        <Collapse open={open}>
          <div className="flex flex-col gap-3 border-t border-border/60 px-3 pb-3 pt-3">
            {found.length > 0 && (
              <div className="flex flex-col gap-1">
                <p className="text-xs text-text-secondary">{t(`${K}.hint`)}</p>
                {ticks(found)}
              </div>
            )}
            {found.length === 0 && <p className="text-xs text-text-secondary">{t(others.length ? `${K}.hint` : `${K}.noneFound`)}</p>}
            {others.length > 0 && (
              <div className="flex flex-col gap-1" role="group" aria-labelledby={`${bodyId}-others`}>
                <p id={`${bodyId}-others`} className="text-xs font-medium text-text-secondary">
                  {t(`${K}.alsoHidden`)}
                </p>
                {ticks(others)}
              </div>
            )}
            {(showDebug || showVite) && (
              <ul className="flex flex-col gap-1.5 border-t border-border/60 pt-3">
                {showDebug && (
                  <Tick id={ALLOW_DEBUG} label={t(`${K}.debug`)} hint={t(`${K}.debugHint`)} checked={allow.includes(ALLOW_DEBUG)} onChange={set} />
                )}
                {showVite && (
                  <Tick
                    id={ALLOW_VITE}
                    label={t(devServer ? `${K}.viteFiles` : `${K}.vite`)}
                    hint={t(devServer ? `${K}.viteFilesHint` : `${K}.viteHint`)}
                    checked={allow.includes(ALLOW_VITE)}
                    onChange={set}
                  />
                )}
              </ul>
            )}
          </div>
        </Collapse>
      </div>
    </div>
  );
}

/** Why the last build shared nothing. */
export interface BuildFailure {
  text: string;
  /** The end of the build's own output, when there is one. */
  output: string;
}

/**
 * Vite runs. With built files: which build visitors get. Without: the start is replaced by the ways
 * on (build, share the dev server, leave), since the pages would come without styles and scripts.
 */
export function ViteNotice({
  vite,
  allowed,
  busy,
  onBuild,
  onDevServer,
  onCancel,
  onOpenLog,
  failure = null,
  canStart = true,
  takeFocus = false,
}: {
  vite: ShareCheck['vite'];
  /** Visitors get the dev server itself, so no build matters. */
  allowed: boolean;
  /** The build runs. */
  busy: boolean;
  onBuild: () => void;
  onDevServer?: () => void;
  onCancel?: () => void;
  onOpenLog?: () => void;
  failure?: BuildFailure | null;
  /** The form above is filled in. */
  canStart?: boolean;
  /** It took the place of what had focus (a refused start). */
  takeFocus?: boolean;
}): ReactElement | null {
  const { t, i18n } = useTranslation();
  const titleId = useId();
  const box = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (takeFocus) box.current?.focus();
  }, [takeFocus]);
  if (!vite || allowed) return null;

  const failed = failure && !busy && (
    <div role="alert" className="flex flex-col items-start gap-2">
      <Line icon="levelError" tone="text-danger">
        <p className="font-medium text-foreground">{t(`${K}.buildFailed`)}</p>
        <p>{failure.text}</p>
      </Line>
      {failure.output && (
        <pre dir="ltr" tabIndex={0} aria-label={t(`${K}.buildOutput`)} className="selectable max-h-40 w-full overflow-auto whitespace-pre-wrap rounded-md border border-border bg-background/60 p-2.5 text-start font-mono text-xs text-foreground [overflow-wrap:anywhere] focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60">
          {failure.output}
        </pre>
      )}
      {onOpenLog && (
        <Button size="sm" onClick={onOpenLog}>
          <Icon name="log" size={14} />
          {t(`${K}.openLog`)}
        </Button>
      )}
    </div>
  );

  if (vite.builtAt !== null) {
    return (
      <div className="flex flex-col gap-2">
        <Line icon="box" tone="text-text-muted">
          <p>{t(`${K}.built`, { date: buildDate(vite.builtAt, i18n.language) })}</p>
          {vite.buildCommand && (
            <Button size="sm" busy={busy} onClick={onBuild}>
              {t(busy ? `${K}.building` : `${K}.buildAgain`)}
            </Button>
          )}
        </Line>
        {failed}
      </div>
    );
  }
  return (
    <div
      ref={box}
      tabIndex={-1}
      role="group"
      aria-labelledby={titleId}
      className="flex flex-col gap-3 rounded-lg border border-warning/40 bg-warning/5 p-4 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
    >
      <Line icon="levelWarning" tone="text-warning">
        <p id={titleId} className="font-semibold text-foreground">
          {t(`${K}.buildFirst`)}
        </p>
        <p>{t(vite.buildCommand ? `${K}.buildFirstText` : `${K}.noBuildScript`)}</p>
      </Line>
      {vite.buildCommand && <Command>{vite.buildCommand}</Command>}
      <div role="status" className={cn('flex flex-col gap-2', !busy && 'hidden')}>
        {busy && (
          <>
            <ProgressBar indeterminate />
            <Hint className="text-xs">{t(`${K}.buildingThenShare`)}</Hint>
          </>
        )}
      </div>
      {failed}
      <div className="flex flex-col gap-2">
        {vite.buildCommand && (
          <Button variant="primary" className="h-auto min-h-9 w-full whitespace-normal py-1.5" busy={busy} disabled={!canStart} onClick={onBuild}>
            {t(`${K}.buildAndShare`)}
          </Button>
        )}
        {onDevServer && (
          <>
            <Button className="h-auto min-h-9 w-full whitespace-normal py-1.5" disabled={!canStart || busy} aria-describedby={`${titleId}-dev`} onClick={onDevServer}>
              {t(`${K}.shareDevServer`)}
            </Button>
            <p id={`${titleId}-dev`} className="text-xs text-text-secondary">
              {t(`${K}.devServerRisk`)}
            </p>
          </>
        )}
        {onCancel && (
          <Button className="w-full" onClick={onCancel}>
            {t('common.cancel')}
          </Button>
        )}
      </div>
    </div>
  );
}

/** What a visitor may still see although the share hides it, each with its way out. */
export function ShareWarnings({
  ids,
  files,
  onClearConfig,
  clearing = false,
  onRecheck,
}: {
  ids: string[];
  /** The file a warning is about, by its id. */
  files?: Record<string, string>;
  onClearConfig: () => void;
  clearing?: boolean;
  onRecheck?: () => void;
}): ReactElement | null {
  const { t } = useTranslation();
  if (ids.length === 0) return null;
  const known = (id: string): boolean => (WARNING_IDS as readonly string[]).includes(id);
  return (
    <ul className="flex flex-col gap-3" aria-label={t(`${K}.warningsLabel`)}>
      {ids.map((id) => (
        <li key={id}>
          <Line icon={id === 'symfony_cache' ? 'levelInfo' : 'levelWarning'} tone={id === 'symfony_cache' ? 'text-text-muted' : 'text-warning'}>
            <p>
              {known(id)
                ? t(`${K}.warning.${id}`, { mode: t('siteDetail.serving.prodToggle'), tab: t('siteDetail.tabConfig'), file: files?.[id] ?? '.htaccess' })
                : t(`${K}.warning.unknown`, { id })}
            </p>
            {id === 'config_cached_debug' && (
              <Button size="sm" busy={clearing} onClick={onClearConfig}>
                {t(`${K}.clearConfig`)}
              </Button>
            )}
            {id === 'symfony_cache' && (
              <div className="w-full">
                <Command copy>{SYMFONY_CLEAR}</Command>
              </div>
            )}
            {(id === 'project_unreadable' || id === 'tool_path') && onRecheck && (
              <Button size="sm" onClick={onRecheck}>
                {t(`${K}.checkAgain`)}
              </Button>
            )}
          </Line>
        </li>
      ))}
    </ul>
  );
}

/** While the share runs: what visitors can open right now, and which build they get. */
export function LiveVisitors({
  check,
  failed,
  extras,
  warnings,
  files,
  locked,
  onRecheck,
  onClearConfig,
  clearing,
}: {
  check: ShareCheck | null;
  failed: boolean;
  /** `debug` / `vite`: open, but no tool of the list. */
  extras: string[];
  /** As at the start of the share; the check's own replace them. */
  warnings: string[];
  files?: Record<string, string>;
  /** The share asks for a password. */
  locked: boolean;
  onRecheck: () => void;
  onClearConfig: () => void;
  clearing: boolean;
}): ReactElement {
  const { t, i18n } = useTranslation();
  const tools = (check?.tools ?? []).filter((x) => x.allowed);
  const allow = [...tools.map((x) => x.id), ...extras];
  const names = useOpenNames(check, allow);
  const ids = shownWarnings(check?.warnings ?? warnings, extras, locked);
  const vite = check?.vite;
  const showVite = vite && !extras.includes(ALLOW_VITE) && !sharesDevServer(check);
  return (
    <div className="flex flex-col gap-3 border-t border-border/60 pt-3">
      <div role="status">
        {names.length > 0 ? (
          <Line icon="levelWarning" tone="text-warning">
            <p className="font-medium text-foreground">{t(`${K}.openNow`)}</p>
            <ul className="flex w-full flex-col gap-1.5">
              {allow.map((id, i) => {
                const path = tools.find((x) => x.id === id)?.path;
                return (
                  <li key={id}>
                    <span className="me-2 text-foreground">{names[i]}</span>
                    {path && (
                      <span dir="ltr" className="font-mono text-xs text-text-muted">
                        {path}
                      </span>
                    )}
                    {TOOL_RISK[id] && <span className="block text-xs font-medium text-danger">{t(TOOL_RISK[id])}</span>}
                  </li>
                );
              })}
            </ul>
            <p className="text-xs">{t(`${K}.closeHint`)}</p>
          </Line>
        ) : check ? (
          !seesMore(ids) && (
            <Line icon="shield" tone="text-text-muted">
              <p>{t(`${K}.hidden`)}</p>
            </Line>
          )
        ) : (
          <Line icon={failed ? 'levelWarning' : 'shield'} tone={failed ? 'text-warning' : 'text-text-muted'}>
            <p>{t(failed ? `${K}.liveFailed` : `${K}.looking`)}</p>
            {failed && (
              <Button size="sm" onClick={onRecheck}>
                {t(`${K}.checkAgain`)}
              </Button>
            )}
          </Line>
        )}
      </div>
      <ShareWarnings ids={ids} files={check ? check.warningFiles : files} onClearConfig={onClearConfig} clearing={clearing} onRecheck={onRecheck} />
      {showVite && (
        <Line icon={vite.builtAt === null ? 'levelWarning' : 'box'} tone={vite.builtAt === null ? 'text-warning' : 'text-text-muted'}>
          <p>{vite.builtAt === null ? t(`${K}.liveNoBuild`) : t(`${K}.liveBuilt`, { date: buildDate(vite.builtAt, i18n.language) })}</p>
        </Line>
      )}
    </div>
  );
}
