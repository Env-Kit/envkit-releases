import { describe, expect, it } from 'vitest';
import { mentionsCmdAutoRun, mysqlErrorPointsAtDataDir, mysqlRepairOffer, mysqlVersionErrorKey, shouldOfferMysqlDataDirReset } from '../mysql-repair';
import type { ServiceDiagnosisInfo } from '@shared/ipc';

type Issue = ServiceDiagnosisInfo['issues'][number];
const issue = (kind: Issue['kind'], message = ''): Issue => ({ kind, message, fixable: false });

describe('mysqlErrorPointsAtDataDir', () => {
  it.each([
    '[ERROR] [MY-012960] [InnoDB] Cannot create redo log files because data files are corrupt',
    'InnoDB: Operating system error number 13 in a file operation.',
    "[ERROR] InnoDB: The innodb_system data file 'ibdata1' must be writable",
    "MariaDB install-db failed:\nCan't write to mysqld's stdin",
    "mysqld: Can't create file 'C:\\envkit\\data\\mysql\\mysql-error.log' (errno: 2 \"No such file or directory\")",
    "[ERROR] [MY-010457] [Server] --initialize specified but the data directory has files in it. Aborting.",
    "Fatal error: Can't open and lock privilege tables: Table 'mysql.db' doesn't exist",
  ])('matches a data-folder failure: %s', (text) => {
    expect(mysqlErrorPointsAtDataDir(text)).toBe(true);
  });

  it.each([
    "[ERROR] Can't start server: Bind on TCP/IP port: Address already in use",
    '[ERROR] [MY-010262] [Server] Do you already have another mysqld server running on port: 3306 ?',
    'mysql: exited with code 3221225781 (0xC0000135) — the Visual C++ runtime (VCRUNTIME140.dll) is missing',
    'mysql: spawn UNKNOWN',
    'mysql: exited immediately',
    // errno 2 about something that is not the data folder
    "Can't read config file C:\\Windows\\my.ini (errno: 2)",
    '',
  ])('does not match: %s', (text) => {
    expect(mysqlErrorPointsAtDataDir(text)).toBe(false);
  });

  it('handles undefined', () => {
    expect(mysqlErrorPointsAtDataDir(undefined)).toBe(false);
  });
});

describe('shouldOfferMysqlDataDirReset', () => {
  const redo = '[ERROR] [MY-012960] [InnoDB] Cannot create redo log files';

  it('offers the reset for a data-folder error with no port conflict', () => {
    expect(shouldOfferMysqlDataDirReset({ issues: [issue('log-error', redo)] }, undefined)).toBe(true);
    expect(shouldOfferMysqlDataDirReset({ issues: [] }, redo)).toBe(true);
    expect(shouldOfferMysqlDataDirReset({ issues: [issue('missing-datadir', 'data dir missing')] }, undefined)).toBe(true);
  });

  it('never offers it when the diagnosis has a port conflict, even with InnoDB noise', () => {
    expect(
      shouldOfferMysqlDataDirReset({ issues: [issue('port-conflict', 'port already in use')] }, redo),
    ).toBe(false);
  });

  it('never offers it when the port could not be checked (the server may be running), even with InnoDB noise', () => {
    expect(
      shouldOfferMysqlDataDirReset({ issues: [issue('port-unchecked', 'could not check port 3306')] }, redo),
    ).toBe(false);
  });

  it('never offers it when the server binary is missing, even with a missing data folder (not installed)', () => {
    // The reset check then failed with this message.
    const notInstalled = "Error occurred in handler for 'envkit:mysql:freshRepairCheck': Error: MySQL/MariaDB is not installed.";
    expect(
      shouldOfferMysqlDataDirReset(
        { issues: [issue('missing-binary', 'binary not found: mariadb'), issue('missing-datadir', 'data directory missing: C:\envkit\data\mysql')] },
        notInstalled,
      ),
    ).toBe(false);
  });

  it('does not offer it for unrelated failures (VC++, bad binary, no detail)', () => {
    expect(shouldOfferMysqlDataDirReset({ issues: [issue('missing-binary', 'mysqld not found')] }, 'spawn ENOENT')).toBe(false);
    expect(shouldOfferMysqlDataDirReset({ issues: [] }, 'exited with code 3221225781 (0xC0000135)')).toBe(false);
    expect(shouldOfferMysqlDataDirReset({ issues: [] }, undefined)).toBe(false);
  });
});

