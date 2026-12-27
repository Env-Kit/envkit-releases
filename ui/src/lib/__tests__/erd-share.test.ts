import { describe, expect, it, vi } from 'vitest';
import { encodeErdPayload, erdDatabaseNameOk, erdDocName, prepareErdStore } from '../erd-share';

/** The tool's own decodeShare (src/share.js of the bundled ER diagram tool). */
async function decodeShare(payload: string): Promise<Record<string, unknown>> {
  const s = payload.slice(1).replace(/-/g, '+').replace(/_/g, '/');
  const bin = atob(s);
  let bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  if (payload[0] === 'z') {
    const stream = new DecompressionStream('deflate-raw');
    const writer = stream.writable.getWriter();
    void writer.write(bytes);
    void writer.close();
    bytes = new Uint8Array(await new Response(stream.readable).arrayBuffer());
  }
  return JSON.parse(new TextDecoder().decode(bytes)) as Record<string, unknown>;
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

const SQL = 'CREATE TABLE a (id int PRIMARY KEY);\nCREATE TABLE b (id int, a_id int REFERENCES a(id));\n'.repeat(20);
const index = (s: Storage) => JSON.parse(s.getItem('dbdiga-docs') as string) as { current: string; docs: { id: string; name: string }[] };

describe('encodeErdPayload', () => {
  it('round-trips through the tool decoder, compressed when it wins', async () => {
    const p = await encodeErdPayload(SQL, 'mysql');
    expect(p[0]).toBe('z');
    expect(p).toMatch(/^[A-Za-z0-9_-]+$/);
    expect(await decodeShare(p)).toEqual({ app: 'dbdiga', version: 1, sql: SQL, dialect: 'mysql' });
  });

  it('carries a saved layout, and falls back to raw JSON without CompressionStream', async () => {
    const layout = { positions: { a: { x: 1, y: 2 } }, camera: { x: 0, y: 0, scale: 1 }, junk: 1 };
    const p = await encodeErdPayload('x', 'postgres', layout);
    const back = await decodeShare(p);
    expect(back).toMatchObject({ app: 'dbdiga', version: 1, sql: 'x', dialect: 'postgres', positions: layout.positions, camera: layout.camera });
    expect(back.junk).toBeUndefined();
    vi.stubGlobal('CompressionStream', undefined);
    try {
      const raw = await encodeErdPayload(SQL, 'postgres');
      expect(raw[0]).toBe('r');
      expect((await decodeShare(raw)).sql).toBe(SQL);
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe('prepareErdStore', () => {
  it('first open: one entry named after the database, nothing to park', () => {
    const s = new MemStorage();
    expect(prepareErdStore(s, 'mysql:shop', erdDocName('shop', 'mysql'))).toBeNull();
    const i = index(s);
    expect(i.docs.map((d) => d.name)).toEqual(['shop (MySQL)']);
    expect(i.current).toBe(i.docs[0].id);
    expect(s.getItem('dbdiga-sql')).toBeNull();
  });

  it('parks the open diagram, then re-opens the same entry with its layout', () => {
    const s = new MemStorage();
    s.setItem('dbdiga-docs', JSON.stringify({ current: 'u1', docs: [{ id: 'u1', name: 'Mine', updatedAt: 1, tables: 1, hash: '' }] }));
    s.setItem('dbdiga-sql', 'CREATE TABLE mine (id int);');
    s.setItem('dbdiga-layout', JSON.stringify({ positions: { mine: { x: 5, y: 5 } } }));
    expect(prepareErdStore(s, 'mysql:shop', 'shop (MySQL)')).toBeNull();
    let i = index(s);
    expect(i.docs.map((d) => d.name)).toEqual(['Mine', 'shop (MySQL)']);
    expect(JSON.parse(s.getItem('dbdiga-doc-u1') as string)).toMatchObject({ sql: 'CREATE TABLE mine (id int);', layout: { positions: { mine: { x: 5, y: 5 } } } });
    const shopId = i.current;

    // The tool loads the schema and saves its layout into the working keys.
    s.setItem('dbdiga-sql', SQL);
    s.setItem('dbdiga-layout', JSON.stringify({ positions: { a: { x: 9, y: 9 } } }));
    expect(prepareErdStore(s, 'mysql:shop', 'shop (MySQL)')).toEqual({ positions: { a: { x: 9, y: 9 } } });
    i = index(s);
    expect(i.docs).toHaveLength(2);
    expect(i.current).toBe(shopId);
    expect(s.getItem('dbdiga-sql')).toBeNull();
  });

  it('switches back to an existing entry that is not open, keeping its layout', () => {
    const s = new MemStorage();
    s.setItem('dbdiga-docs', JSON.stringify({ current: 'u1', docs: [{ id: 'u1', name: 'Mine' }, { id: 's1', name: 'shop (MySQL)' }] }));
    s.setItem('dbdiga-sql', 'CREATE TABLE mine (id int);');
    s.setItem('dbdiga-doc-s1', JSON.stringify({ sql: SQL, layout: { positions: { a: { x: 3, y: 4 } } } }));
    expect(prepareErdStore(s, 'mysql:shop', 'shop (MySQL)')).toEqual({ positions: { a: { x: 3, y: 4 } } });
    expect(index(s).current).toBe('s1');
    expect(index(s).docs).toHaveLength(2);
    expect(s.getItem('dbdiga-doc-s1')).toBeNull();
    expect(JSON.parse(s.getItem('dbdiga-doc-u1') as string).sql).toBe('CREATE TABLE mine (id int);');
  });

  it('leaves everything alone when parking fails (storage full)', () => {
    const s = new MemStorage();
    s.setItem('dbdiga-docs', JSON.stringify({ current: 'u1', docs: [{ id: 'u1', name: 'Mine' }] }));
    s.setItem('dbdiga-sql', 'CREATE TABLE mine (id int);');
    const set = s.setItem.bind(s);
    s.setItem = (k: string, v: string) => {
      if (k.startsWith('dbdiga-doc-')) throw new Error('QuotaExceededError');
      set(k, v);
    };
    expect(prepareErdStore(s, 'mysql:shop', 'shop (MySQL)')).toBeNull();
    expect(s.getItem('dbdiga-sql')).toBe('CREATE TABLE mine (id int);');
    expect(index(s).docs.map((d) => d.name)).toEqual(['Mine']);
  });
  it('finds the database entry by its own map, never by a name the user also uses', () => {
    const s = new MemStorage();
    // The user's own diagram called "shop (MySQL)", and the map already in use for another database.
    s.setItem('dbdiga-docs', JSON.stringify({ current: 'u1', docs: [{ id: 'u1', name: 'shop (MySQL)' }, { id: 'b1', name: 'blog (MySQL)' }] }));
    s.setItem('envkit-erd-map', JSON.stringify({ 'mysql:blog': 'b1' }));
    s.setItem('dbdiga-sql', 'CREATE TABLE mine (id int);');
    prepareErdStore(s, 'mysql:shop', 'shop (MySQL)');
    const i = index(s);
    expect(i.docs.map((d) => d.name)).toEqual(['shop (MySQL)', 'blog (MySQL)', 'shop (MySQL) 2']);
    expect(i.current).not.toBe('u1');
    const map = JSON.parse(s.getItem('envkit-erd-map') as string);
    expect(map).toEqual({ 'mysql:blog': 'b1', 'mysql:shop': i.current });
    expect(JSON.parse(s.getItem('dbdiga-doc-u1') as string).sql).toBe('CREATE TABLE mine (id int);');

    // Renamed by the user: still this database's entry.
    const renamed = JSON.parse(s.getItem('dbdiga-docs') as string);
    renamed.docs.find((d: { id: string }) => d.id === i.current).name = 'Shop schema';
    renamed.current = 'u1';
    s.setItem('dbdiga-docs', JSON.stringify(renamed));
    prepareErdStore(s, 'mysql:shop', 'shop (MySQL)');
    expect(index(s).current).toBe(map['mysql:shop']);
    expect(index(s).docs).toHaveLength(3);
  });

  it('migrates an entry named after the database once, when no map is stored yet', () => {
    const s = new MemStorage();
    s.setItem('dbdiga-docs', JSON.stringify({ current: 's1', docs: [{ id: 's1', name: 'shop (MySQL)' }] }));
    prepareErdStore(s, 'mysql:shop', 'shop (MySQL)');
    expect(index(s).current).toBe('s1');
    expect(JSON.parse(s.getItem('envkit-erd-map') as string)).toEqual({ 'mysql:shop': 's1' });
  });

  it('offers the diagram only for names the daemon dumps', () => {
    for (const ok of ['shop', 'my_app2', '_x', '2shop', 'my-app', 'a b', '../x', 'متجر']) expect(erdDatabaseNameOk(ok)).toBe(true);
    for (const bad of ['', 'a\nb', 'x'.repeat(65)]) expect(erdDatabaseNameOk(bad)).toBe(false);
  });
});
