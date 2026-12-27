/**
 * The Databases page's Redis/MongoDB browsers answer over IPC with a result
 * envelope instead of rejecting: expected conditions (server stopped, key gone,
 * bad filter JSON) must not reach Electron's handler-rejection console.error,
 * which is error telemetry. Unexpected failures still reject (and are reported).
 */
export type DataBrowserErrorCode =
  /** The server isn't running / refused the connection. */
  | 'stopped'
  /** Redis rejected the configured password. */
  | 'auth'
  /** No answer in time; the connection was reset. */
  | 'timeout'
  /** The key/document no longer exists. */
  | 'gone'
  /** A key with that name already exists (Add key). */
  | 'exists'
  /** Input refused by validation. */
  | 'invalid'
  /** Filter/document text isn't valid (E)JSON. */
  | 'badJson'
  /** The MongoDB driver module isn't installed. */
  | 'missing'
  /** Any other error reported by the server; the message says what. */
  | 'server';

export type DataBrowserResult<T> =
  | { ok: true; value: T }
  | { ok: false; code: DataBrowserErrorCode; message: string };

/** What the MongoDB Browse view needs before it can show anything. */
export interface MongoBrowserStatus {
  /** The driver module (or mongo-express's driver) is on disk. */
  moduleInstalled: boolean;
  serverRunning: boolean;
  /** Download size of the module, shown on the Install button. */
  moduleSizeBytes: number;
}
