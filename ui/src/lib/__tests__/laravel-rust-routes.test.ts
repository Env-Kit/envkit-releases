import { describe, expect, it } from 'vitest';

import { filterRoutes, methodTone, parseRustRoutes, shownMethods } from '../laravel-rust-routes';

const json = [
  { methods: ['GET', 'HEAD'], uri: '/', domain: null, handler: 'app::http::handlers::home', middleware: [] },
  { methods: ['POST'], uri: '/users', domain: 'api.test', handler: 'users::store', middleware: ['Auth'] },
  { methods: ['ANY'], uri: '/fallback', domain: null, handler: 'view about', middleware: [] },
];

describe('parseRustRoutes', () => {
  it('reads route:list --json', () => {
    const r = parseRustRoutes(json)!;
    expect(r).toHaveLength(3);
    expect(r[1]).toEqual({ methods: ['POST'], uri: '/users', domain: 'api.test', handler: 'users::store', middleware: ['Auth'] });
    expect(r[0].domain).toBeNull();
  });

  it('is null for anything but a list, and skips rows without a URI', () => {
    expect(parseRustRoutes(undefined)).toBeNull();
    expect(parseRustRoutes('GET /')).toBeNull();
    expect(parseRustRoutes([{ methods: ['GET'] }, 3, null])).toEqual([]);
  });
});

describe('route table helpers', () => {
  it('hides HEAD beside GET only', () => {
    expect(shownMethods(['GET', 'HEAD'])).toEqual(['GET']);
    expect(shownMethods(['HEAD'])).toEqual(['HEAD']);
    expect(shownMethods([])).toEqual(['ANY']);
  });

  it('gives each method a tone', () => {
    expect(methodTone('GET')).toBe('accent');
    expect(methodTone('POST')).toBe('success');
    expect(methodTone('PATCH')).toBe('warning');
    expect(methodTone('DELETE')).toBe('danger');
    expect(methodTone('ANY')).toBe('neutral');
  });

  it('filters by URI, handler, domain and method', () => {
    const r = parseRustRoutes(json)!;
    expect(filterRoutes(r, 'USERS').map((x) => x.uri)).toEqual(['/users']);
    expect(filterRoutes(r, 'post')).toHaveLength(1);
    expect(filterRoutes(r, ' ')).toHaveLength(3);
  });
});
