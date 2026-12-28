import { describe, expect, it } from 'vitest';
import { commandVarProblems } from '../command-env';

const problems = (rows: [string, string][], windows = false) =>
  commandVarProblems(rows.map(([name, value]) => ({ name, value })), windows);

describe('commandVarProblems', () => {
  it('takes letters, digits and underscores', () => {
    expect(problems([['LARAVEL_ENV', '.env.local'], [' _x9 ', ''], ['app_name', 'a "b" % $c']])).toEqual([null, null, null]);
    for (const bad of ['', ' ', '9A', 'A-B', 'A B', 'A=B', 'É', 'A'.repeat(129)]) expect(problems([[bad, 'v']])).toEqual(['name']);
  });

  it('refuses what EnvKit sets, in any case', () => {
    expect(problems([['Path', 'x'], ['PHP_INI_SCAN_DIR', 'x'], ['envkit_data_dir', 'x']])).toEqual(['reserved', 'reserved', 'reserved']);
  });

  it('refuses a name twice, and on Windows in another case too', () => {
    expect(problems([['A', '1'], ['A', '2']])).toEqual([null, 'duplicate']);
    expect(problems([['A', '1'], ['a', '2']])).toEqual([null, null]);
    expect(problems([['A', '1'], ['a', '2']], true)).toEqual([null, 'duplicate']);
  });

  it('refuses a value of several lines or too long', () => {
    expect(problems([['A', 'x\ny'], ['B', 'x\0'], ['C', 'x'.repeat(4001)], ['D', 'x'.repeat(4000)]])).toEqual(['value', 'value', 'value', null]);
  });
});
