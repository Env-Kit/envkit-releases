/**
 * The WordPress setup step shared by the "New WordPress site" and "From
 * blueprint…" dialogs: when to offer the admin fields, how to read them, and
 * which toast reports how far the install got.
 */
import type { Blueprint } from '../../../shared/blueprints';
import type { WordPressCreateResult } from '../../../shared/wordpress';

/**
 * Offer "Finish the setup for me" only for a WordPress blueprint that creates a
 * database and whose zip is KNOWN to ship no db/*.sql dump. An unknown or
 * failed inspect hides the fields — the engine then reports the wizard URL.
 */
export function offersWordPressSetup(
  bp: Pick<Blueprint, 'kind' | 'createDatabase'> | undefined,
  inspect: { hasSqlDump: boolean } | null | undefined,
): boolean {
  return !!bp && bp.kind === 'wordpress' && bp.createDatabase && inspect?.hasSqlDump === false;
}

/** The four admin fields of the setup form (same input names in both dialogs). */
export function readWordPressAdminForm(data: FormData): {
  title: string;
  user: string;
  password: string;
  email: string;
} {
  return {
    title: String(data.get('title') ?? '').trim(),
    user: String(data.get('adminUser') ?? '').trim(),
    // A password is taken verbatim — leading/trailing spaces are the user's choice.
    password: String(data.get('adminPassword') ?? ''),
    email: String(data.get('adminEmail') ?? '').trim(),
  };
}

/** The toast for a WordPress install outcome: tone, locale key and the URL to show. */
export function wordPressOutcomeToast(
  wp: Pick<WordPressCreateResult, 'outcome' | 'adminUrl' | 'installUrl'>,
): { tone: 'success' | 'error'; key: string; url: string } {
  switch (wp.outcome) {
    case 'installed':
      return { tone: 'success', key: 'sites.wpReady', url: wp.adminUrl };
    case 'already-installed':
      return { tone: 'success', key: 'sites.wpAlready', url: wp.adminUrl };
    case 'install-failed':
      return { tone: 'error', key: 'sites.wpInstallFailedHint', url: wp.installUrl };
    default:
      return { tone: 'success', key: 'sites.wpWizard', url: wp.installUrl };
  }
}
