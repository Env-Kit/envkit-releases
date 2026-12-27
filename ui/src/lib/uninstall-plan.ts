/**
 * Pure logic behind the Uninstall confirm on a service's page: what happens to the version's
 * data (services.uninstallPlan), and whether "Also delete its data" is offered. No React, no IPC.
 */
import type { ServiceUninstallPlan } from '@shared/ipc';

export type UninstallDataCase =
  /** Not a data service (PHP, web servers, runtimes…), or no plan: only program files go. */
  | { kind: 'none' }
  /** A data service whose data folder is empty or missing: nothing to delete. `inside`: other
   *  folders that may hold databases, always moved out and kept. */
  | { kind: 'empty'; outside: string | null; inside: string[] }
  /** A data folder that holds something: kept (moved to `movedTo`) unless the user ticks delete. */
  | { kind: 'data'; folder: string; movedTo: string; outside: string | null; inside: string[] };

/** `movedTo` is the folder the engine makes: `<keepUnder>/.data-<version>-<time>`. */
export function uninstallDataCase(plan: ServiceUninstallPlan | null | undefined, sep: '\\' | '/'): UninstallDataCase {
  if (!plan || !plan.dataService) return { kind: 'none' };
  const outside = plan.outsideDataFolder ?? null;
  const inside = plan.keepsInside ?? [];
  if (!plan.holdsData || !plan.dataFolder || !plan.keepUnder) return { kind: 'empty', outside, inside };
  return { kind: 'data', folder: plan.dataFolder, movedTo: `${plan.keepUnder}${sep}.data-${plan.version}-…`, outside, inside };
}

/** The uninstall options sent: data is deleted only when offered AND ticked. */
export function uninstallOptions(c: UninstallDataCase, deleteTicked: boolean): { deleteData?: true } {
  return c.kind === 'data' && deleteTicked ? { deleteData: true } : {};
}
