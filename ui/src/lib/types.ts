/**
 * Renderer-side data shapes. The preload bridge types most IPC returns as
 * `unknown`; these interfaces describe what the engine actually sends so the
 * React components can consume it with types. Cast at the IPC boundary.
 */

export interface RuntimeService {
  name: string;
  state: 'running' | 'stopped' | 'not_configured' | string;
  port?: string;
  message?: string;
  pid?: number;
  /**
   * 'php-isolated' marks a per-version php-cgi entry (name `php-fpm-<version>`, or
   * `php-<version>` from the new app's bridge);
   * 'mysql-instance' an extra MySQL/MariaDB server running next to the active one
   * (name `mysql-<version>`, #105).
   */
  kind?: 'php-isolated' | 'mysql-instance';
  /** Full version for the per-version kinds (e.g. "8.1.34", "5.7.44"). */
  version?: string;
}

export interface VersionOption {
  version: string;
  label: string;
}

export interface BundledService {
  id: string;
  name: string;
  description: string;
  installed: boolean;
  installedVersion?: string;
  /** Newer catalog version than the installed one (engine BundledServiceStatus). */
  hasUpdate?: boolean;
  latestVersion?: string | null;
  /** The system's package manager installs, updates and removes it (the new app on Linux:
   *  the distro's PHP-FPM, nginx, MariaDB…); EnvKit offers no Update/Uninstall for it. */
  systemPackages?: boolean;
  /** The new app: any released version can be typed and installed (a URL template in envkitd,
   *  the checksum from GitHub). Electron decides by CUSTOM_VERSION_SERVICES instead. */
  typedVersions?: boolean;
  /** PHP only: versions are installed but none is the default (none could start on this PC
   *  when the engine last checked); no PHP runs until one is made the default. */
  noDefault?: boolean;
  /** PostgreSQL (new app): the newer minor of the active major, which Update moves the data to. */
  patchUpdate?: string;
  /** PostgreSQL (new app): the newest higher major, offered as a guided upgrade (never automatic). */
  majorUpgrade?: string;
  versions: VersionOption[];
}

