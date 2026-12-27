import { describe, expect, it } from 'vitest';
import { portConflict, switchFailure, switchRolledBack } from '../port-conflict';
import { portKeyService, portsNotStarted, untriedPorts } from '../port-save';
import type { Status } from '../types';

const HEAD = "Error occurred in handler for 'envkit:ports:set': Error: The ports are saved, but not every service came back on them:\n\n";
const FOREIGN = String.raw`port 6390 is in use by pid 4412 (C:\laragon\bin\redis\redis-server.exe), which is not part of EnvKit. Stop it, or pick another port in Settings → Ports.`;

describe('a port save that left a service stopped', () => {
  it('names each service, its port and its own reason', () => {
    const down = portsNotStarted(`${HEAD}Redis didn't start on port 6390: ${FOREIGN}\n\nMailpit didn't start on port 1026, 8026: mailpit exited while starting\nlast log line`);
    expect(down).toEqual([
      { name: 'Redis', port: '6390', reason: FOREIGN },
      { name: 'Mailpit', port: '1026, 8026', reason: 'mailpit exited while starting\nlast log line' },
    ]);
    expect(portConflict(down[0].reason)?.holder).toBe('Laragon');
    expect(portConflict(down[1].reason)).toBeNull();
  });

  it('leaves every other error alone', () => {
    expect(portsNotStarted('Port 6390 is outside the range')).toEqual([]);
  });

  it('knows the service of a port key', () => {
    expect(['nginxSsl', 'frankenphpHttp', 'mailpitUi', 'rustfsConsole', 'opensearchTransport', 'rabbitmqManagement', 'redis', 'php'].map(portKeyService)).toEqual([
      'nginx', 'frankenphp', 'mailpit', 'rustfs', 'opensearch', 'rabbitmq', 'redis', 'php',
    ]);
  });

  it('looks only at the ports of installed services that are stopped', () => {
    const status = {
      services: [
        { name: 'redis', state: 'stopped' },
        { name: 'mysql', state: 'running' },
        { name: 'postgres', state: 'not_configured' },
        { name: 'php-fpm', state: 'error' },
      ],
      bundledServices: [
        { id: 'redis', name: 'Redis', installed: true },
        { id: 'mysql', name: 'MySQL', installed: true },
        { id: 'postgres', name: 'PostgreSQL', installed: false },
        { id: 'php', name: 'PHP', installed: true },
      ],
    } as unknown as Status;
    expect(untriedPorts({ redis: 6390, mysql: 3390, postgres: 5490, php: 9100 }, status)).toEqual([
      { name: 'Redis', port: 6390 },
      { name: 'PHP', port: 9100 },
    ]);
    expect(untriedPorts({ redis: 6390 }, null)).toEqual([]);
  });
});

it('reads a web server switch that went back, and not one that could not', () => {
  const back = `Error occurred in handler for 'envkit:services:setWebServer': Error: Caddy didn't start, so the web server stays Nginx: port 2019 is in use by pid 4242 (C:\\x\\caddy.exe), which is not part of EnvKit. Caddy needs port 2019 to load its config, and this port can't be changed.`;
  expect(switchRolledBack(back)).toEqual({ server: 'Caddy', previous: 'Nginx' });
  expect(portConflict(back)).toEqual({ port: 2019, holder: 'caddy.exe', system: false });
  expect(switchRolledBack("Caddy didn't start: port 80 is in use — and going back to Nginx failed too, so no web server may be running: x")).toBeNull();
});

// 1.0.15 leftover: a failed web server switch read English in the Arabic window.
it('reads every refusal of a web server switch, so each is translated', () => {
  expect(switchFailure("Error: Caddy didn't start, so the web server stays Nginx: exited with code 1")).toEqual({ kind: 'didntStart', server: 'Caddy', previous: 'Nginx', reason: 'exited with code 1' });
  expect(switchFailure('Apache refused its config, so the web server stays Nginx: Syntax error on line 3')).toEqual({ kind: 'refused', server: 'Apache', previous: 'Nginx', reason: 'Syntax error on line 3', vhost: undefined });
  expect(switchFailure('Apache refused its config, so the web server stays Nginx: bad line — the Custom config vhost of site "shop" (C:\\conf (x)\\shop.conf) is the cause. Fix that file, or turn off Custom config for that site, then switch again.')).toEqual({
    kind: 'refused', server: 'Apache', previous: 'Nginx', reason: 'bad line', vhost: { site: 'shop', file: 'C:\\conf (x)\\shop.conf' },
  });
  expect(switchFailure("Caddy can't become the web server yet: port 80 is shared")).toEqual({ kind: 'clash', server: 'Caddy', reason: 'port 80 is shared' });
  expect(switchFailure("Caddy didn't start: a — and going back to Nginx failed too, so no web server may be running: b")).toEqual({ kind: 'stranded', server: 'Caddy', reason: 'a', previous: 'Nginx', back: 'b' });
  expect(switchFailure('Something else')).toBeNull();
});
