/**
 * Databases → ER diagram: hands a database's structure to the bundled diagram tool
 * (`public/erd/`, "SQL to ER Diagram", MIT) through its own share-link format, and keeps the
 * tool's "My diagrams" list to one entry per database.
 *
 * Share format (the tool's src/share.js): `#s=` + 'z' + base64url(deflate-raw(JSON)) or, when
 * compression is unavailable or doesn't win, 'r' + base64url(JSON).
 *
 * The tool lives on the window's own origin, so its localStorage is ours too. Opening a share
 * link parks whatever diagram is open as a new "Shared diagram" entry, so every open would add
 * one. `prepareErdStore` does what the tool's `store.open` does before it boots: the database's
 * own entry (made the first time) becomes the open one and the working keys are emptied, so the
 * tool parks nothing; the entry's saved layout comes back so table positions survive a re-open.
 * Which entry belongs to which database is EnvKit's own record (`envkit-erd-map`, by entry id),
 * never the entry's name: a diagram of the user's that happens to share the name is left alone,
 * and an entry the user renamed is still the database's.
 */

export type ErdDialect = 'mysql' | 'postgres';

/** The tool's saved layout (positions, camera, hidden tables, …); passed through untouched. */
export type ErdLayout = Record<string, unknown>;

const INDEX = 'dbdiga-docs';
const MAP = 'envkit-erd-map';
const WORKING_SQL = 'dbdiga-sql';
const WORKING_LAYOUT = 'dbdiga-layout';
const LAYOUT_KEYS = ['positions', 'camera', 'annotations', 'hidden', 'manualLinks', 'edgeBends', 'edgeAnchors', 'edgePaths', 'lineSpacing'];

