// The engine's restart asks a web server's config check before it stops the running server. A page
// that restarts with stop + start skips it: Restart on Services → nginx took every site down on a
// broken vhost.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { expect, it } from 'vitest';

it('no page restarts a service with stop + start', () => {
  for (const file of ['pages/ServiceDetail.tsx', 'pages/Services.tsx', 'pages/Dashboard.tsx', 'tray.tsx']) {
    const src = readFileSync(resolve(__dirname, '../..', file), 'utf8');
    expect(src, file).not.toMatch(/service\.stop\([^\n]*\n(?!\s*else\b)[^\n]*service\.start\(/);
  }
  const page = readFileSync(resolve(__dirname, '../ServiceDetail.tsx'), 'utf8');
  expect(page).toContain('await envkit.service[verb](runtime);');
  expect(page).toContain('await envkit.service.restart(runtime);');
});
