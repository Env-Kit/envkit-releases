import { describe, expect, it, vi } from 'vitest';

vi.mock('../envkit', () => ({ envkit: { platform: 'win32', runtime: {} } }));

import { isVcppRuntimeError } from '../action';

describe('isVcppRuntimeError', () => {
  it('offers the All-in-One Runtimes for a C++ runtime failure', () => {
    expect(isVcppRuntimeError('mysqld.exe exited: VCRUNTIME140.dll was not found')).toBe(true);
    expect(isVcppRuntimeError('Microsoft Visual C++ Redistributable is missing')).toBe(true);
    expect(isVcppRuntimeError('port 80 is in use')).toBe(false);
  });

  it("not when the message already points to Microsoft's current redistributable (PHP 8.6 needs 14.50+)", () => {
    const msg =
      "PHP 8.6.0 can't start on this PC: it needs the Microsoft Visual C++ runtime 14.50 or newer (this PC has 14.44). Install the latest x64 Visual C++ Redistributable from https://aka.ms/vc14/vc_redist.x64.exe, then make PHP 8.6.0 the default again.";
    expect(isVcppRuntimeError(msg)).toBe(false);
  });
});
