import i18n from './i18n';

// Read from the user agent (not the envkit client, which unit tests don't have).
const ON_WINDOWS = typeof navigator !== 'undefined' && /Windows/.test(navigator.userAgent);

/**
 * The engine (main process) emits some user-facing strings in English — service
 * catalog descriptions and status warnings. They can't use react-i18next, so we
 * map the known English strings to i18n keys here and translate them at the
 * display points in the renderer. Unknown strings pass through unchanged.
 */
const KEY_BY_TEXT: Record<string, string> = {
  // Service catalog descriptions (src/bundled/catalog-meta.ts)
  'Primary web server with SSL vhosts': 'engine.desc.nginx',
  'Alternative web server (httpd) — switchable with nginx': 'engine.desc.apache',
  'Modern web server with a simple Caddyfile — switchable with nginx': 'engine.desc.caddy',
  'Caddy with PHP built in — one binary serves PHP, no php-fpm; runs Laravel Octane': 'engine.desc.frankenphp',
  'PHP runtime — multiple versions side by side (windows.php.net)': 'engine.desc.php',
  'MySQL-compatible database': 'engine.desc.mysql',
  'Real-time hub: push updates to browsers over Server-Sent Events': 'engine.desc.mercure',
  'PostgreSQL database server': 'engine.desc.postgres',
  'JavaScript runtime (nodejs.org)': 'engine.desc.nodejs',
  'Go toolchain (go, gofmt) on your PATH': 'engine.desc.go',
  'Fast JavaScript runtime, bundler and package manager on your PATH': 'engine.desc.bun',
  'Secure TypeScript and JavaScript runtime on your PATH': 'engine.desc.deno',
  'Java Development Kit (Eclipse Temurin) on your PATH': 'engine.desc.java',
  'Java servlet container (Apache Tomcat) for WAR files and JSP': 'engine.desc.tomcat',
  'Rust toolchain (rustc, cargo, clippy, rustfmt) on your PATH': 'engine.desc.rust',
  'In-memory cache and queues': 'engine.desc.redis',
  'In-memory key-value cache': 'engine.desc.memcached',
  'Redis-compatible key-value store (open-source Redis fork)': 'engine.desc.valkey',
  'Typo-tolerant search engine with an HTTP API (Laravel Scout driver)': 'engine.desc.typesense',
  'S3-compatible object storage written in Rust, with a web console': 'engine.desc.rustfs',
  'S3-compatible object storage — the maintained MinIO fork, with the full web console': 'engine.desc.silo',
  'Search and analytics engine with an Elasticsearch-compatible REST API': 'engine.desc.opensearch',
  'Message broker (AMQP) for queues, with a web management UI': 'engine.desc.rabbitmq',
  'Built-in FTP server for moving files into your sites (FileZilla, WinSCP, Cyberduck…)': 'engine.desc.ftp',
  'Fast open-source search engine with an HTTP API + dashboard': 'engine.desc.meilisearch',
  'S3-compatible object storage server with a web console': 'engine.desc.minio',
  'Lightweight database manager served by the web server': 'engine.desc.adminer',
  'Web UI for MySQL/MariaDB (requires PHP + Nginx)': 'engine.desc.phpmyadmin',
  'Local mail catcher — SMTP server + web inbox for app emails': 'engine.desc.mailpit',
  'NoSQL document database server': 'engine.desc.mongodb',
  'Python interpreter (embeddable, for tooling/scripts)': 'engine.desc.python',
  // Status warnings (src/engine/orchestrator.ts)
  'HTTPS is not trusted yet. Open Settings → HTTPS and click “Trust SSL certificate” (UAC prompt), then restart your browser.':
    'engine.warn.httpsNotTrusted',
  "Windows Smart App Control is on. It blocks programs and DLLs that aren't signed by a trusted publisher, which includes parts of the PHP, Node.js and other runtimes EnvKit installs, so services or tools using them may fail. If something doesn't start, turn Smart App Control off in Windows Security → App & browser control. Windows only lets you turn it back on by resetting or reinstalling Windows.":
    'engine.warn.smartAppControl',
  "A folder EnvKit uses (the data directory or a projects folder) is inside EnvKit's install folder. Everything in the install folder is erased when EnvKit updates or is uninstalled. Move it in Settings → Paths before you update or uninstall.":
    'engine.warn.installFolder',
  // Admin UI enable progress (src/engine/admin-ui/admin-ui.ts)
  'Downloading pgAdmin…': 'engine.progress.downloadingPgAdmin',
  'Extracting pgAdmin…': 'engine.progress.extractingPgAdmin',
  'Preparing pgAdmin (one-time setup)…': 'engine.progress.preparingPgAdmin',
  'Downloading mongo-express…': 'engine.progress.downloadingMongoExpress',
  'Extracting mongo-express…': 'engine.progress.extractingMongoExpress',
};

/** `Starting <service>…` progress lines (the service name stays as written). */
const STARTING_RE = /^Starting (.+)…$/;

/** Warnings about one file (rust side_files.rs): the path and the system's reason stay as written. */
const FILE_WARNINGS: [RegExp, string][] = [
  [/^(?<php>PHP.*?) won't start until EnvKit can use its php\.ini\. The other services, sites and PHP versions go on\. (?<why>[^]+)$/, 'engine.warn.phpIni'],
  [/^EnvKit couldn't update phpMyAdmin's settings, so they stay as they are\. Everything else goes on\. (?<why>[^]+)$/, 'engine.warn.phpMyAdminFiles'],
  [/^The php\.ini in this PHP's own folder was left as it is, so php\.exe there may use other settings than your sites\. (?<why>[^]+)$/, 'engine.warn.phpIniCopy'],
  [/^(?<file>.+) was damaged, so EnvKit went on without what was in it\. The damaged file is kept: (?<kept>.+)$/, 'engine.warn.damagedFile'],
];

/** atomic.rs `editable`: the reason a UTF-16 file is left alone, at the end of any error about one. */
const UTF16 = 'it is saved as UTF-16, so EnvKit left it alone. Save it as UTF-8 in your editor';

/** Translate a known engine string to the active language; pass through if unknown. */
export function tEngine(text: string | undefined | null): string {
  if (!text) return '';
  const key = KEY_BY_TEXT[text.trim()];
  // "(UAC prompt)" is Windows; macOS and Linux ask for a password instead.
  if (key === 'engine.warn.httpsNotTrusted' && !ON_WINDOWS) return i18n.t('ux3.os.httpsNotTrusted');
  if (key) return i18n.t(key);
  const starting = STARTING_RE.exec(text.trim());
  if (starting) return i18n.t('engine.progress.starting', { name: starting[1] });
  const said = text.replace(UTF16, () => i18n.t('engine.warn.utf16'));
  for (const [re, fileKey] of FILE_WARNINGS) {
    const parts = re.exec(said.trim())?.groups;
    if (parts) return i18n.t(fileKey, parts);
  }
  return said;
}
