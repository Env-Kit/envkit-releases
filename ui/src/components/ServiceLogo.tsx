import type { CSSProperties, ReactNode } from 'react';
import {
  siAdminer,
  siApachetomcat,
  siBackblaze,
  siDigitalocean,
  siMariadb,
  siMinio,
  siMysql,
  siOpenjdk,
  siOpensearch,
  siRabbitmq,
  siRust,
  siRustfs,
  siSqlite,
  siWasabi,
} from 'simple-icons';
import type { SimpleIcon } from 'simple-icons';
import { cn } from '@/lib/utils';
import { Icon, type IconName } from '@/components/Icon';
import apacheLogo from '@/assets/service-logos/apache.svg';
import awsLogo from '@/assets/service-logos/aws.svg';
import awsDarkLogo from '@/assets/service-logos/aws-dark.svg';
import googleCloudLogo from '@/assets/service-logos/google-cloud.svg';
import bunLogo from '@/assets/service-logos/bun.svg';
import caddyLogo from '@/assets/service-logos/caddy.svg';
import cloudflareLogo from '@/assets/service-logos/cloudflare.svg';
import denoLogo from '@/assets/service-logos/deno.svg';
import frankenphpLogo from '@/assets/service-logos/frankenphp.svg';
import goLogo from '@/assets/service-logos/go.svg';
import meilisearchLogo from '@/assets/service-logos/meilisearch.svg';
import memcachedLogo from '@/assets/service-logos/memcached.svg';
import mercureLogo from '@/assets/service-logos/mercure.svg';
import mongodbLogo from '@/assets/service-logos/mongodb.svg';
import nginxLogo from '@/assets/service-logos/nginx.svg';
import nodejsLogo from '@/assets/service-logos/nodejs.svg';
import pgadminLogo from '@/assets/service-logos/pgadmin.png';
import phpLogo from '@/assets/service-logos/php.svg';
import phpmyadminLogo from '@/assets/service-logos/phpmyadmin.svg';
import postgresqlLogo from '@/assets/service-logos/postgresql.svg';
import pythonLogo from '@/assets/service-logos/python.svg';
import redisLogo from '@/assets/service-logos/redis.svg';

type ServiceLogoId =
  | 'nginx'
  | 'apache'
  | 'caddy'
  | 'frankenphp'
  | 'php'
  | 'mysql'
  | 'mysql-oracle'
  | 'postgres'
  | 'nodejs'
  | 'go'
  | 'bun'
  | 'deno'
  | 'rust'
  | 'redis'
  | 'memcached'
  | 'adminer'
  | 'phpmyadmin'
  | 'mailpit'
  | 'mongodb'
  | 'python'
  | 'pgadmin'
  | 'mongo'
  | 'meilisearch'
  | 'minio'
  | 'mercure'
  | 'valkey'
  | 'typesense'
  | 'rustfs'
  | 'silo'
  | 'opensearch'
  | 'rabbitmq'
  | 'java'
  | 'tomcat'
  | 'ftp'
  // Not a service: SQLite, a database file (the Laravel (Rust) database picker).
  | 'sqlite'
  // Not services: S3 storage providers (Files → S3 connection).
  | 'aws'
  | 'google-cloud'
  | 'digitalocean'
  | 'backblaze'
  | 'wasabi'
  // Not a service: the Cloudflare quick-tunnel share provider (Share dialog), and Cloudflare R2.
  | 'cloudflare';

/**
 * Official full-colour marks (bundled files, see assets/service-logos/SOURCES.md),
 * rendered as <img> so the artwork stays exactly as published. `hue` is the
 * brand's own colour, used only as the faint glow inside {@link ServiceLogoTile}.
 * `darkSrc` / `className` fix marks that disappear on one theme's surface;
 * `scale` evens out marks whose artwork is wide or thin (optical size).
 */
type ImageLogo = { src: string; title: string; hue: string; darkSrc?: string; className?: string; scale?: number };

