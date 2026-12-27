import { describe, expect, it } from 'vitest';
import { isEngineDisconnect, retryOnDisconnect } from '../retry-on-disconnect';

const disconnect = () => Object.assign(new Error('envkitd closed the connection'), { code: 'DISCONNECTED' });
const noSleep = { sleep: async () => {} };

describe('retryOnDisconnect', () => {
  it('returns the first answer', async () => {
    let calls = 0;
    await expect(retryOnDisconnect(async () => ++calls, noSleep)).resolves.toBe(1);
  });

  it('loads again when the engine connection dropped under the call', async () => {
    let calls = 0;
    const load = async () => {
      if (++calls < 3) throw disconnect();
      return 'status';
    };
    await expect(retryOnDisconnect(load, noSleep)).resolves.toBe('status');
    expect(calls).toBe(3);
  });

  it('throws the disconnect after the last try', async () => {
    let calls = 0;
    const load = async () => {
      calls++;
      throw disconnect();
    };
    await expect(retryOnDisconnect(load, { ...noSleep, tries: 3 })).rejects.toThrow('closed the connection');
    expect(calls).toBe(3);
  });

  it('never repeats any other failure', async () => {
    let calls = 0;
    const load = async () => {
      calls++;
      throw new Error('config.toml is not valid TOML');
    };
    await expect(retryOnDisconnect(load, noSleep)).rejects.toThrow('not valid TOML');
    expect(calls).toBe(1);
  });

  it('tells a disconnect from other errors', () => {
    expect(isEngineDisconnect(disconnect())).toBe(true);
    expect(isEngineDisconnect(new Error('x'))).toBe(false);
    expect(isEngineDisconnect(null)).toBe(false);
    expect(isEngineDisconnect('DISCONNECTED')).toBe(false);
  });
});
