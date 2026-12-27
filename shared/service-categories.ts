import type { BundledServiceId } from './service-ids';

/**
 * What a service is for — drives the category filter on the Services page.
 * Order here is the display order (filter options and the card grid).
 */
export const SERVICE_CATEGORIES = ['web', 'php', 'database', 'cache', 'runtime', 'tool'] as const;

export type ServiceCategory = (typeof SERVICE_CATEGORIES)[number];

export interface ServiceMeta {
  id: BundledServiceId;
  name: string;
  description: string;
  category: ServiceCategory;
  /**
   * Platforms the service runs on; absent = every platform. A service listed
   * here is left out of the catalog elsewhere (Services page, MCP, CLI). Only
   * for services that can never run on the other OS — Apache is deliberately
   * NOT limited to Windows: hiding it left Mac users guessing (#55/#70).
   */
  platforms?: readonly NodeJS.Platform[];
}

export const SERVICE_META: ServiceMeta[] = [
  {
    id: 'nginx',
    name: 'Nginx',
    description: 'Primary web server with SSL vhosts',
    category: 'web',
  },
  {
    id: 'apache',
    name: 'Apache',
    description: 'Alternative web server (httpd) — switchable with nginx',
    category: 'web',
  },
  {
    id: 'caddy',
    name: 'Caddy',
    description: 'Modern web server with a simple Caddyfile — switchable with nginx',
    category: 'web',
  },
  {
    id: 'frankenphp',
    name: 'FrankenPHP',
    description: 'Caddy with PHP built in — one binary serves PHP, no php-fpm; runs Laravel Octane',
    category: 'web',
  },
  {
    id: 'php',
    name: 'PHP',
    // Version-agnostic on purpose: "PHP 7.4 – latest" (the supported RANGE) was
    // read as the current version by users on 8.x (#98).
    description: 'PHP runtime — multiple versions side by side (windows.php.net)',
    category: 'php',
  },
  {
    id: 'mysql',
    name: 'MariaDB',
    description: 'MySQL-compatible database',
    category: 'database',
  },
  {
    id: 'postgres',
    name: 'PostgreSQL',
    description: 'PostgreSQL database server',
    category: 'database',
  },
  {
    id: 'nodejs',
    name: 'Node.js',
    description: 'JavaScript runtime (nodejs.org)',
    category: 'runtime',
  },
  {
    id: 'go',
    name: 'Go',
    description: 'Go toolchain (go, gofmt) on your PATH',
    category: 'runtime',
  },
  { id: 'bun', name: 'Bun', description: 'Fast JavaScript runtime, bundler and package manager on your PATH', category: 'runtime' },
  { id: 'deno', name: 'Deno', description: 'Secure TypeScript and JavaScript runtime on your PATH', category: 'runtime' },
  { id: 'rust', name: 'Rust', description: 'Rust toolchain (rustc, cargo, clippy, rustfmt) on your PATH', category: 'runtime' },
  {
    id: 'redis',
    name: 'Redis',
    description: 'In-memory cache and queues',
    category: 'cache',
  },
  {
    id: 'memcached',
    name: 'Memcached',
    description: 'In-memory key-value cache',
    category: 'cache',
  },
  {
    id: 'adminer',
    name: 'Adminer',
    description: 'Lightweight database manager served by the web server',
    category: 'tool',
  },
  {
    id: 'phpmyadmin',
    name: 'phpMyAdmin',
    description: 'Web UI for MySQL/MariaDB (requires PHP + Nginx)',
    category: 'tool',
  },
  {
    id: 'mailpit',
    name: 'Mailpit',
    description: 'Local mail catcher — SMTP server + web inbox for app emails',
    category: 'tool',
  },
  {
    id: 'mongodb',
    name: 'MongoDB',
    description: 'NoSQL document database server',
    category: 'database',
  },
  {
    id: 'python',
    name: 'Python',
    description: 'Python interpreter (embeddable, for tooling/scripts)',
    category: 'runtime',
  },
  {
    id: 'meilisearch',
    name: 'Meilisearch',
    description: 'Fast open-source search engine with an HTTP API + dashboard',
    category: 'cache',
  },
  {
    id: 'minio',
    name: 'MinIO',
    description: 'S3-compatible object storage server with a web console',
    category: 'tool',
  },
  {
    id: 'mercure',
    name: 'Mercure',
    description: 'Real-time hub: push updates to browsers over Server-Sent Events',
    category: 'tool',
  },
  {
    id: 'valkey',
    name: 'Valkey',
    description: 'Redis-compatible key-value store (open-source Redis fork)',
    category: 'cache',
    // No Windows build exists (upstream ships Linux only; EnvKit builds macOS
    // from source), so it is hidden on Windows.
    platforms: ['darwin'],
  },
  {
    id: 'typesense',
    name: 'Typesense',
    description: 'Typo-tolerant search engine with an HTTP API (Laravel Scout driver)',
    category: 'cache',
    // No native Windows build (Linux/macOS only). Hidden on Windows.
    platforms: ['darwin'],
  },
  {
    id: 'rustfs',
    name: 'RustFS',
    description: 'S3-compatible object storage written in Rust, with a web console',
    category: 'tool',
  },
  {
    id: 'silo',
    name: 'SILO',
    description: 'S3-compatible object storage — the maintained MinIO fork, with the full web console',
    category: 'tool',
  },
];

const CATEGORY_BY_ID = new Map<string, ServiceCategory>(SERVICE_META.map((m) => [m.id, m.category]));

/** Category of a catalog service id; unknown ids (a newer remote catalog) are tools. */
export function serviceCategoryOf(id: string): ServiceCategory {
  return CATEGORY_BY_ID.get(id) ?? 'tool';
}
