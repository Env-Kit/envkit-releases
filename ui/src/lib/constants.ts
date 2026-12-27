import { envkit } from './envkit';
import { isNewApp } from './shell';

/** EnvKit links surfaced in the UI (Settings → About, onboarding). */
export const ENVKIT_WEBSITE_URL = 'https://env-kit.github.io/envkit-releases/';
export const ENVKIT_GITHUB_URL = 'https://github.com/Env-Kit/envkit-releases';
export const ENVKIT_DISCORD_URL = 'https://discord.gg/2ArBwMX8pV';
/** Trustpilot "write a review" page for envkit.net (opens the review form directly). */
export const ENVKIT_TRUSTPILOT_REVIEW_URL = 'https://www.trustpilot.com/evaluate/envkit.net';

/** Field metadata for settings forms — mirrors the definitions in the old app.js. */
export interface QuickField {
  key: string;
  /** English label: the fallback, and what the tests and plans name the field by. */
  label: string;
  /** Locale key of the label (the form shows this when set). */
  labelKey?: string;
  type?: 'text' | 'number' | 'checkbox' | 'select';
  options?: { value: string; label: string }[];
  /** Save an emptied text field as '' instead of skipping it (e.g. a password). */
  allowEmpty?: boolean;
}

/** Dashboard runtime rows: bundled service id -> runtime process name. */
const ALL_RUNTIME_ROWS = [
  { bundledId: 'nginx', runtime: 'nginx' },
  { bundledId: 'apache', runtime: 'apache' },
  { bundledId: 'caddy', runtime: 'caddy' },
  { bundledId: 'frankenphp', runtime: 'frankenphp' },
  { bundledId: 'php', runtime: 'php-fpm' },
  { bundledId: 'mysql', runtime: 'mysql' },
  { bundledId: 'postgres', runtime: 'postgres' },
  { bundledId: 'redis', runtime: 'redis' },
  { bundledId: 'memcached', runtime: 'memcached' },
  { bundledId: 'mailpit', runtime: 'mailpit' },
  { bundledId: 'mongodb', runtime: 'mongodb' },
  { bundledId: 'meilisearch', runtime: 'meilisearch' },
  { bundledId: 'minio', runtime: 'minio' },
  { bundledId: 'mercure', runtime: 'mercure' },
  { bundledId: 'valkey', runtime: 'valkey' },
  { bundledId: 'typesense', runtime: 'typesense' },
  { bundledId: 'rustfs', runtime: 'rustfs' },
  { bundledId: 'opensearch', runtime: 'opensearch' },
  { bundledId: 'rabbitmq', runtime: 'rabbitmq' },
  { bundledId: 'tomcat', runtime: 'tomcat' },
  // Listed only once installed (Dashboard skips it in the not-installed hint).
  { bundledId: 'silo', runtime: 'silo' },
  // Built into the engine (new app): nothing to install, off until started.
  { bundledId: 'ftp', runtime: 'ftp' },
] as const;
/**
 * Services with no Windows build at all (upstream publishes none): macOS, and Linux in the new app. Their
 * Services-page card stays — ServiceDetail explains why — but there is no
 * runtime row or enable toggle for something that can never run there.
 */
export const MAC_ONLY_SERVICES: ReadonlySet<string> = new Set(['valkey', 'typesense']);
/**
 * Services with a Windows build only (#106: upstream publishes no macOS build of OpenSearch,
 * and no macOS Erlang for RabbitMQ). envkitd doesn't list them elsewhere either.
 */
export const WINDOWS_ONLY_SERVICES: ReadonlySet<string> = new Set(['opensearch', 'rabbitmq']);
// Apache has no macOS build — it would just sit in the Dashboard table
// permanently "Not installed" with no way to install it, so drop the row there.
// FTP is the new app's engine only: classic has no row for it.
const SHELL_ROWS = isNewApp() ? ALL_RUNTIME_ROWS : ALL_RUNTIME_ROWS.filter((r) => r.bundledId !== 'ftp');
export const RUNTIME_ROWS =
  envkit.platform === 'win32'
    ? SHELL_ROWS.filter((r) => !MAC_ONLY_SERVICES.has(r.bundledId))
    : SHELL_ROWS.filter(
        (r) => r.bundledId !== 'apache' && !WINDOWS_ONLY_SERVICES.has(r.bundledId),
      );

/**
 * Runtime rows that never appear in the Dashboard's "not installed" hint: SILO is
 * something a user finds on the Services page, never something we point them at. Memcached
 * off Windows depends on the catalog having a build for the machine, so it is not suggested there.
 */
export const QUIET_UNTIL_INSTALLED: ReadonlySet<string> = new Set(
  envkit.platform === 'win32' ? ['silo'] : ['silo', 'memcached'],
);



