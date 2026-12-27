/**
 * A doskey macro name, as Cmder's user_aliases.cmd accepts it: no whitespace,
 * no `=`, not empty. Shared by the engine (which writes the file) and the
 * Tools page (which greys out the Add button) so both agree on one rule.
 */
export function isValidCmderAliasName(name: string): boolean {
  return /^[^\s=]+$/.test(name);
}
