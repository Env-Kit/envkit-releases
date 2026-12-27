import { describe, expect, it } from 'vitest';
import { createFocusRequests } from '../sleep-focus';

describe('createFocusRequests', () => {
  it('hands a request to the first matching consumer only', () => {
    const r = createFocusRequests(() => 0);
    r.request('shop', 'wake');
    expect(r.consume('shop', 'awake')).toBe(false);
    expect(r.consume('blog', 'wake')).toBe(false);
    expect(r.consume('shop', 'wake')).toBe(true);
    expect(r.consume('shop', 'wake')).toBe(false);
  });

  it('never fires without a user request (a poll or the 1-hour re-sleep)', () => {
    const r = createFocusRequests(() => 0);
    expect(r.consume('shop', 'wake')).toBe(false);
    expect(r.consume('shop', 'awake')).toBe(false);
  });

  it('expires a request nobody consumed', () => {
    let now = 0;
    const r = createFocusRequests(() => now);
    r.request('shop', 'awake');
    now = 10_000;
    expect(r.consume('shop', 'awake')).toBe(false);
  });

  it('a newer request replaces the older one for the same site', () => {
    const r = createFocusRequests(() => 0);
    r.request('shop', 'wake');
    r.request('shop', 'awake');
    expect(r.consume('shop', 'wake')).toBe(false);
    expect(r.consume('shop', 'awake')).toBe(true);
  });

  it('touch restarts the clock after a slow engine call; cancel drops it', () => {
    let now = 0;
    const r = createFocusRequests(() => now);
    r.request('shop', 'wake');
    now = 20_000; // a slow sleep (measuring + stopping processes)
    r.touch('shop', 'wake');
    now = 20_500;
    expect(r.consume('shop', 'wake')).toBe(true);

    r.request('shop', 'awake');
    r.cancel('shop');
    expect(r.consume('shop', 'awake')).toBe(false);
  });

  it('touch does not resurrect a consumed request', () => {
    const r = createFocusRequests(() => 0);
    r.request('shop', 'wake');
    expect(r.consume('shop', 'wake')).toBe(true); // a poll flipped the state mid-action
    r.touch('shop', 'wake');
    expect(r.consume('shop', 'wake')).toBe(false);
  });
});
