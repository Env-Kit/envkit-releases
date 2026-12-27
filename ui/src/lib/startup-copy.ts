/**
 * Settings → Startup copy per OS. The login-item toggle registers EnvKit with
 * the OS the app runs on, so its label and the section hint must name THAT OS:
 * a Mac read "Launch EnvKit at Windows login" (#166).
 */
export function startupCopyKeys(platform: string): { launchOnLogin: string; hint: string } {
  const mac = platform === 'darwin';
  // Linux (the Rust/Tauri build) is neither: it read "Launch EnvKit at Windows login".
  if (platform === 'linux') return { launchOnLogin: 'ux3.os.launchOnLogin', hint: 'ux3.os.startupHint' };
  return {
    launchOnLogin: mac ? 'settings.startup.launchOnLoginMac' : 'settings.startup.launchOnLogin',
    hint: mac ? 'settings.startup.hintMac' : 'settings.startup.hint',
  };
}