export const BUNDLED_RUNTIME: Record<string, string> = Object.fromEntries(
  RUNTIME_ROWS.map((r) => [r.bundledId, r.runtime]),
);

const ALL_SETTINGS_SERVICES = [
  { key: 'nginx', label: 'Nginx' },
  { key: 'caddy', label: 'Caddy' },
  { key: 'frankenphp', label: 'FrankenPHP' },
  { key: 'apache', label: 'Apache' },
  { key: 'php', label: 'PHP-FPM' },
  // One switch for whichever of the two is installed: "MySQL" alone read as not MariaDB's (#275).
  { key: 'mysql', label: 'MySQL / MariaDB' },
  { key: 'postgres', label: 'PostgreSQL' },
  { key: 'redis', label: 'Redis' },
  { key: 'memcached', label: 'Memcached' },
  { key: 'nodejs', label: 'Node.js' },
  { key: 'go', label: 'Go' },
  { key: 'bun', label: 'Bun' },
  { key: 'deno', label: 'Deno' },
  { key: 'rust', label: 'Rust' },
  { key: 'java', label: 'Java' },
  { key: 'adminer', label: 'Adminer' },
  { key: 'phpmyadmin', label: 'phpMyAdmin' },
  { key: 'mailpit', label: 'Mailpit' },
  { key: 'mongodb', label: 'MongoDB' },
  { key: 'python', label: 'Python' },
  { key: 'meilisearch', label: 'Meilisearch' },
  { key: 'minio', label: 'MinIO' },
  { key: 'mercure', label: 'Mercure' },
  { key: 'valkey', label: 'Valkey' },
  { key: 'typesense', label: 'Typesense' },
  { key: 'rustfs', label: 'RustFS' },
  { key: 'opensearch', label: 'OpenSearch' },
  { key: 'rabbitmq', label: 'RabbitMQ' },
  { key: 'tomcat', label: 'Tomcat' },
] as const;
// Apache can't be installed on macOS, so a toggle for it in Settings → Services
// would control a service that will never run there.
export const SETTINGS_SERVICES =
  envkit.platform === 'win32'
    ? ALL_SETTINGS_SERVICES.filter((s) => !MAC_ONLY_SERVICES.has(s.key))
    : ALL_SETTINGS_SERVICES.filter(
        (s) => s.key !== 'apache' && !WINDOWS_ONLY_SERVICES.has(s.key),
      );

export const PHP_QUICK_FIELDS: QuickField[] = [
  { key: 'memory_limit', label: 'Memory limit', labelKey: 'svcForms.qPhpMemoryLimit' },
  { key: 'upload_max_filesize', label: 'Upload max', labelKey: 'svcForms.qPhpUploadMaxFilesize' },
  { key: 'post_max_size', label: 'Post max', labelKey: 'svcForms.qPhpPostMaxSize' },
  { key: 'max_execution_time', label: 'Max execution (s)', labelKey: 'svcForms.qPhpMaxExecutionTime' },
  { key: 'max_input_time', label: 'Max input (s)', labelKey: 'svcForms.qPhpMaxInputTime' },
  {
    key: 'display_errors',
    label: 'Display errors',
    labelKey: 'svcForms.qPhpDisplayErrors',
    type: 'select',
    options: [
      { value: 'On', label: 'On' },
      { value: 'Off', label: 'Off' },
    ],
  },
  { key: 'error_reporting', label: 'Error reporting', labelKey: 'svcForms.qPhpErrorReporting' },
  { key: 'date.timezone', label: 'Timezone', labelKey: 'svcForms.qPhpDateTimezone' },
];

export const NGINX_QUICK_FIELDS: QuickField[] = [
  { key: 'port', label: 'HTTP port', labelKey: 'svcForms.qNginxPort', type: 'number' },
  { key: 'ssl_port', label: 'HTTPS port', labelKey: 'svcForms.qNginxSslPort', type: 'number' },
  { key: 'client_max_body_size', label: 'Max body size', labelKey: 'svcForms.qNginxClientMaxBodySize' },
  { key: 'keepalive_timeout', label: 'Keepalive (s)', labelKey: 'svcForms.qNginxKeepaliveTimeout', type: 'number' },
  { key: 'server_names_hash_bucket_size', label: 'Server names hash bucket', labelKey: 'svcForms.qNginxServerNamesHashBucketSize', type: 'number' },
  { key: 'fastcgi_connect_timeout', label: 'FastCGI connect timeout', labelKey: 'svcForms.qNginxFastcgiConnectTimeout' },
  { key: 'fastcgi_read_timeout', label: 'FastCGI read timeout', labelKey: 'svcForms.qNginxFastcgiReadTimeout' },
  { key: 'gzip', label: 'Gzip', labelKey: 'svcForms.qNginxGzip', type: 'checkbox' },
  { key: 'sendfile', label: 'Sendfile', labelKey: 'svcForms.qNginxSendfile', type: 'checkbox' },
];

