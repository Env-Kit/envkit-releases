import type { PhpStackInfo } from './php-stack';
import type { NodeStackInfo } from './node-stack';
import type { ProxyRoute } from './proxy-routes';

export type WebServer = 'nginx' | 'apache' | 'caddy' | 'frankenphp';

/** Nginx http / fastcgi tuning (envkit-http.conf + vhost generation). */
export interface NginxOptions {
  client_max_body_size: string;
  keepalive_timeout: number;
  gzip: boolean;
  sendfile: boolean;
  server_names_hash_bucket_size: number;
  fastcgi_connect_timeout: string;
  fastcgi_send_timeout: string;
  fastcgi_read_timeout: string;
}

export interface NginxServiceConfig {
  enabled: boolean;
  binary: string;
  config: string;
  prefix: string;
  port: number;
  ssl_port: number;
  options?: Partial<NginxOptions>;
  installed_version?: string;
}

export interface ApacheServiceConfig {
  enabled: boolean;
  binary: string;
  /** httpd.conf path. */
  config: string;
  /** ServerRoot (the Apache install dir). */
  server_root: string;
  port: number;
  ssl_port: number;
  installed_version?: string;
}

/** Caddy: a single static binary; PHP via php_fastcgi to EnvKit's own php-fpm/php-cgi (like nginx). */
export interface CaddyServiceConfig {
  enabled: boolean;
  binary: string;
  port: number;
  ssl_port: number;
  installed_version?: string;
}

/**
 * FrankenPHP: Caddy with PHP embedded (one static binary, `php_server`). Serves
 * PHP in-process — EnvKit's php-fpm and per-site PHP versions are not involved
 * while it is the active web server.
 */
export interface FrankenphpServiceConfig {
  enabled: boolean;
  binary: string;
  port: number;
  ssl_port: number;
  installed_version?: string;
  /**
   * Loadable extensions enabled in FrankenPHP's generated php.ini (bare names,
   * e.g. `'curl'`). Undefined = recommended defaults ∩ available DLLs; an
   * explicit array (even empty) is the user's choice. Windows only — the macOS
   * build has no ext/ (everything compiled in).
   */
  extensions?: string[];
}

export interface PhpServiceConfig {
  enabled: boolean;
  version: string;
  fpm_binary: string;
  php_binary: string;
  installed_version?: string;
  /**
   * FastCGI port per isolated (non-default) PHP version, e.g. `{ "8.1.34": 9001 }`.
   * Persisted so a version keeps its port when others are installed/removed — the
   * port used to be positional and silently renumbered (envkit-releases #44).
   * Managed by the engine; see `engine/php-isolation.ts`.
   */
  isolated_ports?: Record<string, number>;
  /**
   * Windows: php-cgi workers (PHP_FCGI_CHILDREN) per PHP version, e.g. `{ "8.4.22": 8 }`
   * (#187). Every site on a version shares that version's pool, so N workers serve N
   * requests at once; each worker is its own php-cgi.exe and costs memory. Unset = 4,
   * range 1–32 (`phpCgiWorkersFor` / `assertPhpCgiWorkers` in `services/php-cgi.ts`).
   * macOS runs php-fpm and ignores it.
   */
  cgi_workers?: Record<string, number>;
  /**
   * FastCGI port of the shared (default-version) PHP instance. Unset = 9000.
   * Overridable because 9000 collides with common tools (Zscaler's ZSATunnel,
   * SonarQube, Portainer…) — envkit-releases #138.
   */
  port?: number;
}

/** Common MariaDB [mysqld] options (stored in config.toml, written to my.ini). */
export interface MysqlIniOptions {
  max_connections: number;
  innodb_buffer_pool_size: string;
  max_allowed_packet: string;
  character_set_server: string;
  collation_server: string;
  sql_mode: string;
  slow_query_log: boolean;
  long_query_time: number;
  general_log: boolean;
}

export interface MysqlServiceConfig {
  enabled: boolean;
  binary: string;
  port: number;
  data_dir: string;
  /** MariaDB tuning; merged with defaults and applied to my.ini on start/save. */
  options?: Partial<MysqlIniOptions>;
  installed_version?: string;
  /**
   * Installed NON-active versions that run next to the active one, keyed by full
   * version: `{ "5.7.44": { port: 3307, autostart: true } }` (#105). Ports are
   * sticky; `autostart` brings the instance back on launch. Managed by the engine,
   * see `engine/mysql-instances.ts`.
   */
  instances?: Record<string, { port: number; autostart?: boolean }>;
  /**
   * Root password of the ACTIVE server, for a root that has one (set by hand or
   * from an imported data dir). EnvKit's own clients send it via MYSQL_PWD
   * (`engine/mysql-root-password.ts`). Unset/empty = passwordless root, as EnvKit
   * initializes it.
   */
  root_password?: string;
}

