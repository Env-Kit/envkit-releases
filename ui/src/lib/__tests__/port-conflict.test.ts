import { describe, expect, it } from 'vitest';
import { movablePortKey, portConflict, withoutPortErrors } from '../port-conflict';

const TAIL = ', which is not part of EnvKit. Stop it, or pick another port in Settings → Ports.';

describe('portConflict', () => {
  it('names the app that holds the port', () => {
    const at = (path: string) => portConflict(`MariaDB: port 3306 is in use by pid 4412 (${path})${TAIL}`);
    expect(at(String.raw`C:\laragon\bin\mysql\mysql-8.0.30\bin\mysqld.exe`)).toEqual({ port: 3306, holder: 'Laragon', system: false });
    expect(at(String.raw`C:\xampp\mysql\bin\mysqld.exe`)?.holder).toBe('XAMPP');
    expect(at(String.raw`C:\wamp64\bin\mysql\bin\mysqld.exe`)?.holder).toBe('WampServer');
    expect(at('/opt/homebrew/opt/mysql/bin/mysqld')?.holder).toBe('Homebrew');
    expect(at(String.raw`C:\Program Files\Docker\Docker\resources\com.docker.backend.exe`)?.holder).toBe('Docker');
    // Parentheses inside the path, and a program nobody listed.
    expect(at(String.raw`C:\Program Files (x86)\MySQL\bin\mysqld.exe`)?.holder).toBe('mysqld.exe');
  });

  it('reads several holders, and one whose path is unknown', () => {
    expect(portConflict(`port 6379 is in use by pid 12, 13 (/Applications/DBngin.app/x/redis-server)${TAIL}`)?.holder).toBe('DBngin');
    expect(portConflict(`port 6379 is in use by pid 12${TAIL}`)).toEqual({ port: 6379, holder: null, system: false });
  });

  it('reads the reasons with no program to name', () => {
    expect(portConflict('port 5432 is in use by another program. Stop it, or pick another port in Settings → Ports.')).toEqual({ port: 5432, holder: null, system: false });
    expect(portConflict('port 80 is in use by Windows itself (the System process, PID 4: HTTP.sys, …)')).toEqual({ port: 80, holder: null, system: true });
  });

  it("is not offered for EnvKit's own leftover: a second server would share its data folder", () => {
    expect(portConflict(String.raw`port 3306 is in use by pid 4412 (C:\ProgramData\envkit\services\mysql\bin\mysqld.exe)`)).toBeNull();
    expect(portConflict(null, undefined, 'mysqld exited while starting')).toBeNull();
  });

  it("falls back to the engine's reason when the shown text is translated", () => {
    expect(portConflict('المنفذ مستخدم', `port 3306 is in use by pid 1 (C:\\xampp\\mysqld.exe)${TAIL}`)?.holder).toBe('XAMPP');
  });
});

it('only databases and caches move to another port', () => {
  expect(movablePortKey('mysql')).toBe('mysql');
  expect(movablePortKey('nginx')).toBeNull();
  expect(movablePortKey('php')).toBeNull();
});

it('forgets a taken port only for a service that is past it, and nothing else', () => {
  const errors = new Map([
    ['nginx', `port 8080 is in use by pid 4412 (C:\\node.exe)${TAIL}`],
    ['mysql', `port 3306 is in use by pid 12${TAIL}`],
    ['apache', 'Apache was not restarted, and the running server was left as it is: Syntax error on line 4'],
  ]);
  expect([...withoutPortErrors(errors, (id) => id !== 'mysql').keys()]).toEqual(['mysql', 'apache']);
  // The same map when nothing changes: no re-render on every status poll.
  expect(withoutPortErrors(errors, () => false)).toBe(errors);
});
