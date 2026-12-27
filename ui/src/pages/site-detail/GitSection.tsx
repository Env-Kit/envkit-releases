import { prettifyError } from '@/lib/pretty-error';
import { useCallback, useEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Button, Empty, IconButton, Input, PANEL_CLASS, Spinner, StatusDot, Textarea } from '@/components/ui/primitives';
import { ActionBar } from '@/components/ui/ActionBar';
import { useAiErrorToast } from '@/components/AiAnswerModal';
import { Modal } from '@/components/ui/Modal';
import { Icon, type IconName } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { useConfirm } from '@/lib/use-confirm';
import { cn } from '@/lib/utils';
import type { GitFile, SiteGitOverview } from '@shared/ipc';
import { goneBranchRows } from '@/lib/git-branch-picker';
import { BranchPicker } from './BranchPicker';
import { GoneBranchesModal } from './GoneBranchesModal';
import { WorktreeModal } from './WorktreeModal';
import { GitIdentityCard } from './GitIdentityCard';
import { copyText } from '@/lib/clipboard';

const POLL_MS = 6000;
type GitAction = Parameters<typeof envkit.site.gitRun>[1];

/** Surface treatment shared by the three panels — the `Panel` primitive's. */
const PANEL = PANEL_CLASS;

/** A single-letter status chip per change kind, coloured by meaning. */
const KIND = {
  added: { ch: 'A', cls: 'bg-success/15 text-success ring-success/30' },
  modified: { ch: 'M', cls: 'bg-warning/15 text-warning ring-warning/30' },
  deleted: { ch: 'D', cls: 'bg-danger/15 text-danger ring-danger/30' },
  renamed: { ch: 'R', cls: 'bg-primary/15 text-primary ring-primary/30' },
  copied: { ch: 'C', cls: 'bg-primary/15 text-primary ring-primary/30' },
  untracked: { ch: 'U', cls: 'bg-accent/15 text-accent ring-accent/30' },
  conflict: { ch: '!', cls: 'bg-danger/20 text-danger ring-danger/40' },
} as const;
const kindOf = (k: string) => KIND[k as keyof typeof KIND] ?? KIND.modified;

/** Split a repo-relative path into dimmed dir + emphasised filename. */
function splitPath(p: string): [string, string] {
  const i = p.lastIndexOf('/');
  return i === -1 ? ['', p] : [p.slice(0, i + 1), p.slice(i + 1)];
}

/**
 * Draft a commit message from the changes (staged if any, else all). A quick,
 * offline heuristic the user edits — verb from the dominant change kind, then the
 * changed filenames (first few + "and N more"). Not a cloud LLM; for richer
 * AI-written messages an MCP-connected assistant can drive the git tools.
 */
function suggestCommitMessage(files: GitFile[]): string {
  const staged = files.filter((f) => f.staged);
  const use = staged.length ? staged : files;
  if (use.length === 0) return '';
  const kinds = new Set(use.map((f) => f.kind));
  const verb =
    kinds.size === 1 && kinds.has('added')
      ? 'Add'
      : kinds.size === 1 && kinds.has('deleted')
        ? 'Remove'
        : kinds.size === 1 && kinds.has('renamed')
          ? 'Rename'
          : 'Update';
  const names = use.map((f) => f.path.split('/').pop() || f.path);
  const shown = names.slice(0, 3).join(', ');
  const more = names.length > 3 ? ` and ${names.length - 3} more` : '';
  return `${verb} ${shown}${more}`;
}

/**
 * Per-project Git tab — a focused control surface: a branch + remote toolbar, the
 * working tree split into staged / unstaged with per-file actions, a commit area,
 * and recent history. Polls one cheap overview IPC while visible (paused when
 * hidden, per the CPU rules) and refreshes after every action.
 */