const IMAGE_LOGOS: Partial<Record<ServiceLogoId, ImageLogo>> = {
  nginx: { src: nginxLogo, title: 'nginx', hue: '#009639' },
  apache: { src: apacheLogo, title: 'Apache HTTP Server', hue: '#d22128', scale: 1.2 },
  caddy: { src: caddyLogo, title: 'Caddy', hue: '#22b638' },
  frankenphp: { src: frankenphpLogo, title: 'FrankenPHP', hue: '#b3d133' },
  php: { src: phpLogo, title: 'PHP', hue: '#777bb3', scale: 1.2 },
  postgres: { src: postgresqlLogo, title: 'PostgreSQL', hue: '#336791' },
  nodejs: { src: nodejsLogo, title: 'Node.js', hue: '#5fa04e' },
  go: { src: goLogo, title: 'Go', hue: '#00add8', scale: 1.2 },
  bun: { src: bunLogo, title: 'Bun', hue: '#f9f1e1' },
  // Deno's mark is black-on-white; inverted it is Deno's own dark-mode mark.
  deno: { src: denoLogo, title: 'Deno', hue: '#70ffaf', className: 'dark:invert' },
  redis: { src: redisLogo, title: 'Redis', hue: '#dc382d' },
  memcached: { src: memcachedLogo, title: 'Memcached', hue: '#26a69a' },
  // Light-grey sails: darken them on light surfaces.
  phpmyadmin: { src: phpmyadminLogo, title: 'phpMyAdmin', hue: '#f89c0e', className: 'brightness-[.72] dark:brightness-100' },
  mongodb: { src: mongodbLogo, title: 'MongoDB', hue: '#47a248' },
  mongo: { src: mongodbLogo, title: 'MongoDB', hue: '#47a248' },
  python: { src: pythonLogo, title: 'Python', hue: '#3776ab' },
  // Navy line-art elephant (raster only upstream): lift it on dark surfaces.
  pgadmin: { src: pgadminLogo, title: 'pgAdmin', hue: '#336791', className: 'dark:brightness-[1.9]' },
  meilisearch: { src: meilisearchLogo, title: 'Meilisearch', hue: '#ff5caa' },
  mercure: { src: mercureLogo, title: 'Mercure', hue: '#2ab3d7' },
  // The letters are navy: AWS's own white-letter version on dark surfaces.
  aws: { src: awsLogo, darkSrc: awsDarkLogo, title: 'Amazon Web Services', hue: '#ff9900', scale: 1.15 },
  'google-cloud': { src: googleCloudLogo, title: 'Google Cloud', hue: '#4285f4' },
  cloudflare: { src: cloudflareLogo, title: 'Cloudflare', hue: '#f38020' },
};

/**
 * Single-colour marks where simple-icons' glyph IS the official logo.
 * `fill` overrides the icon hex. `darkFill` is a lighter tint for marks whose
 * brand colour disappears on dark surfaces (same split as an image `darkSrc`).
 */
const GLYPH_LOGOS: Partial<
  Record<ServiceLogoId, { icon: SimpleIcon; className?: string; fill?: string; darkFill?: string }>
> = {
  // Adminer's navy disappears on dark surfaces.
  adminer: { icon: siAdminer, className: 'dark:brightness-[1.9]' },
  minio: { icon: siMinio },
  rustfs: { icon: siRustfs },
  // OpenSearch's blue is too dim on dark surfaces.
  opensearch: { icon: siOpensearch, darkFill: '#4da3e0' },
  rabbitmq: { icon: siRabbitmq },
  // Rust's mark is black; lighten it on dark surfaces.
  rust: { icon: siRust, fill: '#000000', darkFill: '#e5e5e5' },
  // OpenJDK's mark (Temurin is an OpenJDK build): black, lightened on dark surfaces.
  java: { icon: siOpenjdk, fill: '#000000', darkFill: '#e5e5e5' },
  // Tomcat's yellow is too pale on light surfaces.
  tomcat: { icon: siApachetomcat, fill: '#c99a06', darkFill: '#f8dc75' },
  // The `mysql` id is MariaDB (the sea lion). Callers pass 'mysql-oracle'
  // (via mysqlLogoId) when the installed version is Oracle MySQL (#98).
  mysql: { icon: siMariadb, fill: '#003545', darkFill: '#7ec8d4' },
  // MySQL's blue is too dim on dark surfaces.
  'mysql-oracle': { icon: siMysql, fill: '#4479A1', darkFill: '#7aa7cf' },
  // SQLite's navy disappears on dark surfaces.
  sqlite: { icon: siSqlite, fill: '#003B57', darkFill: '#7fb6d6' },
  digitalocean: { icon: siDigitalocean },
  backblaze: { icon: siBackblaze },
  wasabi: { icon: siWasabi },
};

