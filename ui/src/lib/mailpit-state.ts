import type { RuntimeService } from './types';

/** Which card the Mail page shows instead of the inbox, or `inbox` for the inbox itself. */
export type MailpitCard =
  | { kind: 'inbox' }
  | { kind: 'not-installed' }
  | { kind: 'stopped' }
  | { kind: 'error'; message: string };

/**
 * The engine reports Mailpit as `running`, `stopped` or `error` (its process is
 * up, but the inbox port is held by a leftover or foreign process, or nothing
 * listens). The Mail page used to show every non-running state as "Mailpit is
 * stopped" with a Start button, so a successful Start that still ended in
 * `error` looked like it had done nothing (#167). The error state now carries
 * the engine's own message.
 */
export function mailpitCard(installed: boolean, rt: Pick<RuntimeService, 'state' | 'message'>): MailpitCard {
  if (!installed) return { kind: 'not-installed' };
  if (rt.state === 'running') return { kind: 'inbox' };
  if (rt.state === 'error') return { kind: 'error', message: rt.message?.trim() || '' };
  return { kind: 'stopped' };
}

/**
 * Whether the page may ask for the inbox: only when Mailpit is installed and running. The
 * search effect asked on every open, so a machine without Mailpit logged "mailpit is not
 * running; start it first op=mail.list" each time.
 */
export function canListMail(card: MailpitCard): boolean {
  return card.kind === 'inbox';
}