export const PMA_QUICK_FIELDS: QuickField[] = [
  { key: 'hostname', label: 'Site hostname', labelKey: 'svcForms.qPmaHostname' },
  { key: 'mysql_host', label: 'MySQL host', labelKey: 'svcForms.qPmaMysqlHost' },
  { key: 'mysql_port', label: 'MySQL port', labelKey: 'svcForms.qPmaMysqlPort', type: 'number' },
  {
    key: 'auth_type',
    label: 'Auth type',
    labelKey: 'svcForms.qPmaAuthType',
    type: 'select',
    options: [
      { value: 'cookie', label: 'cookie (login form)' },
      { value: 'config', label: 'config (auto login)' },
    ],
  },
  { key: 'allow_no_password', label: 'Allow empty MySQL password', labelKey: 'svcForms.qPmaAllowNoPassword', type: 'checkbox' },
  { key: 'mysql_user', label: 'MySQL user (config auth)', labelKey: 'svcForms.qPmaMysqlUser' },
  { key: 'mysql_password', label: 'MySQL password (config auth)', labelKey: 'svcForms.qPmaMysqlPassword', allowEmpty: true },
  { key: 'max_size', label: 'Max upload size', labelKey: 'svcForms.qPmaMaxSize' },
  { key: 'memory_limit', label: 'Memory limit', labelKey: 'svcForms.qPmaMemoryLimit' },
  { key: 'exec_time_limit', label: 'Max execution (s)', labelKey: 'svcForms.qPmaExecTimeLimit', type: 'number' },
  { key: 'login_cookie_validity', label: 'Login cookie (min)', labelKey: 'svcForms.qPmaLoginCookieValidity', type: 'number' },
  { key: 'default_lang', label: 'Default language', labelKey: 'svcForms.qPmaDefaultLang' },
];

export const MYSQL_QUICK_FIELDS: QuickField[] = [
  { key: 'port', label: 'Port', labelKey: 'svcForms.qMysqlPort', type: 'number' },
  { key: 'max_connections', label: 'Max connections', labelKey: 'svcForms.qMysqlMaxConnections', type: 'number' },
  { key: 'innodb_buffer_pool_size', label: 'InnoDB buffer pool', labelKey: 'svcForms.qMysqlInnodbBufferPoolSize' },
  { key: 'max_allowed_packet', label: 'Max allowed packet', labelKey: 'svcForms.qMysqlMaxAllowedPacket' },
  { key: 'character_set_server', label: 'Character set', labelKey: 'svcForms.qMysqlCharacterSetServer' },
  { key: 'collation_server', label: 'Collation', labelKey: 'svcForms.qMysqlCollationServer' },
  { key: 'sql_mode', label: 'SQL mode', labelKey: 'svcForms.qMysqlSqlMode' },
  { key: 'long_query_time', label: 'Slow query time (s)', labelKey: 'svcForms.qMysqlLongQueryTime', type: 'number' },
  { key: 'slow_query_log', label: 'Slow query log', labelKey: 'svcForms.qMysqlSlowQueryLog', type: 'checkbox' },
  { key: 'general_log', label: 'General log', labelKey: 'svcForms.qMysqlGeneralLog', type: 'checkbox' },
];

/** Logs page: kinds shown (service logs only — per-site logs live on the site page). */
export const LOG_PAGE_KIND_ORDER = [
  'nginx',
  'caddy',
  'frankenphp',
  'apache',
  'php',
  'mysql',
  'postgres',
  'redis',
  'memcached',
  'mongodb',
  'mailpit',
  'meilisearch',
  'minio',
  'mercure',
  'valkey',
  'typesense',
  'rustfs',
  'opensearch',
  'rabbitmq',
  'tomcat',
  'silo',
  'ftp',
];
export const LOG_PAGE_EXCLUDED_KINDS = new Set(['site', 'laravel', 'app', 'custom']);
export const LOG_KIND_LABELS: Record<string, string> = {
  nginx: 'Nginx',
  caddy: 'Caddy',
  frankenphp: 'FrankenPHP',
  apache: 'Apache',
  php: 'PHP',
  mysql: 'MySQL',
  postgres: 'PostgreSQL',
  redis: 'Redis',
  memcached: 'Memcached',
  mongodb: 'MongoDB',
  mailpit: 'Mailpit',
  meilisearch: 'Meilisearch',
  minio: 'MinIO',
  mercure: 'Mercure',
  valkey: 'Valkey',
  typesense: 'Typesense',
  rustfs: 'RustFS',
  opensearch: 'OpenSearch',
  rabbitmq: 'RabbitMQ',
  tomcat: 'Tomcat',
  silo: 'SILO',
  ftp: 'FTP',
};
