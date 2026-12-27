/** Pure helpers for the Databases page's MongoDB browser. */
import { parseNode, printNode, restoreUntouched, toEditable, type JsonNode } from './mongo-ejson';

export type MongoDoc = Record<string, unknown>;

/** A document of the list: `doc` to look at, `source` (every type written out) to edit and address it. */
export interface MongoEntry {
  doc: MongoDoc;
  /** Null when the engine sent the short form only: such a document can't be saved without damage. */
  source: JsonNode | null;
}

export function toEntries(page: { docs: MongoDoc[]; canonical?: string[] }): MongoEntry[] {
  return page.docs.map((doc, i) => {
    const text = page.canonical?.[i];
    if (text === undefined) return { doc, source: null };
    const source = parseNode(text);
    return { doc: JSON.parse(printNode(toEditable(source))) as MongoDoc, source };
  });
}

/** Fields shown on a collapsed document card. */
export const SUMMARY_FIELDS = 4;

/** One-line preview of a relaxed-EJSON value. */
export function previewValue(v: unknown, max = 80): string {
  const cut = (s: string) => (s.length > max ? `${s.slice(0, max - 1)}…` : s);
  if (v === null) return 'null';
  if (typeof v === 'string') return cut(JSON.stringify(v));
  if (typeof v === 'number' || typeof v === 'boolean') return String(v);
  if (Array.isArray(v)) return `[${v.length}]`;
  if (typeof v === 'object') {
    const o = v as Record<string, unknown>;
    const keys = Object.keys(o);
    if (keys.length === 1) {
      const [k] = keys;
      const inner = o[k!];
      if (k === '$oid' && typeof inner === 'string') return `ObjectId("${inner}")`;
      if (k === '$date') {
        if (typeof inner === 'string') return inner;
        if (inner && typeof inner === 'object' && '$numberLong' in inner) {
          return new Date(Number((inner as { $numberLong: string }).$numberLong)).toISOString();
        }
      }
      if ((k === '$numberDecimal' || k === '$numberLong' || k === '$numberDouble') && typeof inner === 'string') return inner;
    }
    return '{…}';
  }
  return cut(String(v));
}

/** How a relaxed-EJSON value should look in the browser (for styling only). */
export type ValueKind = 'string' | 'number' | 'literal' | 'id' | 'date' | 'container';

export function valueKind(v: unknown): ValueKind {
  if (v === null || typeof v === 'boolean') return 'literal';
  if (typeof v === 'number') return 'number';
  if (typeof v === 'string') return 'string';
  if (v && typeof v === 'object' && !Array.isArray(v)) {
    const keys = Object.keys(v);
    if (keys.length === 1) {
      if (keys[0] === '$oid') return 'id';
      if (keys[0] === '$date') return 'date';
      if (keys[0] === '$numberDecimal' || keys[0] === '$numberLong' || keys[0] === '$numberDouble') return 'number';
    }
  }
  return 'container';
}

/** The first fields after `_id` (the card header carries `_id`), counting the rest. */
export function docSummary(
  doc: MongoDoc,
  n = SUMMARY_FIELDS,
): { fields: [key: string, preview: string, kind: ValueKind][]; more: number } {
  const keys = Object.keys(doc).filter((k) => k !== '_id');
  return {
    fields: keys.slice(0, n).map((k) => [k, previewValue(doc[k]), valueKind(doc[k])]),
    more: Math.max(0, keys.length - n),
  };
}

/** `_id` for the card header: an ObjectId as its bare hex, anything else as a preview. */
export function idLabel(doc: MongoDoc): { objectId: boolean; text: string } {
  const id = doc._id;
  if (id && typeof id === 'object' && !Array.isArray(id)) {
    const oid = (id as Record<string, unknown>).$oid;
    if (typeof oid === 'string' && Object.keys(id).length === 1) return { objectId: true, text: oid };
  }
  return { objectId: false, text: previewValue(id) };
}

