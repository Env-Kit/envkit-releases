import { useEffect, useState } from 'react';
import { AnimatePresence, motion } from 'motion/react';
import { useTranslation } from 'react-i18next';
import { Button, Callout, type CalloutTone } from '@/components/ui/primitives';
import { announcementLink } from '@/lib/announcement-link';
import { Markdown } from '@/components/Markdown';
import { envkit } from '@/lib/envkit';
import { cn } from '@/lib/utils';

type Announcement = {
  id: string;
  title: string;
  body: string;
  /**
   * The same text as Markdown, sent only when the announcement was written in Markdown; `body`
   * then holds a plain-text copy for apps that can't render it.
   */
  bodyMarkdown?: string;
  severity: string;
  /** Optional button (backend sends both only when a link is set). https only. */
  linkUrl?: string;
  linkLabel?: string;
};

const TONE: Record<string, CalloutTone> = {
  info: 'info',
  warning: 'warning',
  critical: 'danger',
};

/**
 * Top-of-window banner for server-side announcements delivered via analytics
 * heartbeats. Shows the newest unseen item; dismiss marks it seen.
 */
export function AnnouncementBanner() {
  const { t } = useTranslation();
  const [list, setList] = useState<Announcement[]>([]);

  useEffect(() => {
    return envkit.announcements.onChange((next) => {
      setList(Array.isArray(next) ? next : []);
    });
  }, []);

  const current = list[0];
  if (!current) return null;

  const dismiss = () => {
    void envkit.announcements.markSeen(current.id);
    setList((prev) => prev.filter((a) => a.id !== current.id));
  };

  const link = announcementLink(current);
  const label = current.linkLabel?.trim() || t('announcement.open');

  return (
    <AnimatePresence>
      <motion.div
        key={current.id}
        role="status"
        aria-live="polite"
        className={cn(
          // The wrapper spans the window but takes no clicks, and starts under the title bar:
          // the window controls and the title-bar menus stay reachable while a banner shows.
          'pointer-events-none fixed inset-x-0 top-[var(--titlebar-h)] z-[var(--z-toast)] flex justify-center px-4 pt-3',
        )}
        initial={{ opacity: 0, y: -12 }}
        animate={{ opacity: 1, y: 0 }}
        exit={{ opacity: 0, y: -8 }}
        transition={{ duration: 0.18 }}
      >
        {/* An opaque base under the Callout's tint: the banner floats over the page. */}
        <div data-announcement className="pointer-events-auto w-full max-w-xl rounded-lg bg-popover shadow-lg">
          <Callout
            tone={TONE[current.severity] ?? 'info'}
            title={current.title}
            onDismiss={dismiss}
            dismissLabel={t('announcement.dismiss')}
            actions={
              link ? (
                <Button size="sm" onClick={() => {
                    void envkit.shell.openExternal(link).catch(() => {});
                    dismiss();
                  }}>
                  {label}
                </Button>
              ) : undefined
            }
          >
            {typeof current.bodyMarkdown === 'string' && current.bodyMarkdown.trim() ? (
              <Markdown text={current.bodyMarkdown} className="ssh-md-compact" />
            ) : (
              <p className="whitespace-pre-wrap leading-relaxed">{current.body}</p>
            )}
          </Callout>
        </div>
      </motion.div>
    </AnimatePresence>
  );
}
