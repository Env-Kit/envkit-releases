import { describe, expect, it } from 'vitest';
import { calmNoticeTone, errorToastIsReported, isEnvironmentError } from '../environment-errors';
import { fromEnvironmentError, prettifyError } from '../../ui/src/lib/pretty-error';

describe('environment errors drop "our team has been notified"', () => {
  it('matches both cmd AutoRun block messages, wrapped by the IPC prefix too', () => {
    const key = 'HKEY_CURRENT_USER\\Software\\Microsoft\\Command Processor\\AutoRun';
    for (const lead of ["MariaDB can't create its data folder", 'MariaDB may be failing']) {
      const msg = `${lead} because cmd.exe's AutoRun is broken. The command in ${key} prints an error every time cmd.exe starts.`;
      expect(isEnvironmentError(msg)).toBe(true);
      expect(errorToastIsReported(`Error invoking remote method 'envkit:service:start': Error: ${msg}`)).toBe(false);
    }
  });

  it('leaves out a refused dev server port, and keeps the allowed range readable', () => {
    const range = 'Port 80 is outside the range for a dev server. Enter a port from 1024 to 65535, or leave it empty for a free one.';
    const taken = "port 80 can't be used for a dev server (below 1024, or used by EnvKit or another site)";
    for (const msg of [range, taken]) expect(errorToastIsReported(`Error invoking remote method 'envkit:sites:setDevServer': Error: ${msg}`)).toBe(false);
    expect(prettifyError(new Error(range))).toBe(range);
    expect(errorToastIsReported('app-dev exited while starting (exit status: 1)')).toBe(true);
  });

  it('leaves out one port refused for HTTP and HTTPS, and keeps a real nginx failure', () => {
    const refused = "Nginx HTTP port 8080 is also Nginx HTTPS's port. Pick another port for Nginx in Settings → Ports.";
    expect(errorToastIsReported(`Error invoking remote method 'envkit:ports:set': Error: ${refused}`)).toBe(false);
    expect(prettifyError(new Error(refused))).toBe(refused);
    expect(
      errorToastIsReported(
        'nginx exited while starting (exit status: 1): nginx: [emerg] a duplicate listen 0.0.0.0:8080 in ~/Library/Application Support/envkit/conf/nginx/nginx.conf:37',
      ),
    ).toBe(true);
  });

  it('leaves out a port refused because another EnvKit service has it', () => {
    const refused = "nginx port 8000 is also MariaDB's port. Pick another port for nginx in Settings → Ports.";
    expect(errorToastIsReported(`Error invoking remote method 'envkit:ports:set': Error: ${refused}`)).toBe(false);
    expect(prettifyError(new Error(refused))).toBe(refused.replace(/^nginx/, 'Nginx'));
    expect(errorToastIsReported("nginx didn't start on port 8000: port 8000 is in use by pid 14548 (~\\AppData\\Local\\envkit\\services\\mysql\\11.8.10\\bin\\mariadbd.exe)")).toBe(true);
  });

  it('leaves out a MySQL port refused because another EnvKit service has it', () => {
    const refused = "MySQL/MariaDB 8.4.3 port 80 is also Apache's port. Pick another port for MySQL/MariaDB 8.4.3.";
    expect(errorToastIsReported(`Error invoking remote method 'envkit:mysql:saveSettings': Error: ${refused}`)).toBe(false);
    expect(prettifyError(new Error(refused))).toBe(refused);
  });

  it('leaves out a refused LAN access change (#184)', () => {
    expect(
      errorToastIsReported(
        "Error invoking remote method 'envkit:ports:set': Error: macOS only lets an administrator bind 127.0.0.1 to a port below 1024, and the web server uses port 80.",
      ),
    ).toBe(false);
  });

  it('leaves out a refused public site TLD (envkit-releases#256)', () => {
    expect(
      errorToastIsReported(
        `Error invoking remote method 'envkit:general:setTld': Error: ".com" can't be the site TLD: EnvKit couldn't add its names to the hosts file, so no site would open. Use .test (or .localhost, .local, .internal, .home.arpa), or one label of your own that isn't a public TLD, like .dev or .lan.`,
      ),
    ).toBe(false);
    expect(errorToastIsReported('Save TLD: could not write the vhosts')).toBe(true);
  });

  it('matches engine [diag] facts, a foreign port holder, permissions and a full disk', () => {
    for (const msg of [
      'mysql: exited with code 1\n[diag] comSpecProbe=autorun-output; dataDirAttrs=R',
      'nginx: port 80 is in use by Skype (PID 4412), which is not part of EnvKit. Quit Skype or change the port.',
      "mysql: port 3306 is still held by EnvKit's mysql 11.8.2 (PID 99), a different installed version than the one selected.",
      "EPERM: operation not permitted, rename 'C:\\Users\\x\\AppData\\Local\\envkit\\a'",
      'Access is denied.',
      'ENOSPC: no space left on device, write',
      'getaddrinfo ENOTFOUND github.com',
    ]) {
      expect(errorToastIsReported(msg), msg).toBe(false);
    }
  });

  it('keeps the line for ordinary failures (a code bug still gets reported)', () => {
    expect(errorToastIsReported("TypeError: Cannot read properties of undefined (reading 'port')")).toBe(true);
    expect(errorToastIsReported('php-fpm: exited with code 3221225477')).toBe(true);
    expect(errorToastIsReported('Site name must be unique')).toBe(true);
  });

  it('keeps Site Sleep refusals unreported as before', () => {
    expect(errorToastIsReported("blog uses a custom vhost, so it can't show the sleep page")).toBe(false);
  });

  it('remembers prettified environment texts (the [diag] line is stripped from them)', () => {
    const text = prettifyError(new Error('mariadb: exited with code 1\n[diag] comSpecProbe=autorun-output'));
    expect(text).not.toContain('[diag]');
    expect(fromEnvironmentError(text)).toBe(true);
    expect(fromEnvironmentError(`Start MariaDB: ${text}`)).toBe(true);
    expect(fromEnvironmentError(prettifyError(new Error('unexpected token in JSON')))).toBe(false);
  });
});