export type JsonToken = { text: string; kind: 'key' | 'string' | 'number' | 'literal' | 'punct' };

/**
 * Split pretty-printed JSON (JSON.stringify(_, null, 2) output) into tokens for a
 * read-only highlighted view. Whitespace and newlines travel as 'punct' text, so
 * joining every token's text gives back the input exactly.
 */
export function jsonTokens(json: string): JsonToken[] {
  const out: JsonToken[] = [];
  const re = /("(?:[^"\\]|\\.)*")(\s*:)?|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)|\b(true|false|null)\b/g;
  let last = 0;
  for (let m = re.exec(json); m; m = re.exec(json)) {
    if (m.index > last) out.push({ text: json.slice(last, m.index), kind: 'punct' });
    if (m[1] !== undefined) {
      out.push({ text: m[1], kind: m[2] !== undefined ? 'key' : 'string' });
      if (m[2] !== undefined) out.push({ text: m[2], kind: 'punct' });
    } else if (m[3] !== undefined) {
      out.push({ text: m[3], kind: 'number' });
    } else {
      out.push({ text: m[4]!, kind: 'literal' });
    }
    last = re.lastIndex;
  }
  if (last < json.length) out.push({ text: json.slice(last), kind: 'punct' });
  return out;
}

/** The `_id` as Extended JSON text, as replace/delete expect it. */
export function idText({ doc, source }: MongoEntry): string {
  const id = source?.kind === 'object' ? source.entries.find(([k]) => k === '_id') : undefined;
  return id ? printNode(id[1]) : JSON.stringify(doc._id);
}

/** The whole document as it is shown, in the order it is stored. */
export function entryText({ doc, source }: MongoEntry): string {
  return source ? printNode(toEditable(source), 2) : JSON.stringify(doc, null, 2);
}

function withoutId(source: JsonNode): JsonNode {
  return source.kind === 'object' ? { kind: 'object', entries: source.entries.filter(([k]) => k !== '_id') } : source;
}

/** A document for the editor, without `_id` (read-only, shown apart). */
export function editableText(source: JsonNode): string {
  return printNode(toEditable(withoutId(source)), 2);
}

/** What Save sends: only the changed top-level fields, or the whole document. */
export type MongoSave = { set: string; unset: string[] } | { doc: string };

/** `edited` with everything that wasn't touched as it came. Null when nothing was changed. */
export function mongoSave(edited: string, source: JsonNode): MongoSave | null {
  const before = withoutId(source);
  const after = restoreUntouched(parseNode(edited), before);
  if (after.kind !== 'object' || before.kind !== 'object') return { doc: printNode(after) };
  if (printNode(after) === printNode(before)) return null;
  const was = new Map(before.entries.map(([k, v]) => [k, printNode(v)]));
  const now = new Map(after.entries);
  const changed = [...now].filter(([k, v]) => was.get(k) !== printNode(v));
  const unset = [...was.keys()].filter((k) => !now.has(k));
  // An update can't name such a field, and it can't move one.
  const plain = [...changed.map(([k]) => k), ...unset].every((k) => k !== '' && !k.startsWith('$') && !k.includes('.'));
  const kept = [...now.keys()].filter((k) => was.has(k));
  const sameOrder = [...was.keys()].filter((k) => now.has(k)).every((k, i) => k === kept[i]);
  if (!plain || !sameOrder) return { doc: printNode(after) };
  return { set: printNode({ kind: 'object', entries: changed }), unset };
}

export type JsonObjectError = 'json' | 'object';

/** '' is "no filter"; otherwise one JSON object. Null when fine. */
export function checkObjectText(text: string, allowEmpty: boolean): JsonObjectError | null {
  if (allowEmpty && text.trim() === '') return null;
  let v: unknown;
  try {
    v = JSON.parse(text);
  } catch {
    return 'json';
  }
  return v && typeof v === 'object' && !Array.isArray(v) ? null : 'object';
}
