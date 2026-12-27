import type { EnvKitAPI } from '@shared/ipc';
import { BRAND } from '@shared/brand';

declare global {
  interface Window {
    envkit: EnvKitAPI;
  }
}

function resolveEnvKitApi(): EnvKitAPI {
  // No window: a unit test that imports a module which talks to the bridge only when it is used.
  if (typeof window === 'undefined') return {} as EnvKitAPI;
  const api = window.envkit;
  if (!api) {
    throw new Error(
      `${BRAND.name} preload bridge missing — restart the app after npm run build`,
    );
  }
  return api;
}

/** Typed handle to the preload-exposed IPC bridge (see `src/main/preload.ts`). */
export const envkit: EnvKitAPI = resolveEnvKitApi();
