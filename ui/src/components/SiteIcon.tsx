import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { FrameworkLogo } from '@/components/FrameworkLogo';
import { envkit } from '@/lib/envkit';
import { siteLogoId, siteStackLabel } from '@/lib/framework';
import type { Site } from '@/lib/types';
import { cn } from '@/lib/utils';

type IconSite = Pick<Site, 'name' | 'root' | 'framework' | 'stack' | 'nodeStack'>;

interface Entry {
  root: string;
  /** undefined while the first call runs; null when the site has no icon (or it failed to load). */
  src: string | null | undefined;
  pending: Promise<string | null>;
}

/**
 * One `site.icon` call per site per session, shared by every surface that shows the site (the
 * 4 s status tick re-renders them all). A changed root asks again.
 */
const cache = new Map<string, Entry>();

function load(site: IconSite): Entry {
  const hit = cache.get(site.name);
  if (hit && hit.root === site.root) return hit;
  const call = envkit.site?.icon;
  const entry: Entry = { root: site.root, src: undefined, pending: Promise.resolve(null) };
  entry.pending =
    typeof call === 'function'
      ? call(site.name)
          .then((r) => r?.src ?? null)
          .catch(() => null)
      : Promise.resolve(null);
  void entry.pending.then((src) => {
    if (cache.get(site.name) === entry) entry.src = src;
  });
  cache.set(site.name, entry);
  return entry;
}

function useSiteIconSrc(site: IconSite): string | null {
  const key = `${site.name}\u0000${site.root}`;
  const entry = load(site);
  const [state, setState] = useState<{ key: string; src: string | null }>({ key, src: entry.src ?? null });
  useEffect(() => {
    let live = true;
    const e = load(site);
    if (e.src !== undefined) setState({ key, src: e.src });
    else void e.pending.then((s) => live && setState({ key, src: s }));
    return () => {
      live = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- a site is the same icon until its name or root changes
  }, [key]);
  // Another site in the same slot never shows the previous one's icon while its own loads.
  if (entry.src !== undefined) return entry.src;
  return state.key === key ? state.src : null;
}

/**
 * A site's own icon: its favicon, else its GitHub owner's avatar, with the framework logo as a
 * corner badge; without either, exactly the framework logo. The image is always a data URL
 * from the engine (an SVG stays an <img>, never inlined).
 */
export function SiteIcon({ site, size = 24, title, className }: { site: IconSite; size?: number; title?: string; className?: string }) {
  const { t } = useTranslation();
  const src = useSiteIconSrc(site);
  const [broken, setBroken] = useState<string | null>(null);
  const label = title ?? siteStackLabel(site, t);
  const logoId = siteLogoId(site);
  if (!src || broken === src) return <FrameworkLogo id={logoId} size={size} title={label} className={className} />;
  const badge = Math.max(8, Math.round(size * 0.45));
  const offset = -Math.round(badge * 0.3);
  return (
    <span className={cn('relative inline-flex shrink-0', className)} style={{ width: size, height: size }} data-site-icon="image">
      <img
        src={src}
        width={size}
        height={size}
        alt=""
        draggable={false}
        className="size-full rounded-[22%] object-contain ring-1 ring-border"
        onError={() => {
          // A file the webview can't draw: the logo, for every surface showing this site.
          const e = cache.get(site.name);
          if (e && e.src === src) e.src = null;
          setBroken(src);
        }}
      />
      <span
        className="absolute flex items-center justify-center rounded-full bg-surface ring-[1.5px] ring-surface"
        style={{ width: badge + 2, height: badge + 2, bottom: offset, insetInlineEnd: offset }}
        data-site-icon-badge=""
      >
        <FrameworkLogo id={logoId} size={badge} title={label} />
      </span>
    </span>
  );
}
