import { describe, expect, it } from 'vitest';
import {
  checkObjectText,
  docSummary,
  editableText,
  idLabel,
  idText,
  entryText,
  jsonTokens,
  previewValue,
  mongoSave,
  toEntries,
  valueKind,
} from '../mongo-browser';

describe('previewValue', () => {
  it('shows EJSON types the way people read them', () => {
    expect(previewValue({ $oid: '6ad4e32dade1b8915baec679' })).toBe('ObjectId("6ad4e32dade1b8915baec679")');
    expect(previewValue({ $date: '2026-10-18T12:00:00Z' })).toBe('2026-10-18T12:00:00Z');
    expect(previewValue({ $date: { $numberLong: '0' } })).toBe('1970-01-01T00:00:00.000Z');
    expect(previewValue({ $numberDecimal: '9.99' })).toBe('9.99');
    expect(previewValue('active')).toBe('"active"');
    expect(previewValue([1, 2, 3])).toBe('[3]');
    expect(previewValue({ a: 1, b: 2 })).toBe('{…}');
    expect(previewValue(null)).toBe('null');
    expect(previewValue('x'.repeat(100), 10)).toHaveLength(10);
  });
});

describe('document helpers', () => {
  const doc = { name: 'Ada', _id: { $oid: 'abc' }, a: 1, b: 2, c: 3 };
  it('summarises the first fields after _id with their kind, counting the rest', () => {
    expect(docSummary(doc)).toEqual({
      fields: [['name', '"Ada"', 'string'], ['a', '1', 'number'], ['b', '2', 'number'], ['c', '3', 'number']],
      more: 0,
    });
    expect(docSummary({ ...doc, d: 4, e: null }).more).toBe(2);
  });
  it('labels _id for the card header', () => {
    expect(idLabel(doc)).toEqual({ objectId: true, text: 'abc' });
    expect(idLabel({ _id: 'slug' })).toEqual({ objectId: false, text: '"slug"' });
    expect(idLabel({ _id: 42 })).toEqual({ objectId: false, text: '42' });
  });
  it('classifies values for styling', () => {
    expect(valueKind('x')).toBe('string');
    expect(valueKind(1)).toBe('number');
    expect(valueKind({ $numberDecimal: '9.99' })).toBe('number');
    expect(valueKind(null)).toBe('literal');
    expect(valueKind(true)).toBe('literal');
    expect(valueKind({ $oid: 'abc' })).toBe('id');
    expect(valueKind({ $date: '2026-10-18T12:00:00Z' })).toBe('date');
    expect(valueKind([1])).toBe('container');
    expect(valueKind({ a: 1 })).toBe('container');
  });
  it('tokenises pretty JSON losslessly, telling keys from string values', () => {
    const json = JSON.stringify({ a: 'x: "y"', n: -1.5e3, ok: true, z: null, arr: [1, 'two'] }, null, 2);
    const tokens = jsonTokens(json);
    expect(tokens.map((tk) => tk.text).join('')).toBe(json);
    const kinds = (text: string) => tokens.filter((tk) => tk.text === text).map((tk) => tk.kind);
    expect(kinds('"a"')).toEqual(['key']);
    expect(kinds('"x: \\"y\\""')).toEqual(['string']);
    expect(kinds('-1500')).toEqual(['number']);
    expect(kinds('true')).toEqual(['literal']);
    expect(kinds('null')).toEqual(['literal']);
    expect(kinds('"two"')).toEqual(['string']);
  });
  it('checks filter/document text', () => {
    expect(checkObjectText('', true)).toBeNull();
    expect(checkObjectText('', false)).toBe('json');
    expect(checkObjectText('{ "status": "active" }', true)).toBeNull();
    expect(checkObjectText('{ "status": ', true)).toBe('json');
    expect(checkObjectText('[1]', true)).toBe('object');
  });
});

/** A document as the engine sends it: canonical text, every type written out. */
const CANONICAL =
  '{"_id":{"$numberLong":"9007199254740993"},"name":"Ada","price":{"$numberInt":"5"},"whole":{"$numberDouble":"5.0"},' +
  '"rate":{"$numberDouble":"0.1"},"big":{"$numberDouble":"10000000000.0"},"zero":{"$numberDouble":"-0.0"},"nan":{"$numberDouble":"NaN"},' +
  '"long":{"$numberLong":"9007199254740993"},"small":{"$numberLong":"7"},"at":{"$date":{"$numberLong":"1766620800123"}},' +
  '"old":{"$date":{"$numberLong":"-5000"}},"ref":{"$oid":"6ad4e32dade1b8915baec679"},"money":{"$numberDecimal":"9.90"},' +
  '"blob":{"$binary":{"base64":"AAEC/w==","subType":"00"}},"re":{"$regularExpression":{"pattern":"^a","options":"i"}},' +
  '"years":{"2025":{"$numberInt":"1"},"2024":{"$numberDouble":"2.0"}},"list":[{"$numberDouble":"1.0"},{"$numberInt":"2"},[]],"none":null,"yes":true,"empty":{}}';
