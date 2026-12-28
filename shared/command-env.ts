/**
 * A site's own environment variables for the commands EnvKit starts (Site → Run). The rules are the
 * engine's (sites/command_env.rs), which checks again: here they put the message on the row.
 */
export const MAX_COMMAND_VARS = 100;
const MAX_NAME = 128;
const MAX_VALUE = 4000;

/** What a command needs to find its programs and the site's PHP settings: EnvKit sets these. */
const RESERVED = ['PATH', 'PATHEXT', 'COMSPEC', 'SYSTEMROOT', 'WINDIR', 'PHPRC', 'PHP_INI_SCAN_DIR', 'ZDOTDIR'];

export type CommandVarProblem = 'name' | 'reserved' | 'duplicate' | 'value';

export interface CommandVar {
  name: string;
  value: string;
}

/** The first problem of each row, or null. `windows`: there `Path` and `PATH` are one variable. */
export function commandVarProblems(rows: CommandVar[], windows: boolean): (CommandVarProblem | null)[] {
  const seen = new Set<string>();
  return rows.map(({ name: typed, value }) => {
    const name = typed.trim();
    if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name) || name.length > MAX_NAME) return 'name';
    const upper = name.toUpperCase();
    if (RESERVED.includes(upper) || upper.startsWith('ENVKIT_')) return 'reserved';
    const key = windows ? upper : name;
    if (seen.has(key)) return 'duplicate';
    seen.add(key);
    return /[\r\n\0]/.test(value) || [...value].length > MAX_VALUE ? 'value' : null;
  });
}
