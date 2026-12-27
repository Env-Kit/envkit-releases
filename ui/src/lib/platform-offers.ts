/**
 * What the app does not offer on a platform because it could only fail there. Reads the platform
 * when asked (no import of the engine API), so pure modules and their tests can use it.
 */
function platform(): string | undefined {
  return typeof window === 'undefined' ? undefined : window.envkit?.platform;
}

/**
 * pgAdmin has a bundle for macOS and Windows only (the engine answers "pgAdmin has no build for
 * linux …"), so Linux does not show its buttons or its card.
 */
export function pgAdminAvailable(): boolean {
  return platform() !== 'linux';
}