const [entry] = toEntries({ docs: [{ _id: 1 }], canonical: [CANONICAL] });
const source = entry!.source!;
const withoutId = CANONICAL.replace('"_id":{"$numberLong":"9007199254740993"},', '');

describe('editing keeps what was not touched', () => {
  it('shows the short form only where the engine reads it back as the same value', () => {
    const shown = JSON.parse(editableText(source)) as Record<string, unknown>;
    expect(shown).not.toHaveProperty('_id');
    expect(shown).toMatchObject({
      name: 'Ada',
      price: 5,
      whole: { $numberDouble: '5.0' },
      rate: 0.1,
      big: 10_000_000_000,
      zero: { $numberDouble: '-0.0' },
      long: { $numberLong: '9007199254740993' },
      small: { $numberLong: '7' },
      at: { $date: '2025-12-25T00:00:00.123Z' },
      old: { $date: { $numberLong: '-5000' } },
      list: [{ $numberDouble: '1.0' }, 2, []],
    });
  });
  it('sends nothing when nothing was changed', () => {
    expect(mongoSave(editableText(source), source)).toBeNull();
    // Another layout is no change either.
    expect(mongoSave(editableText(source).replace(/\n\s*/g, ' '), source)).toBeNull();
  });
  const edit = (from: string, to: string) => {
    const text = editableText(source);
    expect(text).toContain(from);
    return mongoSave(text.replace(from, to), source);
  };
  it('sends one changed field and nothing else, keeping its type', () => {
    expect(edit('"price": 5', '"price": 6')).toEqual({ set: '{"price":6}', unset: [] });
    expect(edit('"rate": 0.1', '"rate": 6')).toEqual({ set: '{"rate":{"$numberDouble":"6"}}', unset: [] });
    expect(edit('"name": "Ada"', '"n": 9007199254740995')).toEqual({ set: '{"n":{"$numberLong":"9007199254740995"}}', unset: ['name'] });
    // Inside an object the untouched neighbours keep their types.
    expect(edit('"2025": 1', '"2025": 4')).toEqual({ set: '{"years":{"2025":4,"2024":{"$numberDouble":"2.0"}}}', unset: [] });
  });
  it('sends the whole document, type for type, when an update cannot say it', () => {
    for (const name of ['a.b', '$a', '']) {
      expect(edit('"name": "Ada"', `"${name}": "Ada"`)).toEqual({ doc: withoutId.replace('"name"', `"${name}"`) });
    }
    const two = toEntries({ docs: [{}], canonical: ['{"a":{"$numberDouble":"1.0"},"b":{"$numberLong":"2"}}'] })[0]!.source!;
    expect(mongoSave('{"b":{"$numberLong":"2"},"a":{"$numberDouble":"1.0"}}', two)).toEqual({
      doc: '{"b":{"$numberLong":"2"},"a":{"$numberDouble":"1.0"}}',
    });
  });
  it('keeps the items of a list when one is removed above them', () => {
    const src = toEntries({ docs: [{}], canonical: ['{"l":["x",{"$numberDouble":"0.1"},{"$numberDouble":"0.2"}]}'] })[0]!.source!;
    expect(mongoSave('{"l":[0.1,0.2]}', src)).toEqual({ set: '{"l":[{"$numberDouble":"0.1"},{"$numberDouble":"0.2"}]}', unset: [] });
  });
  it('keeps the stored order of keys that look like numbers', () => {
    expect(entryText(entry!).indexOf('"2025"')).toBeLessThan(entryText(entry!).indexOf('"2024"'));
  });
  it('addresses the document by its exact _id', () => {
    expect(idText(entry!)).toBe('{"$numberLong":"9007199254740993"}');
    expect(idText({ doc: { _id: 'slug' }, source: null })).toBe('"slug"');
  });
  it('has nothing to edit when the engine sent the short form only', () => {
    expect(toEntries({ docs: [{ _id: 1, a: 5 }] })).toEqual([{ doc: { _id: 1, a: 5 }, source: null }]);
  });
});
