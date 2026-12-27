import { useEffect, useId, useRef, useState, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import {
  StatusPill,
  Button,
  Callout,
  Field,
  Hint,
  IconButton,
  Input,
  ProgressBar,
  Toggle,
} from '@/components/ui/primitives';
import { Skeleton } from '@/components/ui/Skeleton';
import { Dropdown } from '@/components/ui/Dropdown';
import { CopyButton } from '@/components/ui/CopyButton';
import { Modal } from '@/components/ui/Modal';
import { Icon, type IconName } from '@/components/Icon';
import { LanShareModal } from '@/components/LanShareModal';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { prettifyError } from '@/lib/pretty-error';
import { shareBenefits } from '@/lib/share-benefits';
import { checkSubdomain, shareHostname, suggestSubdomain, SHARE_DOMAIN } from '@shared/share-subdomain';
import {
  SHARE_AUTH_DEFAULT_USER,
  checkSharePassword,
  checkShareUser,
  generateSharePassword,
} from '@shared/share-auth';
import type { ShareAuthRequest, ShareResumeNotice, ShareState } from '@shared/ipc';
import { SHARE_PROVIDER_TRAITS, shareDurationChoices, type ShareProvider, type ShareStartRequest } from '@shared/share-providers';
import { relativeTime } from '@/lib/cron-describe';
import { readLastShareProvider, writeLastShareProvider } from '@/lib/share-provider-pick';
import { createShareActions, type ShareActionDeps, type ShareActions } from '@/lib/share-actions';
import { rememberShared } from '@/lib/share-nudge';
import { BackToPicker, ShareProviderLogo, ShareProviderPicker, providerNameKey } from './SharePicker';
import { OwnDomainStep } from './OwnDomainStep';
import { ShareErrorText } from './ShareErrorText';
import { LiveMail, MailList } from './ShareMail';
import { MAIL_MAX, parseMail, shareError as shareErrorText } from '@/lib/share-mail';
import { ShareLink } from './ShareLink';
import { LiveVisitors, ShareWarnings, ViteNotice, VisitorTools, VisitorsPending, useOpenNames, type BuildFailure } from './ShareVisitors';
import { useShareCheck } from '@/lib/use-share-check';
import { ALLOW_VITE, buildLogEnd, filesReady, needsBuild, refusedCommand, savedAllow, savedExtras, shownWarnings } from '@/lib/share-visitors';

/**
 * One state-driven Share Online card: pick a provider → idle → starting → live
 * → stopping, with an inline error state that keeps the typed subdomain so the
 * user can fix it. The dialog opens on the provider picker (EnvKit Share or a
 * Cloudflare quick tunnel); the chosen provider's own step follows.
 * Share state arrives on the `share:changed` push — never polled, so an open
 * dialog costs no CPU.
 *
 * The engine's start is a single promise with no intermediate phases, so the
 * starting state uses an INDETERMINATE progress bar — honest, not a fake
 * percentage or step list.
 */
type SharePhase =
  | 'idle'
  | 'starting'
  | 'live'
  | 'reconnecting'
  | 'stopping'
  | 'error'
  | 'expired'
  /** The tunnel is gone (a quick tunnel ended, or EnvKit Share gave up restarting). */
  | 'ended';

/** A start; one from the dialog's form carries its ticks, the others keep what the site has saved. */
type CardRequest = ShareStartRequest & { form?: { extra: string[] } };

/** Which view of the idle dialog is showing. */
type DialogStep = 'pick' | 'configure';

const DURATION_KEY = (provider: ShareProvider) => `envkit.share.duration.${provider}`;

/** The last choice for this provider, or its default. */
function readShareDuration(provider: ShareProvider): number {
  try {
    const saved = localStorage.getItem(DURATION_KEY(provider));
    if (saved !== null && shareDurationChoices(provider).includes(Number(saved))) return Number(saved);
  } catch {
    /* a convenience only */
  }
  return SHARE_PROVIDER_TRAITS[provider].defaultDurationHours;
}

function writeShareDuration(provider: ShareProvider, hours: number): void {
  try {
    localStorage.setItem(DURATION_KEY(provider), String(hours));
  } catch {
    /* a convenience only */
  }
}

/** Mirrors the broker's own suggestion rule (suffix pool, ≤63 chars, valid). */
function localSuggestions(value: string, limit = 3): string[] {
  const out: string[] = [];
  for (const suffix of ['-app', '-dev', '-local', '2', '-2', '-live']) {
    if (out.length >= limit) break;
    const candidate = `${value}${suffix}`.slice(0, 63);
    if (checkSubdomain(candidate).ok && !out.includes(candidate)) out.push(candidate);
  }
  return out;
}

/** One label + selectable monospace value + copy button in the "Password protected" box. */
function CredentialRow({
  label,
  value,
  copyLabel,
}: {
  label: string;
  value: string;
  copyLabel: string;
}) {
  const { t } = useTranslation();
  return (
    <div className="flex items-center gap-2">
      <span className="w-24 shrink-0 text-xs text-text-muted">{label}</span>
      <span dir="ltr" className="selectable min-w-0 flex-1 break-all text-start font-mono text-sm text-foreground rtl:text-end">
        {value}
      </span>
      <CopyButton
        size="default"
        value={value}
        label={copyLabel}
        toast={t('siteDetail.share.credentialCopied')}
        failToast={t('sites.copyFailed')}
      />
    </div>
  );
}

const LINKS_NOTE_KEYS = {
  custom: 'siteDetail.share.provider.linksNotRewrittenCustom',
  caddy: 'siteDetail.share.provider.linksNotRewrittenCaddy',
  'nginx-update': 'siteDetail.share.provider.linksNotRewrittenNginx',
} as const;

/** The end of the site's last build output; '' when this engine doesn't list its build log. */
async function buildOutput(name: string): Promise<string> {
  try {
    const id = `site:${name}:build`;
    if (!(await envkit.logs.list()).some((l) => l.id === id)) return '';
    return buildLogEnd((await envkit.logs.tail(id, 200)).lines);
  } catch {
    return '';
  }
}

/** Joined control: input + fixed domain suffix in one bordered row. An address, so left to right in every language. */
export function SubdomainRow({ invalid, children }: { invalid: boolean; children: ReactNode }) {
  return (
    <div dir="ltr" className={'field field-within field-ring flex h-[38px] items-stretch overflow-hidden p-px rounded-md bg-background/60' + (invalid ? ' border-danger/60' : '')}>
      {children}
      <span className="flex shrink-0 items-center border-s border-input bg-surface/60 px-3 font-mono text-xs text-text-muted">.{SHARE_DOMAIN}</span>
    </div>
  );
}

export function ShareCard({
  name,
  iconOnly = false,
  showLan = true,
  openSignal = 0,
  linksNote = null,
  serving,
}: {
  name: string;
  /** Visitors may still get links to the .test address (the engine's shareLinksNote). */
  linksNote?: 'custom' | 'caddy' | 'nginx-update' | null;
  /** Development or Production (dev_server.mode): what visitors get depends on it. */
  serving?: string;
  iconOnly?: boolean;
  /** The LAN-share globe button; a host that offers LAN sharing elsewhere hides it. */
  showLan?: boolean;
  /** Bump to open the share dialog from outside (the site page's share hint). */
  openSignal?: number;
}) {
  const { t, i18n } = useTranslation();
  const toast = useToast();
  const linksNoteKey = linksNote ? LINKS_NOTE_KEYS[linksNote] : null;
  const [open, setOpen] = useState(false);
  const [lanOpen, setLanOpen] = useState(false);
  const [shares, setShares] = useState<ShareState[]>([]);
  const [subdomain, setSubdomain] = useState('');
  const [busy, setBusy] = useState<'start' | 'stop' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [requireAuth, setRequireAuth] = useState(false);
  const [authUser, setAuthUser] = useState(SHARE_AUTH_DEFAULT_USER);
  const [authPassword, setAuthPassword] = useState('');
  const [step, setStep] = useState<DialogStep>('pick');
  const [provider, setProvider] = useState<ShareProvider>(() => readLastShareProvider());
  const inputRef = useRef<HTMLInputElement>(null);
  const passwordId = useId();
  // What visitors may open: the user's ticks, null until they change one (then the saved ones count).
  const [picked, setPicked] = useState<string[] | null>(null);
  const [toolsOpen, setToolsOpen] = useState(false);
  // Who may open it: null until the user changes it (then the saved list counts).
  const [mailOn, setMailOn] = useState<boolean | null>(null);
  const [mailText, setMailText] = useState<string | null>(null);
  /** The start the engine refused because the site's files aren't built (share_needs_build). */
  const [refused, setRefused] = useState<{ request: CardRequest; command: string | null } | null>(null);
  const [building, setBuilding] = useState(false);
  const [buildFailure, setBuildFailure] = useState<BuildFailure | null>(null);
  const [clearing, setClearing] = useState(false);
  const visitorsRef = useRef<HTMLDivElement>(null);

  // One source of truth: the initial read plus every push from the supervisor.
  useEffect(() => {
    let alive = true;
    void envkit.share.state().then((state) => {
      if (alive) setShares(state);
    });
    const off = envkit.share.onChanged((state) => setShares(state));
    return () => {
      alive = false;
      off();
    };
  }, []);

  // A share that did not come back after an update (Rust app; the classic app has none).
  const [resumeNotices, setResumeNotices] = useState<ShareResumeNotice[]>([]);
  const [prefillHost, setPrefillHost] = useState('');
  useEffect(() => {
    let alive = true;
    const read = () => {
      void envkit.share.resumeNotices?.().then((n) => {
        if (alive) setResumeNotices(n);
      });
    };
    read();
    const off = envkit.share.onChanged(read);
    return () => {
      alive = false;
      off();
    };
  }, []);

  // Any public share retires the site page's share hint (lib/share-nudge.ts).
  useEffect(() => {
    if (shares.length > 0) rememberShared();
  }, [shares]);

  // Only this site's share matters here; other sites keep their own tunnels.
  const mine = shares.find((s) => s.site === name) ?? null;
  const liveAuth = mine?.auth ?? null;
  const liveMail = mine?.allowedMail ?? [];
  const resume = mine ? null : (resumeNotices.find((n) => n.site === name) ?? null);
  const resumeText = resume
    ? resume.status === 'retrying'
      ? t('siteDetail.share.provider.resumeRetrying')
      : resume.reconnect
        ? t('siteDetail.share.provider.resumeReconnect')
        : t('siteDetail.share.provider.resumeFailed', { reason: resume.reason })
    : '';

  const phase: SharePhase =
    busy === 'stop'
      ? 'stopping'
      : mine?.status === 'expired'
        ? 'expired'
        : mine?.status === 'stopped'
          ? 'ended'
          : mine
            ? mine.status === 'live'
              ? 'live'
              : mine.status === 'reconnecting'
                ? 'reconnecting'
                : 'starting'
            : busy === 'start'
              ? 'starting'
              : error
                ? 'error'
                : 'idle';
  // Asked when the dialog opens, when the share comes up and after a switch to Production, never polled.
  const running = phase === 'live' || phase === 'reconnecting';
  const look = useShareCheck(name, open || running, [open, running && mine?.startedAt, serving].join());
  const checked = look.check;
  const allow = picked ?? savedAllow(checked);
  const savedMail = checked?.allowedMail ?? [];
  const limited = mailOn ?? savedMail.length > 0;
  const mailTyped = mailText ?? savedMail.join('\n');
  const mail = parseMail(mailTyped);
  const mailValid = !limited || (mail.bad === null && mail.list.length > 0 && mail.list.length <= MAIL_MAX);
  /**
   * The list for a start from the form. Left out, the engine keeps the saved one and refuses a
   * provider that can't check it: so nothing opens to everybody that the dialog didn't say.
   */
  const mailRequest = (to: ShareProvider): string[] | undefined => {
    if (!SHARE_PROVIDER_TRAITS[to].supportsEmailList) return savedMail.length > 0 ? [] : undefined;
    if (mailOn === null && mailText === null) return undefined;
    return limited ? mail.list : [];
  };
  const openNow = useOpenNames(checked, running ? savedAllow(checked) : []);
  // The user may build or save in another window meanwhile.
  const recheckRef = useRef(look.recheck);
  recheckRef.current = look.recheck;
  useEffect(() => {
    if (!open) return;
    const again = () => void recheckRef.current();
    window.addEventListener('focus', again);
    return () => window.removeEventListener('focus', again);
  }, [open]);

  // The modal shows the three-card provider picker (only before a share exists).
  const pickerShown = (phase === 'idle' || phase === 'error') && step === 'pick';

  const check = checkSubdomain(subdomain);
  const previewHost = check.ok ? shareHostname(check.value) : '';
  const taken = error !== null && /already taken|already used/i.test(error);
  const suggestions = taken && check.ok ? localSuggestions(check.value) : [];

  const userCheck = checkShareUser(authUser);
  const passwordCheck = checkSharePassword(authPassword);
  const authValid = !requireAuth || (userCheck.ok && passwordCheck.ok);
  const canStart = check.ok && authValid;

  /** The dialog's protection choice. Share again passes no request: it keeps the stored one. */
  const formAuth = (): ShareAuthRequest =>
    requireAuth ? { enabled: true, user: authUser.trim(), password: authPassword } : { enabled: false };

  // Start / stop sequencing (lib/share-actions.ts): Stop also cancels a start
  // that is still pending, and a cancelled start's late outcome is ignored.
  const [durations, setDurations] = useState<Partial<Record<ShareProvider, number>>>({});
  const durationFor = (p: ShareProvider): number => durations[p] ?? readShareDuration(p);

  /** Bumped by Stop / Cancel, and when the page is left: what waited for a build or a check then starts nothing. */
  const startRun = useRef(0);
  useEffect(
    () => () => {
      startRun.current += 1;
    },
    [],
  );

  /** One start, with the ticks it opens. Nothing is sent before the project was looked at. */
  const startShare = async ({ form, ...request }: CardRequest): Promise<void> => {
    const mine = startRun.current;
    let sent = request;
    if (form && look.supported) {
      const allowedMail = mailRequest(request.provider ?? 'envkit');
      const answer = await look.settled();
      if (startRun.current !== mine) return;
      sent = { ...request, ...(allowedMail && { allowedMail }), allow: [...new Set([...(picked ?? savedAllow(answer)), ...form.extra])] };
    }
    try {
      await envkit.share.start(name, sent);
    } catch (err) {
      if ((err as { code?: string })?.code !== 'share_needs_build') throw err;
      if (startRun.current !== mine) return;
      // Not an error to read but a choice to make: the dialog offers the ways on.
      if (request.provider) setProvider(request.provider);
      if (request.subdomain) setSubdomain(request.subdomain);
      if (request.hostname) setPrefillHost(request.hostname);
      setStep('configure');
      setRefused({ request: { form, ...request }, command: refusedCommand((err as Error).message) });
      setOpen(true);
      void look.recheck();
    }
  };

  const actionDeps = (): ShareActionDeps => ({
    start: startShare,
    stop: async () => {
      const ownHost = mine?.provider === 'own-domain' ? mine.hostname : null;
      await envkit.share.stop(name);
      if (!ownHost) return;
      const { pending } = await envkit.share.ownDomain.status();
      if (pending.some((p) => p.hostname === ownHost)) toast.error(t('siteDetail.share.provider.ownDomainCleanupPending'), { reported: false });
    },
    setBusy,
    setError,
    describeError: (err) => shareErrorText(err, t),
    onStopError: (message) => toast.error(`${t('siteDetail.share.stopping')}: ${message}`),
  });
  const depsRef = useRef(actionDeps);
  depsRef.current = actionDeps;
  const actions = useRef<ShareActions | null>(null);
  actions.current ??= createShareActions(() => depsRef.current());
  const run = (request: CardRequest) => {
    setRefused(null);
    setBuildFailure(null);
    return actions.current!.run({ durationHours: durationFor(request.provider ?? 'envkit'), ...request });
  };

  /** EnvKit Share under `target`.envkit.net. */
  const start = async (target: string, auth: ShareAuthRequest | undefined, form?: CardRequest['form']) => {
    const parsed = checkSubdomain(target);
    if (!parsed.ok || busy) return;
    setSubdomain(parsed.value);
    await run({ provider: 'envkit', subdomain: parsed.value, auth, form });
  };

  /** A Cloudflare quick tunnel: no name, no password — a fresh random link. */
  const startQuick = (form?: CardRequest['form']) => run({ provider: 'cloudflare', form });

  const openRef = useRef(open);
  openRef.current = open;

  const lastBuild = useRef(0);
  /** The site's production build; `share` starts the share after it, unless the user left meanwhile. */
  const build = async (share?: () => void) => {
    if (building) return;
    const mine = startRun.current;
    const run = ++lastBuild.current;
    setBuilding(true);
    setBuildFailure(null);
    let failure: BuildFailure | null = null;
    try {
      await envkit.sitesActions.build(name);
      const after = await look.recheck();
      if (share && after?.vite && after.vite.builtAt === null) failure = { text: t('siteDetail.share.visitors.buildNoFiles'), output: '' };
    } catch (err) {
      failure = { text: prettifyError(err), output: await buildOutput(name) };
      void look.recheck();
    }
    // Also after Stop or Cancel, or the button would stay busy; not while a later build runs.
    if (lastBuild.current === run) setBuilding(false);
    if (startRun.current !== mine) return;
    setBuildFailure(failure);
    if (!failure) share?.();
    else if (!openRef.current) toast.error(t('siteDetail.share.visitors.buildFailed'));
  };

  const openBuildLog = async () => {
    try {
      const { logsDir } = await envkit.settings.paths();
      const sep = logsDir.includes('\\') ? '\\' : '/';
      await envkit.settings.openPath([logsDir, 'sites', name, 'build.log'].join(sep));
    } catch (err) {
      toast.error(prettifyError(err));
    }
  };

  /** Leaves the build choice: a build that runs goes on, but shares nothing. */
  const leaveBuild = () => {
    startRun.current += 1;
    setBuilding(false);
    setRefused(null);
    setBuildFailure(null);
    setOpen(false);
  };

  const clearConfig = async () => {
    setClearing(true);
    try {
      await envkit.site.artisan(name, ['config:clear']);
      await look.recheck();
      toast.success(t('siteDetail.share.visitors.configCleared'));
      // The button that had focus went away with its warning.
      visitorsRef.current?.focus();
    } catch (err) {
      toast.error(`${t('siteDetail.share.visitors.clearConfig')}: ${prettifyError(err)}`);
    } finally {
      setClearing(false);
    }
  };

  // Built meanwhile, or Vite ended: nothing is missing any more, so the start button comes back.
  useEffect(() => {
    if (filesReady(checked)) setRefused(null);
  }, [checked]);
  /** The share ended because Vite was started without built files: the same choice as a refused start. */
  const endedUnbuilt = phase === 'ended' && mine?.errorCode === 'share_needs_build' && !filesReady(checked);
  // The engine's refusal counts more than the last look: that one may be from before Vite started.
  const mustBuild = !!refused || endedUnbuilt || (look.supported && needsBuild(checked, allow));
  const vite = refused || endedUnbuilt
    ? { running: true, builtAt: null, buildCommand: checked?.vite ? checked.vite.buildCommand : (refused?.command ?? refusedCommand(mine?.error ?? '')) }
    : (checked?.vite ?? null);

  /**
   * The end of every provider's form: which build visitors get and the start button, or, without a
   * build, the ways on in its place. `begin` starts the share, `extra` opens more than the ticks.
   */
  const startArea = (canBegin: boolean, begin: (extra?: string[]) => void, button: ReactNode) => (
    <>
      <ViteNotice
        key={refused ? 'refused' : 'checked'}
        vite={vite}
        allowed={!mustBuild && (allow.includes(ALLOW_VITE) || !!checked?.warnings.includes('dev_server'))}
        busy={building}
        canStart={canBegin}
        failure={buildFailure}
        takeFocus={!!refused}
        onBuild={() => void build(mustBuild ? () => begin() : undefined)}
        onDevServer={() => begin([ALLOW_VITE])}
        onCancel={leaveBuild}
        onOpenLog={() => void openBuildLog()}
      />
      {!mustBuild && button}
    </>
  );

  /** Share again after an expiry / an ended tunnel, through the same provider. `extra`: open more than the saved ticks. */
  const shareAgain = (extra?: string[]) => {
    if (busy) return;
    // Land on that provider's own step, so a failure shows its error panel.
    const again = refused?.request.provider ?? mine?.provider ?? provider;
    setProvider(again);
    setStep('configure');
    const opened = extra && { allow: [...savedAllow(checked), ...extra] };
    if (refused) {
      void run({ ...refused.request, ...opened });
      return;
    }
    switch (again) {
      case 'cloudflare':
        void run({ provider: 'cloudflare', ...opened });
        break;
      case 'own-domain':
        if (mine?.hostname) void run({ provider: 'own-domain', hostname: mine.hostname, ...opened });
        break;
      case 'envkit': {
        const wanted = checkSubdomain(mine?.subdomain || subdomain);
        if (!wanted.ok) return;
        setSubdomain(wanted.value);
        void run({ provider: 'envkit', subdomain: wanted.value, ...opened });
        break;
      }
    }
  };

  /** The notice's action: the normal start with the saved settings, or on to the Cloudflare connection. */
  const resumeAction = () => {
    if (!resume) return;
    if (resume.reconnect) {
      // Back to the name the share used, so it isn't typed again after connecting.
      setPrefillHost(resume.request.hostname ?? '');
      openModal();
      setProvider('own-domain');
      setStep('configure');
      return;
    }
    void run(resume.request);
  };
  const dismissResume = () => {
    void envkit.share.resumeDismiss?.(name);
    setResumeNotices((n) => n.filter((x) => x.site !== name));
  };
  const resumePanel = resume && (
    <div className="mb-3 flex flex-col gap-2 rounded-lg border border-border bg-background/60 p-3" aria-live="polite">
      <p className="text-sm text-text-secondary">{resumeText}</p>
      {resume.status === 'failed' && (
        <div className="flex items-center gap-2">
          <Button size="sm" variant="primary" busy={busy === 'start'} onClick={resumeAction}>
            {resume.reconnect ? t('siteDetail.share.provider.resumeConnectAgain') : t('siteDetail.share.provider.resumeStartAgain')}
          </Button>
          <Button size="sm" variant="outline" onClick={dismissResume}>
            {t('siteDetail.share.dismiss')}
          </Button>
        </div>
      )}
    </div>
  );

  const continueWith = () => {
    writeLastShareProvider(provider);
    // Empty after a Stop in this same dialog, when the share was not started from its form.
    if (!subdomain) setSubdomain(suggestSubdomain(name));
    setError(null);
    setStep('configure');
  };

  const durationField = (
    <Field label={t('siteDetail.share.duration.label')}>
      <Dropdown
        value={String(durationFor(provider))}
        onChange={(v) => {
          const hours = Number(v);
          setDurations((d) => ({ ...d, [provider]: hours }));
          writeShareDuration(provider, hours);
        }}
        options={shareDurationChoices(provider).map((hours) => ({
          value: String(hours),
          label: hours === 0 ? t('siteDetail.share.duration.untilStopped') : t(`siteDetail.share.duration.hours${hours}`),
        }))}
      />
    </Field>
  );

  /** Stop the share — or cancel one that is still starting (see lib/share-actions.ts). */
  const stop = () => {
    startRun.current += 1;
    return actions.current!.stop();
  };

  const setProtection = (on: boolean) => {
    setRequireAuth(on);
    if (on && !authPassword) setAuthPassword(generateSharePassword());
  };

  const openModal = () => {
    if (!subdomain) setSubdomain(mine?.subdomain || suggestSubdomain(name));
    setError(null);
    setPicked(null);
    setMailOn(null);
    setMailText(null);
    setToolsOpen(false);
    setRefused(null);
    if (!building) setBuildFailure(null);
    // Always start on the picker, preselecting the last provider used.
    setProvider(readLastShareProvider());
    setStep('pick');
    setOpen(true);
    // The login belongs to the site, so a re-share starts from the stored one.
    void envkit.share.getAuth(name).then((stored) => {
      if (!stored) return;
      setRequireAuth(true);
      setAuthUser(stored.user);
      setAuthPassword(stored.password);
    });
  };

  // Opened from outside (the share hint, which only shows while nothing is shared).
  const openModalRef = useRef(openModal);
  openModalRef.current = openModal;
  // Only a bump after mount opens it: the card is keyed by site, so a remount on another
  // site must not reopen the dialog from the previous site's signal.
  const seenSignal = useRef(openSignal);
  useEffect(() => {
    if (openSignal > seenSignal.current) openModalRef.current();
    seenSignal.current = openSignal;
  }, [openSignal]);

  const statusBadge = mine && mine.status !== 'expired' && (
    <StatusPill state={mine.status === 'live' ? 'running' : 'starting'}>
      {mine.status === 'live'
        ? t('siteDetail.share.live')
        : mine.status === 'reconnecting'
          ? t('siteDetail.share.reconnecting')
          : t('siteDetail.share.starting')}
    </StatusPill>
  );

  const expiredActions = (
    <div className="flex items-center gap-2">
      <Button size="sm" variant="primary" busy={busy === 'start'} onClick={() => shareAgain()}>
        {t('siteDetail.share.shareAgain')}
      </Button>
      <Button size="sm" variant="outline" busy={busy === 'stop'} onClick={() => void stop()}>
        {t('siteDetail.share.dismiss')}
      </Button>
    </div>
  );

  const liveProvider: ShareProvider = mine?.provider ?? 'envkit';
  const quickLive = liveProvider === 'cloudflare';
  const shareError = mine?.error ? shareErrorText(mine.error, t) : '';
  const endedMessage =
    (mine?.errorCode === 'share_needs_build' ? t('siteDetail.share.visitors.stoppedNoFiles') : shareError) || (quickLive ? t('siteDetail.share.provider.cloudflareEndedHint') : t('siteDetail.share.expiredHint'));
  const startingHintKey: Record<ShareProvider, string> = {
    envkit: 'siteDetail.share.startingHint',
    cloudflare: 'siteDetail.share.provider.cloudflareStartingHint',
    'own-domain': 'siteDetail.share.provider.ownDomainStartingHint',
  };

  // The same protection form for every provider that supports a password.
  const passwordFields = (
      <div className="flex flex-col gap-2">
        <Toggle
          label={t('siteDetail.share.requirePassword')}
          checked={requireAuth}
          onChange={setProtection}
        />
        <Hint>{t('siteDetail.share.requirePasswordHint')}</Hint>
        {requireAuth && (
          <div className="flex flex-col gap-3 border-s-2 border-border/60 ps-3">
            <Field label={t('siteDetail.share.usernameLabel')}>
              <Input
                value={authUser}
                spellCheck={false}
                autoComplete="off"
                onChange={(e) => setAuthUser(e.target.value)}
                aria-invalid={!userCheck.ok}
                className={userCheck.ok ? undefined : 'border-danger/60'}
              />
            </Field>
            {!userCheck.ok && (
              <Hint className="text-danger">{t('siteDetail.share.invalidUser')}</Hint>
            )}
            {/* Not a <Field>: its <label> would also swallow the regenerate button's click. */}
            <div className="flex flex-col gap-1.5 text-sm">
              <label htmlFor={passwordId} className="text-text-secondary">
                {t('siteDetail.share.passwordLabel')}
              </label>
              <div className="flex items-center gap-1.5">
                <Input
                  id={passwordId}
                  value={authPassword}
                  spellCheck={false}
                  autoComplete="off"
                  onChange={(e) => setAuthPassword(e.target.value)}
                  aria-invalid={!passwordCheck.ok}
                  className={passwordCheck.ok ? 'font-mono' : 'border-danger/60 font-mono'}
                />
                <IconButton
                  label={t('siteDetail.share.regeneratePassword')}
                  onClick={() => setAuthPassword(generateSharePassword())}
                >
                  <Icon name="refresh" size={14} />
                </IconButton>
              </div>
            </div>
            {!passwordCheck.ok && (
              <Hint className="text-danger">{t('siteDetail.share.invalidPassword')}</Hint>
            )}
          </div>
        )}
      </div>
  );

  // Under the password: who may open the link. Only an engine that answers share.check knows lists.
  const mailFields = look.supported && (
    <MailList
      supported={SHARE_PROVIDER_TRAITS[provider].supportsEmailList}
      saved={savedMail.length > 0}
      on={limited}
      text={mailTyped}
      onToggle={setMailOn}
      onText={setMailText}
    />
  );

  // Then: what the link shows besides the site itself.
  const locked = requireAuth && provider !== 'cloudflare';
  const warnings = shownWarnings(checked?.warnings ?? [], allow, locked);
  const pick = (next: string[]) => {
    setPicked(next);
    if (next.includes(ALLOW_VITE)) setRefused(null);
  };
  const cannotHide = warnings.includes('custom_config') || warnings.includes('project_unreadable');
  const visitors = look.supported && (
    <div ref={visitorsRef} tabIndex={-1} className="flex flex-col gap-3 outline-none">
      {checked ? (
        !cannotHide && (
          <VisitorTools check={checked} allow={allow} locked={locked} onChange={pick} open={toolsOpen} onToggle={() => setToolsOpen((o) => !o)} />
        )
      ) : (
        <VisitorsPending failed={look.failed} onRetry={() => void look.recheck()} />
      )}
      <ShareWarnings ids={warnings} files={checked?.warningFiles} onClearConfig={() => void clearConfig()} clearing={clearing} onRecheck={() => void look.recheck()} />
    </div>
  );

  const benefits: { icon: IconName; text: string }[] = shareBenefits(requireAuth).map((b) => ({
    icon: b.icon,
    text: t(b.key),
  }));

  return (
    <>
      <div className="flex shrink-0 items-center gap-1.5">
        {mine?.status === 'expired' || mine?.status === 'stopped' ? (
          <div className="flex items-center gap-1.5">
            <StatusPill state="error">
              {mine.status === 'expired' ? t('siteDetail.share.expired') : t('siteDetail.share.provider.ended')}
            </StatusPill>
            {mine.hostname && (
              <span dir="ltr" className="max-w-[16rem] truncate font-mono text-xs text-text-muted" title={mine.url}>
                {mine.hostname}
              </span>
            )}
            {expiredActions}
          </div>
        ) : mine ? (
          // Compact live strip for the action bar — the URL is the element.
          <div className="flex items-center gap-1.5">
            {statusBadge}
            <span title={t(providerNameKey(mine.provider))} className="inline-flex">
              <ShareProviderLogo provider={mine.provider} size={14} />
            </span>
            {(liveAuth || liveMail.length > 0) && (
              <span
                role="img"
                aria-label={t(liveAuth ? 'siteDetail.share.protectedTitle' : 'siteDetail.share.mail.toggle')}
                title={t(liveAuth ? 'siteDetail.share.protectedTitle' : 'siteDetail.share.mail.toggle')}
                className="text-success"
              >
                <Icon name="shield" size={14} />
              </span>
            )}
            {mine.hostname && (
              <>
                <button
                  type="button"
                  dir="ltr"
                  onClick={() => void envkit.shell.openExternal(mine.url)}
                  title={mine.url}
                  className="max-w-[16rem] truncate rounded-md border border-success/40 bg-success/5 px-2.5 py-1 font-mono text-xs text-foreground transition-colors hover:border-success/60"
                >
                  {mine.hostname}
                </button>
                <CopyButton
                  value={mine.url}
                  label={t('siteDetail.share.copy')}
                  toast={t('siteDetail.share.copied')}
                  failToast={t('sites.copyFailed')}
                />
              </>
            )}
            <IconButton
              size="sm"
              label={[t('siteDetail.share.details'), ...(openNow.length ? [t('siteDetail.share.visitors.open', { list: openNow.join(', ') })] : [])].join('. ')}
              aria-haspopup="dialog"
              aria-expanded={open}
              onClick={() => setOpen(true)}
            >
              <Icon name={openNow.length ? 'levelWarning' : 'more'} size={14} className={openNow.length ? 'text-warning' : undefined} />
            </IconButton>
            <Button size="sm" variant="danger" busy={busy === 'stop'} onClick={() => void stop()}>
              {t('siteDetail.share.stop')}
            </Button>
            {shareError && (
              <Hint className="max-w-[16rem] truncate text-danger" title={shareError}>
                {shareError}
              </Hint>
            )}
          </div>
        ) : resume ? (
          // A resume after an update that did not work: calm, one action, one way out.
          <div className="flex items-center gap-1.5">
            <Button size="sm" title={resumeText} variant="outline" onClick={openModal}>
              <Icon name="external" />
              {t('siteDetail.shareOnline')}
            </Button>
            <span className="max-w-[16rem] truncate text-xs text-text-muted" title={resumeText}>
              {resumeText}
            </span>
          </div>
        ) : iconOnly ? (
          <IconButton
            size="sm"
            label={t('siteDetail.shareOnline')}
            aria-haspopup="dialog"
            aria-expanded={open}
            busy={phase === 'starting' || building}
            onClick={openModal}
          >
            <Icon name="external" />
          </IconButton>
        ) : (
          <Button
            size="sm"
            title={t('siteDetail.shareTooltip')}
            aria-haspopup="dialog"
            aria-expanded={open}
            busy={phase === 'starting' || building}
            onClick={openModal}
          >
            <Icon name="external" />
            {t('siteDetail.shareOnline')}
          </Button>
        )}
        {showLan && (
          <IconButton size="sm" label={t('lanShare.openFromSite')} onClick={() => setLanOpen(true)}>
            <Icon name="language" />
          </IconButton>
        )}
      </div>

      <LanShareModal open={lanOpen} onClose={() => setLanOpen(false)} siteName={name} />

      {/* Past the form (starting, live, ended) nothing typed can be lost any more. */}
      <Modal
        open={open}
        onClose={() => setOpen(false)}
        title={t('siteDetail.shareOnline')}
        guardChanges={phase === 'idle' || phase === 'error'}
        // The provider picker shows its three cards side by side; every other step reads best narrow.
        className={pickerShown ? 'max-w-3xl' : undefined}
      >
        {(phase === 'idle' || phase === 'error') && resumePanel}
        {phase === 'stopping' ? (
          // ---- Stopping: closing the public connection. ----------------------
          <div className="flex flex-col gap-3" aria-live="polite">
            <StatusPill state="starting" pulse className="self-start">
              {t('siteDetail.share.stopping')}
            </StatusPill>
            <p className="text-sm text-text-secondary">{t('siteDetail.share.stoppingHint')}</p>
            <Skeleton className="h-3 w-full" />
          </div>
        ) : phase === 'expired' || phase === 'ended' ? (
          // ---- Expired (24h ceiling / install unrecognised) or ended (the ----
          // ---- tunnel process is gone — a quick tunnel is never restarted). --
          <div role="alert" className="flex flex-col gap-3 rounded-lg border border-danger/30 bg-danger/5 p-4">
            <div className="flex items-center gap-2">
              <StatusPill state="error">
                {phase === 'expired' ? t('siteDetail.share.expired') : t('siteDetail.share.provider.ended')}
              </StatusPill>
              <ShareProviderLogo provider={liveProvider} size={14} />
              <span className="text-xs text-text-muted">{t(providerNameKey(liveProvider))}</span>
            </div>
            <p className="text-sm text-text-secondary">
              {phase === 'expired' ? t('siteDetail.share.expiredHint') : endedMessage}
            </p>
            {mine?.hostname && (
              <p className="font-mono text-xs text-text-muted" title={mine.url}>
                {mine.hostname}
              </p>
            )}
            {refused || endedUnbuilt ? startArea(true, shareAgain, null) : expiredActions}
          </div>
        ) : phase === 'starting' ? (
          // ---- Starting: single-promise op → honest indeterminate progress. -
          <div className="flex flex-col gap-3" aria-live="polite">
            <StatusPill state="starting" pulse className="self-start">
              {t('siteDetail.share.starting')}
            </StatusPill>
            <p className="text-base font-semibold text-foreground">
              {t('siteDetail.share.startingTitle')}
            </p>
            <p className="text-sm text-text-secondary">
              {t(startingHintKey[mine?.provider ?? provider])}
            </p>
            <ProgressBar indeterminate />
            <div className="flex justify-end">
              <Button size="sm" variant="outline" busy={busy === 'stop'} onClick={() => void stop()}>
                {t('common.cancel')}
              </Button>
            </div>
          </div>
        ) : phase === 'live' || phase === 'reconnecting' ? (
          // ---- Live: the URL is the primary element. -------------------------
          <div className="flex flex-col gap-3 rounded-lg border border-success/30 p-4">
            <div className="flex items-center gap-3">
              <span className="flex size-10 shrink-0 items-center justify-center rounded-full bg-success/15 text-success">
                <Icon name="check" size={20} />
              </span>
              <div className="min-w-0">
                <p className="text-base font-semibold text-foreground">
                  {t('siteDetail.share.onlineTitle')}
                </p>
                <div className="mt-1 flex flex-wrap items-center gap-2">
                  {statusBadge}
                  <span className="inline-flex items-center gap-1.5 text-xs text-text-secondary">
                    <ShareProviderLogo provider={liveProvider} size={14} />
                    {t('siteDetail.share.provider.via', { provider: t(providerNameKey(liveProvider)) })}
                  </span>
                </div>
              </div>
            </div>
            {mine?.url && <ShareLink url={mine.url} locked={liveAuth !== null} />}
            {liveAuth && (
              <div className="flex flex-col gap-2 border-t border-border/60 pt-3">
                <p className="flex items-center gap-1.5 text-xs font-medium text-text-secondary">
                  <Icon name="shield" size={13} />
                  {t('siteDetail.share.protectedTitle')}
                </p>
                <CredentialRow
                  label={t('siteDetail.share.usernameLabel')}
                  value={liveAuth.user}
                  copyLabel={t('siteDetail.share.copyUsername')}
                />
                <CredentialRow
                  label={t('siteDetail.share.passwordLabel')}
                  value={liveAuth.password}
                  copyLabel={t('siteDetail.share.copyPassword')}
                />
              </div>
            )}
            {liveMail.length > 0 && <LiveMail list={liveMail} />}
            {look.supported && (
              <div ref={visitorsRef} tabIndex={-1} className="outline-none">
                <LiveVisitors
                  check={checked}
                  failed={look.failed}
                  extras={savedExtras(checked)}
                  warnings={mine?.warnings ?? []}
                  files={mine?.warningFiles}
                  locked={liveAuth !== null}
                  onRecheck={() => void look.recheck()}
                  onClearConfig={() => void clearConfig()}
                  clearing={clearing}
                />
              </div>
            )}
            {shareError && <Hint className="text-danger">{shareError}</Hint>}
            <Hint>
              {mine?.expiresAt
                ? t('siteDetail.share.duration.stops', { time: relativeTime(mine.expiresAt, i18n.language) })
                : t('siteDetail.share.duration.runsUntilStopped')}
            </Hint>
            {liveProvider === 'own-domain' && <Hint>{t('siteDetail.share.provider.ownDomainLiveNote')}</Hint>}
            {linksNoteKey && <Hint>{t(linksNoteKey)}</Hint>}
            {quickLive && (
              <p className="flex items-start gap-2 text-sm text-text-secondary">
                <Icon name="refresh" size={14} className="mt-0.5 shrink-0 text-text-muted" />
                {t('siteDetail.share.provider.cloudflareChangesNote')}
              </p>
            )}
            <Hint>
              {liveAuth
                ? t('siteDetail.share.protectedWarning')
                : t(liveMail.length > 0 ? 'siteDetail.share.mail.limitedWarning' : 'siteDetail.share.publicWarning')}
            </Hint>
            <div className="flex flex-wrap items-center justify-end gap-2">
              <Button
                size="sm"
                variant="primary"
                onClick={() => mine && void envkit.shell.openExternal(mine.url)}
              >
                <Icon name="external" size={14} />
                {t('siteDetail.share.openSite')}
              </Button>
              <Button size="sm" variant="danger" busy={false} onClick={() => void stop()}>
                {t('siteDetail.share.stopSharing')}
              </Button>
            </div>
          </div>
        ) : step === 'pick' ? (
          // ---- Step 1: which provider carries the link. ---------------------
          <ShareProviderPicker value={provider} onChange={setProvider} onContinue={continueWith} />
        ) : provider === 'own-domain' ? (
          // ---- Step 2 (Your own domain): connect once, then pick a name. ----
          <OwnDomainStep
            siteName={name}
            initialHost={prefillHost}
            error={phase === 'error' ? error : null}
            clearError={() => setError(null)}
            onBack={() => setStep('pick')}
            onStart={(hostname, auth, extra = []) => void run({ provider: 'own-domain', hostname, auth, form: { extra } })}
            passwordFields={
              <>
                {passwordFields}
                {mailFields}
                {visitors}
              </>
            }
            startArea={startArea}
            building={building}
            durationField={durationField}
            requireAuth={requireAuth}
            authValid={authValid}
            formAuth={formAuth}
          />
        ) : provider === 'cloudflare' ? (
          // ---- Step 2 (Cloudflare): a short confirmation, then Start. -------
          <div className="flex flex-col gap-3">
            <BackToPicker onClick={() => setStep('pick')} />
            <div className="flex items-center gap-3">
              <span className="flex size-10 shrink-0 items-center justify-center rounded-lg border border-border bg-background/60">
                <ShareProviderLogo provider="cloudflare" size={22} />
              </span>
              <div className="min-w-0">
                <p className="text-sm font-semibold text-foreground">{t(providerNameKey('cloudflare'))}</p>
                <p dir="ltr" className="truncate text-start rtl:text-right font-mono text-xs text-text-muted">
                  {SHARE_PROVIDER_TRAITS.cloudflare.exampleHost}
                </p>
              </div>
            </div>
            <p className="text-sm text-text-secondary">{t('siteDetail.share.provider.cloudflareDescription')}</p>
            <p className="flex items-start gap-2 text-sm text-text-secondary">
              <Icon name="refresh" size={14} className="mt-0.5 shrink-0 text-text-muted" />
              {t('siteDetail.share.provider.cloudflareChangesNote')}
            </p>
            {/* The password option, shown but unavailable, with the reason. */}
            <div className="flex flex-col gap-1.5 rounded-lg border border-border bg-surface/40 p-3">
              <Toggle label={t('siteDetail.share.requirePassword')} checked={false} onChange={() => {}} disabled />
              <Hint className="text-xs">{t('siteDetail.share.provider.cloudflareNoPasswordReason')}</Hint>
            </div>
            {mailFields}
            {visitors}
            {durationField}
            {startArea(
              mailValid,
              (extra = []) => void startQuick({ extra }),
              phase === 'error' && error ? (
                <Callout tone="danger" role="alert" title={t('siteDetail.share.errorTitle')}>
                  <ShareErrorText text={error} />
                  <div className="flex gap-2">
                    <Button size="sm" variant="primary" busy={busy === 'start'} disabled={building || !mailValid} onClick={() => void startQuick({ extra: [] })}>
                      {t('siteDetail.share.tryAgain')}
                    </Button>
                  </div>
                </Callout>
              ) : (
                <Button variant="primary" className="w-full" busy={busy === 'start'} disabled={building || !mailValid} onClick={() => void startQuick({ extra: [] })}>
                  {t('siteDetail.share.startButton')}
                </Button>
              ),
            )}
            <Hint>{t(limited ? 'siteDetail.share.mail.limitedWarning' : 'siteDetail.share.publicWarning')}</Hint>
          </div>
        ) : (
          // ---- Step 2 (EnvKit Share): one stable form, state-driven. --------
          <div className="flex flex-col gap-3">
            <BackToPicker onClick={() => setStep('pick')} />
            <p className="text-sm text-text-secondary">{t('siteDetail.share.description')}</p>
            <Field label={t('siteDetail.share.subdomainLabel')}>
              <SubdomainRow invalid={(subdomain !== '' && !check.ok) || taken}>
                <Input
                  ref={inputRef}
                  value={subdomain}
                  autoFocus
                  spellCheck={false}
                  onChange={(e) => {
                    setSubdomain(e.target.value);
                    setError(null);
                  }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && canStart && !mustBuild && !building) void start(subdomain, formAuth(), { extra: [] });
                  }}
                  aria-invalid={(subdomain !== '' && !check.ok) || taken}
                  bare
                />
              </SubdomainRow>
            </Field>
            <Hint>
              {subdomain !== '' && !check.ok
                ? t(`siteDetail.share.invalid.${check.reason}`)
                : previewHost
                  ? t('siteDetail.share.preview', { url: `https://${previewHost}` })
                  : t('siteDetail.share.subdomainHint')}
            </Hint>
            {passwordFields}
            {mailFields}
            {visitors}
            {durationField}
            {phase === 'error' && error && !mustBuild && (
              <Callout tone="danger" role="alert" title={t('siteDetail.share.errorTitle')}>
                <ShareErrorText text={error} />
                {suggestions.length > 0 && (
                  <div className="flex flex-wrap items-center gap-1.5">
                    <span className="text-xs text-text-muted">
                      {t('siteDetail.share.trySuggestion')}
                    </span>
                    {suggestions.map((s) => (
                      <button
                        key={s}
                        type="button"
                        onClick={() => {
                          setSubdomain(s);
                          setError(null);
                        }}
                        className="rounded-md border border-border bg-surface/60 px-2 py-0.5 font-mono text-xs text-foreground transition-colors hover:bg-surface"
                      >
                        {s}
                      </button>
                    ))}
                  </div>
                )}
                <div className="flex gap-2">
                  <Button
                    size="sm"
                    onClick={() => {
                      setError(null);
                      inputRef.current?.select();
                      inputRef.current?.focus();
                    }}
                  >
                    {t('siteDetail.share.tryAnother')}
                  </Button>
                  <Button
                    size="sm"
                    variant="primary"
                    disabled={!canStart || building}
                    onClick={() => void start(subdomain, formAuth(), { extra: [] })}
                  >
                    {t('siteDetail.share.tryAgain')}
                  </Button>
                </div>
              </Callout>
            )}
            {startArea(
              canStart,
              (extra = []) => void start(subdomain, formAuth(), { extra }),
              phase !== 'error' && (
                <Button
                  variant="primary"
                  className="w-full"
                  disabled={!canStart || building}
                  onClick={() => void start(subdomain, formAuth(), { extra: [] })}
                >
                  {t('siteDetail.share.startButton')}
                </Button>
              ),
            )}
            <ul className="mt-1 flex flex-col gap-2 border-t border-border/60 pt-3">
              {benefits.map((b) => (
                <li key={b.icon} className="flex items-center gap-2.5 text-xs text-text-secondary">
                  <span className="flex size-6 shrink-0 items-center justify-center rounded-md bg-surface/80 text-text-muted">
                    <Icon name={b.icon} size={13} />
                  </span>
                  {b.text}
                </li>
              ))}
            </ul>
          </div>
        )}
      </Modal>
    </>
  );
}
