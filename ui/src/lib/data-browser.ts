import type { TFunction } from 'i18next';
import type { DataBrowserErrorCode, DataBrowserResult } from '@shared/ipc';

/** A browser call that came back `{ ok: false }` — an expected condition. */
export class BrowserFailure extends Error {
  constructor(
    readonly code: DataBrowserErrorCode,
    message: string,
  ) {
    super(message);
  }
}

/** Unwrap a result envelope; `{ ok: false }` throws a BrowserFailure. */
export async function unwrap<T>(call: Promise<DataBrowserResult<T>>): Promise<T> {
  const r = await call;
  if (!r.ok) throw new BrowserFailure(r.code, r.message);
  return r.value;
}

export interface BrowserError {
  code: DataBrowserErrorCode | 'unknown';
  message: string;
}

export function toBrowserError(err: unknown): BrowserError {
  if (err instanceof BrowserFailure) return { code: err.code, message: err.message };
  const message = err instanceof Error ? err.message.replace(/^Error invoking remote method '[^']+': (Error: )?/, '') : String(err);
  return { code: 'unknown', message };
}

/** The one line shown for an error, in the UI language where the code is known. */
export function browserErrorText(err: BrowserError, engine: string, t: TFunction): string {
  switch (err.code) {
    case 'stopped':
      return t('databases.browse.stopped', { engine });
    case 'auth':
      return t('databases.redis.authChanged');
    case 'timeout':
      return t('databases.browse.timeout', { engine });
    case 'gone':
      return engine === 'Redis' ? t('databases.redis.keyGone') : t('databases.mongo.docGone');
    case 'exists':
      return t('databases.redis.keyExists');
    case 'badJson':
      return t('databases.mongo.badJson');
    case 'missing':
      return t('databases.mongo.moduleMissing');
    default:
      return err.message;
  }
}