export interface PostgresServiceConfig {
  enabled: boolean;
  binary: string;
  port: number;
  data_dir: string;
  installed_version?: string;
}

export interface NodejsServiceConfig {
  enabled: boolean;
  binary: string;
  installed_version?: string;
}

export interface GoServiceConfig {
  enabled: boolean;
  binary: string;
  installed_version?: string;
}

export interface BunServiceConfig extends GoServiceConfig {}

export interface DenoServiceConfig extends GoServiceConfig {}

export interface RustServiceConfig extends GoServiceConfig {}

export interface RedisServiceConfig {
  enabled: boolean;
  binary: string;
  config: string;
  port: number;
  installed_version?: string;
  /** requirepass — the password clients must AUTH with (empty = no auth). */
  password?: string;
  /** maxmemory cap, e.g. "256mb" (empty = unlimited). */
  maxmemory?: string;
  /** eviction policy when maxmemory is reached, e.g. "allkeys-lru". */
  maxmemory_policy?: string;
  /** Enable the append-only file for persistence. */
  appendonly?: boolean;
}

export interface MemcachedServiceConfig {
  enabled: boolean;
  binary: string;
  installed_version?: string;
  port: number;
  memory_mb: number;
  max_connections: number;
}

/** phpMyAdmin config.inc.php + envkit site hostname. */
export interface PhpMyAdminOptions {
  mysql_host: string;
  mysql_port: number;
  auth_type: 'cookie' | 'config';
  allow_no_password: boolean;
  mysql_user: string;
  mysql_password: string;
  max_size: string;
  memory_limit: string;
  exec_time_limit: number;
  login_cookie_validity: number;
  default_lang: string;
}

export interface PhpMyAdminServiceConfig {
  enabled: boolean;
  path: string;
  hostname: string;
  options?: Partial<PhpMyAdminOptions>;
  installed_version?: string;
}

export interface AdminerServiceConfig {
  enabled: boolean;
  path: string;
  hostname: string;
  installed_version?: string;
}

/** Web admin UI served by reverse-proxy at a .test host (pgAdmin, mongo-express). */
export interface AdminUiServiceConfig {
  enabled: boolean;
  port: number;
  hostname: string;
}

export interface MailpitServiceConfig {
  enabled: boolean;
  binary: string;
  /** SMTP port apps send to (MAIL_PORT). */
  port: number;
  /** Web inbox port. */
  ui_port: number;
  installed_version?: string;
}

export interface MongodbServiceConfig {
  enabled: boolean;
  binary: string;
  port: number;
  data_dir: string;
  installed_version?: string;
}

export interface PythonServiceConfig {
  enabled: boolean;
  binary: string;
  installed_version?: string;
}

/** Meilisearch — a single-binary search engine with an HTTP API + web UI. */
export interface MeilisearchServiceConfig {
  enabled: boolean;
  binary: string;
  /** HTTP API + dashboard port (default 7700). */
  port: number;
  data_dir: string;
  installed_version?: string;
}

/** Mercure — a real-time (SSE) hub; a Caddy build EnvKit runs with its own Caddyfile. */
export interface MercureServiceConfig {
  enabled: boolean;
  binary: string;
  installed_version?: string;
  /** Plain-HTTP hub port on 127.0.0.1 (default 3700 — 3000 belongs to Node dev servers). */
  port: number;
  /** HS256 secret publishers sign with — generated once on first start. */
  publisher_jwt_key: string;
  /** HS256 secret subscriber tokens are signed with — seeded with the publisher key. */
  subscriber_jwt_key: string;
  /** `.test` host the web server proxies to the hub over HTTPS (default mercure.test). */
  hostname?: string;
}

/** MinIO — a single-binary S3-compatible object storage server + web console. */
export interface MinioServiceConfig {
  enabled: boolean;
  binary: string;
  /** S3 API port (default 9500 — 9000 is PHP-FPM's). */
  port: number;
  /** Web console port (default 9501). */
  console_port: number;
  data_dir: string;
  installed_version?: string;
  /** Bucket names to keep anonymously downloadable (#50 — same policy
   * `mc anonymous set download` applies). Optional so old configs stay valid. */
  public_buckets?: string[];
}

/**
 * SILO (github.com/pgsty/silo, AGPL-3.0) — a maintained fork of MinIO that keeps
 * MinIO's S3 API, `.minio.sys` data format, MINIO_* env and root credentials
 * (minioadmin/minioadmin unless MINIO_ROOT_* is set — EnvKit never sets it).
 *
 * The section exists ONLY once SILO has been installed (sync-config creates it),
 * so an existing user's config.toml never gains it by itself. `replaces_minio`
 * records "Switch to SILO": SILO then runs on MinIO's own port, console port and
 * data dir (copied here) while MinIO is disabled; `standalone` keeps SILO's own
 * values so "Switch back to MinIO" can restore them.
 */