/**
 * Mailpit isn't in simple-icons and its official asset is a white envelope for
 * coloured backgrounds, so the envelope inherits the text colour instead (which
 * an <img> can't do) — it stays visible in both themes.
 */
const MAILPIT: { title: string; hue: string; viewBox: string; content: ReactNode } = {
  title: 'Mailpit',
  hue: '#00b786',
  viewBox: '0 0 132.292 121.708',
  content: (
    <>
      <path
        fill="currentColor"
        d="M12.321 0l53.861 53.918L120.365 0zM5.155 9.025l60.842 59.673 61.211-59.489-.185 36.835L66.921 70.54l15.164 12.616-8.137 5.986-41.609.184c-4.838-.022-25.877-18.34-27.185-41.255z"
      />
      <path
        fill="#00b786"
        d="M78.385 72.049l53.907-21.679-8.031 57.318-11.845-9.132c-21.727 23.171-45.255 26.289-67.997 20.837S12.281 98.39 5.155 83.8-.67 53.116 2.843 38.769c1.13 10.511-1.313 16.316 6.38 33.612 6.31 11.399 14.413 20.417 25.89 24.956 13.9 6.195 32.247 3.357 41.701-3.039l14.24-12.156z"
      />
    </>
  ),
};

/**
 * Services without a bundled mark (neither is in simple-icons or devicon): a
 * neutral UI glyph, tinted only by the tile's glow in the brand colour.
 */
const ICON_LOGOS: Partial<Record<ServiceLogoId, { icon: IconName; title: string; hue: string }>> = {
  valkey: { icon: 'layers', title: 'Valkey', hue: '#6983ff' },
  typesense: { icon: 'search', title: 'Typesense', hue: '#1035bc' },
  // No official mark in simple-icons/devicon; SILO's own site uses a teal accent.
  silo: { icon: 'box', title: 'SILO', hue: '#0f9b8e' },
  // Built-in FTP server: a protocol, not a product with a mark.
  ftp: { icon: 'folder', title: 'FTP', hue: '#64748b' },
};

function logoHue(id: string): string | undefined {
  if (id === 'mailpit') return MAILPIT.hue;
  const iconLogo = ICON_LOGOS[id as ServiceLogoId];
  if (iconLogo) return iconLogo.hue;
  const glyph = GLYPH_LOGOS[id as ServiceLogoId];
  return IMAGE_LOGOS[id as ServiceLogoId]?.hue ?? (glyph ? `#${glyph.icon.hex}` : undefined);
}

