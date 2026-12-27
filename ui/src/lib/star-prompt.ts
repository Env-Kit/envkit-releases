/**
 * When the one-time "Star EnvKit on GitHub" card may show (decided 2026-12). Two moments, one
 * flag: right after a 4–5★ in-app rating, or once the user has a site served by a running web
 * server and has used EnvKit on 3+ different days. Shown once ever (the engine keeps the outcome,
 * envkit-core feedback.rs `StarPrompt`), never over a dialog, the tour or the rating card.
 */
import type { StarPromptSource } from '@shared/analytics-events';
import type { StarPromptOutcome } from '@shared/ipc';
import { MIN_ACTIVE_DAYS } from './feedback-ask';

/** Fire right after a 4–5★ rating went out; the card shows once the rating card has closed. */
export const STAR_PROMPT_AFTER_RATING_EVENT = 'envkit:star-prompt-after-rating';

export interface StarPromptInput {
  /** The engine's outcome: any value means it already showed (null/undefined = never). */
  outcome: StarPromptOutcome | null | undefined;
  /** A 4–5★ rating was sent in this session and the card hasn't shown for it yet. */
  ratedHigh: boolean;
  siteCount: number;
  /** The selected web server is running. */
  webServerRunning: boolean;
  /** Different days EnvKit was used on (feedback.rs touch). */
  activeDays: number;
  /** Something else holds the user's attention (a dialog, the tour, toasts, the rating card). */
  busy: boolean;
}

/** Which trigger shows the card now, or null. */
export function starPromptSource(s: StarPromptInput): StarPromptSource | null {
  if (s.outcome || s.busy) return null;
  if (s.ratedHigh) return 'rating';
  if (s.siteCount > 0 && s.webServerRunning && s.activeDays >= MIN_ACTIVE_DAYS) return 'milestone';
  return null;
}
