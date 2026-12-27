import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { phpSecurity, type PhpSecurityData } from '@shared/php-security';
import { PHP_SECURITY_DATA } from '@shared/php-security-data.generated';

/**
 * Security warning under an installed PHP version (#153): end-of-life branches, and
 * the CVEs php.net fixed in later releases of this version's branch, each linked to
 * its CVE record. Says plainly when the fixed release is not installable in EnvKit yet.
 */
export function PhpSecurityNote({
  version,
  catalog,
  installed = [],
  isDefault = false,
  sites = 0,
  data = PHP_SECURITY_DATA,
  now,
  onUpdate,
  onMoveSites,
  onRemove,
  onMakeDefault,
  busy = false,
}: {
  version: string;
  catalog: readonly string[];
  /** Installed PHP versions: when one of them is the fix, there is nothing to install. */
  installed?: readonly string[];
  /** This version is the default (it also serves every site without its own version). */
  isDefault?: boolean;
  /** Sites pinned to this version. */
  sites?: number;
  data?: PhpSecurityData;
  now?: Date;
  /** One-click update to the installable patch (install, carry settings, move sites). */
  onUpdate?: (to: string) => void;
  /** The fix is installed: move this version's sites to it. */
  onMoveSites?: (to: string) => void;
  /** The fix is installed and no site uses this version: uninstall this version. */
  onRemove?: () => void;
  /** The fix is installed and this version is the default: make the fix the default. */
  onMakeDefault?: (to: string) => void;
  busy?: boolean;
}) {
  const { t } = useTranslation();
  const s = phpSecurity(version, data, now, catalog, installed);
  if (!s || !s.insecure) return null;
  const open = (id: string) => void envkit.shell.openExternal(`https://www.cve.org/CVERecord?id=${id}`);
  return (
    <div role="note" className="flex flex-col gap-1.5 rounded-md bg-warning/5 px-3 py-2 text-sm">
      <div className="flex items-start gap-2 text-warning">
        <Icon name="shield" size={14} className="mt-0.5 shrink-0" aria-hidden />
        <div className="flex min-w-0 flex-col gap-1">
          {s.eol && <p>{t('phpSecurity.eol', { branch: s.branch, date: s.securityEnd })}</p>}
          {s.cves.length > 0 && (
            <p>{t('phpSecurity.cves', { n: s.cves.length, branch: s.branch, latest: s.latest })}</p>
          )}
          {s.cves.length > 0 &&
            (s.installedFix && (s.installedFixes ?? 0) > 0 ? (
              // The fix is already on disk: nothing to install. This version is still
              // installed and still vulnerable, so the note stays; the action is the next step.
              <div className="flex flex-wrap items-center gap-2">
                <p className="text-text-secondary">
                  {t('phpSecurity.installedFix', { version: s.installedFix, fixes: s.installedFixes })}
                </p>
                {isDefault
                  ? onMakeDefault && (
                      <Button size="sm" variant="primary" busy={busy} onClick={() => onMakeDefault(s.installedFix!)}>
                        {t('phpSecurity.makeDefaultButton', { version: s.installedFix })}
                      </Button>
                    )
                  : sites > 0
                    ? onMoveSites && (
                        <Button size="sm" variant="primary" busy={busy} onClick={() => onMoveSites(s.installedFix!)}>
                          {t('phpSecurity.moveButton', { count: sites, version: s.installedFix })}
                        </Button>
                      )
                    : onRemove && (
                        <Button size="sm" variant="outline" busy={busy} onClick={onRemove}>
                          {t('phpSecurity.removeButton', { version })}
                        </Button>
                      )}
              </div>
            ) : s.installable && (s.installableFixes ?? 0) > 0 ? (
              <div className="flex flex-wrap items-center gap-2">
                <p className="text-text-secondary">
                  {t(onUpdate ? 'phpSecurity.updateNewer' : 'phpSecurity.installNewer', {
                    version: s.installable,
                    fixes: s.installableFixes,
                  })}
                </p>
                {onUpdate && (
                  <Button size="sm" variant="primary" busy={busy} onClick={() => onUpdate(s.installable!)}>
                    {t('phpSecurity.updateButton', { version: s.installable })}
                  </Button>
                )}
              </div>
            ) : (
              <p className="text-text-secondary">{t('phpSecurity.notOffered', { version: s.latest })}</p>
            ))}
          {s.eol && <p className="text-text-secondary">{t('phpSecurity.eolAdvice')}</p>}
        </div>
      </div>
      {s.cves.length > 0 && (
        <details className="ms-6">
          <summary className="cursor-pointer rounded-sm text-xs text-text-secondary select-none focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60">
            {t('phpSecurity.showCves', { n: s.cves.length })}
          </summary>
          <ul className="mt-1.5 flex max-h-56 flex-col gap-1 overflow-y-auto pe-1">
            {s.cves.map((c) => (
              <li key={`${c.id}@${c.fixedIn}`} className="flex min-w-0 items-baseline gap-2 text-xs">
                <Button variant="link" size="sm" dir="ltr" className="font-mono" onClick={() => open(c.id)}>
                  {c.id}
                </Button>
                <span className="min-w-0 flex-1 truncate text-text-secondary" title={c.summary}>
                  {c.summary}
                </span>
                <span dir="ltr" className="shrink-0 text-text-muted">
                  {t('phpSecurity.fixedIn', { version: c.fixedIn })}
                </span>
              </li>
            ))}
          </ul>
          <p className="mt-1.5 text-xs text-text-muted">{t('phpSecurity.source', { date: data.generatedAt })}</p>
        </details>
      )}
    </div>
  );
}

/** Short suffix for a version option: "end of life" / "N CVEs", or ''. */
export function phpSecuritySuffix(
  version: string,
  t: (k: string, o?: Record<string, unknown>) => string,
  data: PhpSecurityData = PHP_SECURITY_DATA,
  now?: Date,
): string {
  const s = phpSecurity(version, data, now);
  if (!s || !s.insecure) return '';
  return ` · ${s.eol ? t('phpSecurity.optionEol') : t('phpSecurity.optionCves', { n: s.cves.length })}`;
}
