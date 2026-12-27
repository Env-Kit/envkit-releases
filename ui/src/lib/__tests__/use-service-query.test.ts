import { afterEach, describe, expect, it, vi } from 'vitest';
import { getServiceQuery, setServiceQuery, subscribeServiceQuery } from '../use-service-query';

afterEach(() => setServiceQuery(''));

describe('service query store', () => {
  it('shares one query and notifies every reader (side list + overview grid)', () => {
    const list = vi.fn();
    const grid = vi.fn();
    const offList = subscribeServiceQuery(list);
    const offGrid = subscribeServiceQuery(grid);
    setServiceQuery('redis');
    expect(getServiceQuery()).toBe('redis');
    expect(list).toHaveBeenCalledTimes(1);
    expect(grid).toHaveBeenCalledTimes(1);
    offList();
    offGrid();
  });

  it('skips the notify when the text is unchanged, and stops after unsubscribe', () => {
    const l = vi.fn();
    const off = subscribeServiceQuery(l);
    setServiceQuery('');
    expect(l).not.toHaveBeenCalled();
    off();
    setServiceQuery('php');
    expect(l).not.toHaveBeenCalled();
  });
});