describe('calm notices: expected outcomes the engine returns as errors', () => {
  it('Start FTP with no user is an info notice', () => {
    expect(calmNoticeTone("Error occurred in handler for 'envkit:services:start': Error: Add an FTP user first: Services → FTP → Settings → Users.")).toBe('info');
  });
  it('a database kept on purpose on delete is a warning', () => {
    expect(calmNoticeTone("Database owntest (mysql) was not dropped: it is on your own MySQL on port 3306, not EnvKit's server, so it was kept. Drop it there if you no longer need it.")).toBe('warn');
    expect(calmNoticeTone('Database shop (mysql) was not dropped: site "shop2" also uses it, so it was kept.')).toBe('warn');
  });
  it('another program on the port is a warning without "notified" (start and Diagnose & repair)', () => {
    const start = String.raw`Start Mercure: Port 3700 is in use by pid 27560 (C:\Program Files\nodejs\node.exe), which is not part of EnvKit. Stop it, or pick another port in Settings → Ports.`;
    const repair = "node.exe (PID 27560) on port 3700 is not one of EnvKit's programs, so EnvKit won't stop it. Quit it yourself, then repair again.";
    for (const msg of [start, repair]) {
      expect(calmNoticeTone(msg)).toBe('warn');
      expect(errorToastIsReported(msg)).toBe(false);
    }
  });
  it('no wording of a taken port says "notified"', () => {
    for (const msg of [
      'port 6390 is in use by another program. Stop it, or pick another port in Settings → Ports.',
      'port 80 is in use by Windows itself (the System process, PID 4: HTTP.sys, …)',
      'listen EADDRINUSE: address already in use 127.0.0.1:3000',
      'listen tcp 127.0.0.1:2019: bind: Only one usage of each socket address (protocol/network address/port) is normally permitted.',
    ]) {
      expect(errorToastIsReported(msg)).toBe(false);
      expect(fromEnvironmentError(prettifyError(new Error(msg)))).toBe(true);
    }
    // EnvKit's own leftover is ours to fix.
    expect(errorToastIsReported(String.raw`port 3306 is in use by pid 4242 (C:\ProgramData\envkit\services\mysql\bin\mysqld.exe)`)).toBe(true);
  });
  it('starting a web server that is not the selected one is an info notice', () => {
    const msg = 'Caddy was not started: Nginx is the selected web server. To use Caddy, switch to it in Settings → Web server, or turn on “Also run on its own ports” there to run both.';
    expect(calmNoticeTone(msg)).toBe('info');
    expect(calmNoticeTone('Caddy is the selected web server, but it is not installed.')).toBeNull();
  });
  it('real failures stay errors', () => {
    expect(calmNoticeTone('Database shop (mysql) was not dropped: Access denied')).toBeNull();
    expect(calmNoticeTone('Port 21 is in use by another program')).toBeNull();
  });
});