export interface SiloServiceConfig {
  enabled: boolean;
  binary: string;
  installed_version?: string;
  /** S3 API port on 127.0.0.1. */
  port: number;
  /** Web console port on 127.0.0.1. */
  console_port: number;
  data_dir: string;
  /** Same meaning as MinIO's: buckets kept anonymously downloadable. */
  public_buckets?: string[];
  /** True while SILO stands in for MinIO (same ports + data dir, MinIO disabled). */
  replaces_minio?: boolean;
  /** SILO's own port/console/data dir, saved while it replaces MinIO. */
  standalone?: { port: number; console_port: number; data_dir: string };
}

/**
 * Valkey — Redis-compatible key-value store. Flag-driven (no config file); the
 * default port is 6380 so it can run next to Redis on 6379.
 */
export interface ValkeyServiceConfig {
  enabled: boolean;
  binary: string;
  installed_version?: string;
  port: number;
  /** RDB snapshot directory (`--dir`). */
  data_dir: string;
}

/** Typesense — a single-binary search engine with an HTTP API (Laravel Scout). */
export interface TypesenseServiceConfig {
  enabled: boolean;
  binary: string;
  installed_version?: string;
  /** HTTP API port (default 8108). */
  port: number;
  /** Raft peering port Typesense always binds, even single-node (default 8107). */
  peering_port: number;
  data_dir: string;
  /** Admin API key, generated once on install (`ensureTypesenseApiKey`). */
  api_key: string;
}

/**
 * RustFS — a single-binary S3-compatible object store (Apache-2.0) with a web
 * console. Runs next to MinIO, so its default ports are distinct (9600/9601).
 */
export interface RustfsServiceConfig {
  enabled: boolean;
  binary: string;
  installed_version?: string;
  /** S3 API port on 127.0.0.1 (default 9600 — MinIO has 9500, PHP-FPM 9000–9100). */
  port: number;
  /** Web console port on 127.0.0.1 (default 9601). */
  console_port: number;
  data_dir: string;
  /** Root access key (AWS_ACCESS_KEY_ID), generated once on install and kept. */
  access_key: string;
  /** Root secret key (AWS_SECRET_ACCESS_KEY), generated once on install and kept. */
  secret_key: string;
  /** Bucket EnvKit creates on start and puts in the .env block (AWS_BUCKET). */
  bucket: string;
}

