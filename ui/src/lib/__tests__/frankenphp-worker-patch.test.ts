import { describe, expect, it } from 'vitest';
import { workerFieldsPatch, workerTogglePatch } from '../frankenphp-worker-patch';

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
