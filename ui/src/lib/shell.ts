/**
 * Which shell this window runs in: the new app (Tauri window + the envkitd daemon) or classic
 * (Electron). The pages are shared, so a control the new app's engine does not act on yet is
 * hidden there rather than shown as a switch that saves and does nothing.
 */
export function isNewApp(win: unknown = typeof window === 'undefined' ? undefined : window): boolean {
  return typeof win === 'object' && win !== null && '__TAURI__' in win;
}

/**
 * The name this build carries ("EnvKit", or "EnvKit Dev" for a build without the release settings),
 * from the shell. Null in classic, or when the shell doesn't say.
 */
export async function appName(win: unknown = typeof window === 'undefined' ? undefined : window): Promise<string | null> {
  const app = (win as { __TAURI__?: { app?: { getName?: () => Promise<string> } } } | undefined)?.__TAURI__?.app;
  try {
    return (await app?.getName?.()) || null;
  } catch {
    return null;
  }
}

/**
 * Settings the new app stores (so a classic config keeps them) but nothing in it reads yet.
 * Each is hidden in the new app only; classic shows them all. Remove an entry when the daemon
 * or the shell implements it.
 */
export const NOT_IN_NEW_APP = [
  'hardware_acceleration',
  // The daemon installs catalog versions only (installer.rs: "… is not offered in this build").
  'custom_version',
] as const;

export type NewAppGap = (typeof NOT_IN_NEW_APP)[number];

/** Whether to draw the control for `setting` in this shell. */
export function settingAvailable(setting: NewAppGap, newApp: boolean = isNewApp()): boolean {
  return !(newApp && NOT_IN_NEW_APP.includes(setting));
}
