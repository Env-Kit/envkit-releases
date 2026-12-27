import { describe, expect, it, vi } from 'vitest';
import { baseName, uploadPastedImage, type PasteImageSftp } from '../ssh-paste-image';

// A screenshot couldn't be pasted into an AI agent running in the
// Servers terminal (only clipboard text was read). It now goes up to /tmp and its path is typed.
const noSleep = () => Promise.resolve();

function sftp(states: string[][], ids = ['t1']): PasteImageSftp & { upload: ReturnType<typeof vi.fn> } {
  let call = 0;
  return {
    upload: vi.fn(async () => ({ conflicts: [], ids })),
    transfers: async () => (states[Math.min(call++, states.length - 1)] ?? []).map((state, i) => ({ id: ids[i] ?? `x${i}`, state, error: state === 'failed' ? 'Permission denied' : null }) as never),
  };
}

describe('baseName', () => {
  it('takes the file name of a Windows or POSIX path', () => {
    expect(baseName('C:\\Users\\me\\AppData\\Local\\Temp\\envkit-paste\\envkit-paste-1.png')).toBe('envkit-paste-1.png');
    expect(baseName('/var/folders/x/T/envkit-paste/envkit-paste-2.png')).toBe('envkit-paste-2.png');
  });
});

describe('uploadPastedImage', () => {
  it('uploads into /tmp and resolves with the remote path once the transfer is done', async () => {
    const s = sftp([['queued'], ['running'], ['done']]);
    await expect(uploadPastedImage(s, 'tab1', 'C:\\Temp\\envkit-paste\\envkit-paste-9.png', { sleep: noSleep })).resolves.toBe('/tmp/envkit-paste-9.png');
    expect(s.upload).toHaveBeenCalledWith('tab1', ['C:\\Temp\\envkit-paste\\envkit-paste-9.png'], '/tmp', true);
  });

  it('rejects with the transfer error when the upload fails', async () => {
    await expect(uploadPastedImage(sftp([['running'], ['failed']]), 'tab1', '/t/a.png', { sleep: noSleep })).rejects.toThrow('Permission denied');
  });

  it('rejects when no transfer started', async () => {
    await expect(uploadPastedImage(sftp([[]], []), 'tab1', '/t/a.png', { sleep: noSleep })).rejects.toThrow('did not start');
  });

  it('gives up after the timeout', async () => {
    await expect(uploadPastedImage(sftp([['running']]), 'tab1', '/t/a.png', { sleep: noSleep, timeoutMs: 1000, pollMs: 250 })).rejects.toThrow('too long');
  });
});
