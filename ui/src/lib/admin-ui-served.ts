import { coerceWebServer } from '../../../shared/web-server';

/**
 * pgAdmin and mongo-express are opened through the web server, and Apache has no vhost for them
 * (rust apache.rs, "Not yet"): their address answers with a 404 there.
 */
export function adminUiNotServed(kind: string, webServer: string | undefined): boolean {
  return (kind === 'pgadmin' || kind === 'mongo-express') && coerceWebServer(webServer) === 'apache';
}
