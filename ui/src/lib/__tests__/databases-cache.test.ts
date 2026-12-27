import { beforeEach, describe, expect, it, vi } from 'vitest';

const engineDetails = vi.fn();
vi.mock('@/lib/envkit', () => ({ envkit: { databases: { engineDetails: (...a: unknown[]) => engineDetails(...a) } } }));
vi.mock('@/lib/store', () => ({ bundledById: () => null, runtimeStatus: () => ({ state: 'stopped' }) }));

import { clearDbEngineDetailsCached, getDbEngineDetailsCached, loadDbEngineDetailsSequential } from '../databases-cache';
import type { DbEngineDetails } from '@shared/ipc';

const details = (databases: string[]) => ({ engine: 'mysql', databases }) as unknown as DbEngineDetails;

describe('databases cache', () => {
  beforeEach(() => {
    clearDbEngineDetailsCached();
    engineDetails.mockReset();
  });

  it('a page open (fresh) replaces a cached list: a database a site made since shows without Reload', async () => {
    engineDetails.mockResolvedValueOnce(details(['app']));
    await loadDbEngineDetailsSequential([{ engine: 'mysql' }]);
    expect(getDbEngineDetailsCached({ engine: 'mysql' })).toEqual(details(['app']));

    // A cached read asks nothing.
    await loadDbEngineDetailsSequential([{ engine: 'mysql' }]);
    expect(engineDetails).toHaveBeenCalledTimes(1);

    engineDetails.mockResolvedValueOnce(details(['app', 'forum']));
    const seen: DbEngineDetails[] = [];
    await loadDbEngineDetailsSequential([{ engine: 'mysql' }], { fresh: true, onEngine: (d) => seen.push(d) });
    expect(engineDetails).toHaveBeenCalledTimes(2);
    expect(seen).toEqual([details(['app', 'forum'])]);
    expect(getDbEngineDetailsCached({ engine: 'mysql' })).toEqual(details(['app', 'forum']));
  });

  it('fresh joins a load already in flight (the sidebar hover prefetch) instead of starting another', async () => {
    let resolve: (d: DbEngineDetails) => void = () => {};
    engineDetails.mockReturnValueOnce(new Promise<DbEngineDetails>((r) => (resolve = r)));
    const first = loadDbEngineDetailsSequential([{ engine: 'mysql' }]);
    const second = loadDbEngineDetailsSequential([{ engine: 'mysql' }], { fresh: true });
    resolve(details(['x']));
    await Promise.all([first, second]);
    expect(engineDetails).toHaveBeenCalledTimes(1);
  });
});