/** The bare brand mark, `size` px square. Use inline (lists, menus, chips). */
export function ServiceLogo({
  id,
  size = 28,
  className,
  title,
}: {
  id: string;
  size?: number;
  className?: string;
  title?: string;
}) {
  const image = IMAGE_LOGOS[id as ServiceLogoId];
  if (image) {
    const label = title ?? image.title;
    const imgClass = cn('shrink-0 object-contain', image.className, className);
    const style = image.scale ? { transform: `scale(${image.scale})` } : undefined;
    const img = (src: string, extra?: string) => (
      <img src={src} alt={label} title={label} width={size} height={size} draggable={false} className={cn(imgClass, extra)} style={style} />
    );
    if (!image.darkSrc) return img(image.src);
    return (
      <>
        {img(image.src, 'dark:hidden')}
        {img(image.darkSrc, 'hidden dark:block')}
      </>
    );
  }

  if (id === 'mailpit') {
    return (
      <svg role="img" viewBox={MAILPIT.viewBox} width={size} height={size} className={cn('shrink-0 text-foreground', className)} aria-label={title ?? MAILPIT.title}>
        <title>{title ?? MAILPIT.title}</title>
        {MAILPIT.content}
      </svg>
    );
  }

  const iconLogo = ICON_LOGOS[id as ServiceLogoId];
  if (iconLogo) {
    return (
      <span
        role="img"
        aria-label={title ?? iconLogo.title}
        title={title ?? iconLogo.title}
        className={cn('inline-flex shrink-0 items-center justify-center text-text-secondary', className)}
        style={{ width: size, height: size }}
      >
        <Icon name={iconLogo.icon} size={Math.round(size * 0.8)} />
      </span>
    );
  }

  const glyph = GLYPH_LOGOS[id as ServiceLogoId];
  if (glyph) {
    const { icon } = glyph;
    const label = title ?? icon.title;
    const fill = glyph.fill ?? `#${icon.hex}`;
    const mark = (paint: string, extra?: string) => (
      <svg
        role="img"
        viewBox="0 0 24 24"
        width={size}
        height={size}
        className={cn('shrink-0', glyph.className, extra, className)}
        aria-label={label}
      >
        <title>{label}</title>
        <path d={icon.path} fill={paint} />
      </svg>
    );
    if (!glyph.darkFill) return mark(fill);
    return (
      <>
        {mark(fill, 'dark:hidden')}
        {mark(glyph.darkFill, 'hidden dark:inline-block')}
      </>
    );
  }

  return (
    <span
      className={cn(
        'inline-flex shrink-0 items-center justify-center rounded-lg bg-surface/80 text-2xs font-bold uppercase text-text-muted',
        className,
      )}
      style={{ width: size, height: size }}
      aria-hidden
    >
      {id.slice(0, 2)}
    </span>
  );
}

/**
 * The brand mark seated in a squircle tile: tonal surface, hairline ring, a top
 * highlight, and a faint glow in the brand's OWN colour (never EnvKit's mint —
 * that is reserved for meaning). `size` is the tile; the mark fills ~64% of it.
 * Use wherever a service is the subject of a card or header.
 */
export function ServiceLogoTile({
  id,
  size = 44,
  className,
  title,
}: {
  id: string;
  size?: number;
  className?: string;
  title?: string;
}) {
  const hue = logoHue(id);
  const style: CSSProperties = {
    width: size,
    height: size,
    borderRadius: Math.round(size * 0.28),
    ...(hue ? { ['--logo-hue' as string]: hue } : {}),
  };
  return (
    <span
      className={cn(
        'relative isolate inline-flex shrink-0 items-center justify-center overflow-hidden',
        'bg-gradient-to-b from-surface to-surface-raised/70 ring-1 ring-inset ring-border',
        'shadow-[inset_0_1px_0_rgb(255_255_255/0.9),0_1px_2px_rgb(15_23_42/0.06)]',
        'dark:from-surface-raised dark:to-surface dark:shadow-[inset_0_1px_0_rgb(255_255_255/0.06)]',
        hue &&
          'before:absolute before:inset-0 before:-z-10 before:bg-[radial-gradient(circle_at_50%_70%,color-mix(in_srgb,var(--logo-hue)_16%,transparent),transparent_70%)] dark:before:bg-[radial-gradient(circle_at_50%_70%,color-mix(in_srgb,var(--logo-hue)_22%,transparent),transparent_70%)]',
        className,
      )}
      style={style}
    >
      <ServiceLogo id={id} size={Math.round(size * 0.64)} title={title} />
    </span>
  );
}