function b64url(bytes: Uint8Array): string {
  let bin = '';
  const CH = 0x8000;
  for (let i = 0; i < bytes.length; i += CH) {
    bin += String.fromCharCode(...bytes.subarray(i, i + CH));
  }
  return btoa(bin).replace(/\+/g, '-').replace(/\//g, '_').replace(/=+$/, '');
}

async function deflateRaw(bytes: Uint8Array): Promise<Uint8Array> {
  const stream = new CompressionStream('deflate-raw');
  const writer = stream.writable.getWriter();
  void writer.write(bytes as Uint8Array<ArrayBuffer>);
  void writer.close();
  return new Uint8Array(await new Response(stream.readable).arrayBuffer());
}

/** The `#s=` payload for a schema (plus a saved layout to restore, when there is one). */
export async function encodeErdPayload(sql: string, dialect: ErdDialect, layout?: ErdLayout | null): Promise<string> {
  const obj: Record<string, unknown> = { app: 'dbdiga', version: 1, sql, dialect };
  if (layout) {
    for (const k of LAYOUT_KEYS) if (layout[k] != null) obj[k] = layout[k];
  }
  const bytes = new TextEncoder().encode(JSON.stringify(obj));
  if (typeof CompressionStream !== 'undefined') {
    try {
      const z = await deflateRaw(bytes);
      if (z.length < bytes.length) return 'z' + b64url(z);
    } catch {
      /* the raw form below */
    }
  }
  return 'r' + b64url(bytes);
}

/** The key of a database in EnvKit's entry map (`envkit-erd-map`); an extra MySQL version's own. */
export function erdKey(engine: string, database: string, instance?: string): string {
  return `${engine}${instance ? `@${instance}` : ''}:${database}`;
}

/** Whether Databases offers the ER diagram for a name: the daemon's rule (db::names::check). */
export function erdDatabaseNameOk(name: string): boolean {
  return name !== '' && name.length <= 64 && !/\p{Cc}/u.test(name);
}

/** The name a database's entry gets in the tool's "My diagrams" when it is made. */
export function erdDocName(database: string, dialect: ErdDialect): string {
  return `${database} (${dialect === 'mysql' ? 'MySQL' : 'PostgreSQL'})`;
}

type DocEntry = { id: string; name: string; updatedAt: number; tables: number; hash: string };
type DocIndex = { current: string; docs: DocEntry[] };

const newId = () => Date.now().toString(36) + Math.random().toString(36).slice(2, 6);

function readJson<T>(storage: Storage, key: string): T | null {
  const raw = storage.getItem(key);
  if (!raw) return null;
  try {
    return JSON.parse(raw) as T;
  } catch {
    return null;
  }
}

function isIndex(v: unknown): v is DocIndex {
  const i = v as DocIndex | null;
  return !!i && typeof i.current === 'string' && Array.isArray(i.docs) && i.docs.every((d) => d && typeof d.id === 'string' && typeof d.name === 'string');
}

/**
 * Makes the entry EnvKit made for `key` (a database) the tool's open diagram before it boots, and
 * returns that entry's saved layout (null for a new entry, which is called `name`). Any failure leaves the tool's own behaviour (a "Shared diagram" entry);
 * the working keys are emptied only after the open diagram was parked.
 */
export function prepareErdStore(storage: Storage, key: string, name: string): ErdLayout | null {
  try {
    const stored = readJson<unknown>(storage, INDEX);
    let idx: DocIndex;
    if (isIndex(stored) && stored.docs.length > 0) {
      idx = stored;
    } else {
      // Never opened (or unreadable): what the tool itself starts with, one untitled entry that
      // owns any working diagram.
      const id = newId();
      idx = { current: id, docs: [{ id, name: 'Untitled diagram', updatedAt: Date.now(), tables: 0, hash: '' }] };
    }
    if (!idx.docs.some((d) => d.id === idx.current)) idx.current = idx.docs[0].id;
    const workingSql = storage.getItem(WORKING_SQL) ?? '';
    const storedMap = readJson<Record<string, string>>(storage, MAP);
    const map = storedMap && typeof storedMap === 'object' ? storedMap : {};
    const mapped = typeof map[key] === 'string' ? map[key] : undefined;
    // Entries made before the map existed (no map stored yet) are found by their name, once;
    // from then on only by id.
    let target = mapped !== undefined ? idx.docs.find((d) => d.id === mapped) : storedMap === null ? idx.docs.find((d) => d.name === name) : undefined;
    let layout: ErdLayout | null = null;

    if (target && target.id === idx.current) {
      layout = readJson<ErdLayout>(storage, WORKING_LAYOUT);
    } else {
      if (workingSql.trim()) {
        const parked = {
          sql: workingSql,
          dialect: storage.getItem('dbdiga-dialect'),
          format: storage.getItem('dbdiga-format'),
          layout: readJson<ErdLayout>(storage, WORKING_LAYOUT),
        };
        storage.setItem(`dbdiga-doc-${idx.current}`, JSON.stringify(parked));
      }
      if (target) {
        layout = readJson<{ layout?: ErdLayout }>(storage, `dbdiga-doc-${target.id}`)?.layout ?? null;
      } else if (!workingSql.trim() && idx.docs.length === 1 && idx.docs[0].name === 'Untitled diagram' && !Object.values(map).includes(idx.docs[0].id)) {
        // A tool that holds nothing yet: its one empty entry becomes this database's.
        target = idx.docs[0];
        target.name = name;
      } else {
        // The tool's own rule for a new name: "<name> 2", "<name> 3"… when it is taken.
        const names = new Set(idx.docs.map((d) => d.name));
        let unique = name;
        for (let n = 2; names.has(unique); n++) unique = `${name} ${n}`;
        target = { id: newId(), name: unique, updatedAt: Date.now(), tables: 0, hash: '' };
        idx.docs.push(target);
      }
      idx.current = target.id;
    }
    storage.setItem(INDEX, JSON.stringify(idx));
    storage.setItem(MAP, JSON.stringify({ ...map, [key]: target.id }));
    // Its content now lives in the working keys (the tool's store.open removes it the same way).
    storage.removeItem(`dbdiga-doc-${target.id}`);
    storage.removeItem(WORKING_SQL);
    storage.removeItem(WORKING_LAYOUT);
    return layout && typeof layout === 'object' ? layout : null;
  } catch {
    return null;
  }
}

/** The tool's own theme key (it remembers 'dark' | 'light'); follows the app's theme. */
export function setErdTheme(storage: Storage, theme: 'dark' | 'light'): void {
  try {
    storage.setItem('dbdiga-theme', theme);
  } catch {
    /* best-effort */
  }
}
