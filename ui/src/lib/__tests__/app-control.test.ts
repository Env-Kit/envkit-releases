import { describe, expect, it } from 'vitest';
import { APP_CONTROL_SETTINGS_URL, isAppControlBlock } from '../app-control';

describe('isAppControlBlock', () => {
  it('matches the engine messages and Windows text for an App Control refusal', () => {
    // php_runs.rs.
    expect(
      isAppControlBlock(
        "Error occurred in handler for 'envkit:services:install': Error: PHP 8.5.13 can't start on this PC: Windows blocked php.exe (Smart App Control or an application control policy). Turn off Smart App Control in Windows Security > App & browser control, or ask your administrator to allow EnvKit's PHP, then make PHP 8.5.13 the default again.",
      ),
    ).toBe(true);
    // A real message, as it reached the user then.
    expect(
      isAppControlBlock(
        "Database failed: ~\\AppData\\Local\\envkit\\services\\mysql\\11.8.10\\bin\\mariadb-install-db.exe: An Application Control policy has blocked this file. (os error 4551)",
      ),
    ).toBe(true);
    // Another Windows build's text for the same refusal.
    expect(isAppControlBlock('mariadb-install-db.exe: Your organization used Device Guard to block this app. (os error 4551)')).toBe(true);
    expect(isAppControlBlock('php exited while starting (exit code: 0xC0E90002)')).toBe(true);
  });

  it('leaves other errors alone', () => {
    expect(isAppControlBlock('mariadb exited while starting (exit code: 0xc0000135)')).toBe(false);
    expect(isAppControlBlock('port 80 is in use by another program')).toBe(false);
    expect(isAppControlBlock('mysqld: (os error 45510)')).toBe(false);
  });

  it('opens Windows Security on App & browser control', () => {
    expect(APP_CONTROL_SETTINGS_URL).toBe('windowsdefender://appbrowser');
  });
});