export interface DevConfig {
  version: number;
  general: {
    web_server: WebServer;
    park_path: string;
    /** Local TLD for site hostnames (default "test"). */
    tld?: string;
    /**
     * EnvKit's loopback DNS resolver for `*.<tld>` (wildcard subdomains). `auto`
     * (default) = on for macOS once the elevated helper is up, off on Windows;
     * `on` / `off` force it. The hosts-file sync always stays on.
     */
    dns_resolver?: 'auto' | 'on' | 'off';
    /** Port the resolver listens on (127.0.0.1). Default 15353; Windows requires 53. */
    dns_resolver_port?: number;
    /** Custom parent folder for new projects (default <data>\projects). */
    projects_dir?: string;
    /**
     * Additional parked project roots (Herd-style). New projects still default to
     * `projects_dir` (the primary); these are watched for auto-park only, and
     * offered as create destinations when more than one root exists. Absent =
     * today's single-dir behaviour. Machine-local paths — not exported.
     */
    extra_project_dirs?: string[];
    /**
     * Auto-park: watch the projects folder and automatically register any folder
     * dropped in it as a `.test` site (hostname + SSL + hosts), and unregister it
     * when the folder is removed — Laragon-style "parking". Default off.
     */
    auto_park?: boolean;
    /** @deprecated Use path_env_selected. If true and path_env_selected unset, all candidates are selected. */
    path_in_env?: boolean;
    /** IDs from listEnvPathCandidates to prepend to the Windows user PATH. */
    path_env_selected?: string[];
    /** Which PATH to write: per-user (default) or system-wide (Machine, needs admin). */
    path_scope?: 'user' | 'machine';
    /** Start the app hidden to the tray. */
    start_minimized?: boolean;
    /** Closing the window keeps EnvKit running in the tray (default true); when false, closing exits the app. */
    close_to_tray?: boolean;
    /** macOS: keep the Dock icon while the window is closed (default true). Off = menu bar only. */
    show_dock_icon?: boolean;
    /** Auto-start enabled services when the app launches (default true). */
    autostart?: boolean;
    /** Launch EnvKit automatically at Windows login. */
    launch_on_login?: boolean;
    /** Route Xdebug-triggered requests to a dedicated Xdebug-enabled php-cgi. */
    xdebug?: boolean;
    /**
     * With `xdebug` on: every request to a site whose project has enabled PhpStorm
     * line breakpoints (`.idea/workspace.xml`) is debugged, no trigger needed (#192).
     * nginx and Caddy only; sites on the default PHP version. Unset = off.
     */
    xdebug_breakpoints?: boolean;
    /**
     * Auto-restart php-fpm if it stops/exits unexpectedly (default false → manual
     * only). When false, php-fpm stays stopped until started manually; when true, a
     * background supervisor restarts it (recovers php-cgi's Windows "exit after N
     * requests"/crash behavior).
     */
    php_auto_restart?: boolean;
    /**
     * Write each site's PHP errors to a `php_error.log` in that project's own
     * folder (via the web server's FastCGI PHP_ADMIN_VALUE), so errors are visible
     * right next to the code. Opt-in — default off.
     */
    php_project_error_log?: boolean;
    /**
     * Default for every site's "Force HTTPS" (redirect plain HTTP to HTTPS, #149).
     * A site's own `force_https` overrides it. Default off.
     */
    force_https?: boolean;
    /** Capture dump()/dd() from EVERY PHP site into the Dumps page (off by default). */
    dumps?: boolean;
    /**
     * One-time migration marker: existing installs had display_errors forced Off
     * (no UI to change it). Once true, EnvKit has seeded display_errors=On into the
     * php.ini of installed PHP versions, after which the Services → PHP dropdown
     * fully owns it. Prevents re-clobbering a user who later turns it off.
     */
    php_display_errors_seeded?: boolean;
    /**
     * One-time marker: the old pgweb PostgreSQL admin UI has been migrated to
     * pgAdmin (pgweb removed, enabled state carried over). Set once by
     * `migratePgwebToPgAdminOnce`; prevents re-running the migration.
     */
    pgweb_migrated_to_pgadmin?: boolean;
    /** Use Cmder/Clink (rich tab completion) in EnvKit-opened terminals (default true). */
    enhanced_terminal?: boolean;
    /**
     * Install EnvKit's Clink into cmd.exe's global AutoRun so rich completion
     * loads in EVERY cmd.exe session (default true). Turn off to leave plain
     * cmd.exe untouched — no Clink injection or banner in other terminals;
     * EnvKit's own terminals still load Clink via init.bat. Windows-only.
     */
    clink_autorun?: boolean;
    /**
     * GPU hardware acceleration (default false — off for faster startup and to avoid
     * flaky-GPU blank-window crashes). When off, visuals render statically on the CPU
     * (brand globe/background). Set true to enable the animated WebGL globe/background.
     */
    hardware_acceleration?: boolean;
    /**
     * Free the main window's renderer after it has been closed to the tray for a
     * while (default true); reopening rebuilds it (main/window-unload.ts). Off
     * keeps the hidden window loaded for an instant reopen at ~100 MB.
     */
    free_hidden_window?: boolean;
    /**
     * Turn off decorative effects (card hover glow, shine, animated backgrounds and
     * transitions) for slower PCs, like the OS "reduce motion" setting (default false).
     */
    reduce_effects?: boolean;
    /** EnvKit Supporter (shared/supporter.ts): set once a Ko-fi supporter token verified. */
    supporter?: boolean;
    /** The signed Ko-fi supporter token; unlocks the supporter themes and icons. */
    supporter_token?: string;
    /** Supporter theme id (midnight | gold | aurora | mono | rose | forest); unset = the default theme. */
    supporter_theme?: string;
    /** Supporter app icon id (gold | midnight | mono | outline); unset = the shipped icon. */
    app_icon?: string;
    /** Site names hidden from the lists (Sites, Dashboard, tray); never written empty (engine/view-prefs.ts). */
    hidden_sites?: string[];
    /** Bundled service ids hidden from the lists (Services, Dashboard, tray); never written empty. */
    hidden_services?: string[];
    /** Sites page order: recent | added | running | framework | custom; unset = name. */
    sites_sort?: string;
    /** The Sites Custom order (site names); never written empty (engine/view-prefs.ts). */
    sites_order?: string[];
    /**
     * Whether the web servers answer other devices on the network (default true,
     * never written unless turned off). false binds nginx, Apache, Caddy and
     * FrankenPHP to 127.0.0.1 and ::1 only; Share online keeps working (#184).
     */
    lan_access?: boolean;
    /**
     * macOS only: the vibrant (translucent, wallpaper-blurred) window material
     * (default true). The blur is composited by the OS window server, so it is
     * free for the renderer even in Lite mode. The macOS "Reduce transparency"
     * accessibility preference overrides it. Ignored on other platforms.
     */
    vibrancy?: boolean;
    /**
     * Site Sleep: the Dashboard suggests sleeping a site whose background
     * processes use memory and that hasn't been opened for this many days
     * (default 14, clamped to 1–365). A suggestion only — nothing sleeps
     * automatically.
     */
    sleep_suggest_days?: number;
    /**
     * Site name served at https://localhost and http(s)://127.0.0.1 (and any
     * unmatched host). Empty = EnvKit dashboard. The leaf cert carries
     * localhost + loopback-IP SANs, so both URLs are trusted (#45).
     */
    default_site?: string;
    /**
     * Preferred code editor for the site "Open in editor" action — an EditorId
     * ('vscode' | 'phpstorm' | …, see src/engine/editors.ts). Unset/'system' opens
     * the folder in the OS default handler.
     */
    preferred_editor?: string;
    /** macOS: terminal app Site → Terminal opens (terminal.rs MAC_TERMINALS ids). Unset = Terminal.app. */
    terminal_app?: string;
    /** Browser EnvKit opens links in (browser.rs BROWSERS ids). Unset = the system default. */
    browser?: string;
    /**
     * Per-framework editor overrides for "Open in editor" — e.g. open Laravel in
     * PhpStorm but Vite/Next in VS Code. Keyed by SiteFramework → EditorId; an
     * unset/empty value for a framework falls back to `preferred_editor`.
     */
    preferred_editor_overrides?: Partial<Record<SiteFramework, string>>;
    /**
     * Legacy, unused since AI features moved to the connected AI agent.
     * Kept so an existing config.toml round-trips without losing the user's value.
     */
    github_token?: string;
    /** Cmder alias name that cd's to the projects folder (default `ekit-projects`). */
    cmder_alias?: string;
    /** Expose the local MCP control server so AI clients can drive EnvKit (default off). */
    mcp_enabled?: boolean;
    /**
     * Default serving mode for sites that don't pin their own (dev_server.mode).
     * 'dev' = run the framework dev server (HMR); 'prod' = build + serve production.
     * The Settings "switch all sites" action also sets this. Default 'dev'.
     */
    default_serve_mode?: 'dev' | 'prod';
    /** Default Let's Encrypt account email (per-site SSL can override). */
    acme_email?: string;
    /**
     * HTTP(S) proxy for all outbound requests (downloads, mirror, updater,
     * webhooks) — e.g. `http://proxy.corp:8080`. Empty = use the
     * HTTP_PROXY/HTTPS_PROXY/NO_PROXY environment (or none).
     */
    proxy_url?: string;
    /**
     * Extra trusted root CA (PEM file) for outbound HTTPS — corporate TLS
     * inspection (#139). The OS trust store is always added on top of Node's
     * bundled roots; this covers a CA that isn't in the OS store either.
     */
    ca_cert_path?: string;
  };
  services: {
    nginx: NginxServiceConfig;
    apache: ApacheServiceConfig;
    caddy: CaddyServiceConfig;
    frankenphp: FrankenphpServiceConfig;
    php: PhpServiceConfig;
    mysql: MysqlServiceConfig;
    postgres: PostgresServiceConfig;
    nodejs: NodejsServiceConfig;
    go: GoServiceConfig;
    bun: BunServiceConfig;
    deno: DenoServiceConfig;
    rust: RustServiceConfig;
    redis: RedisServiceConfig;
    memcached: MemcachedServiceConfig;
    adminer: AdminerServiceConfig;
    phpmyadmin: PhpMyAdminServiceConfig;
    mailpit: MailpitServiceConfig;
    mongodb: MongodbServiceConfig;
    python: PythonServiceConfig;
    /** Search engine (Meilisearch). */
    meilisearch: MeilisearchServiceConfig;
    /** Object storage (MinIO). */
    minio: MinioServiceConfig;
    /** Real-time hub (Mercure). */
    mercure: MercureServiceConfig;
    /** Redis-compatible key-value store (Valkey). */
    valkey: ValkeyServiceConfig;
    /** Search engine (Typesense). */
    typesense: TypesenseServiceConfig;
    /** Object storage (RustFS). */
    rustfs: RustfsServiceConfig;
    /**
     * Object storage (SILO, the maintained MinIO fork). Optional and absent until
     * SILO is installed — never added to an existing config by default.
     */
    silo?: SiloServiceConfig;
    /** PostgreSQL web admin UI (pgAdmin). Optional — absent on older configs. */
    pgadmin?: AdminUiServiceConfig;
    /** MongoDB web admin UI (mongo-express). Optional — absent on older configs. */
    mongoExpress?: AdminUiServiceConfig;
  };
}

