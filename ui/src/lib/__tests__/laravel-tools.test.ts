import { describe, expect, it } from 'vitest';
import { laravelToolsAvailable } from '../laravel-tools';

// What the daemon answers for a site that has no artisan:
//   "Error occurred in handler for 'envkit:sites:laravelDev': Error: Laravel dev is only available for Laravel sites"
//   "Error occurred in handler for 'envkit:sites:installReverb': Error: Reverb is only available for Laravel sites"
// The page once showed the Laravel sections on framework alone; the daemon also wants artisan.
describe('laravelToolsAvailable', () => {
  it('needs artisan as well as the laravel framework', () => {
    expect(laravelToolsAvailable({ framework: 'laravel', hasArtisan: false })).toBe(false);
    expect(laravelToolsAvailable({ framework: 'laravel' })).toBe(false);
    expect(laravelToolsAvailable({ framework: 'laravel', hasArtisan: true })).toBe(true);
  });

  it('is off for other frameworks even with an artisan file', () => {
    expect(laravelToolsAvailable({ framework: 'wordpress', hasArtisan: true })).toBe(false);
    expect(laravelToolsAvailable({ framework: null, hasArtisan: true })).toBe(false);
  });
});
