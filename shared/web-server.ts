import type { DevConfig, WebServer } from './config-types';

export const WEB_SERVER_IDS: readonly WebServer[] = ['nginx', 'apache', 'caddy', 'frankenphp'];

/** Web servers driven by a Caddyfile (Caddy itself and FrankenPHP). */
export type CaddyEngine = 'caddy' | 'frankenphp';

export function isWebServerId(value: unknown): value is WebServer {
  return typeof value === 'string' && (WEB_SERVER_IDS as readonly string[]).includes(value);
}

export function isCaddyFamily(server: WebServer): server is CaddyEngine {
  return server === 'caddy' || server === 'frankenphp';
}

/** Unknown/missing → nginx (the historical default). */
export function coerceWebServer(value: unknown): WebServer {
  return isWebServerId(value) ? value : 'nginx';
}

export function activeWebServer(config: Pick<DevConfig, 'general'>): WebServer {
  return coerceWebServer(config.general?.web_server);
}

export function webServerLabel(server: WebServer): string {
  switch (server) {
    case 'apache':
      return 'Apache';
    case 'caddy':
      return 'Caddy';
    case 'frankenphp':
      return 'FrankenPHP';
    default:
      return 'Nginx';
  }
}

/**
 * Apache ships for Windows only (no macOS build); nginx, Caddy and FrankenPHP
 * run everywhere (FrankenPHP publishes a macOS arm64 binary and a Windows zip).
 */
export function webServerAvailable(server: WebServer, platform: NodeJS.Platform = process.platform): boolean {
  if (server === 'apache') return platform === 'win32';
  return true;
}

/** The `services.<id>` block that configures a web server. */
function webServerServiceConfig(
  config: Pick<DevConfig, 'services'>,
  server: WebServer,
): { binary?: string; port?: number; ssl_port?: number } | undefined {
  switch (server) {
    case 'apache':
      return config.services.apache;
    case 'caddy':
      return config.services.caddy;
    case 'frankenphp':
      return config.services.frankenphp;
    default:
      return config.services.nginx;
  }
}

export function webServerPorts(config: DevConfig, server: WebServer = activeWebServer(config)): { port: number; ssl_port: number } {
  const svc = webServerServiceConfig(config, server);
  return { port: svc?.port ?? 80, ssl_port: svc?.ssl_port ?? 443 };
}