describe('broken cmd AutoRun', () => {
  it('never offers a data-folder reset — resetting cannot fix it (0.33.0-beta.48 ran it twice)', () => {
    const err =
      "mysql: MariaDB install-db failed:\nMySQL/MariaDB may be failing because cmd.exe's AutoRun is broken. …\nFATAL ERROR: database creation failed";
    expect(mysqlErrorPointsAtDataDir(err)).toBe(false);
    expect(shouldOfferMysqlDataDirReset({ issues: [] }, err)).toBe(false);
    expect(
      shouldOfferMysqlDataDirReset({ issues: [] }, "mysql: MariaDB can't create its data folder because cmd.exe's AutoRun is broken."),
    ).toBe(false);
  });
});

describe('extra-version row errors (#105)', () => {
  it('keys a version row error and spots a cmd AutoRun cause', () => {
    expect(mysqlVersionErrorKey('11.8.9')).toBe('mysql@11.8.9');
    expect(mentionsCmdAutoRun("MariaDB 11.8.9 can't create its data folder … HKEY_CURRENT_USER\\Software\\Microsoft\\Command Processor\\AutoRun prints …")).toBe(true);
    expect(mentionsCmdAutoRun('MariaDB 11.8.9: exited with code 1')).toBe(false);
    expect(mentionsCmdAutoRun(undefined)).toBe(false);
  });
});

describe('damaged Aria log (MariaDB 11.8.2, Windows telemetry)', () => {
  const ariaTail = [
    'mysql: exited with code 1',
    '2026-10-23 10:01:02 0 [Note] InnoDB: Compressed tables use zlib 1.3.1',
    '2026-10-23 10:01:02 0 [ERROR] Aria recovery failed. Please run aria_chk -r on all Aria tables and delete all aria_log.######## files',
    "2026-10-23 10:01:02 0 [ERROR] Plugin 'Aria' registration as a STORAGE ENGINE failed.",
  ].join('\n');

  it.each([
    'Aria recovery failed',
    "Plugin 'Aria' registration as a STORAGE ENGINE failed",
    ariaTail,
  ])('never points at the data folder: %s', (text) => {
    expect(mysqlErrorPointsAtDataDir(text)).toBe(false);
    expect(shouldOfferMysqlDataDirReset({ issues: [] }, text)).toBe(false);
  });

  it('an InnoDB failure without Aria still offers the reset', () => {
    expect(mysqlErrorPointsAtDataDir('[ERROR] InnoDB: Plugin initialization aborted with error Data structure corruption')).toBe(true);
  });
});

describe('a broken server program never leads to a data folder reset', () => {
  // The setup can't run without the program, so the data folder is always missing as well.
  const noData = [issue('missing-datadir', 'data directory missing: C:\\envkit\\services\\mysql\\11.8.10\\data')];
  const setup = "mariadb setup failed (exit code: 1): ERROR: Can't write to mysqld's stdin\nFATAL ERROR: database creation failed";
  const broken = [
    `${setup}\n\nserver.dll is missing from the MariaDB install folder (an antivirus may have removed it). Reinstall it with Services → MariaDB → Diagnose & repair.`,
    `${setup}\n\nmysqld.exe is missing from the MariaDB install folder (an antivirus may have removed it). Reinstall it with Services → MariaDB → Diagnose & repair.`,
    `${setup}\n\nmysqld.exe can't start (exit code: 0xc0000135): a DLL it needs could not be loaded.`,
    "MariaDB 11.8.10 can't be set up: mariadb-install-db.exe is missing from its install folder (C:\\envkit\\services\\mysql\\11.8.10), so the install looks incomplete (an antivirus may have removed files). Reinstall MariaDB 11.8.10 from Services → MariaDB.",
    'MariaDB install-db failed: exited with code 3221225781 (0xC0000135) — the Visual C++ runtime (VCRUNTIME140.dll) is missing',
    'install-db: %1 is not a valid Win32 application. (os error 193)',
  ];

  it.each(broken)('%s', (error) => {
    expect(shouldOfferMysqlDataDirReset({ issues: noData }, error)).toBe(false);
    expect(mysqlRepairOffer(undefined, { issues: noData }, error)).toBeNull();
  });

  it("goes by the engine's check of the program files first", () => {
    expect(mysqlRepairOffer({ reinstall: true }, { issues: noData }, setup)).toBe('reinstall');
    expect(mysqlRepairOffer({ reinstall: false }, { issues: noData }, setup)).toBeNull();
    // The files are gone, so the diagnosis has no binary at all.
    expect(mysqlRepairOffer({ reinstall: true }, { issues: [issue('missing-binary', 'binary not found')] }, 'not installed')).toBe('reinstall');
  });

  it('still offers the reset when the programs work and the data folder is the problem', () => {
    expect(mysqlRepairOffer(undefined, { issues: noData }, setup)).toBe('reset');
  });
});
