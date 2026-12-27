import { describe, expect, it } from 'vitest';
import {
  DEFAULT_SERVICE_FILTERS,
  SERVICE_SEARCH_ALIASES,
  filterCounts,
  filterServices,
  formatServicePort,
  matchesServiceQuery,
  parseServiceFilters,
} from '../service-filters';

const cards = [
  { id: 'redis', installed: true, running: true },
  { id: 'nginx', installed: true, running: false },
  { id: 'mysql', installed: false, running: false },
  { id: 'php', installed: true, running: true },
  { id: 'apache', installed: false, running: false },
];

describe('filterServices', () => {
  it('orders by category, then catalog order, regardless of state', () => {
    expect(filterServices(cards, DEFAULT_SERVICE_FILTERS).map((c) => c.id)).toEqual([
      'nginx',
      'apache',
      'php',
      'mysql',
      'redis',
    ]);
  });

  it('combines the status and category filters', () => {
    expect(filterServices(cards, { status: 'running', category: 'all' }).map((c) => c.id)).toEqual([
      'php',
      'redis',
    ]);
    expect(filterServices(cards, { status: 'notInstalled', category: 'web' }).map((c) => c.id)).toEqual([
      'apache',
    ]);
    expect(filterServices(cards, { status: 'running', category: 'database' })).toEqual([]);
  });

  it('never counts a not-installed service as running', () => {
    expect(filterServices([{ id: 'redis', installed: false, running: true }], { status: 'running', category: 'all' })).toEqual([]);
  });
});

describe('filterCounts', () => {
  it('counts each option within the other filter', () => {
    const counts = filterCounts(cards, { status: 'installed', category: 'web' });
    expect(counts.status).toEqual({ all: 2, installed: 1, running: 0, notInstalled: 1 });
    expect(counts.category.all).toBe(3);
    expect(counts.category.web).toBe(1);
    expect(counts.category.database).toBe(0);
  });
});

describe('parseServiceFilters', () => {
  it('restores a valid stored choice', () => {
    expect(parseServiceFilters('{"status":"running","category":"cache"}')).toEqual({
      status: 'running',
      category: 'cache',
    });
  });

  it('falls back to All for missing, unknown or corrupt values', () => {
    expect(parseServiceFilters(null)).toEqual(DEFAULT_SERVICE_FILTERS);
    expect(parseServiceFilters('not json')).toEqual(DEFAULT_SERVICE_FILTERS);
    expect(parseServiceFilters('{"status":"gone","category":"web"}')).toEqual({ status: 'all', category: 'web' });
  });
});

describe('formatServicePort', () => {
  it('prefixes a bare port and leaves lists alone', () => {
    expect(formatServicePort('80')).toBe(':80');
    expect(formatServicePort('80, 443')).toBe('80, 443');
    expect(formatServicePort('')).toBeNull();
    expect(formatServicePort(undefined)).toBeNull();
  });
});

describe('matchesServiceQuery', () => {
  const fields = ['MariaDB', 'mysql', 'Fast relational database server'];

  it('matches every service while the query is blank', () => {
    expect(matchesServiceQuery(fields, '')).toBe(true);
    expect(matchesServiceQuery(fields, '   ')).toBe(true);
  });

  it('matches name, id or description, case-insensitively', () => {
    expect(matchesServiceQuery(fields, 'maria')).toBe(true);
    expect(matchesServiceQuery(fields, 'MYSQL')).toBe(true);
    expect(matchesServiceQuery(fields, ' relational ')).toBe(true);
    expect(matchesServiceQuery(fields, 'redis')).toBe(false);
  });

  it('skips missing fields', () => {
    expect(matchesServiceQuery([undefined, null, 'nginx'], 'ngi')).toBe(true);
    expect(matchesServiceQuery([undefined, null], 'x')).toBe(false);
  });

  it('matches a service by its companion admin-tool alias', () => {
    const postgres = ['PostgreSQL', 'postgres', 'SQL database'];
    const mysql = ['MariaDB', 'mysql', 'Fast relational database server'];
    const mongodb = ['MongoDB', 'mongodb', 'Document database'];

    expect(SERVICE_SEARCH_ALIASES.postgres).toEqual(['pgadmin']);
    expect(SERVICE_SEARCH_ALIASES.mongodb).toEqual(['mongo-express', 'mongo express']);
    expect(SERVICE_SEARCH_ALIASES.mysql).toEqual(['phpmyadmin', 'adminer']);

    expect(matchesServiceQuery(postgres, 'pgadmin', 'postgres')).toBe(true);
    expect(matchesServiceQuery(postgres, 'PGADMIN', 'postgres')).toBe(true);
    expect(matchesServiceQuery(mysql, 'pgadmin', 'mysql')).toBe(false);
    expect(matchesServiceQuery(mysql, 'phpmyadmin', 'mysql')).toBe(true);
    expect(matchesServiceQuery(mysql, 'Adminer', 'mysql')).toBe(true);
    expect(matchesServiceQuery(mongodb, 'mongo-express', 'mongodb')).toBe(true);
    expect(matchesServiceQuery(mongodb, 'mongo express', 'mongodb')).toBe(true);
    // No service id: aliases stay off, so the admin-UI cards keep their own fields.
    expect(matchesServiceQuery(postgres, 'pgadmin')).toBe(false);
  });
});
