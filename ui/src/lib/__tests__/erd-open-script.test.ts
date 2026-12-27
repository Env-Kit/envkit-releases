import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { encodeErdPayload, prepareErdStore, type ErdLayout } from '../erd-share';

/**
 * ER diagram → Open in browser: envkitd's /envkit-open.js (crates/envkit-core/src/databases/erd_open.js)
 * repeats prepareErdStore and encodeErdPayload for the browser's own storage. Both run the same
 * cases here, so the browser keeps "My diagrams" exactly as the in-app dialog does.
 */
type OpenScript = {
  prepare: (s: Storage, key: string, name: string) => ErdLayout | null;
  encode: (sql: string, dialect: string, layout?: ErdLayout | null) => Promise<string>;
};

function loadScript(): OpenScript {
  const src = readFileSync(new URL('../../../../crates/envkit-core/src/databases/erd_open.js', import.meta.url), 'utf8');
  const g = globalThis as unknown as { __ekErdOpenExports?: Partial<OpenScript> };
  g.__ekErdOpenExports = {};
  try {
    new Function(src)();
    return g.__ekErdOpenExports as OpenScript;
  } finally {
    delete g.__ekErdOpenExports;
  }
}

class MemStorage implements Storage {
  m = new Map<string, string>();
  get length() {
    return this.m.size;
  }
  clear() {
    this.m.clear();
  }
  getItem(k: string) {
    return this.m.has(k) ? (this.m.get(k) as string) : null;
  }
  key(i: number) {
    return [...this.m.keys()][i] ?? null;
  }
  removeItem(k: string) {
    this.m.delete(k);
  }
  setItem(k: string, v: string) {
    this.m.set(k, String(v));
  }
}

/** The storage with entry ids replaced by their names, so two runs (random ids) compare. */
function shape(s: MemStorage) {
  const idx = JSON.parse(s.getItem('dbdiga-docs') ?? 'null') as { current: string; docs: { id: string; name: string }[] } | null;
  const byId = new Map((idx?.docs ?? []).map((d) => [d.id, d.name]));
  const map = JSON.parse(s.getItem('envkit-erd-map') ?? '{}') as Record<string, string>;
  const parked = [...s.m.keys()].filter((k) => k.startsWith('dbdiga-doc-')).map((k) => [byId.get(k.slice(11)), s.getItem(k)]);
  return {
    docs: idx?.docs.map((d) => d.name),
    current: idx ? byId.get(idx.current) : undefined,
    map: Object.fromEntries(Object.entries(map).map(([k, id]) => [k, byId.get(id)])),
    parked: parked.sort(),
    working: [s.getItem('dbdiga-sql'), s.getItem('dbdiga-layout')],
  };
}

/** What the tool does while a diagram is open: keeps its SQL and layout in the working keys. */
function toolWorks(s: Storage, sql: string, layout: ErdLayout) {
  s.setItem('dbdiga-sql', sql);
  s.setItem('dbdiga-layout', JSON.stringify(layout));
}

const script = loadScript();

describe('erd_open.js matches erd-share.ts', () => {
  const cases: { name: string; seed: (s: Storage) => void; steps: [string, string, ErdLayout | null][] }[] = [
    { name: 'a fresh browser', seed: () => {}, steps: [['mariadb:shop', 'shop (MySQL)', { positions: { a: { x: 1, y: 2 } } }], ['mariadb:shop', 'shop (MySQL)', null], ['postgres:shop', 'shop (PostgreSQL)', { positions: { b: { x: 3, y: 4 } } }], ['mariadb:shop', 'shop (MySQL)', null]] },
    {
      name: "the user's own diagram open",
      seed: (s) => {
        s.setItem('dbdiga-docs', JSON.stringify({ current: 'u1', docs: [{ id: 'u1', name: 'shop (MySQL)', updatedAt: 1, tables: 1, hash: '' }] }));
        s.setItem('envkit-erd-map', '{}');
        toolWorks(s, 'CREATE TABLE mine (id int);', { camera: { z: 2 } });
      },
      steps: [['mariadb:shop', 'shop (MySQL)', null], ['mariadb:shop', 'shop (MySQL)', null]],
    },
    {
      name: 'an entry made before the map existed',
      seed: (s) => {
        s.setItem('dbdiga-docs', JSON.stringify({ current: 'u1', docs: [{ id: 'u1', name: 'Other', updatedAt: 1, tables: 1, hash: '' }, { id: 'e1', name: 'shop (MySQL)', updatedAt: 1, tables: 1, hash: '' }] }));
        s.setItem('dbdiga-doc-e1', JSON.stringify({ sql: 'x', layout: { positions: { t: { x: 9, y: 9 } } } }));
        toolWorks(s, 'CREATE TABLE other (id int);', {});
      },
      steps: [['mariadb:shop', 'shop (MySQL)', null]],
    },
    { name: 'unreadable storage', seed: (s) => s.setItem('dbdiga-docs', '{nope'), steps: [['mariadb:shop', 'shop (MySQL)', null]] },
  ];

  for (const c of cases) {
    it(c.name, () => {
      const [a, b] = [new MemStorage(), new MemStorage()];
      c.seed(a);
      c.seed(b);
      c.steps.forEach(([key, name, after], i) => {
        const la = prepareErdStore(a, key, name);
        const lb = script.prepare(b, key, name);
        expect(lb, `step ${i} layout`).toEqual(la);
        expect(shape(b), `step ${i}`).toEqual(shape(a));
        if (after) {
          toolWorks(a, `-- ${key}`, after);
          toolWorks(b, `-- ${key}`, after);
        }
      });
      // One entry per database, never a "Shared diagram".
      expect(shape(b).docs?.some((n) => /^Shared diagram/.test(n))).toBe(false);
    });
  }

  it('encodes the same payload', async () => {
    const sql = 'CREATE TABLE a (id int PRIMARY KEY);\n'.repeat(30);
    const layout = { positions: { a: { x: 1, y: 2 } }, other: 1 };
    expect(await script.encode(sql, 'postgres', layout)).toBe(await encodeErdPayload(sql, 'postgres', layout));
    expect(await script.encode('x', 'mysql', null)).toBe(await encodeErdPayload('x', 'mysql', null));
  });
});