export function GitSection({ name, hostname }: { name: string; hostname: string }) {
  const { t } = useTranslation();
  const toast = useToast();
  const aiErrorToast = useAiErrorToast();
  const { confirm, dialog: confirmDialog } = useConfirm();
  const [ov, setOv] = useState<SiteGitOverview | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [busy, setBusy] = useState('');
  const [message, setMessage] = useState('');
  const [creatingBranch, setCreatingBranch] = useState(false);
  const [worktreeOpen, setWorktreeOpen] = useState(false);
  const [cleanupOpen, setCleanupOpen] = useState(false);
  const [newBranch, setNewBranch] = useState('');
  // File-diff viewer: the file being inspected + its loaded unified diff.
  const [diff, setDiff] = useState<{ file: GitFile; text: string; loading: boolean } | null>(null);
  const branchInput = useRef<HTMLInputElement>(null);

  const refresh = useCallback(async () => {
    try {
      setOv(await envkit.site.gitOverview(name));
    } catch {
      setOv(null);
    } finally {
      setLoaded(true);
    }
  }, [name]);

  // Fetch once when the tab opens so ahead/behind reflects the REAL remote state
  // (git doesn't contact the remote on its own — otherwise "Up to date" is stale).
  // Silent + best-effort: no toast, ignore errors (e.g. no remote / offline).
  // `fetchQuiet`, not `fetch`: a rejected IPC handler is logged by Electron itself
  // and reported as a crash, so the throwing variant sent an error report for
  // failures this effect deliberately discards.
  useEffect(() => {
    let alive = true;
    void envkit.site
      .gitRun(name, 'fetchQuiet')
      .catch(() => {})
      .finally(() => {
        if (alive) void refresh();
      });
    return () => {
      alive = false;
    };
  }, [name, refresh]);

  useEffect(() => {
    let timer: number | undefined;
    const start = () => {
      if (timer !== undefined) return;
      void refresh();
      timer = window.setInterval(() => void refresh(), POLL_MS);
    };
    const stop = () => {
      if (timer !== undefined) window.clearInterval(timer);
      timer = undefined;
    };
    const onVis = () => (document.hidden ? stop() : start());
    if (!document.hidden) start();
    document.addEventListener('visibilitychange', onVis);
    return () => {
      stop();
      document.removeEventListener('visibilitychange', onVis);
    };
  }, [refresh]);

  useEffect(() => {
    if (creatingBranch) branchInput.current?.focus();
  }, [creatingBranch]);

  const run = async (
    key: string,
    action: GitAction,
    payload?: { file?: string; message?: string; all?: boolean; branch?: string },
    okMsg?: string,
  ): Promise<boolean> => {
    if (busy) return false;
    setBusy(key);
    try {
      const { output } = await envkit.site.gitRun(name, action, payload);
      toast.success(okMsg || output.split('\n').slice(-1)[0] || t('siteDetail.git.done'));
      await refresh();
      return true;
    } catch (err) {
      toast.error(prettifyError(err));
      return false;
    } finally {
      setBusy('');
    }
  };

  // No atomic unstage-all in the engine API — restore each staged file, then
  // refresh once (not per-file) so the tree updates in a single repaint.
  const unstageAll = async (files: GitFile[]) => {
    if (busy) return;
    setBusy('unstageAll');
    try {
      for (const f of files) await envkit.site.gitRun(name, 'unstage', { file: f.path });
      await refresh();
    } catch (err) {
      toast.error(prettifyError(err));
    } finally {
      setBusy('');
    }
  };

  // The branch picker's fetch: never throws (an offline/auth failure is shown in
  // the picker, not as a toast or a rejected IPC call), then refreshes the list.
  const fetchForPicker = async (): Promise<{ ok: boolean; output: string }> => {
    try {
      const r = await envkit.site.gitRun(name, 'fetchTry');
      return { ok: r.ok !== false, output: r.output };
    } catch (err) {
      return { ok: false, output: prettifyError(err) };
    } finally {
      await refresh();
    }
  };

  const copyHash = async (hash: string) => {
    if (await copyText(hash)) {
      toast.success(t('siteDetail.git.copied'));
    }
    /* clipboard blocked — nothing actionable to surface */
  };

  const submitNewBranch = async () => {
    if (!newBranch.trim()) return;
    const ok = await run('createBranch', 'createBranch', { branch: newBranch });
    if (ok) {
      setNewBranch('');
      setCreatingBranch(false);
    }
  };

  const commit = () => {
    if (!message.trim() || !ov?.detail.files.length) return;
    void run('commit', 'commit', { message, all: true }, t('siteDetail.git.committed')).then(
      (ok) => ok && setMessage(''),
    );
  };

  // Open the diff viewer for a file and load its unified diff.
  const openDiff = async (f: GitFile) => {
    setDiff({ file: f, text: '', loading: true });
    try {
      const text = await envkit.site.gitDiff(name, f.path, f.staged);
      setDiff({ file: f, text, loading: false });
    } catch (err) {
      setDiff({ file: f, text: prettifyError(err), loading: false });
    }
  };

  // Run a git action from inside the diff viewer, then close it — the file's
  // staged/tracked state just changed, so the shown diff is now stale.
  const diffAct = (
    key: string,
    action: GitAction,
    payload?: { file?: string; message?: string; all?: boolean; branch?: string },
    okMsg?: string,
  ) => {
    setDiff(null);
    void run(key, action, payload, okMsg);
  };

  // Discard always asks first; the engine also keeps a copy of the file.
  const discard = async (file: string, fromDiff: boolean) => {
    const ok = await confirm({
      title: t('siteDetail.git.discardTitle'),
      message: t('siteDetail.git.discardConfirm', { file }),
      confirmLabel: t('siteDetail.git.discard'),
      variant: 'danger',
    });
    if (!ok) return;
    if (fromDiff) diffAct('discard', 'discardFile', { file });
    else void run('discard', 'discardFile', { file });
  };

  // Draft the commit message with the AI agent connected on the AI page (no tools, no MCP).
  const aiMessage = async () => {
    if (busy) return;
    setBusy('ai');
    try {
      setMessage(await envkit.site.generateCommitMessage(name));
    } catch (err) {
      aiErrorToast(err);
    } finally {
      setBusy('');
    }
  };

  // Commit, then push in one go (chains the two existing actions).
  const commitAndPush = async () => {
    if (!message.trim() || !ov?.detail.files.length || busy) return;
    const ok = await run('commit', 'commit', { message, all: true }, t('siteDetail.git.committed'));
    if (!ok) return;
    setMessage('');
    await run('push', 'push', undefined, t('siteDetail.git.pushed'));
  };

  if (!loaded) {
    return (
      <div className="flex items-center gap-2 text-sm text-text-secondary">
        <Spinner /> {t('siteDetail.loading')}
      </div>
    );
  }
  if (!ov?.detail.isRepo) {
    return <Empty>{t('siteDetail.git.notRepo')}</Empty>;
  }

  const d = ov.detail;
  const staged = d.files.filter((f) => f.staged);
  const unstaged = d.files.filter((f) => !f.staged);

  const FileRow = ({ f }: { f: GitFile }) => {
    const k = kindOf(f.kind);
    const [dir, base] = splitPath(f.path);
    return (
      <div className="group flex items-center gap-2.5 rounded-md px-2 py-1.5 transition-colors hover:bg-surface-raised/60">
        <span
          className={cn(
            'grid size-5 shrink-0 place-items-center rounded font-mono text-2xs font-semibold ring-1',
            k.cls,
          )}
          title={f.kind}
        >
          {k.ch}
        </span>
        <button
          type="button"
          onClick={() => void openDiff(f)}
          title={t('siteDetail.git.viewDiff')}
          className="min-w-0 flex-1 truncate rounded text-start font-mono text-xs hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
        >
          <span className="text-text-muted">{dir}</span>
          <span className="text-foreground">{base}</span>
        </button>
        <div className="flex items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100">
          {f.staged ? (
            <RowAction
              icon="chevronDown"
              label={t('siteDetail.git.unstage')}
              onClick={() => void run('unstage', 'unstage', { file: f.path })}
            />
          ) : (
            <>
              <RowAction
                icon="eyeOff"
                label={t('siteDetail.git.ignore')}
                onClick={() =>
                  void run('ignore', 'ignore', { file: f.path }, t('siteDetail.git.ignored', { file: f.path }))
                }
              />
              {f.kind !== 'untracked' && (
                <RowAction
                  icon="clear"
                  tone="danger"
                  label={t('siteDetail.git.discard')}
                  onClick={() => void discard(f.path, false)}
                />
              )}
              <RowAction
                icon="plus"
                label={t('siteDetail.git.stage')}
                onClick={() => void run('stage', 'stage', { file: f.path })}
              />
            </>
          )}
        </div>
      </div>
    );
  };

  return (
    <div className="flex flex-col gap-3">
      {/* ── Toolbar: branch · sync · remote actions ─────────────────────────── */}
      <div className={cn(PANEL, 'flex items-center gap-3 px-3 py-2.5')}>
        <Icon name="gitBranch" size={15} className="shrink-0 text-text-secondary" />

        {creatingBranch ? (
          <form
            className="flex min-w-0 flex-1 items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              void submitNewBranch();
            }}
          >
            <Input
              ref={branchInput}
              controlSize="sm"
              value={newBranch}
              placeholder={t('siteDetail.git.newBranchPlaceholder')}
              onChange={(e) => setNewBranch(e.target.value)}
              onKeyDown={(e) => e.key === 'Escape' && setCreatingBranch(false)}
              className="min-w-0 flex-1 font-mono text-xs"
            />
            <Button size="sm" variant="primary" type="submit" busy={busy === 'createBranch'} disabled={!newBranch.trim()}>
              {t('siteDetail.git.createBranch')}
            </Button>
            <IconButton size="sm" onClick={() => setCreatingBranch(false)} label={t('siteDetail.git.cancel')}>
              <Icon name="dismiss" size={13} />
            </IconButton>
          </form>
        ) : (
          <>
            <div className="flex shrink-0 items-center gap-2">
              <BranchPicker
                branches={ov.branches}
                current={d.branch || ov.branches.current}
                detached={d.detached}
                dirty={!d.clean}
                disabled={busy === 'checkout'}
                onSelect={(b) =>
                  void run(
                    'checkout',
                    'checkout',
                    { branch: b.ref },
                    b.local
                      ? t('siteDetail.git.switched', { branch: b.name })
                      : t('siteDetail.git.trackingCheckout', { branch: b.name, ref: b.ref }),
                  )
                }
                onFetch={fetchForPicker}
                onCleanUp={() => setCleanupOpen(true)}
              />
              <IconButton size="sm" onClick={() => setCreatingBranch(true)} label={t('siteDetail.git.newBranch')}>
                <Icon name="plus" size={14} />
              </IconButton>
              <SyncPills ahead={d.ahead} behind={d.behind} clean={d.clean} t={t} />
            </div>

            <ActionBar
              label={t('siteDetail.git.repo')}
              align="end"
              items={[
                {
                  id: 'worktree',
                  label: t('siteDetail.git.worktree'),
                  hint: t('siteDetail.git.worktreeHintShort'),
                  icon: 'external',
                  onSelect: () => setWorktreeOpen(true),
                },
                {
                  id: 'fetch',
                  label: t('siteDetail.git.fetch'),
                  icon: 'cloudDownload',
                  priority: 1,
                  busy: busy === 'fetch',
                  onSelect: () => void run('fetch', 'fetch', undefined, t('siteDetail.git.fetched')),
                },
                {
                  id: 'pull',
                  label: t('siteDetail.git.pull'),
                  icon: 'download',
                  priority: 2,
                  busy: busy === 'pull',
                  onSelect: () => void run('pull', 'pull', undefined),
                  adornment:
                    d.behind > 0 ? <span className="text-2xs tabular-nums opacity-80">{d.behind}</span> : undefined,
                },
                {
                  id: 'push',
                  label: t('siteDetail.git.push'),
                  icon: 'upload',
                  variant: 'primary',
                  priority: 3,
                  busy: busy === 'push',
                  onSelect: () => void run('push', 'push', undefined, t('siteDetail.git.pushed')),
                  adornment:
                    d.ahead > 0 ? <span className="text-2xs tabular-nums opacity-80">{d.ahead}</span> : undefined,
                },
              ]}
            />
          </>
        )}
      </div>

      {/* ── Identity: who commits here, Git profiles (#212) ─────────────────── */}
      <GitIdentityCard name={name} />

      {/* ── Working tree ─────────────────────────────────────────────────────── */}
      <div className={PANEL}>
        <div className="flex items-center justify-between gap-2 border-b border-border/70 px-3 py-2">
          <span className="text-sm font-medium">
            {t('siteDetail.git.changes')}
            {d.files.length > 0 && (
              <span className="ms-1.5 text-text-muted tabular-nums">{d.files.length}</span>
            )}
          </span>
          <div className="flex items-center gap-1">
            {staged.length > 0 && (
              <Button size="sm" variant="ghost" busy={busy === 'unstageAll'} onClick={() => void unstageAll(staged)}>
                <Icon name="chevronDown" size={13} />
                {t('siteDetail.git.unstageAll')}
              </Button>
            )}
            {unstaged.length > 0 && (
              <Button size="sm" variant="ghost" busy={busy === 'stageAll'} onClick={() => void run('stageAll', 'stageAll', undefined, t('siteDetail.git.stagedAll'))}>
                <Icon name="plus" size={13} />
                {t('siteDetail.git.stageAll')}
              </Button>
            )}
          </div>
        </div>

        {d.files.length === 0 ? (
          <div className="flex items-center gap-2 px-3 py-6 text-sm text-text-muted">
            <Icon name="check" size={15} className="text-success" />
            {t('siteDetail.git.noChanges')}
          </div>
        ) : (
          <div className="p-1.5">
            {staged.length > 0 && (
              <Group label={t('siteDetail.git.staged')} count={staged.length} tone="success">
                {staged.map((f) => (
                  <FileRow key={`s:${f.path}`} f={f} />
                ))}
              </Group>
            )}
            {unstaged.length > 0 && (
              <Group label={t('siteDetail.git.unstaged')} count={unstaged.length}>
                {unstaged.map((f) => (
                  <FileRow key={`u:${f.path}`} f={f} />
                ))}
              </Group>
            )}
          </div>
        )}

        {/* Commit */}
        <div className="border-t border-border/70 p-3">
          <Textarea
            value={message}
            placeholder={t('siteDetail.git.commitPlaceholder')}
            onChange={(e) => setMessage(e.target.value)}
            onKeyDown={(e) => {
              if ((e.metaKey || e.ctrlKey) && e.key === 'Enter') {
                e.preventDefault();
                commit();
              }
            }}
            rows={2}
            className="resize-y"
          />
          <div className="mt-2 flex items-center justify-between gap-3">
            <div className="flex min-w-0 flex-1 items-center gap-2">
              <Button
                variant="ghost"
                size="sm"
                busy={busy === 'ai'}
                disabled={d.files.length === 0}
                onClick={() => void aiMessage()}
                title={t('aiAgent.commitHint')}
              >
                <Icon name="sparkles" size={13} />
                {t('siteDetail.git.ai')}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                disabled={d.files.length === 0}
                onClick={() => setMessage(suggestCommitMessage(d.files))}
                title={t('siteDetail.git.suggestHint')}
              >
                <Icon name="sparkles" size={13} />
                {t('siteDetail.git.suggest')}
              </Button>
              <span className="min-w-0 truncate text-xs text-text-muted">
                {d.files.length === 0
                  ? t('siteDetail.git.nothingToCommit')
                  : t('siteDetail.git.willStageAll', { n: d.files.length })}
              </span>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              <Button
                variant="ghost"
                size="sm"
                busy={busy === 'commit' || busy === 'push'}
                disabled={!message.trim() || d.files.length === 0}
                onClick={() => void commitAndPush()}
              >
                <Icon name="upload" size={13} />
                {t('siteDetail.git.commitPush')}
              </Button>
              <Button variant="primary" size="sm" busy={busy === 'commit'} disabled={!message.trim() || d.files.length === 0} onClick={commit}>
                <Icon name="check" size={13} />
                {t('siteDetail.git.commitAll')}
              </Button>
            </div>
          </div>
        </div>
      </div>

      {/* ── History ──────────────────────────────────────────────────────────── */}
      <div className={PANEL}>
        <div className="border-b border-border/70 px-3 py-2 text-sm font-medium">
          {t('siteDetail.git.history')}
        </div>
        {ov.log.length === 0 ? (
          <p className="px-3 py-4 text-sm text-text-muted">{t('siteDetail.git.noHistory')}</p>
        ) : (
          <ul className="divide-y divide-border/40">
            {ov.log.map((c) => (
              <li key={c.hash} className="flex items-center gap-3 px-3 py-2">
                <button
                  type="button"
                  onClick={() => void copyHash(c.hash)}
                  title={t('siteDetail.git.copyHash')}
                  aria-label={t('siteDetail.git.copyHash')}
                  className={cn(
                    'shrink-0 rounded bg-primary/10 px-1.5 py-0.5 font-mono text-2xs text-primary transition-colors',
                    'hover:bg-primary/20 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
                  )}
                >
                  {c.shortHash}
                </button>
                <span className="min-w-0 flex-1 truncate text-sm" title={c.subject}>
                  {c.subject}
                </span>
                <span className="shrink-0 text-xs text-text-muted">
                  {c.author} · {c.relDate}
                </span>
              </li>
            ))}
          </ul>
        )}
      </div>

      <WorktreeModal
        open={worktreeOpen}
        onClose={() => setWorktreeOpen(false)}
        name={name}
        hostname={hostname}
        branches={worktreeBranchChoices(ov.branches).filter((b) => b !== (d.branch || ov.branches.current))}
      />

      <GoneBranchesModal
        open={cleanupOpen}
        onClose={() => setCleanupOpen(false)}
        site={name}
        rows={goneBranchRows(ov.branches.list)}
        onChanged={refresh}
      />

      {/* ── File diff viewer ─────────────────────────────────────────────────── */}
      <Modal
        open={diff !== null}
        onClose={() => setDiff(null)}
        title={diff ? splitPath(diff.file.path)[1] : ''}
        className="max-w-3xl"
      >
        {diff && (
          <div className="flex flex-col gap-2">
            <div className="truncate font-mono text-xs text-text-muted" title={diff.file.path}>
              {diff.file.path}
              <span className="ms-2 text-2xs text-text-muted">
                {diff.file.staged ? t('siteDetail.git.staged') : t('siteDetail.git.unstaged')}
              </span>
            </div>
            {diff.loading ? (
              <div className="flex items-center gap-2 py-8 text-sm text-text-secondary">
                <Spinner /> {t('siteDetail.loading')}
              </div>
            ) : diff.text.trim() ? (
              <DiffView text={diff.text} />
            ) : (
              <Empty className="py-6">{t('siteDetail.git.noDiff')}</Empty>
            )}

            {/* Act on the file straight from its diff — stage/unstage/discard/ignore. */}
            <div className="flex flex-wrap items-center justify-end gap-2 border-t border-border/70 pt-3">
              {diff.file.staged ? (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => diffAct('unstage', 'unstage', { file: diff.file.path })}
                >
                  <Icon name="chevronDown" size={13} />
                  {t('siteDetail.git.unstage')}
                </Button>
              ) : (
                <>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() =>
                      diffAct(
                        'ignore',
                        'ignore',
                        { file: diff.file.path },
                        t('siteDetail.git.ignored', { file: diff.file.path }),
                      )
                    }
                  >
                    <Icon name="eyeOff" size={13} />
                    {t('siteDetail.git.ignore')}
                  </Button>
                  {diff.file.kind !== 'untracked' && (
                    <Button
                      size="sm"
                      variant="danger"
                      onClick={() => void discard(diff.file.path, true)}
                    >
                      <Icon name="clear" size={13} />
                      {t('siteDetail.git.discard')}
                    </Button>
                  )}
                  <Button
                    size="sm"
                    variant="primary"
                    onClick={() => diffAct('stage', 'stage', { file: diff.file.path })}
                  >
                    <Icon name="plus" size={13} />
                    {t('siteDetail.git.stage')}
                  </Button>
                </>
              )}
            </div>
          </div>
        )}
      </Modal>
      {confirmDialog}
    </div>
  );
}

