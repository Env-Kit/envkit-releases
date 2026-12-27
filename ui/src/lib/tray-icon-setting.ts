/**
 * Settings → General → Tray icon (general.tray_icon, 1.0.2). The shell reads the same value
 * (desktop/src/tray_icon.rs `Style::parse`): "color" / "mono", and anything else is each OS's
 * look before the setting existed: the colour mark, but monochrome (a template image) on macOS.
 */
export type TrayIconStyle = 'color' | 'mono';

export function trayIconStyle(saved: unknown, platform: string): TrayIconStyle {
  if (saved === 'mono' || saved === 'color') return saved;
  return platform === 'darwin' ? 'mono' : 'color';
}

/** The hint under the picker: what Monochrome looks like on this OS. */
export function trayIconHintKey(platform: string): string {
  if (platform === 'darwin') return 'settings.trayIcon.hintMac';
  if (platform === 'win32') return 'settings.trayIcon.hintWindows';
  return 'settings.trayIcon.hintLinux';
}