export interface Site {
  name: string;
  hostname: string;
  /** The real internet names among the domain and aliases (shop.com), per envkitd. */
  publicNames?: string[];
  /** The user turned on Use on this computer: `publicNames` open this site here (hosts file). */
  publicHosts?: boolean;
  /** Saved names under a domain EnvKit itself needs (github.com): never mapped or certified, per envkitd. */
  reservedNames?: string[];
  /** Where a person opens it, with the web server's HTTPS port. */
  url?: string;
  framework: string;
  /** Folder-derived PHP stack (informational; see shared/php-stack.ts). */
  stack?: import('@shared/php-stack').PhpStackInfo;
  /** Package.json-derived Node stack, e.g. NestJS (see shared/node-stack.ts). */
  nodeStack?: import('@shared/node-stack').NodeStackInfo;
  /** Reverse-proxy target port (framework 'proxy'). */
  proxy_port?: number;
  /** Absolute project root (where commands run); doc_root may be a subfolder. */
  root: string;
  doc_root: string;
  /** The document root as stored (relative or absolute); '' = picked automatically. Absent
   *  when the engine doesn't say (Electron), and the editor then starts from doc_root. */
  doc_root_custom?: string;
  enabled?: boolean;
  favorite?: boolean;
  /** dump()/dd() output from this site goes to the Dumps page. */
  dumps?: boolean;
  /** Browser live reload on save (Site → Overview → Live reload). */
  live_reload?: { enabled?: boolean; database?: boolean; skip_admin?: boolean } | null;
  octane?: { enabled?: boolean } | null;
  /**
   * Background-process configs as the engine's registeredToSite sends them —
   * typed only as far as the shared Site Sleep rules read them
   * (shared/site-sleep-rules.ts → hasBackgroundProcesses).
   */
  queue_workers?: { id?: string; enabled?: boolean }[] | null;
  processes?: { id?: string; enabled?: boolean }[] | null;
  scheduler?: { enabled?: boolean } | null;
  reverb?: { enabled?: boolean } | null;
  /** Group title (sites sharing one form a section on the Sites page). */
  group?: string;
  /** Free-text notes about the project (#154), see shared/site-notes.ts. */
  notes?: string;
  /** Pinned PHP version for this site (isolated php-cgi when non-default). */
  php_version?: string;
  /** `php_version` isn't installed: the site runs on the default PHP. */
  php_missing?: boolean;
  rewrite?: 'laravel' | 'wordpress' | 'static' | 'spa' | 'thinkphp' | 'phpbb';
  nginx_extra?: string;
  /** Path prefixes forwarded to other local ports (see shared/proxy-routes.ts). */
  proxy_routes?: import('@shared/proxy-routes').ProxyRoute[];
  force_https?: boolean;
  /** Custom log files / globs relative to the site root (see shared/log-paths.ts). */
  log_paths?: string[];
  custom_config?: boolean;
  dev_server?: {
    enabled?: boolean;
    port?: number;
    script?: string;
    mode?: 'dev' | 'prod';
    build_script?: string;
    start_script?: string;
    output_dir?: string;
    prod_port?: number;
  };
  ssl?: {
    mode: 'local' | 'letsencrypt';
    challenge?: 'http-01' | 'dns-01';
    email?: string;
    dns_provider?: string;
    status?: 'none' | 'pending' | 'issued' | 'error';
    issued_at?: number;
    expires_at?: number;
    last_error?: string;
  };
  /** Site Sleep: background processes paused (see shared/site-sleep-rules.ts). */
  asleep?: boolean;
  /**
   * Rust app only (#268): a Laravel for Rust / Go or HydePHP project with nothing running yet.
   * `prepare` = linked, never prepared; `off` = its server was turned off. Overview → Prepare starts it.
   * `start` = a Node project auto-park found: none of its code has run, Start turns its dev server on.
   * `refused` = its folder can't be a site (EnvKit's data folder, a drive, a system folder): not served.
   */
  not_ready?: 'prepare' | 'off' | 'start' | 'refused';
  /** The engine's sentence for `refused`, in English. */
  refused_why?: string;
  /** ISO time the site was put to sleep. */
  asleep_since?: string;
  /** ISO time the site was added to EnvKit; absent on sites added before it was recorded. */
  added_at?: string;
  /** ISO "Wake for 1 hour" deadline. */
  wake_until?: string;
  /** It goes back to sleep at `wake_until`; without it that time means nothing (sites from before 1.0.16). */
  resleep?: boolean;
  /** false = never suggest sleeping this site. */
  sleep_suggest?: boolean;
  /** Memory (RSS, bytes) its background processes used when it went to sleep (sleep page). */
  sleep_usage_bytes?: number;
}

export interface WebPortConflict {
  message: string;
  port: number;
  pid: number;
  exe: string;
  process: string;
  /** EnvKit's own leftover (new app); false: another program. */
  ours?: boolean;
}

/** A web server that also runs next to the active one, on its own ports (#234). */
export interface ExtraWebServer {
  id: 'nginx' | 'apache' | 'caddy' | 'frankenphp';
  label: string;
  http: number;
  https: number;
}

export interface ExtraSiteUrl {
  server: ExtraWebServer['id'];
  label: string;
  url: string;
  httpUrl: string;
}

export interface Status {
  services: RuntimeService[];
  /** #234: the web servers turned on with "Also run on its own ports" (absent on older engines). */
  extraWebServers?: ExtraWebServer[];
  bundledServices: BundledService[];
  sites: Site[];
  warnings?: string[];
  /** A MySQL/MariaDB data move a launch couldn't finish (null when none): its panel offers Discard. */
  mysqlCarry?: {
    from?: string;
    to?: string;
    state?: string;
    unreadable?: boolean;
    /** No journal, but a copy EnvKit made is still in place: an unfinished move (Discard). */
    evidence?: boolean;
    /** A finished move's marker EnvKit couldn't remove (message names the file). */
    orphan?: boolean;
    message: string;
    /** "finish" for a committed move, "discard" before the commit. */
    action?: 'finish' | 'discard';
    canAct?: boolean;
    reason?: string | null;
    /** The private upgrade server is still running on the copy ("Stop it"). */
    serverRunning?: boolean;
  } | null;
  /** A non-EnvKit web server holding :80/:443 (null when clear). */
  portConflict?: WebPortConflict | null;
  ssl?: { trusted: boolean; caCertPath: string };
  dataDir?: string;
  configPath?: string;
  projectsDir?: string;
  logsDir?: string;
  hostsPath?: string;
}

