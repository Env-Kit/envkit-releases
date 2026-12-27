/** Pure helpers for Tools → Git profiles (the form's key choice and the "Use for sites…" picker). */

/** How a profile gets its SSH key: a new one made on Save, a file the user has, or none. */
export type SshKeyChoice = 'create' | 'existing' | 'none';

/** A new profile starts on "Create a key for me"; an existing one shows the key it has. */
export function initialKeyChoice(sshKey: string | null | undefined, isNew: boolean): SshKeyChoice {
  if (sshKey && sshKey.trim()) return 'existing';
  return isNew ? 'create' : 'none';
}

/** The profile name to save: what the user typed, else the email, else the commit name. */
export function profileLabel(label: string, userEmail: string, userName: string): string {
  return label.trim() || userEmail.trim() || userName.trim();
}

/**
 * Cheap checks done before a key is generated, so a typo in the email doesn't leave an unused key
 * in ~/.ssh. The engine still validates everything on Save; this only mirrors its two basic rules.
 */
export function readyForKey(userName: string, userEmail: string): boolean {
  const email = userEmail.trim();
  return userName.trim() !== '' && email.includes('@') && !/\s/.test(email);
}

/**
 * The sites to apply the profile to and the sites to revert, from the checked set and the sites
 * that use the profile now. Unchanged sites are left alone. Both lists keep the input order.
 */
export function planSiteChanges(checked: ReadonlySet<string>, current: readonly string[]): { apply: string[]; revert: string[] } {
  const now = new Set(current);
  return {
    apply: [...checked].filter((s) => !now.has(s)),
    revert: current.filter((s) => !checked.has(s)),
  };
}
