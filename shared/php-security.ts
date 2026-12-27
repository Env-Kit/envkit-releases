/**
 * Is an installed PHP version insecure? (#153)
 *
 * From php.net's own data (php-security-data.generated.ts, made by a script):
 * a version is affected by every CVE that php.net fixed in a LATER release of the same
 * branch, and a branch past its security-support end gets no fixes at all any more
 * (so newer vulnerabilities in it are never listed, let alone fixed).
 */
export interface PhpSecurityData {
  generatedAt: string;
  branches: Record<string, { securityEnd?: string; activeEnd?: string; latest?: string }>;
  /** [CVE id, the release that fixed it, a one-line summary from the ChangeLog] */
  cves: Array<[id: string, fixedIn: string, summary: string]>;
}

export interface PhpCve {
  id: string;
  fixedIn: string;
  summary: string;
}

export interface PhpSecurityStatus {
  branch: string;
  /** Past the branch's security-support end. */
  eol: boolean;
  securityEnd?: string;
  /** Newest release php.net has published on this branch. */
  latest?: string;
  /** CVEs fixed after this version on its branch, newest first. */
  cves: PhpCve[];
  insecure: boolean;
  /** Newest catalog version on this branch that is newer than this one. */
  installable?: string;
  /** How many of `cves` that installable version fixes. */
  installableFixes?: number;
  /**
   * Newest INSTALLED version on this branch that is newer than this one, when nothing
   * in the catalog is newer still: the fix is already on disk, there is nothing to install.
   */
  installedFix?: string;
  /** How many of `cves` that installed version fixes. */
  installedFixes?: number;
}

function parts(v: string): number[] | null {
  const m = /^(\d+)\.(\d+)\.(\d+)/.exec(v.trim());
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

function cmp(a: number[], b: number[]): number {
  for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i] - b[i];
  return 0;
}

export function phpSecurity(
  version: string,
  data: PhpSecurityData,
  now: Date = new Date(),
  catalog: readonly string[] = [],
  installed: readonly string[] = [],
): PhpSecurityStatus | null {
  const v = parts(version);
  if (!v) return null;
  const branch = `${v[0]}.${v[1]}`;
  const info = data.branches[branch];
  if (!info) return null;
  const sameBranchLater = (x: string) => {
    const p = parts(x);
    return !!p && p[0] === v[0] && p[1] === v[1] && cmp(p, v) > 0;
  };
  const cves = data.cves
    .filter(([, fixedIn]) => sameBranchLater(fixedIn))
    .map(([id, fixedIn, summary]) => ({ id, fixedIn, summary }))
    .sort((a, b) => cmp(parts(b.fixedIn)!, parts(a.fixedIn)!) || a.id.localeCompare(b.id));
  const eol = !!info.securityEnd && now.getTime() > Date.parse(`${info.securityEnd}T23:59:59Z`);
  let installable: string | undefined;
  for (const c of catalog) {
    if (sameBranchLater(c) && (!installable || cmp(parts(c)!, parts(installable)!) > 0)) installable = c;
  }
  const fixesUpTo = (x: string) => cves.filter((c) => cmp(parts(c.fixedIn)!, parts(x)!) <= 0).length;
  const installableFixes = installable ? fixesUpTo(installable) : undefined;
  let newestInstalled: string | undefined;
  for (const c of installed) {
    if (sameBranchLater(c) && (!newestInstalled || cmp(parts(c)!, parts(newestInstalled)!) > 0)) newestInstalled = c;
  }
  const installedFix =
    newestInstalled && (!installable || cmp(parts(newestInstalled)!, parts(installable)!) >= 0)
      ? newestInstalled
      : undefined;
  return {
    branch,
    eol,
    securityEnd: info.securityEnd,
    latest: info.latest,
    cves,
    insecure: eol || cves.length > 0,
    installable,
    installableFixes,
    installedFix,
    installedFixes: installedFix ? fixesUpTo(installedFix) : undefined,
  };
}
