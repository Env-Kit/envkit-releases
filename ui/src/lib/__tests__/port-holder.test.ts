import { describe, expect, it } from 'vitest';
import { heldBy, serviceOnPort } from '../port-conflict';

const other = { port: 8080, https: 443, patch: { nginxHttp: 8080 } };

it('knows whose port it is, so a held database port never moves the web server', () => {
  expect(serviceOnPort(3306, { nginxHttp: 80, mysql: 3306 })).toBe('mysql');
  expect(serviceOnPort(80, { nginxHttp: 80, mysql: 3306 })).toBeNull();
  expect(serviceOnPort(80, null)).toBeNull();
});

describe('heldBy', () => {
  it('names the app and offers to close it', () => {
    const exe = 'C:\\laragon\\bin\\apache\\httpd-2.4\\bin\\httpd.exe';
    expect(heldBy({ port: 80, holders: [{ pid: 4412, exe }], closable: true }, other)).toEqual({ app: 'Laragon', exe, pid: 4412, closable: true, keep: undefined, other });
  });

  it('never offers to close a program that cannot be named', () => {
    expect(heldBy({ port: 80, holders: [], closable: true }, null).closable).toBe(false);
    expect(heldBy({ port: 80, holders: [], closable: false, keep: 'system' }, other)).toMatchObject({ app: null, keep: 'system', other });
    expect(heldBy(null, null)).toMatchObject({ app: null, closable: false, other: null });
  });
});
