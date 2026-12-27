/**
 * "Prepare CodeIgniter" — shared between the engine, IPC and the renderer.
 * See engine/codeigniter.ts for what the action writes.
 */
export interface CodeIgniterPrepareResult {
  /** `.env` did not exist and was created (from the project's `env` sample when present). */
  envCreated: boolean;
  /** `.env` keys whose value changed (empty on a re-run with nothing to do). */
  changedKeys: string[];
  /** The `app.baseURL` written, e.g. `https://shop.test/`. */
  baseUrl: string;
  /** Database name written to `database.default.database`. */
  dbName: string;
  /** The database was created (or already existed) on the main MySQL server. */
  dbCreated: boolean;
  /** Why the database step was skipped/failed (MySQL not installed, …); `.env` is written either way. */
  dbError?: string;
}

export interface CodeIgniterCreateResult {
  name: string;
  hostname: string;
  url: string;
  /** null when the scaffold worked but preparing `.env` failed (see prepareError). */
  prepare: CodeIgniterPrepareResult | null;
  prepareError?: string;
}
