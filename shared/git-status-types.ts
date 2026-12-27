export interface SiteGitStatus {
  isRepo: boolean;
  /** Branch name, or '' when detached/unknown. */
  branch?: string;
  detached?: boolean;
  /** origin remote URL (any host), when configured. */
  remoteUrl?: string;
  /** Parsed GitHub repo when origin points at github.com, else null. */
  github?: { owner: string; repo: string; url: string } | null;
  /** Local vs origin/<branch>: equal shas = synced; differ = out-of-sync. */
  sync?: 'synced' | 'out-of-sync' | 'no-upstream';
  localSha?: string;
  upstreamSha?: string;
}
