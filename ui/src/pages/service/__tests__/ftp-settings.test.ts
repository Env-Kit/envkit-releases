import { describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/envkit', () => ({ envkit: {} }));
vi.mock('@/lib/toast', () => ({ useToast: () => ({ error: () => {}, success: () => {} }) }));
vi.mock('@/lib/store', () => ({ useStore: () => ({ refresh: async () => {} }) }));

const { ftpLanHints } = await import('../FtpSettings');

describe('Services → FTP → Settings: LAN', () => {
  it('says only this computer connects while either switch is off', () => {
    expect(ftpLanHints({ lanAccess: true, lanOpen: false }, false).connect).toBe('svcForms.ftp.connectLocal');
    expect(ftpLanHints({ lanAccess: false, lanOpen: false }, true).connect).toBe('svcForms.ftp.connectLocal');
    expect(ftpLanHints({ lanAccess: true, lanOpen: true }, true).connect).toBe('svcForms.ftp.connectLan');
  });

  it('warns that the FTP switch needs LAN access', () => {
    expect(ftpLanHints({ lanAccess: false, lanOpen: false }, true).toggle).toBe('svcForms.ftp.allowLanNeedsLan');
    expect(ftpLanHints({ lanAccess: true, lanOpen: false }, true).toggle).toBe('svcForms.ftp.allowLanHint');
    expect(ftpLanHints({ lanAccess: false, lanOpen: false }, false).toggle).toBe('svcForms.ftp.allowLanHint');
  });
});
