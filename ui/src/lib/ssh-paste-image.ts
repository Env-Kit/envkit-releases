/**
 * A screenshot pasted into the SSH terminal (Servers): the shell saved it as a local PNG; this
 * uploads it to the server and resolves with the remote path, which the terminal then types.
 * AI CLIs run over SSH (Claude Code, Codex, Gemini) can't read this computer's clipboard, but they
 * take an image by its path.
 */
import type { SshTransfer } from '@shared/ssh';

/** Where pasted images go on the server. */
export const PASTE_IMAGE_DIR = '/tmp';

export interface PasteImageSftp {
  upload: (tab: string, paths: string[], dir: string, overwrite?: boolean) => Promise<{ conflicts: string[]; ids: string[] }>;
  transfers: () => Promise<Pick<SshTransfer, 'id' | 'state' | 'error'>[]>;
}

/** The file name of a local path, Windows or POSIX. */
export function baseName(local: string): string {
  return local.split(/[\\/]/).filter(Boolean).pop() ?? local;
}

/**
 * Upload `local` into PASTE_IMAGE_DIR and wait for the transfer. Resolves with the remote path;
 * rejects with the transfer's error when it fails, is canceled, or takes longer than `timeoutMs`.
 */
export async function uploadPastedImage(
  sftp: PasteImageSftp,
  tab: string,
  local: string,
  opts: { timeoutMs?: number; pollMs?: number; sleep?: (ms: number) => Promise<void> } = {},
): Promise<string> {
  const { timeoutMs = 60_000, pollMs = 250, sleep = (ms) => new Promise((r) => setTimeout(r, ms)) } = opts;
  const remote = `${PASTE_IMAGE_DIR}/${baseName(local)}`;
  // Each paste has its own time-stamped name, so overwrite only matters for a repeat of the same file.
  const { ids } = await sftp.upload(tab, [local], PASTE_IMAGE_DIR, true);
  if (ids.length === 0) throw new Error('The upload did not start.');
  for (let waited = 0; waited <= timeoutMs; waited += pollMs) {
    const mine = (await sftp.transfers()).filter((x) => ids.includes(x.id));
    const bad = mine.find((x) => x.state === 'failed' || x.state === 'canceled');
    if (bad) throw new Error(bad.error || `The upload was ${bad.state}.`);
    if (mine.length > 0 && mine.every((x) => x.state === 'done')) return remote;
    await sleep(pollMs);
  }
  throw new Error('The upload took too long.');
}