/** Per-site Laravel Reverb (WebSocket) settings. */
export interface SiteReverbConfig {
  enabled?: boolean;
  port?: number;
}

/** Laravel Octane application servers. */
export type OctaneServer = 'frankenphp' | 'swoole' | 'roadrunner';

/**
 * FrankenPHP worker mode for a PHP site: the app boots once and stays in memory
 * (`php_server { worker … }`), for a script written for it (`frankenphp_handle_request`,
 * Symfony's FrankenPHP runtime). Laravel uses Octane instead. Only rendered while
 * FrankenPHP is the web server.
 */
export interface SiteFrankenphpWorkerConfig {
  enabled?: boolean;
  /** Worker script, relative to the site root (default `public/index.php`). */
  file?: string;
  /** Worker threads; absent = FrankenPHP's default. */
  num?: number;
}

/** Per-site Laravel Octane: `php artisan octane:start`, proxied at the site's host. */
export interface SiteOctaneConfig {
  enabled?: boolean;
  port?: number;
  /** Explicit server; absent = OCTANE_SERVER from .env, else auto-detect. */
  server?: OctaneServer;
  /** `--workers`; absent = Octane's default (CPU count). */
  workers?: number;
}

export type SiteQueueWorkerMode = 'work' | 'listen';

/** Per-site Laravel queue worker (php artisan queue:work or queue:listen). */
export interface SiteQueueWorker {
  /** Stable id for pid/log/tracking keys. */
  id: string;
  /** User-chosen display name, e.g. "emails". */
  label: string;
  enabled?: boolean;
  /**
   * `listen` runs `queue:listen` (boots the app per job, so code edits apply
   * without a restart); absent = `queue:work`.
   */
  mode?: SiteQueueWorkerMode;
  /** queue:work {connection} argument (empty = default connection). */
  connection?: string;
  /** --queue=high,default (comma-separated queue names). */
  queue?: string;
  tries?: number;
  timeout?: number;
  sleep?: number;
  memory?: number;
  maxJobs?: number;
  /** Number of concurrent worker processes (default 1, max 10). */
  processes?: number;
  /**
   * Free-text extra `queue:work` arguments appended verbatim (shell-split on
   * whitespace, double quotes honoured). e.g. `--backoff=60,120,180 --max-time=3600`.
   */
  extraArgs?: string;
}

