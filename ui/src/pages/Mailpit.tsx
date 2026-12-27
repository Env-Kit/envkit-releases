import { memo, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { useNavigate, useSearchParams } from 'react-router-dom';
import { Badge, Button, Callout, Empty, IconButton, NewDot, Panel, PANEL_CLASS, SearchInput } from '@/components/ui/primitives';
import { Tabs, tabPanelProps } from '@/components/ui/Tabs';
import { Icon } from '@/components/Icon';
import { ConfirmModal } from '@/components/ConfirmModal';
import { ServiceLogoTile } from '@/components/ServiceLogo';
import { useAction } from '@/lib/action';
import { useSeenAfterVisit } from '@/lib/seen-feature';
import { mailpitPorts } from '@/lib/mailpit-ports';
import { envkit } from '@/lib/envkit';
import { hasRemoteImages, MAIL_FRAME_SANDBOX, mailFrameHtml, mailLocalHosts, prepareMail } from '@/lib/mail-html';
import { canListMail, mailpitCard } from '@/lib/mailpit-state';
import { bundledById, runtimeStatus, useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';
import { prettifyError } from '@/lib/pretty-error';
import { LoadFailed } from '@/components/ui/LoadFailed';
import { cn } from '@/lib/utils';
import { ConnectCard } from '@/pages/service/ConnectCard';
import type { MailpitList, MailpitMessage, MailpitSummary } from '../../../shared/mailpit-types';

type Tab = 'html' | 'text' | 'headers';

/** Poll the inbox while visible (Mailpit is local; a list call is ~1 ms). */
const POLL_MS = 3000;

function initials(name: string): string {
  const parts = name.replace(/[<>"]/g, '').trim().split(/[\s@._-]+/).filter(Boolean);
  return (parts[0]?.[0] ?? '?').toUpperCase() + (parts[1]?.[0] ?? '').toUpperCase();
}

/** Today → 14:02, this year → 14 Oct, else 14/10/2025. */
function shortDate(iso: string, lang: string): string {
  // In the UI language (like Cron and Logs), not the system locale: an English time inside an
  // Arabic page was reordered ("AM 01:24").
  const d = new Date(iso);
  const now = new Date();
  if (d.toDateString() === now.toDateString()) return d.toLocaleTimeString(lang, { hour: '2-digit', minute: '2-digit' });
  if (d.getFullYear() === now.getFullYear()) return d.toLocaleDateString(lang, { day: 'numeric', month: 'short' });
  return d.toLocaleDateString(lang);
}

function sizeLabel(bytes: number): string {
  return bytes < 1024 ? `${bytes} B` : bytes < 1024 * 1024 ? `${Math.round(bytes / 1024)} KB` : `${(bytes / 1024 / 1024).toFixed(1)} MB`;
}

const addr = (a?: { Name: string; Address: string } | null) => (a ? (a.Name ? `${a.Name} <${a.Address}>` : a.Address) : '');
const addrs = (list?: { Name: string; Address: string }[] | null) => (list ?? []).map(addr).join(', ');

/**
 * The Mailpit inbox, native: a message list (search, unread, attachments) and a
 * reader (HTML in a sandboxed frame, plain text, headers), talking to Mailpit's
 * REST API through main. Polls only while the page is visible.
 */
export function Mailpit() {
  const { t, i18n } = useTranslation();
  const navigate = useNavigate();
  const { runAction, isBusy } = useAction();
  const toast = useToast();
  const { status, refreshLive, config } = useStore();
  const mail = mailpitPorts(config);
  const installed = Boolean(bundledById(status, 'mailpit')?.installed);
  const mailpitRt = runtimeStatus(status, 'mailpit');
  const running = mailpitRt.state === 'running';
  const card = mailpitCard(installed, mailpitRt);

  const [list, setList] = useState<MailpitList | null>(null);
  const [error, setError] = useState(false);
  const [query, setQuery] = useState('');
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [message, setMessage] = useState<MailpitMessage | null>(null);
  const [tab, setTab] = useState<Tab>('html');
  // Messages whose images from the internet the user asked for; forgotten when the page closes.
  const [imagesLoaded, setImagesLoaded] = useState<ReadonlySet<string>>(new Set());
  const [headers, setHeaders] = useState<Record<string, string[]> | null>(null);
  const [headersError, setHeadersError] = useState<string | null>(null);
  const [headersTry, setHeadersTry] = useState(0);
  const [showSetup, setShowSetup] = useState(false);
  const [notify, setNotify] = useState(true);
  const [deleteTarget, setDeleteTarget] = useState<MailpitMessage | null>(null);
  const [confirmDeleteAll, setConfirmDeleteAll] = useState(false);
  const [params, setParams] = useSearchParams();
  const queryRef = useRef(query);
  queryRef.current = query;
  // No list call while Mailpit isn't installed or isn't running: the page shows that state.
  const canListRef = useRef(false);
  canListRef.current = canListMail(card);

  const load = useCallback(async () => {
    if (!canListRef.current) return;
    try {
      setList(await envkit.mailpit.list({ query: queryRef.current, limit: 200 }));
      setError(false);
    } catch {
      setError(true);
    }
  }, []);

  // Poll while visible; refetch right away on query change and on return.
  useEffect(() => {
    if (!running) return;
    void load();
    let timer: number | null = null;
    const start = () => {
      if (timer === null) timer = window.setInterval(() => void load(), POLL_MS);
    };
    const stop = () => {
      if (timer !== null) window.clearInterval(timer);
      timer = null;
    };
    const onVis = () => {
      if (document.hidden) stop();
      else {
        void load();
        start();
      }
    };
    if (!document.hidden) start();
    document.addEventListener('visibilitychange', onVis);
    return () => {
      stop();
      document.removeEventListener('visibilitychange', onVis);
    };
  }, [running, load]);

  // New mail arrives over Mailpit's event socket (via main): refresh at once.
  useEffect(() => envkit.mailpit.onNew(() => void load()), [load]);
  useEffect(() => {
    void envkit.mailpit.getNotify().then(setNotify).catch(() => undefined);
  }, []);
  // ?id= from a clicked notification selects that message.
  const linkedId = params.get('id');
  useEffect(() => {
    if (!linkedId) return;
    setSelectedId(linkedId);
    setParams({}, { replace: true });
  }, [linkedId, setParams]);

  useEffect(() => {
    const id = window.setTimeout(() => void load(), 200);
    return () => window.clearTimeout(id);
  }, [query, load]);

  // Open a message (Mailpit marks it read on fetch).
  useEffect(() => {
    if (!selectedId) {
      setMessage(null);
      return;
    }
    let alive = true;
    setHeaders(null);
    void envkit.mailpit
      .get(selectedId)
      .then((m) => {
        if (!alive) return;
        setMessage(m);
        // Gone from Mailpit since the list was fetched: reload so the stale row
        // drops and the selection moves on.
        if (m) setTab(m.HTML ? 'html' : 'text');
        void load();
      })
      .catch(() => alive && setMessage(null));
    return () => {
      alive = false;
    };
  }, [selectedId, load]);

  useEffect(() => {
    if (tab !== 'headers' || !selectedId || headers) return;
    setHeadersError(null);
    void envkit.mailpit
      .headers(selectedId)
      .then(setHeaders)
      .catch((err) => setHeadersError(prettifyError(err)));
  }, [tab, selectedId, headers, headersTry]);

  const inboxUrl = `http://127.0.0.1:${mail.ui}`;
  // As text, so that a status poll with the same sites changes nothing below.
  const hostNames = mailLocalHosts(config?.general?.tld ?? 'test', status?.sites ?? []).join(' ');
  const localHosts = useMemo(() => hostNames.split(' ').filter(Boolean), [hostNames]);
  const remoteImages = Boolean(message && imagesLoaded.has(message.ID));
  const prepared = useMemo(() => (message?.HTML ? prepareMail(message, inboxUrl) : null), [message, inboxUrl]);
  const mailHtml = useMemo(() => (prepared ? mailFrameHtml(prepared, { remoteImages, localHosts }) : ''), [prepared, remoteImages, localHosts]);
  const imagesHeld = !remoteImages && prepared !== null && hasRemoteImages(prepared, localHosts);
  const imagesFeature = useSeenAfterVisit('feat-mail-remote-images', imagesHeld && tab === 'html');

  const messages = list?.messages ?? [];
  // Keep a selection valid: first message when nothing (or something deleted) is selected.
  useEffect(() => {
    if (!messages.length) {
      if (selectedId) setSelectedId(null);
      return;
    }
    if (!selectedId || !messages.some((m) => m.ID === selectedId)) setSelectedId(messages[0].ID);
  }, [messages, selectedId]);

  const act = (key: string, run: () => Promise<unknown>, done?: string) =>
    runAction({
      key,
      successToast: false,
      run: async () => {
        await run();
        if (done) toast.success(done);
        await load();
      },
    });

  const openExternal = (url: string) =>
    runAction({ key: `mp-open-${url}`, successToast: false, run: () => envkit.shell.openExternal(url) });

  // ---- not installed / stopped / running but not serving (engine `error` state)
  if (card.kind !== 'inbox') {
    const title =
      card.kind === 'not-installed' ? t('mailpit.notInstalledTitle') : card.kind === 'error' ? t('mailpit.errorTitle') : t('mailpit.stoppedTitle');
    const body =
      card.kind === 'not-installed'
        ? t('mailpit.notInstalledBody')
        : card.kind === 'error'
          ? card.message || t('mailpit.stoppedBody')
          : t('mailpit.stoppedBody');
    return (
      <div className="flex h-full items-center justify-center">
        <div className={cn(PANEL_CLASS, 'flex max-w-md flex-col items-center gap-4 p-8 text-center')}>
          <ServiceLogoTile id="mailpit" size={56} />
          <div className="flex flex-col gap-1.5">
            <h2 className="text-base font-semibold text-foreground">{title}</h2>
            <p className={cn('text-sm', card.kind === 'error' ? 'text-danger' : 'text-text-secondary')} role={card.kind === 'error' ? 'alert' : undefined}>
              {body}
            </p>
          </div>
          {card.kind === 'stopped' ? (
            <Button
              variant="primary"
              size="sm"
              busy={isBusy('mp-start')}
              onClick={() =>
                runAction({
                  key: 'mp-start',
                  label: t('serviceDetail.startLabel', { name: 'Mailpit' }),
                  run: async () => {
                    await envkit.service.start('mailpit');
                    await refreshLive();
                  },
                })
              }
            >
              <Icon name="play" size={14} />
              {t('serviceDetail.start')}
            </Button>
          ) : card.kind === 'error' ? (
            <Button variant="primary" size="sm" onClick={() => navigate('/services/mailpit')}>
              <Icon name="server" size={14} />
              {t('mailpit.openServices')}
            </Button>
          ) : (
            <Button variant="primary" size="sm" onClick={() => navigate('/services/mailpit')}>
              <Icon name="download" size={14} />
              {t('mailpit.install')}
            </Button>
          )}
        </div>
      </div>
    );
  }

  return (
    <div className="flex h-full min-h-0 flex-col gap-4">
      {showSetup && (
        <div className={cn(PANEL_CLASS, 'p-4')}>
          <ConnectCard id="mailpit" />
          <p className="mt-3 text-xs text-text-muted">{t('mailpit.setupHint', { port: mail.smtp })}</p>
        </div>
      )}

      {/* Split by the pane's own width, not the window's: at the 900 px minimum
          window the pane is ~600 px, and stacking there left the reader under a
          half-visible list. The list takes ~40% down to 14rem; it only stacks on
          a pane narrower than 32rem. */}
      <div className="@container flex min-h-0 flex-1 flex-col">
        <Panel flush className="grid min-h-0 flex-1 grid-cols-1 @lg:grid-cols-[minmax(14rem,40%)_minmax(0,1fr)] @4xl:grid-cols-[22rem_minmax(0,1fr)]">
          {/* Message list */}
          <div className="flex min-h-0 flex-col border-border/60 @lg:border-e">
            <div className="flex items-center gap-2 border-b border-border/60 px-3 py-2.5">
              <SearchInput
                wrapperClassName="min-w-0 flex-1"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder={t('mailpit.search')}
                aria-label={t('mailpit.search')}
              />
              {/* Both shells raise the OS notice (the new app: desktop/src/os_notice.rs). */}
              <IconButton
                size="sm"
                aria-pressed={notify}
                label={notify ? t('mailpit.notifyOn') : t('mailpit.notifyOff')}
                title={notify ? t('mailpit.notifyOn') : t('mailpit.notifyOff')}
                onClick={() => {
                  const next = !notify;
                  setNotify(next);
                  void envkit.mailpit.setNotify(next);
                  toast.success(next ? t('mailpit.notifyEnabled') : t('mailpit.notifyDisabled'));
                }}
                className={cn(notify && 'text-primary')}
              >
                <Icon name={notify ? 'bell' : 'bellOff'} size={14} />
              </IconButton>
              <IconButton size="sm" label={t('mailpit.setup')} onClick={() => setShowSetup((v) => !v)} className={cn(showSetup && 'text-primary')}>
                <Icon name="settings" size={14} />
              </IconButton>
            </div>
            <div className="flex items-center gap-2 px-3 py-2 text-xs text-text-muted">
              <span className="font-medium text-text-secondary">{t('mailpit.inbox')}</span>
              <span className="tabular-nums">{list?.total ?? 0}</span>
              {(list?.unread ?? 0) > 0 && (
                <Badge tone="accent" count>
                  {t('mailpit.unread', { count: list?.unread ?? 0 })}
                </Badge>
              )}
              <span className="ms-auto flex items-center gap-1">
                <IconButton size="sm" className="size-7" label={t('mailpit.markAllRead')} disabled={!list?.unread} onClick={() => void act('mp-read-all', () => envkit.mailpit.markRead([]))}>
                  <Icon name="check" size={13} />
                </IconButton>
                <IconButton
                  size="sm"
                  tone="danger"
                  className="size-7"
                  label={t('mailpit.deleteAll')}
                  disabled={!messages.length}
                  onClick={() => setConfirmDeleteAll(true)}
                >
                  <Icon name="trash" size={13} />
                </IconButton>
              </span>
            </div>
            <ul className="min-h-0 flex-1 overflow-y-auto px-2 pb-2" aria-label={t('mailpit.inbox')}>
              {messages.map((m) => (
                <MessageRow key={m.ID} m={m} active={m.ID === selectedId} onSelect={setSelectedId} />
              ))}
              {list && messages.length === 0 && (
                <li>
                  <Empty className="rounded-none border-0 py-10">{query ? t('mailpit.noMatch') : t('mailpit.emptyList')}</Empty>
                </li>
              )}
              {error && <li className="px-4 py-3 text-xs text-danger">{t('mailpit.loadFailed')}</li>}
            </ul>
          </div>

          {/* Reader */}
          <div className="flex min-h-0 flex-col bg-background">
            {message ? (
              <>
                <div className="flex flex-col gap-3 border-b border-border/60 px-4 py-4 @3xl:px-5">
                  <div className="flex items-start gap-3">
                    <h2 className="min-w-0 flex-1 text-lg font-semibold tracking-[-0.01em] text-foreground">{message.Subject || t('mailpit.noSubject')}</h2>
                    <div className="flex shrink-0 items-center gap-1">
                      <IconButton size="sm" label={t('mailpit.openInMailpit')} onClick={() => void openExternal(`${inboxUrl}/view/${message.ID}`)}>
                        <Icon name="external" size={14} />
                      </IconButton>
                      <IconButton
                        size="sm"
                        tone="danger"
                        label={t('mailpit.delete')}
                        onClick={() => setDeleteTarget(message)}
                      >
                        <Icon name="trash" size={14} />
                      </IconButton>
                    </div>
                  </div>
                  <div className="flex items-start gap-3">
                    <span className="flex size-9 shrink-0 items-center justify-center rounded-full bg-primary/15 text-xs font-semibold text-primary">
                      {initials(message.From?.Name || message.From?.Address || '?')}
                    </span>
                    <dl className="grid min-w-0 flex-1 grid-cols-[auto_minmax(0,1fr)] gap-x-3 gap-y-0.5 text-xs">
                      <dt className="text-text-muted">{t('mailpit.from')}</dt>
                      <dd dir="ltr" title={addr(message.From)} className="truncate text-start text-foreground">{addr(message.From)}</dd>
                      <dt className="text-text-muted">{t('mailpit.to')}</dt>
                      <dd dir="ltr" title={addrs(message.To)} className="truncate text-start text-text-secondary">{addrs(message.To)}</dd>
                      {addrs(message.Cc) && (
                        <>
                          <dt className="text-text-muted">Cc</dt>
                          <dd dir="ltr" className="truncate text-start text-text-secondary">{addrs(message.Cc)}</dd>
                        </>
                      )}
                    </dl>
                    <span className="shrink-0 text-xs text-text-muted">{new Date(message.Date).toLocaleString(i18n.language)}</span>
                  </div>
                  {(message.Attachments?.length ?? 0) > 0 && (
                    <div className="flex flex-wrap gap-2">
                      {message.Attachments!.map((a) => (
                        <button
                          key={a.PartID}
                          type="button"
                          onClick={() => void openExternal(`${inboxUrl}/api/v1/message/${message.ID}/part/${a.PartID}`)}
                          className="flex items-center gap-2 rounded-lg bg-surface/60 px-2.5 py-1.5 text-xs text-text-secondary ring-1 ring-inset ring-border transition-colors hover:text-foreground"
                        >
                          <Icon name="download" size={12} aria-hidden />
                          <span dir="ltr" className="max-w-48 truncate">{a.FileName}</span>
                          <span className="text-text-muted">{sizeLabel(a.Size)}</span>
                        </button>
                      ))}
                    </div>
                  )}
                  <Tabs
                    idPrefix="mail"
                    size="sm"
                    className="-mb-4 border-b-0"
                    aria-label={message.Subject || t('mailpit.noSubject')}
                    active={tab}
                    onSelect={setTab}
                    tabs={(['html', 'text', 'headers'] as const).map((id) => ({
                      id,
                      label: t(`mailpit.tab.${id}`),
                      disabled: id === 'html' && !message.HTML,
                    }))}
                  />
                </div>
                <div className="min-h-0 flex-1 overflow-hidden" {...tabPanelProps('mail', tab)}>
                  {tab === 'html' && message.HTML ? (
                    // No scripts, forms or top navigation; links open as popups, which main
                    // turns into the user's browser (http/https only) — see lib/mail-html.ts.
                    <div className="flex h-full flex-col">
                      {imagesHeld && (
                        <Callout
                          tone="info"
                          className="items-center rounded-none border-x-0 border-t-0 py-2 text-xs"
                          actions={
                            <Button
                              size="sm"
                              onClick={() => {
                                imagesFeature.markSeen();
                                setImagesLoaded((ids) => new Set(ids).add(message.ID));
                              }}
                            >
                              {t('mailpit.loadImages')}
                              {!imagesFeature.seen && <NewDot title={t('nav.newFeature')} />}
                            </Button>
                          }
                        >
                          {t('mailpit.imagesHeld')}
                        </Callout>
                      )}
                      <iframe title={message.Subject} sandbox={MAIL_FRAME_SANDBOX} srcDoc={mailHtml} className="min-h-0 w-full flex-1 bg-white" />
                    </div>
                  ) : tab === 'headers' ? (
                    <div className="h-full overflow-auto p-5 font-mono text-xs">
                      {headers ? (
                        Object.entries(headers).map(([k, vals]) => (
                          <div key={k} className="grid grid-cols-[minmax(6rem,12rem)_minmax(0,1fr)] gap-3 border-b border-border/40 py-1">
                            <span className="text-text-muted">{k}</span>
                            <span dir="ltr" className="break-all text-text-secondary">{vals.join(', ')}</span>
                          </div>
                        ))
                      ) : headersError ? (
                        <LoadFailed error={headersError} onRetry={() => setHeadersTry((n) => n + 1)} align="start" />
                      ) : (
                        <span className="text-text-muted">{t('common.loading')}</span>
                      )}
                    </div>
                  ) : (
                    <pre dir="auto" className="h-full overflow-auto whitespace-pre-wrap p-5 font-mono text-xs leading-relaxed text-text-secondary">
                      {message.Text || t('mailpit.noText')}
                    </pre>
                  )}
                </div>
              </>
            ) : (
              <EmptyReader onSetup={() => setShowSetup(true)} hasMessages={messages.length > 0} smtpPort={mail.smtp} />
            )}
          </div>
        </Panel>
      </div>

      <ConfirmModal
        open={!!deleteTarget}
        onClose={() => setDeleteTarget(null)}
        onConfirm={() => {
          if (deleteTarget) void act(`mp-del-${deleteTarget.ID}`, () => envkit.mailpit.delete([deleteTarget.ID]), t('mailpit.deleted'));
        }}
        title={t('confirm.mailDeleteTitle')}
        message={t('confirm.mailDeleteBody', { subject: deleteTarget?.Subject || t('mailpit.noSubject') })}
        confirmLabel={t('mailpit.delete')}
      />
      <ConfirmModal
        open={confirmDeleteAll}
        onClose={() => setConfirmDeleteAll(false)}
        onConfirm={() => void act('mp-del-all', () => envkit.mailpit.delete([]), t('mailpit.deletedAll'))}
        title={t('confirm2.mailDeleteAllTitle')}
        message={t('mailpit.deleteAllConfirm')}
        confirmLabel={t('mailpit.deleteAll')}
      />
    </div>
  );
}

const MessageRow = memo(function MessageRow({ m, active, onSelect }: { m: MailpitSummary; active: boolean; onSelect: (id: string) => void }) {
  const from = m.From?.Name || m.From?.Address || '—';
  const lang = useTranslation().i18n.language;
  return (
    <li>
      <button
        type="button"
        onClick={() => onSelect(m.ID)}
        aria-current={active ? 'true' : undefined}
        className={cn(
          'flex w-full min-w-0 flex-col gap-0.5 rounded-lg px-3 py-2.5 text-start transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring/60',
          active ? 'bg-surface shadow-sm' : 'hover:bg-surface/60',
        )}
      >
        <span className="flex min-w-0 items-center gap-2">
          <span aria-hidden className={cn('size-1.5 shrink-0 rounded-full', m.Read ? 'bg-transparent' : 'bg-primary')} />
          <span className={cn('min-w-0 flex-1 truncate text-sm', m.Read ? 'text-text-secondary' : 'font-semibold text-foreground')}>{from}</span>
          {m.Attachments > 0 && <Icon name="paperclip" size={12} className="shrink-0 text-text-muted" aria-hidden />}
          <span className="shrink-0 text-2xs tabular-nums text-text-muted">{shortDate(m.Created, lang)}</span>
        </span>
        <span className={cn('truncate ps-3.5 text-xs', m.Read ? 'text-text-secondary' : 'font-medium text-foreground')}>{m.Subject || '—'}</span>
        <span className="truncate ps-3.5 text-xs text-text-muted">{m.Snippet}</span>
      </button>
    </li>
  );
});

function EmptyReader({ onSetup, hasMessages, smtpPort }: { onSetup: () => void; hasMessages: boolean; smtpPort: number }) {
  const { t } = useTranslation();
  const lines = useMemo(() => [`MAIL_MAILER=smtp`, `MAIL_HOST=127.0.0.1`, `MAIL_PORT=${smtpPort}`], [smtpPort]);
  if (hasMessages) return <div className="flex flex-1 items-center justify-center text-sm text-text-muted">{t('mailpit.pick')}</div>;
  return (
    <div className="flex flex-1 flex-col items-center justify-center gap-4 p-8 text-center">
      <span className="flex size-12 items-center justify-center rounded-xl bg-surface-raised/60 ring-1 ring-inset ring-border">
        <Icon name="mail" size={20} className="text-primary" aria-hidden />
      </span>
      <div className="flex max-w-sm flex-col gap-1.5">
        <h3 className="text-base font-semibold text-foreground">{t('mailpit.emptyTitle')}</h3>
        <p className="text-sm text-text-secondary">{t('mailpit.emptyBody', { port: smtpPort })}</p>
      </div>
      <pre dir="ltr" className="rounded-lg bg-surface/60 px-4 py-3 text-start font-mono text-xs text-text-secondary ring-1 ring-inset ring-border">
        {lines.join('\n')}
      </pre>
      <Button size="sm" variant="ghost" onClick={onSetup}>
        <Icon name="settings" size={14} />
        {t('mailpit.setup')}
      </Button>
    </div>
  );
}