/**
 * Suggestions for "Branch as subdomain": local branches, plus branches only on
 * origin (the worktree flow tracks `origin/<branch>` when no local one exists).
 */
function worktreeBranchChoices(branches: SiteGitOverview['branches']): string[] {
  const origin = branches.list.filter((b) => !b.local && b.remote === 'origin').map((b) => b.name);
  return [...new Set([...branches.all, ...origin])];
}

/** Render a unified diff with per-line colour (added/removed/hunk/meta). */
function DiffView({ text }: { text: string }) {
  const lineClass = (l: string): string => {
    if (l.startsWith('@@')) return 'text-primary bg-primary/5';
    if (/^(diff |index |new file|deleted file|rename |similarity |--- |\+\+\+ )/.test(l))
      return 'text-text-muted';
    if (l.startsWith('+')) return 'text-success bg-success/10';
    if (l.startsWith('-')) return 'text-danger bg-danger/10';
    return 'text-text-secondary';
  };
  return (
    <div className="max-h-[60vh] overflow-auto rounded-lg border border-border bg-background/60 py-1 font-mono text-xs leading-relaxed">
      {text.replace(/\n$/, '').split('\n').map((l, i) => (
        <div key={i} className={cn('whitespace-pre px-3', lineClass(l))}>
          {l || ' '}
        </div>
      ))}
    </div>
  );
}

