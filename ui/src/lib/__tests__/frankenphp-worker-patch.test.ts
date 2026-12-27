import { describe, expect, it } from 'vitest';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { workerFieldsPatch, workerModeOffered, workerTogglePatch } from '../frankenphp-worker-patch';

const source = (p: string) => readFileSync(resolve(__dirname, p), 'utf8');

// Site → Run showed the worker mode switch on
// Laravel (Rust), Laravel (Go) and HydePHP sites, and the engine refused it.
const REFUSED =
  "Error occurred in handler for 'envkit:sites:setFrankenphpWorker': Error: Worker mode is only available for PHP sites";

describe('workerModeOffered', () => {
  it('is never offered on a framework the engine refuses', () => {
    const engine = source('../../../../crates/envkit-core/src/services/frankenphp_worker.rs');
    expect(engine).toContain(`"${REFUSED.split('Error: ')[1]}"`);
    const list = /pub const NODE_FRAMEWORKS: &\[&str\] = &\[([^\]]+)\]/.exec(
      source('../../../../crates/envkit-core/src/sites/framework.rs'),
    );
    const refused = [...(list?.[1] ?? '').matchAll(/"([^"]+)"/g)].map((m) => m[1]);
    expect(refused).toEqual(expect.arrayContaining(['vite', 'laravel-rust', 'laravel-go', 'hyde']));
    for (const framework of [...refused, 'proxy']) {
      expect(workerModeOffered({ framework }), framework).toBe(false);
    }
    expect(workerModeOffered({ framework: 'generic', isProxy: true })).toBe(false);
  });

  it('stays on PHP sites', () => {
    for (const framework of ['laravel', 'wordpress', 'symfony', 'php', 'generic']) {
      expect(workerModeOffered({ framework }), framework).toBe(true);
    }
  });

  it('decides whether the site page shows the section', () => {
    expect(source('../../pages/SiteDetail.tsx')).toMatch(
      /\{workerModeOffered\(detail\) && \(\s*<FrankenphpWorkerSection/,
    );
  });
});

describe('workerTogglePatch', () => {
  // The worker script was public/worker.php, but on start EnvKit still looked for
  // public/index.php. The toggle saved only `enabled`, so a script typed but
  // not saved yet was dropped and the engine fell back to public/index.php.
  it('turning on saves the script and threads as typed', () => {
    expect(workerTogglePatch(true, ' public/worker.php ', '4')).toEqual({
      enabled: true,
      file: 'public/worker.php',
      num: 4,
    });
  });

  it('turning on with empty inputs keeps the defaults', () => {
    expect(workerTogglePatch(true, '', '  ')).toEqual({ enabled: true, file: null, num: null });
  });

  it('turning off changes nothing else', () => {
    expect(workerTogglePatch(false, 'public/worker.php', '4')).toEqual({ enabled: false });
  });
});

describe('workerFieldsPatch', () => {
  it('passes a non-number through for the engine to refuse', () => {
    expect(workerFieldsPatch('x.php', 'abc').num).toBeNaN();
  });
});
