/**
 * Extended JSON for the MongoDB editor, kept as a small tree instead of JavaScript values.
 * JSON.parse would round a long number, make 5.0 a 5 and move keys like "2024" to the front;
 * a document that is saved must keep all of that.
 *
 * The engine sends a document as canonical Extended JSON (every type written out). The editor
 * shows the short form where the engine reads the short form back as the same value, and on
 * Save every field that still reads the same goes back exactly as it came.
 */
export type JsonNode =
  | { kind: 'object'; entries: [string, JsonNode][] }
  | { kind: 'array'; items: JsonNode[] }
  | { kind: 'string'; value: string }
  /** The number as written. */
  | { kind: 'number'; raw: string }
  | { kind: 'literal'; raw: 'true' | 'false' | 'null' };

const LITERALS = ['true', 'false', 'null'] as const;

/** Strict JSON text to a tree; throws a SyntaxError as JSON.parse does. */
export function parseNode(text: string): JsonNode {
  JSON.parse(text); // The grammar check; below only well-formed text is walked.
  let i = 0;
  const space = () => {
    while (' \t\r\n'.includes(text[i] ?? '-')) i++;
  };
  const string = (): string => {
    const start = i++;
    while (text[i] !== '"') i += text[i] === '\\' ? 2 : 1;
    return JSON.parse(text.slice(start, ++i)) as string;
  };
  const value = (): JsonNode => {
    space();
    const c = text[i];
    if (c === '"') return { kind: 'string', value: string() };
    if (c === '{' || c === '[') {
      const entries: [string, JsonNode][] = [];
      const items: JsonNode[] = [];
      i++;
      for (space(); text[i] !== '}' && text[i] !== ']'; space()) {
        if (text[i] === ',') {
          i++;
          space();
        }
        if (c === '[') items.push(value());
        else {
          const key = string();
          space();
          i++; // ':'
          entries.push([key, value()]);
        }
      }
      i++;
      return c === '[' ? { kind: 'array', items } : { kind: 'object', entries };
    }
    const literal = LITERALS.find((l) => text.startsWith(l, i));
    if (literal) {
      i += literal.length;
      return { kind: 'literal', raw: literal };
    }
    const start = i;
    while (/[-+.\deE]/.test(text[i] ?? '')) i++;
    return { kind: 'number', raw: text.slice(start, i) };
  };
  return value();
}

/** The tree as JSON text, laid out like JSON.stringify(_, null, indent). */
export function printNode(node: JsonNode, indent = 0, depth = 1): string {
  const wrap = (open: string, close: string, parts: string[]) => {
    if (parts.length === 0) return open + close;
    if (!indent) return open + parts.join(',') + close;
    const pad = ' '.repeat(indent * depth);
    return `${open}\n${pad}${parts.join(`,\n${pad}`)}\n${' '.repeat(indent * (depth - 1))}${close}`;
  };
  switch (node.kind) {
    case 'object':
      return wrap('{', '}', node.entries.map(([k, v]) => `${JSON.stringify(k)}:${indent ? ' ' : ''}${printNode(v, indent, depth + 1)}`));
    case 'array':
      return wrap('[', ']', node.items.map((v) => printNode(v, indent, depth + 1)));
    case 'string':
      return JSON.stringify(node.value);
    default:
      return node.raw;
  }
}

const same = (a: JsonNode, b: JsonNode) => printNode(a) === printNode(b);

const INT32 = 2 ** 31;
const number = (raw: string): JsonNode => ({ kind: 'number', raw });

/** `{ "$key": "text" }` as [key, text]. */
function typed(node: JsonNode): [string, string] | null {
  if (node.kind !== 'object' || node.entries.length !== 1) return null;
  const [key, inner] = node.entries[0]!;
  return inner.kind === 'string' ? [key, inner.value] : null;
}

/**
 * Canonical to what the editor shows. Short only where the engine reads it back as the same
 * type: a plain number is an Int32 when it is whole and fits, else a Double.
 */
export function toEditable(node: JsonNode): JsonNode {
  if (node.kind === 'array') return { kind: 'array', items: node.items.map(toEditable) };
  if (node.kind !== 'object') return node;
  const one = typed(node);
  if (one?.[0] === '$numberInt') return number(one[1]);
  if (one?.[0] === '$numberDouble') {
    const n = Number(one[1]);
    const readsAsInt = Number.isInteger(n) && n >= -INT32 && n < INT32;
    return Number.isFinite(n) && !readsAsInt ? number(JSON.stringify(n)) : node;
  }
  const [key, inner] = node.entries[0] ?? [];
  if (node.entries.length === 1 && key === '$date' && inner) {
    const ms = Number(typed(inner)?.[1] ?? NaN);
    // The engine reads ISO dates of these years only.
    return ms >= 0 && ms < 253_402_300_800_000
      ? { kind: 'object', entries: [['$date', { kind: 'string', value: new Date(ms).toISOString() }]] }
      : node;
  }
  // $oid, $numberLong, $binary, … have no shorter form.
  if (key?.startsWith('$')) return node;
  return { kind: 'object', entries: node.entries.map(([k, v]) => [k, toEditable(v)]) };
}

/** A number somebody typed: whole numbers a JavaScript number can't hold go as a long. */
function typedNumber(raw: string, before: JsonNode | undefined): JsonNode {
  const wrap = (key: string, value: string): JsonNode => ({ kind: 'object', entries: [[key, { kind: 'string', value }]] });
  // The field keeps its type: a double stays a double when 5.5 becomes 6, a long stays a long.
  const type = before && typed(before)?.[0];
  if (type === '$numberDouble' || (type === '$numberLong' && /^-?\d+$/.test(raw))) return wrap(type, raw);
  if (/^-?\d+$/.test(raw) && !Number.isSafeInteger(Number(raw))) {
    const n = BigInt(raw);
    if (n >= -(2n ** 63n) && n < 2n ** 63n) return wrap('$numberLong', raw);
  }
  return number(raw);
}

/**
 * The text to send: `edited` with every part that still reads as it was shown replaced by the
 * canonical original.
 */
export function restoreUntouched(edited: JsonNode, canonical: JsonNode | undefined): JsonNode {
  if (canonical && same(edited, toEditable(canonical))) return canonical;
  if (edited.kind === 'number') return typedNumber(edited.raw, canonical);
  if (edited.kind === 'array') {
    const before = canonical?.kind === 'array' ? canonical.items : [];
    // An item that moved (one was added or removed above it) is found by how it was shown.
    const byText = new Map(before.map((c) => [printNode(toEditable(c)), c]));
    return { kind: 'array', items: edited.items.map((v, i) => byText.get(printNode(v)) ?? restoreUntouched(v, before[i])) };
  }
  // `$date` and the like are one value; in a document that has names of its own, "$x" is a name.
  const isValue = (n: JsonNode | undefined) => n?.kind !== 'object' || !n.entries.length || n.entries[0]![0].startsWith('$');
  if (edited.kind === 'object' && !(edited.entries[0]?.[0].startsWith('$') && isValue(canonical))) {
    const before = new Map(canonical?.kind === 'object' ? canonical.entries : []);
    return { kind: 'object', entries: edited.entries.map(([k, v]) => [k, restoreUntouched(v, before.get(k))]) };
  }
  return edited;
}
