// Every page the Tauri shell loads talks to the shell over Tauri's IPC (http://ipc.localhost on
// Windows, ipc: on macOS/Linux). The tray popover and log windows had no connect-src, so
// default-src 'self' refused the IPC fetch and every call fell back to postMessage, logging
// "Refused to connect … http://ipc.localhost/envkit_op".
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { describe, expect, it } from 'vitest';

function sourcesOf(name: string, page: string): string[] {
  const html = readFileSync(resolve(__dirname, '../../..', page), 'utf8');
  const csp = /http-equiv="Content-Security-Policy"\s+content="([^"]+)"/.exec(html)?.[1] ?? '';
  const directive = csp.split(';').map((d) => d.trim()).find((d) => d.startsWith(`${name} `));
  return directive ? directive.split(/\s+/).slice(1) : [];
}

describe('page CSP allows Tauri IPC', () => {
  for (const page of ['index.html', 'tray.html', 'log.html', 'ssh.html', 'files.html']) {
    it(page, () => {
      const sources = sourcesOf('connect-src', page);
      expect(sources).toContain('ipc:');
      expect(sources).toContain('http://ipc.localhost');
    });
  }
});

// The Mail page's frame inherits this policy: without `http:` the logo of an app on
// http://localhost:8000, and the images Mailpit itself serves, stayed broken in a mail.
it('the page of the mail preview allows images over http', () => {
  expect(sourcesOf('img-src', 'index.html')).toEqual(expect.arrayContaining(['data:', 'https:', 'http:']));
});
