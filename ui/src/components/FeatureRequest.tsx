import { useEffect, useRef, useState } from 'react';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { Button, Callout, Input, Textarea } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { envkit } from '@/lib/envkit';
import { DiscardChangesPrompt } from '@/components/ui/DiscardChangesPrompt';
import { useBackdropDismiss } from '@/lib/use-backdrop-dismiss';
import { useDialogMotion } from '@/lib/use-dialog-motion';
import { featureIssueUrl, featureRequestOff, TELEMETRY_OFF } from '@/lib/feature-issue-url';
import { useStore } from '@/lib/store';

// Light anti-spam guard, enforced on Send (the button never greys out).
const RATE_LIMIT_MS = 2 * 60 * 1000;
const TITLE_MAX = 140;
const DETAILS_MAX = 1600;

/** The "Request a feature" dialog, opened from the sidebar's Community menu. */
export function FeatureRequestModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const { t } = useTranslation();
  const [title, setTitle] = useState('');
  const [details, setDetails] = useState('');
  const [sending, setSending] = useState(false);
  const [done, setDone] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [limited, setLimited] = useState(false);
  // The engine answered "Telemetry is disabled." to a Send (ENVKIT_NO_TELEMETRY, a test build).
  const [engineSaidOff, setEngineSaidOff] = useState(false);
  const { config } = useStore();
  const telemetryOff = featureRequestOff(config?.general, engineSaidOff);
  const lastSent = useRef(0);
  const titleRef = useRef<HTMLInputElement>(null);

  // A stray click outside must not wipe a half-typed request:
  // once a field changes, a backdrop click is ignored and Escape asks
  // "Discard changes?" first; Cancel always closes.
  const { backdropProps, panelProps, onEscape, confirmingDiscard, keepEditing, discard, markClean } =
    useBackdropDismiss(open, () => {
      if (!sending) close();
    });

  useEffect(() => {
    if (!open) return;
    const focus = window.setTimeout(() => titleRef.current?.focus(), 50);
    const onKey = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !e.defaultPrevented && !sending) onEscape();
    };
    window.addEventListener('keydown', onKey);
    return () => {
      window.clearTimeout(focus);
      window.removeEventListener('keydown', onKey);
    };
  }, [open, sending, onEscape]);

  const close = () => {
    onClose();
    // Reset after the exit animation so a re-open starts fresh.
    window.setTimeout(() => {
      setDone(false);
      setError(null);
      setLimited(false);
      setEngineSaidOff(false);
      setTitle('');
      setDetails('');
    }, 250);
  };

  const submit = async () => {
    if (!title.trim() || sending) return;
    if (Date.now() - lastSent.current < RATE_LIMIT_MS) {
      setLimited(true);
      return;
    }
    setSending(true);
    setError(null);
    try {
      const res = await envkit.feedback.requestFeature({
        title: title.trim(),
        details: details.trim() || undefined,
      });
      if (!res.ok && res.error === TELEMETRY_OFF) {
        setEngineSaidOff(true);
        return;
      }
      if (!res.ok) {
        setError(res.error || t('featureRequest.sendFailed'));
        return;
      }
      lastSent.current = Date.now();
      // Sent: nothing left to lose, so Escape on the thank-you closes at once.
      markClean();
      setDone(true);
      window.setTimeout(close, 1800);
    } catch {
      setError(t('featureRequest.sendFailed'));
    } finally {
      setSending(false);
    }
  };

  // Flat-tint scrim (no backdrop blur) + the shared dialog motion (use-dialog-motion.ts).
  const dialogMotion = useDialogMotion();

  return (
    <AnimatePresence>
      {open && (
        <motion.div
          className="fixed inset-0 z-[var(--z-modal)] flex items-center justify-center p-4 pt-[calc(var(--titlebar-h)+1rem)]"
          {...dialogMotion.overlay}
        >
          <div className="absolute inset-0 bg-scrim" {...backdropProps} aria-hidden />
          <motion.div
            role="dialog"
            aria-modal="true"
            aria-labelledby="feature-request-title"
            {...panelProps}
            className="relative max-h-full w-full max-w-md overflow-y-auto rounded-xl border border-border bg-popover p-6 shadow-2xl outline-none"
            {...dialogMotion.panel}
          >
            <div inert={confirmingDiscard}>
            {done ? (
              <div className="flex flex-col items-center gap-3 py-6 text-center">
                <span className="flex size-12 items-center justify-center rounded-full bg-success/15 text-success ring-1 ring-inset ring-success/25">
                  <Icon name="check" className="size-6" />
                </span>
                <p className="text-base font-semibold text-foreground">{t('featureRequest.thanks')}</p>
                <p className="text-sm text-text-secondary">{t('featureRequest.thanksBody')}</p>
              </div>
            ) : (
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  void submit();
                }}
              >
                <div className="flex items-center gap-3">
                  <span className="flex size-10 shrink-0 items-center justify-center rounded-full bg-primary/15 text-primary ring-1 ring-inset ring-primary/25">
                    <Icon name="sparkles" size={18} />
                  </span>
                  <div className="min-w-0">
                    <h2 id="feature-request-title" className="text-lg font-semibold text-foreground">
                      {t('featureRequest.title')}
                    </h2>
                    <p className="text-sm text-text-secondary">{t('featureRequest.subtitle')}</p>
                  </div>
                </div>

                <label className="mt-5 block text-xs font-medium text-text-secondary" htmlFor="feature-request-what">
                  {t('featureRequest.whatLabel')}
                </label>
                <Input
                  id="feature-request-what"
                  ref={titleRef}
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                  placeholder={t('featureRequest.whatPlaceholder')}
                  maxLength={TITLE_MAX}
                  className="mt-1.5"
                />

                <label className="mt-4 block text-xs font-medium text-text-secondary" htmlFor="feature-request-why">
                  {t('featureRequest.whyLabel')}
                </label>
                <Textarea
                  id="feature-request-why"
                  value={details}
                  onChange={(e) => setDetails(e.target.value)}
                  placeholder={t('featureRequest.whyPlaceholder')}
                  rows={4}
                  maxLength={DETAILS_MAX}
                  className="mt-1.5 resize-none"
                />

                {limited && (
                  <Callout tone="info" className="mt-4">{t('featureRequest.rateLimited')}</Callout>
                )}
                {telemetryOff && (
                  <Callout tone="info" role="status" className="mt-4">
                    <p>{t('featureRequest.offNote')}</p>
                  </Callout>
                )}
                {error && (
                  <Callout tone="danger" role="alert" className="mt-4">{error}</Callout>
                )}

                <div className="mt-5 flex flex-wrap items-center justify-end gap-2">
                  <Button type="button" variant="ghost" onClick={close} disabled={sending}>
                    {t('featureRequest.cancel')}
                  </Button>
                  {/* Usage data off: the request can't be sent from here, so GitHub is the way. */}
                  <Button
                    type="submit"
                    variant={telemetryOff ? 'outline' : 'primary'}
                    busy={sending}
                    disabled={sending || !title.trim() || telemetryOff}
                  >
                    {t('featureRequest.send')}
                  </Button>
                  {telemetryOff && (
                    <Button type="button" variant="primary" onClick={() => void envkit.shell.openExternal(featureIssueUrl(title, details))}>
                      {t('featureRequest.openOnGithub')}
                    </Button>
                  )}
                </div>
              </form>
            )}
            </div>
            <DiscardChangesPrompt open={confirmingDiscard} onKeep={keepEditing} onDiscard={discard} />
          </motion.div>
        </motion.div>
      )}
    </AnimatePresence>
  );
}
