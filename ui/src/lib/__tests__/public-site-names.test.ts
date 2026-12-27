import { describe, expect, it } from 'vitest';
import { publicSiteNames, reservedSiteNames } from '../validate';

describe('publicSiteNames (envkit-releases#256)', () => {
  it('lists the real internet names a site maps to this computer', () => {
    expect(publicSiteNames('example.com', ['www.example.com', 'Example.com', '*.example.com'], 'test')).toEqual([
      'example.com',
      'www.example.com',
    ]);
  });

  it('leaves local names and the configured TLD out', () => {
    expect(publicSiteNames('shop.test', ['shop.localhost', 'a.home.arpa', 'y.local', 'z.internal'], 'test')).toEqual([]);
    expect(publicSiteNames('shop.dev', ['api.shop.dev'], '.dev')).toEqual([]);
    expect(publicSiteNames('x.lan', [], 'lan')).toEqual([]);
  });

  it('agrees with envkitd: .lan under another TLD is written, an IP or a domain EnvKit needs never is', () => {
    // envkitd writes x.lan with --domain once confirmed, so it is public here too (it used to be called local).
    expect(publicSiteNames('x.lan', ['y.invalid'], 'test')).toEqual(['x.lan', 'y.invalid']);
    // envkitd refuses these outright: not "public names that will open this site".
    expect(publicSiteNames('10.0.0.1', ['foo.envkit.net', 'api.github.com'], 'test')).toEqual([]);
    expect(reservedSiteNames('github.com', ['foo.envkit.net', '*.githubusercontent.com', 'shop.com'], 'test')).toEqual([
      'github.com',
      'foo.envkit.net',
      '*.githubusercontent.com',
    ]);
  });
});