export interface AppConfig {
  general?: {
    web_server?: string;
    tld?: string;
    path_in_env?: boolean;
    path_env_selected?: string[];
    start_minimized?: boolean;
    close_to_tray?: boolean;
    show_dock_icon?: boolean;
    autostart?: boolean;
    launch_on_login?: boolean;
    xdebug?: boolean;
    xdebug_breakpoints?: boolean;
    php_auto_restart?: boolean;
    php_project_error_log?: boolean;
    force_https?: boolean;
    enhanced_terminal?: boolean;
    /** macOS: the terminal app Site → Terminal opens (Tools → Terminal). Unset = Terminal.app. */
    terminal_app?: string;
    /** Browser EnvKit opens links in (Settings → Startup → Browser). Unset = the system default. */
    browser?: string;
    clink_autorun?: boolean;
    hardware_acceleration?: boolean;
    free_hidden_window?: boolean;
    /** Settings → General → Tray icon (1.0.2). Unset = colour, monochrome on macOS. */
    tray_icon?: 'color' | 'mono';
    /** Settings → General → Updates: which updates open the notice. Unset = all. */
    update_notices?: 'all' | 'weekly' | 'required';
    reduce_effects?: boolean;
    supporter?: boolean;
    supporter_token?: string;
    supporter_theme?: string;
    app_icon?: string;
    hidden_sites?: string[];
    hidden_services?: string[];
    sites_sort?: string;
    sites_order?: string[];
    lan_access?: boolean;
    /** Settings → General → About: usage data and error reports. Unset = on; only false is stored. */
    telemetry?: boolean;
    vibrancy?: boolean;
    sleep_suggest_days?: number;
    default_site?: string;
    preferred_editor?: string;
    preferred_editor_overrides?: Record<string, string>;
    auto_park?: boolean;
    default_serve_mode?: 'dev' | 'prod';
    acme_email?: string;
    github_token?: string;
    cmder_alias?: string;
    proxy_url?: string;
    ca_cert_path?: string;
    dns_resolver?: 'auto' | 'on' | 'off';
    dns_resolver_port?: number;
  };
  services?: Record<string, { enabled?: boolean; path?: string; hostname?: string; port?: number }>;
}