/** Restart policy for a supervised custom process. */
export type SiteProcessRestart = 'always' | 'on-failure' | 'never';

/**
 * Per-site user-defined long-running command (Node worker, artisan reverb,
 * `npm run …`, …). Supervised like queue workers: start with the site, restart
 * on crash per `restart`, stop with the app.
 */
export interface SiteProcess {
  /** Stable id for pid/log/tracking keys. */
  id: string;
  /** User-chosen display name (≤40 chars). */
  label: string;
  enabled?: boolean;
  /** Shell command to run (non-empty, no newlines, ≤1000 chars). */
  command: string;
  /** Working directory relative to the site root (default '.'). Must stay inside the root. */
  cwd?: string;
  /** Restart policy (default 'always'). */
  restart?: SiteProcessRestart;
  /** Extra env vars layered on the site PATH env. */
  env?: Record<string, string>;
}

/** Per-site Laravel scheduler (php artisan schedule:work). */
export interface SiteSchedulerConfig {
  enabled?: boolean;
}

/**
 * Per-site browser auto-refresh (issue #128): EnvKit watches the project files
 * and reloads the open tab on save. PHP sites only; absent = off.
 */
export interface SiteLiveReloadConfig {
  enabled?: boolean;
  /**
   * Also reload the site's OTHER open tabs after a write request (POST/PUT/
   * PATCH/DELETE) on it — a save in WP admin / a Laravel dashboard. Only
   * effective while `enabled`; absent = off.
   */
  database?: boolean;
  /** WordPress: tabs of the dashboard never reload; absent = off. */
  skip_admin?: boolean;
}

export type SiteFramework =
  | 'laravel'
  | 'wordpress'
  | 'generic'
  | 'nextjs'
  | 'nuxtjs'
  | 'vite'
  | 'angular'
  | 'node'
  /** Reverse proxy to a local port EnvKit does not manage (Docker, Go, Rust …). */
  | 'proxy';

/** Per-site Node dev-server (React/Vite/Next.js/Node) settings. */
/** Which runtime runs a Node site's dev/prod server. Default (absent) = Node via npm/pnpm/yarn. */
export type DevServerRuntime = 'node' | 'bun' | 'deno';

export interface SiteDevServerConfig {
  enabled?: boolean;
  /**
   * 'bun' runs the script with `bun run --bun <script>` (Bun's own runtime, not
   * just its package manager), 'deno' with `deno task <script>`. Absent/'node' =
   * the project's package manager on the resolved Node.
   */
  runtime?: DevServerRuntime;
  /** Port the dev server listens on (nginx proxies the .test host to it). */
  port?: number;
  /** npm script to run (defaults to "dev"). */
  script?: string;
  /** Read only: the command line it runs instead of a script (`laravel dev`, `./serve.sh`). */
  command?: string;
  /**
   * Serving mode for the site. 'dev' (default) runs the framework dev server with
   * HMR; 'prod' builds the project and serves the production output (static dist
   * for Vite/Angular/CRA, or a proxied prod server for Next.js/Nuxt/Express).
   */
  mode?: 'dev' | 'prod';
  /** npm script to run for a production build (defaults to "build"). */
  build_script?: string;
  /** npm script (or command) to start the production server (server frameworks). */
  start_script?: string;
  /** Override the built static output dir (relative to root) for static frameworks. */
  output_dir?: string;
  /** Port the production server listens on (proxied for server frameworks). */
  prod_port?: number;
}

