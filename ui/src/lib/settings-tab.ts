/** Settings remembers its open section here (pages/Settings.tsx reads it when it mounts). */
export const SETTINGS_TAB_KEY = 'envkit-settings-tab';

/** Make Settings open on `id` the next time it is shown (call before navigating to /settings). */
export function rememberSettingsTab(id: string): void {
  try {
    sessionStorage.setItem(SETTINGS_TAB_KEY, id);
  } catch {
    // no storage: Settings opens on its default section
  }
}
