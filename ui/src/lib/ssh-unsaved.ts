/**
 * Servers → SSH: files with unsaved changes per tab (the editor open on it, or a draft it keeps
 * for when the file opens again). Editor state is this window's memory, so such a tab cannot move
 * to another window: "Save or discard the open file first".
 */
const unsaved = new Set<string>();
const key = (tab: string, path: string) => `${tab}\u0000${path}`;

export function setUnsavedFile(tab: string, path: string, dirty: boolean): void {
  if (dirty) unsaved.add(key(tab, path));
  else unsaved.delete(key(tab, path));
}

/** Whether any of `tabs` has a file with unsaved changes. */
export function hasUnsavedFile(tabs: Iterable<string>): boolean {
  const want = new Set(tabs);
  for (const k of unsaved) if (want.has(k.slice(0, k.indexOf('\u0000')))) return true;
  return false;
}