/** Per-site TLS/SSL configuration. */
export interface SiteSslConfig {
  /** 'local' = self-signed .test cert (default); 'letsencrypt' = real ACME cert. */
  mode: 'local' | 'letsencrypt';
  /** ACME challenge type for Let's Encrypt. */
  challenge?: 'http-01' | 'dns-01';
  /** ACME account email (falls back to general.acme_email). */
  email?: string;
  /** DNS provider id for dns-01 (e.g. 'cloudflare' | 'manual'). */
  dns_provider?: string;
  /** Last known issuance state. */
  status?: 'none' | 'pending' | 'issued' | 'error';
  /** Epoch ms when the current cert was issued. */
  issued_at?: number;
  /** Epoch ms when the current cert expires (drives auto-renew). */
  expires_at?: number;
  /** Last issuance/renewal error message (surfaced in the UI). */
  last_error?: string;
}

export interface Site {
  name: string;
  hostname: string;
  /** Where a person opens it, with the web server's HTTPS port. Set by getSites(), never stored. */
  url?: string;
  root: string;
  doc_root: string;
  framework: SiteFramework;
  /**
   * Folder-derived PHP stack (CodeIgniter, Symfony, …) + its composer PHP
   * requirement. Informational only, recomputed on every load — never persisted.
   */
  stack?: PhpStackInfo;
  /**
   * Package.json-derived Node stack (NestJS) of a `node` site. Informational
   * only, recomputed on every load — never persisted.
   */
  nodeStack?: NodeStackInfo;
  /** Defaults to true when absent. */
  enabled?: boolean;
  /** Defaults to false when absent. */
  favorite?: boolean;
  /** dump()/dd() output from this site goes to the Dumps page. */
  dumps?: boolean;
  /**
   * Optional group title. Sites sharing a title are shown together under a
   * collapsible header on the Sites page; undefined = ungrouped. Pure
   * metadata — no vhost/hosts/SSL impact.
   */
  group?: string;
  /** Free-text notes about the project (#154). Metadata only, see shared/site-notes.ts. */
  notes?: string;
  /** Extra server_names beyond the primary hostname. */
  aliases?: string[];
  reverb?: SiteReverbConfig;
  /** Laravel Octane (long-running app server behind the vhost). */
  octane?: SiteOctaneConfig;
  /** FrankenPHP worker mode (non-Laravel PHP sites, FrankenPHP web server only). */
  frankenphp_worker?: SiteFrankenphpWorkerConfig;
  /** Node dev-server config (React/Vite/Next.js/Node sites). */
  dev_server?: SiteDevServerConfig;
  /** Managed Laravel queue workers for this site. */
  queue_workers?: SiteQueueWorker[];
  /** Managed Laravel scheduler for this site. */
  scheduler?: SiteSchedulerConfig;
  /**
   * Browser auto-refresh: a file watcher on the site root plus an injected
   * EventSource client (PHP auto_prepend_file) that reloads the tab on save.
   */
  live_reload?: SiteLiveReloadConfig;
  /** User-defined long-running commands supervised for this site. */
  processes?: SiteProcess[];
  /** Isolated PHP version for this site (empty/undefined = use the default). */
  php_version?: string;
  /** Local port a `proxy` site forwards to (127.0.0.1:<port>). */
  proxy_port?: number;
  /**
   * LAN ports (#190): nginx/Apache also serve the site over plain HTTP on this port,
   * bound to every IPv4 interface and answering any Host (settings/lan.rs). `lan_port` is the
   * first one, `lan_ports` the whole list when there are several.
   */
  lan_port?: number;
  lan_ports?: number[];
  /** The one site that this computer's IP address opens, on the web server's own HTTP port. */
  lan_ip?: boolean;
  /** URL-rewrite template for the nginx `location /` block (default derived from framework). */
  rewrite?: 'laravel' | 'wordpress' | 'static' | 'spa' | 'thinkphp';
  /** Raw extra nginx directives injected into the server block (advanced). */
  nginx_extra?: string;
  /**
   * Path prefixes forwarded to other loopback ports before the site's own
   * catch-all (any site type), e.g. /users → 127.0.0.1:4001. Rendered by nginx,
   * Apache and Caddy alike; skipped while asleep and for custom_config sites.
   * See shared/proxy-routes.ts.
   */
  proxy_routes?: ProxyRoute[];
  /**
   * Redirect plain-HTTP requests for this site to HTTPS (301), so a page and the
   * asset URLs an app builds from an https APP_URL share one origin (#149).
   * true = always, false = never, unset = follow `general.force_https`.
   * Share tunnels reach the web server over HTTPS, so they are never redirected.
   */
  force_https?: boolean;
  /**
   * Custom log files / glob patterns relative to the site root (#143), e.g.
   * `var/log/*.log`. Listed by the Logs views next to the logs EnvKit finds on
   * its own. Validated by shared/log-paths.ts (inside the project, log-like
   * file names only); envkit.json's `logs` adds to these at read time.
   */
  log_paths?: string[];
  /**
   * When true, EnvKit stops generating/regenerating this site's web-server vhost
   * and instead emits it ONCE into an included custom file the user fully owns
   * (custom SSL cert/key, any directives) — reloads never overwrite it. Works for
   * both nginx and apache. Toggle off to hand the vhost back to EnvKit.
   */
  custom_config?: boolean;
  /**
   * The subdomain this site is shared under (`<share_subdomain>.envkit.net`).
   * When set, the site's vhost ALSO answers for that hostname, so the tunnel can
   * forward the ORIGINAL public Host header — cloudflared sends no header
   * carrying it, so rewriting Host to .test made every absolute URL and redirect
   * point back at .test (issue #54).
   *
   * Deliberately a CONCRETE hostname per site rather than a shared `*.envkit.net`
   * wildcard. The wildcard was a leftover from the ngrok/quick-tunnel era, when
   * the public name was random and unknown until the tunnel came up; only one
   * site could hold it, because duplicate server_names across vhosts are
   * ambiguous. Named tunnels give us the name up front, so every site can carry
   * its own and any number of sites can be shared at once.
   *
   * Render-only — this name never gets a hosts-file entry or a certificate
   * (the tunnel connects with noTLSVerify). Kept after a share stops so
   * re-sharing does not need a re-render.
   */
  share_subdomain?: string;
  /**
   * HTTP basic auth on the SHARE host only (the `.test` host stays open). The
   * hashes are computed once when the credentials are set, so rendering stays
   * pure; the plaintext password never reaches this object (it lives only in
   * the site registry, for the Share dialog and re-sharing).
   */
  share_auth?: ShareAuthRender;
  /**
   * The random `<words>.trycloudflare.com` hostname of this site's LIVE Cloudflare
   * quick tunnel, so the vhost answers for it the same way it answers for
   * `share_subdomain` (a concrete name, Host passed through — #54).
   *
   * RUNTIME-ONLY, never persisted: the orchestrator overlays it from the running
   * tunnels whenever it (re)loads the site list (`withEphemeralShareHosts` in
   * render/share-split.ts). A quick tunnel is its cloudflared process, which dies
   * with the app, so a stored hostname could only ever be stale — deriving it
   * means there is nothing to clear at launch or after a crash. Every renderer
   * reads it through `sitePublicShareHosts`, never directly.
   */
  share_quick_host?: string;
  /**
   * The hostname of this site's LIVE Your own domain share. Runtime-only like
   * `share_quick_host`, and for the same reason (it lives as long as the process
   * and is overlaid the same way). Separate because a password covers it, and
   * never `share_subdomain`, which always means a name under envkit.net. No
   * hosts-file entry or certificate SAN either: sharing as `www.example.com` must
   * not point the developer's own machine at loopback.
   */
  share_own_host?: string;
  /**
   * Render-only, set by share-split.ts on a share host's own block: the site's
   * local hostnames, so that block can point links built from them at the public
   * host (render/share-rewrite.ts). Never stored.
   */
  share_local_hosts?: string[];
  /** Per-site TLS: local self-signed (default) or a real Let's Encrypt cert. */
  ssl?: SiteSslConfig;
  /**
   * Site Sleep (machine state, never exported): the site's background
   * processes (queue workers, scheduler, Reverb, Octane, dev server, custom
   * processes) are paused while true. Rules live in shared/site-sleep-rules.ts.
   */
  asleep?: boolean;
  /** ISO time the site was put to sleep. */
  asleep_since?: string;
  /** ISO time the site was added to EnvKit (Sites → Sort → Recently added); absent on older sites. */
  added_at?: string;
  /** ISO deadline set by "Wake for 1 hour"; the site re-sleeps after it unless visited recently. */
  wake_until?: string;
  /** false = never suggest sleeping this site (absent = suggest normally). */
  sleep_suggest?: boolean;
  /** Memory (RSS, bytes) its background processes used when it went to sleep, shown on the sleep page. */
  sleep_usage_bytes?: number;
}

/** Render-time view of a protected share's login: no plaintext password. */
export interface ShareAuthRender {
  user: string;
  /** `$apr1$…` (Apache MD5-crypt) for the nginx / Apache htpasswd file. */
  apr1: string;
  /** `$2a$10$…` / `$2b$10$…` for Caddy / FrankenPHP `basic_auth`. */
  bcrypt: string;
}