/** Compact ↑ahead / ↓behind / in-sync indicators. */
function SyncPills({
  ahead,
  behind,
  clean,
  t,
}: {
  ahead: number;
  behind: number;
  clean: boolean;
  t: (k: string) => string;
}) {
  if (ahead === 0 && behind === 0) {
    return (
      <span className="inline-flex items-center gap-1.5 text-xs text-text-muted">
        <StatusDot size="xs" state={clean ? 'running' : 'paused'} />
        {clean ? t('siteDetail.git.synced') : t('siteDetail.git.localChanges')}
      </span>
    );
  }
  return (
    <span className="inline-flex items-center gap-2 font-mono text-xs tabular-nums">
      {ahead > 0 && (
        <span className="text-success" title={t('siteDetail.git.aheadHint')}>
          ↑{ahead}
        </span>
      )}
      {behind > 0 && (
        <span className="text-warning" title={t('siteDetail.git.behindHint')}>
          ↓{behind}
        </span>
      )}
    </span>
  );
}

function Group({
  label,
  count,
  tone,
  children,
}: {
  label: string;
  count: number;
  tone?: 'success';
  children: React.ReactNode;
}) {
  return (
    <div className="mb-1 last:mb-0">
      <div className="flex items-center gap-1.5 px-2 pt-1.5 pb-0.5">
        <StatusDot size="xs" state={tone === 'success' ? 'running' : 'muted'} />
        <span className="text-xs font-medium text-text-muted">{label}</span>
        <span className="text-xs text-text-muted tabular-nums">{count}</span>
      </div>
      {children}
    </div>
  );
}

/** Light, borderless per-row action — distinct from the heavier toolbar IconButton. */
function RowAction({
  icon,
  label,
  onClick,
  tone,
}: {
  icon: IconName;
  label: string;
  onClick: () => void;
  tone?: 'danger';
}) {
  return (
    <button
      type="button"
      title={label}
      aria-label={label}
      onClick={onClick}
      className={cn(
        'grid size-7 place-items-center rounded transition-colors',
        'hover:bg-surface-raised focus-visible:opacity-100 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
        tone === 'danger' ? 'text-text-muted hover:text-danger' : 'text-text-secondary hover:text-primary',
      )}
    >
      <Icon name={icon} size={13} />
    </button>
  );
}
