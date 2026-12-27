import { describe, expect, it } from 'vitest';
import {
  FTP_USERS_HASH,
  isFtpNoUsers,
  isPhpNoDefault,
  phpNoDefaultPick,
  vcFixDefaultVersion,
  vcRedistFix,
} from '../guided-errors';

const handler = (op: string, m: string) => `Error occurred in handler for '${op}': Error: ${m}`;

describe('isFtpNoUsers', () => {
  it('matches ftp::NO_USERS_MESSAGE, raw or wrapped', () => {
    const m = 'Add an FTP user first: Services → FTP → Settings → Users.';
    expect(isFtpNoUsers(m)).toBe(true);
    expect(isFtpNoUsers(handler('envkit:services:start', m))).toBe(true);
    expect(isFtpNoUsers('The FTP folder C:\\x doesn\'t exist. Create it or pick another in Services → FTP → Settings.')).toBe(false);
  });

  it('opens the FTP Users list', () => {
    expect(FTP_USERS_HASH).toBe('#/services/ftp?focus=users');
  });
});

describe('vcRedistFix', () => {
  // A real message.
  const missing = handler(
    'envkit:services:install',
    "PHP 8.5.13 can't start on this PC: the Microsoft Visual C++ 2015-2026 runtime it needs is missing or too old. Install the latest x64 Visual C++ Redistributable from https://aka.ms/vc14/vc_redist.x64.exe, then make PHP 8.5.13 the default again. It stays installed, but it isn't the default.",
  );

  it('offers the install for a PHP or web server that the runtime keeps from starting', () => {
    expect(vcRedistFix(missing)).toEqual({});
    expect(
      vcRedistFix(
        "PHP 8.6.0 can't start on this PC: it needs the Microsoft Visual C++ runtime 14.50 or newer (this PC has 14.44). Install the latest x64 Visual C++ Redistributable from https://aka.ms/vc14/vc_redist.x64.exe, then make PHP 8.6.0 the default again.",
      ),
    ).toEqual({ min: '14.50' });
    expect(
      vcRedistFix(
        "Apache refused its config, so the web server stays Nginx: Apache can't start on this PC: a DLL it needs could not be loaded, most often the Microsoft Visual C++ 2015-2026 runtime. Install the latest x64 Visual C++ Redistributable from https://aka.ms/vc14/vc_redist.x64.exe, then try again",
      ),
    ).toEqual({});
  });

  it('offers it again after a declined prompt or a failed install', () => {
    expect(
      vcRedistFix(
        "mariadb exited while starting (exit code: 0xc0000135) EnvKit tried to install the Microsoft Visual C++ Redistributable for you, but Windows' permission prompt was declined: try again and choose Yes, or install it yourself from https://aka.ms/vc14/vc_redist.x64.exe.",
      ),
    ).toEqual({});
    expect(
      vcRedistFix(
        `${missing} EnvKit tried to install the Microsoft Visual C++ Redistributable for you, but couldn't (the download failed: timeout): install it yourself from https://aka.ms/vc14/vc_redist.x64.exe, then try again.`,
      ),
    ).not.toBeNull();
  });

  it('stays out when installing again cannot help', () => {
    expect(vcRedistFix(`${missing} EnvKit installed the Microsoft Visual C++ Redistributable 14.52.37029, but Windows has to restart before programs can use it: restart Windows, then try again.`)).toBeNull();
    expect(vcRedistFix(`${missing} This PC already has a new enough Microsoft Visual C++ runtime, so another DLL is missing or blocked; restarting Windows may help.`)).toBeNull();
    expect(vcRedistFix("PHP 8.5.13 can't start on this PC: Windows blocked php.exe (Smart App Control or an application control policy).")).toBeNull();
    expect(vcRedistFix('port 80 is in use by another program')).toBeNull();
  });

  it('names the PHP version to make the default again', () => {
    expect(vcFixDefaultVersion(missing)).toBe('8.5.13');
    expect(vcFixDefaultVersion('Apache can\'t start on this PC: … then try again')).toBeNull();
  });
});

describe('phpNoDefaultPick', () => {
  const noDefault = (versions: string) =>
    handler(
      'envkit:services:start',
      `No PHP is the default right now: none of the installed versions (${versions}) could start on this PC when EnvKit last checked. Pick one with Make default (Services → PHP); it is checked first.\n\nLast check: PHP 8.5.13 can't start on this PC: …`,
    );

  it('offers the newest of several installed versions', () => {
    expect(isPhpNoDefault(noDefault('8.4.28, 8.5.13'))).toBe(true);
    expect(phpNoDefaultPick(noDefault('8.4.28, 8.5.13'))).toBe('8.5.13');
    expect(phpNoDefaultPick(noDefault('8.10.0, 8.9.2, 7.4.33'))).toBe('8.10.0');
  });

  it('offers nothing with one version (Start makes that one the default) or another message', () => {
    expect(phpNoDefaultPick(noDefault('8.5.13'))).toBeNull();
    expect(phpNoDefaultPick('PHP 8.5.13 is not installed')).toBeNull();
    expect(isPhpNoDefault('PHP 8.5.13 is not installed')).toBe(false);
  });
});
