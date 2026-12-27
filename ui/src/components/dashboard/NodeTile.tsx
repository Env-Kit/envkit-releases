import type { CSSProperties, ReactNode } from 'react';
import { cn } from '@/lib/utils';

/** Brand colour per service/runtime id, for the tile's faint glow. */
const HUES: Record<string, string> = {
  nginx: '#009639',
  apache: '#d22128',
  caddy: '#1f88c0',
  frankenphp: '#7a5af8',
  php: '#777bb4',
  mysql: '#4479A1',
  mariadb: '#003545',
  postgres: '#4169e1',
  redis: '#ff4438',
  memcached: '#64748b',
  mailpit: '#e2504c',
  mongodb: '#47a248',
  meilisearch: '#ff5caa',
  minio: '#c72e49',
  mercure: '#2ab3d7',
  valkey: '#6983ff',
  typesense: '#1035bc',
  rustfs: '#0196d0',
  silo: '#0f9b8e',
  opensearch: '#005eb8',
  rabbitmq: '#ff6600',
  java: '#ed8b00',
  tomcat: '#f8dc75',
  nodejs: '#5fa04e',
  python: '#3776ab',
  bun: '#f9b4c4',
  go: '#00add8',
  deno: '#94a3b8',
  rust: '#ce422b',
};

/**
 * A brand-tinted tile: the mark on a raised square with a faint glow of its own
 * colour. Shared by the routing board's lanes and the services panel.
 */
export function NodeTile({
  id,
  hue: hueOverride,
  size = 40,
  glow = true,
  children,
}: {
  id?: string;
  /** Brand colour when the id isn't in the table (any #rrggbb). */
  hue?: string;
  size?: number;
  /** The brand colour lit from below. */
  glow?: boolean;
  children: ReactNode;
}) {
  const hue = hueOverride ?? (id ? HUES[id] : undefined);
  const style: CSSProperties = { width: size, height: size, borderRadius: Math.round(size * 0.28) };
  if (hue) (style as Record<string, string | number>)['--hue'] = hue;
  return (
    <span
      className={cn(
        'relative isolate flex shrink-0 items-center justify-center overflow-hidden',
        'bg-gradient-to-b from-surface to-surface-raised/70 ring-1 ring-inset ring-border',
        'shadow-[inset_0_1px_0_rgb(255_255_255/0.9)] dark:from-surface-raised dark:to-surface dark:shadow-[inset_0_1px_0_rgb(255_255_255/0.06)]',
        glow &&
          hue &&
          'before:absolute before:inset-0 before:-z-10 before:bg-[radial-gradient(circle_at_50%_75%,color-mix(in_srgb,var(--hue)_22%,transparent),transparent_70%)]',
      )}
      style={style}
    >
      {children}
    </span>
  );
}
