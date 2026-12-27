/** useSeenFeature id for SILO's "new" marker (Services card → cleared on SILO's page). */
export const SILO_FEATURE_ID = 'feat-service-silo';

/**
 * The user clicked "Switch to SILO": SILO serves MinIO's ports and data, and the
 * engine refuses to start MinIO (s3StartConflict). False for everyone who never
 * switched, including every config without a `services.silo` section.
 */
export function configReplacesMinio(
  config: { services?: Record<string, unknown> } | null | undefined,
): boolean {
  const silo = config?.services?.silo as { replaces_minio?: unknown } | undefined;
  return silo?.replaces_minio === true;
}

/**
 * A Start on this service can only be refused right now: a stopped MinIO while
 * SILO stands in for it. The stopped MinIO row still
 * offered Start, which threw "MinIO is switched to SILO …". A MinIO that is
 * somehow running keeps its Stop.
 */
export function minioStartLocked(serviceId: string, replacesMinio: boolean, running = false): boolean {
  return serviceId === 'minio' && replacesMinio && !running;
}

/**
 * What SILO's Settings tab loads. The tab shows as soon as a SILO version
 * folder is on disk, but `services.silo` (and so its settings) exists only
 * once the install is recorded with its binary; asking for settings before
 * that threw "SILO is not installed.". So read
 * `info` first and only ask for settings when SILO is installed.
 */
export async function loadSiloSettings<S, I extends { installed: boolean }>(api: {
  info: () => Promise<I>;
  getSettings: () => Promise<S>;
}): Promise<{ info: I | null; settings: S | null }> {
  const info = await api.info().catch(() => null);
  if (info && !info.installed) return { info, settings: null };
  return { info, settings: await api.getSettings() };
}
