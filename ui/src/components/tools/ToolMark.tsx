import { siComposer, siGit, siGithub, siLaragon, siLaravel, siStatamic, siWordpress, siXampp, type SimpleIcon } from 'simple-icons';
import { Icon, type IconName } from '@/components/Icon';
import { ServiceLogo } from '@/components/ServiceLogo';
import { NodeTile } from '@/components/dashboard/NodeTile';

/** What a Tools entry shows as its mark: a brand logo where one exists, else a line icon. */
export type ToolMarkId =
  | 'composer'
  | 'pie'
  | 'git'
  | 'gh'
  | 'laravel'
  | 'statamic'
  | 'wordpress'
  | 'globalTools'
  | 'herd'
  | 'laragon'
  | 'xampp'
  | 'wamp'
  | 'sharing'
  | 'terminal'
  | 'portable'
  | 'environment';

const BRAND: Partial<Record<ToolMarkId, SimpleIcon>> = {
  composer: siComposer,
  git: siGit,
  gh: siGithub,
  laravel: siLaravel,
  statamic: siStatamic,
  wordpress: siWordpress,
  herd: siLaravel,
  laragon: siLaragon,
  xampp: siXampp,
};

const SERVICE_MARK: Partial<Record<ToolMarkId, { id: string; hue: string }>> = {
  pie: { id: 'php', hue: '#777bb4' },
  sharing: { id: 'cloudflare', hue: '#f38020' },
};

const LINE_ICON: Partial<Record<ToolMarkId, IconName>> = {
  terminal: 'terminal',
  portable: 'download',
  environment: 'navServices',
  globalTools: 'box',
  // simple-icons has no WampServer mark; a neutral line icon, never a lookalike.
  wamp: 'server',
};

/** Near-black marks (GitHub) follow the text colour so they read on dark surfaces. */
const isInk = (hex: string) => parseInt(hex.slice(0, 2), 16) + parseInt(hex.slice(2, 4), 16) + parseInt(hex.slice(4, 6), 16) < 120;

export function ToolMark({ id, size = 18 }: { id: ToolMarkId; size?: number }) {
  const brand = BRAND[id];
  if (brand) {
    return (
      <svg
        role="img"
        viewBox="0 0 24 24"
        width={size}
        height={size}
        // Composer's brown sinks into the dark surfaces; lift it there only.
        className={id === 'composer' ? 'shrink-0 dark:brightness-[1.7]' : 'shrink-0'}
        aria-label={brand.title}
      >
        <path d={brand.path} fill={isInk(brand.hex) ? 'currentColor' : `#${brand.hex}`} />
      </svg>
    );
  }
  const svc = SERVICE_MARK[id];
  if (svc) return <ServiceLogo id={svc.id} size={size} />;
  return <Icon name={LINE_ICON[id] ?? 'tools'} size={size} className="shrink-0 text-text-secondary" aria-hidden />;
}

/** The mark on a brand-tinted tile (panel headers, tool rows). */
export function ToolTile({ id, size = 40 }: { id: ToolMarkId; size?: number }) {
  const brand = BRAND[id];
  const hue = brand && !isInk(brand.hex) ? `#${brand.hex}` : SERVICE_MARK[id]?.hue;
  return (
    <NodeTile hue={hue} size={size}>
      <ToolMark id={id} size={Math.round(size * 0.55)} />
    </NodeTile>
  );
}
