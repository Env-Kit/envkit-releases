import type { UpdateErrorReason, UpdateStatus } from '@shared/ipc';

/**
 * The explanation + next step for each classified update failure
 * (main/update-failure.ts). 'signature' keeps its own dialog copy
 * (update.manualBody) and 'unknown' shows the raw message, so neither is here.
 * Typed as a full Record so a new reason fails `tsc` until it has copy.
 */
export const UPDATE_REASON_KEYS: Record<Exclude<UpdateErrorReason, 'signature' | 'unknown'>, string> = {
  'verify-failed': 'update.reasons.verifyFailed',
  'install-blocked': 'update.reasons.installBlocked',
  checksum: 'update.reasons.checksum',
  network: 'update.reasons.network',
  'rate-limit': 'update.reasons.rateLimit',
  'feed-missing': 'update.reasons.feedMissing',
  'read-only-volume': 'update.reasons.readOnlyVolume',
  'file-locked': 'updateLocked.reason',
};

export interface UpdateErrorText {
  /** What happened and what to do next. */
  text: string;
  /** The raw updater message, shown muted under the explanation (absent when it IS the text). */
  detail?: string;
}

/** Turn an `error` status into the text every update surface shows. */
export function updateErrorText(
  status: Extract<UpdateStatus, { state: 'error' }>,
  t: (key: string) => string,
): UpdateErrorText {
  // The new app's engine is not connected (the bridge's check): say so, not the raw RPC error.
  if (status.engineDown === true) return { text: t('update.reasons.engineDown') };
  const reason = status.reason ?? 'unknown';
  if (reason === 'signature') return { text: t('update.manualBody') };
  if (reason === 'unknown') return { text: status.message };
  return { text: t(UPDATE_REASON_KEYS[reason]), detail: status.message || undefined };
}
