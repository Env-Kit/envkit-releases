import { describe, expect, it } from 'vitest';
import { needsSystemPackage } from '../service-filters';
import en from '../locales/en';

// envkit-releases#241 (EnvKit 1.0.4 AppImage, CachyOS): "The version dropdown shows \"Sin versiones\",
// so I can't install any service. The page says it should be downloaded from the EnvKit mirror."
// On Linux nginx, PHP-FPM, MariaDB… come from the distro (envkitd flags them systemPackages):
// the page must say so instead of an empty picker and an Install button.
describe('needsSystemPackage', () => {
  it('is true for a distro-owned service that is not installed yet', () => {
    expect(needsSystemPackage({ systemPackages: true }, false)).toBe(true);
  });
  it('is false once installed, for downloadable services, and for an older envkitd', () => {
    expect(needsSystemPackage({ systemPackages: true }, true)).toBe(false);
    expect(needsSystemPackage({ systemPackages: false }, false)).toBe(false);
    expect(needsSystemPackage({}, false)).toBe(false);
    expect(needsSystemPackage(null, false)).toBe(false);
  });
  it('tells the user to use the package manager, not the EnvKit mirror', () => {
    const msg = (en as any).translation.serviceDetail.systemPackagesMissing as string;
    expect(msg).toContain('{{name}}');
    expect(msg).toMatch(/package manager/);
    expect(msg).not.toMatch(/mirror/i);
  });
});
