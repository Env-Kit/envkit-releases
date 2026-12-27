import { describe, expect, it, vi } from 'vitest';
import { buildDatabasesShell } from '../databases-shell';
import { configHttpsPort, siteAuthority, siteUrl } from '../site-url';
import type { AppConfig } from '../types';

vi.mock('../store', () => ({
  bundledById: () => null,
  runtimeStatus: () => ({ state: 'stopped' }),
}));

const withPorts = (ssl: number, web = 'nginx') =>
  ({
    general: { web_server: web },
    services: {
      nginx: { ssl_port: web === 'nginx' ? ssl : 443 },
      apache: { ssl_port: ssl },
      adminer: { path: 'C:/adminer', enabled: true },
    },
  }) as unknown as AppConfig;

describe('configHttpsPort', () => {
  it('is 443 until the config has loaded', () => {
    expect(configHttpsPort(null)).toBe(443);
  });

  it("reads the active web server's port", () => {
    expect(configHttpsPort(withPorts(18443))).toBe(18443);
    expect(configHttpsPort(withPorts(18443, 'apache'))).toBe(18443);
  });
});

describe('siteAuthority', () => {
  it('has the port when it is not 443', () => {
    expect(siteAuthority('shop.test', withPorts(18443, 'apache'))).toBe('shop.test:18443');
    expect(siteAuthority('shop.test', withPorts(443))).toBe('shop.test');
  });
});

describe('siteUrl', () => {
  it("uses the engine's url", () => {
    expect(siteUrl({ hostname: 'shop.test', url: 'https://shop.test:18443' })).toBe('https://shop.test:18443');
  });
});

describe('Adminer links in the Databases shell', () => {
  const adminerUrlOf = (config: AppConfig) =>
    buildDatabasesShell(null, config).engines[0].adminUis?.find(
      (ui) => ui.kind === 'adminer',
    );

  it('have no port on 443', () => {
    expect(adminerUrlOf(withPorts(443))).toMatchObject({
      url: 'https://adminer.test/?server=127.0.0.1:3306&username=root',
    });
  });

  it('carry a custom HTTPS port', () => {
    expect(adminerUrlOf(withPorts(18443))).toMatchObject({
      url: 'https://adminer.test:18443/?server=127.0.0.1:3306&username=root',
    });
  });
});
