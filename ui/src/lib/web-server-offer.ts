import { webServerAvailable } from '../../../shared/web-server';
import type { WebServer } from '../../../shared/config-types';
import { isNewApp } from '@/lib/shell';

/**
 * Whether the window offers a web server on this platform. The classic engine's rule
 * (web-server.ts: Apache on Windows only) holds there; the new app also runs Apache on macOS
 * (its own httpd build, PHP through php-fpm), so it offers it there too.
 */
export function webServerOffered(id: WebServer, platform: NodeJS.Platform, newApp: boolean = isNewApp()): boolean {
  if (id === 'apache' && platform === 'darwin' && newApp) return true;
  return webServerAvailable(id, platform);
}
