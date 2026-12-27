/** The Tauri bridge's error code when envkitd dropped the connection or is not connected. */
export function isEngineDisconnect(err: unknown): boolean {
  return typeof err === 'object' && err !== null && (err as { code?: unknown }).code === 'DISCONNECTED';
}

/**
 * Runs `load`, and runs it again when the engine connection dropped under it. The page's first
 * load can reach a daemon in its last second (an update's relaunch): the call dies with the
 * connection, the window reconnects to the new daemon, and the next try answers. Any other error,
 * and the last disconnect, is thrown.
 */
export async function retryOnDisconnect<T>(
  load: () => Promise<T>,
  { tries = 3, gapMs = 1000, sleep = (ms: number) => new Promise<void>((r) => setTimeout(r, ms)) } = {},
): Promise<T> {
  for (let attempt = 1; ; attempt++) {
    try {
      return await load();
    } catch (err) {
      if (attempt >= tries || !isEngineDisconnect(err)) throw err;
      await sleep(gapMs);
    }
  }
}
