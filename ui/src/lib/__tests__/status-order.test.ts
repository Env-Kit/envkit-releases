import { describe, expect, it } from 'vitest';
import { StatusOrder, removedSites, withLiveOf } from '../status-order';
import type { Status } from '../types';

const status = (state: string, sites: string[] = []) =>
  ({
    services: [{ name: 'nginx', state }],
    bundledServices: [{ id: 'nginx', runtimeState: state, versions: [state] }],
    sites: sites.map((name) => ({ name })),
  }) as unknown as Status;

describe('StatusOrder', () => {
  it("a poll that left before a restart does not overwrite the restart's refresh", () => {
    const o = new StatusOrder();
    const poll = o.issue();
    const refresh = o.issue();
    expect(o.acceptFull(refresh)).toBe('all');
    expect(o.acceptLive(poll)).toBe(false);
    expect(o.acceptLive(o.issue())).toBe(true);
  });

  it('nothing asked for during a web server switch is shown, whenever it arrives', () => {
    const o = new StatusOrder();
    const before = o.issue();
    const release = o.hold();
    const [poll, full] = [o.issue(), o.issue()];
    expect(o.acceptLive(poll)).toBe(false);
    release();
    release();
    expect(o.acceptFull(full)).toBe('drop');
    expect(o.acceptLive(before)).toBe(false);
    expect(o.acceptFull(o.issue())).toBe('all');
  });

  it('an older full status keeps its sites but not its service states; an older one than another full status is dropped', () => {
    const o = new StatusOrder();
    const [first, second, poll] = [o.issue(), o.issue(), o.issue()];
    expect(o.acceptLive(poll)).toBe(true);
    expect(o.acceptFull(second)).toBe('keepLive');
    expect(o.acceptFull(first)).toBe('drop');
    expect(withLiveOf(status('running'), status('stopped', ['shop']))).toEqual({
      services: [{ name: 'nginx', state: 'running' }],
      bundledServices: [{ id: 'nginx', runtimeState: 'running', versions: ['stopped'] }],
      sites: [{ name: 'shop' }],
    });
  });
});

it('removedSites names only the sites that left', () => {
  expect(removedSites(status('running', ['shop', 'blog']), status('running', ['blog', 'new']))).toEqual(['shop']);
  expect(removedSites(null, status('running', ['blog']))).toEqual([]);
  expect(removedSites(status('running', ['blog']), null)).toEqual([]);
});