export interface SiteDetail extends Site {
  root: string;
  /** Share card note when visitors may still get .test links (engine/render/share-rewrite.ts). */
  shareLinksNote?: 'custom' | 'caddy' | 'nginx-update' | null;
  url: string;
  envPath?: string;
  laravelLogPath?: string;
  laravelLogId?: string;
  hasArtisan?: boolean;
  aliases?: string[];
  defaultHostname: string;
  php_version?: string;
  /** `php_version` isn't installed: the site runs on the default PHP. */
  php_missing?: boolean;
  /** True for Node/React/Next.js sites (served by proxying a dev server). */
  isNode?: boolean;
  /** True for reverse-proxy sites (hostname → 127.0.0.1:proxyPort, nothing on disk). */
  isProxy?: boolean;
  proxyPort?: number | null;
  /** LAN ports (#190): plain HTTP on every IPv4 interface; empty when off. */
  lanPorts?: number[];
  /** The one site `http://<LAN IPv4>` itself opens. */
  lanIp?: boolean;
  /** What is served now: `http://<LAN IPv4>` when `lanIp`, then `:<port>` for each port; per LAN address, private ranges first. */
  lanPortUrls?: string[];
  /** #234: the same site through each web server that also runs on its own ports. */
  extraUrls?: ExtraSiteUrl[];
  devServer?: { enabled?: boolean; runtime?: 'node' | 'bun' | 'deno'; port?: number; script?: string; command?: string } | null;
  devServerStatus?: { name: string; state: string; pid?: number; message?: string };
  /** Laravel Reverb (WebSockets). */
  hasReverb?: boolean;
  reverb?: { enabled?: boolean; port?: number } | null;
  reverbStatus?: { name: string; state: string; pid?: number; message?: string };
  reverbEnvSuggestionText?: string | null;
  /** Laravel Octane (long-running app server behind the vhost). */
  hasOctane?: boolean;
  octane?: { enabled?: boolean; port?: number; server?: 'frankenphp' | 'swoole' | 'roadrunner'; workers?: number } | null;
  octaneStatus?: { name: string; state: string; pid?: number; message?: string };
  /** The server Octane would start with right now (explicit → .env → auto). */
  octaneServer?: 'frankenphp' | 'swoole' | 'roadrunner' | null;
  frankenphpInstalled?: boolean;
  redisEnabled?: boolean;
  /** Managed Laravel queue workers. */
  queueWorkers?: {
    id: string;
    label: string;
    enabled?: boolean;
    mode?: 'work' | 'listen';
    connection?: string;
    queue?: string;
    tries?: number;
    timeout?: number;
    sleep?: number;
    memory?: number;
    maxJobs?: number;
    processes?: number;
    extraArgs?: string;
  }[];
  scheduler?: { enabled?: boolean } | null;
  /** Browser auto-refresh on save (PHP sites, #128). */
  liveReload?: { enabled?: boolean; database?: boolean; skip_admin?: boolean } | null;
  /** 'vite' = Laravel's Vite dev server owns reloads right now. */
  liveReloadStatus?: 'off' | 'watching' | 'vite';
  /** False for Node/proxy sites and custom-config vhosts. */
  liveReloadAvailable?: boolean;
  /** "Debug automatically when PhpStorm has breakpoints" for this site (#192). */
  xdebugBreakpoints?: {
    /** general.xdebug_breakpoints */
    settingOn: boolean;
    /** Why it does not apply right now; null = it does. */
    blocker:
      | 'setting-off'
      | 'xdebug-off'
      | 'xdebug-missing'
      | 'web-server'
      | 'not-php'
      | 'custom-config'
      | 'octane'
      | 'php-version'
      | 'disabled'
      | null;
    /** The project's .idea/workspace.xml has enabled PHP line breakpoints. */
    hasBreakpoints: boolean;
    /** Every request to the site goes to the Xdebug PHP right now. */
    debugging: boolean;
    /** Default PHP version (the one with the Xdebug PHP). */
    phpVersion: string;
  };
  /** FrankenPHP worker mode as saved for the site. */
  frankenphpWorker?: { enabled?: boolean; file?: string; num?: number } | null;
  /** True while FrankenPHP serves the site in worker mode right now. */
  frankenphpWorkerActive?: boolean;
  /** Why the worker was taken out after failing to boot (classic mode until saved again). */
  frankenphpWorkerError?: string | null;
  /** True when FrankenPHP is the selected web server. */
  frankenphpActive?: boolean;
  /** User-defined long-running commands. */
  processes?: {
    id: string;
    label: string;
    enabled?: boolean;
    command: string;
    cwd?: string;
    restart?: 'always' | 'on-failure' | 'never';
    env?: Record<string, string>;
  }[];
  workersStatus?: {
    queueWorkers: {
      workerId: string;
      label: string;
      running: number;
      total: number;
      state: 'running' | 'stopped' | 'partial';
    }[];
    scheduler: { name: string; state: string; pid?: number; message?: string };
    processes?: {
      id: string;
      label: string;
      running: boolean;
      pid?: number;
      restarts: number;
      lastExit: number | null;
    }[];
  };
}

export interface VersionInfo {
  installed: boolean;
  active: boolean;
  version: string;
  path: string;
}

export interface LogSource {
  id: string;
  label: string;
  kind: string;
  /** File size in bytes; null when the file doesn't exist yet. */
  size?: number | null;
  path?: string;
  /** Follows the newest file of a daily-rotated channel. */
  logical?: boolean;
  /** Last modified, epoch ms. */
  mtime?: number;
}

export interface PhpExtension {
  name: string;
  enabled: boolean;
  recommended?: boolean;
  /** Compiled into the binary (macOS static build): always on, not toggleable. */
  builtin?: boolean;
}

export interface PeclPackage {
  iniName: string;
  label: string;
  peclName: string;
  dllPresent: boolean;
  enabled: boolean;
  /** Native runtime the extension needs beyond PHP (Oracle client, ODBC driver). */
  requires?: string;
  /** Set when no build exists for this PHP build / OS (a loader, or a PECL package with no
   * Windows build for this PHP minor yet: `noBuild`). */
  unavailable?:
    | { reason: 'os' | 'legacyBuild' | 'external' }
    | { reason: 'version'; version: string; supported: string }
    | { reason: 'noBuild'; version: string };
}

export interface PeclInfo {
  build?: { version: string; variantKey: string; zendModuleApi?: string };
  packages: PeclPackage[];
}

/** A save-settings response can echo back fresh config/status. */
export interface SaveResult {
  config?: AppConfig;
  status?: Status;
}
