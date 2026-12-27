/**
 * Files → a storage connection's form: what is wrong with a field, before it is sent. The same
 * rules as envkitd's (vfs/store.rs `validate`), so the message can sit next to the field.
 */
export type StorageField = 'host' | 'port' | 'account' | 'user';
/** The message of each field with a problem: a key under `files.store.err`. */
export type StorageErrors = Partial<Record<StorageField, 'host' | 'hostFormat' | 'port' | 'account' | 'accessKey'>>;

/** A host name or address: no scheme, path or spaces (store.rs `valid_host`). */
export function validHost(h: string): boolean {
  const bare = h.replace(/^\[/, '').replace(/\]$/, '');
  return bare.length > 0 && bare.length <= 253 && /^[A-Za-z0-9._:-]+$/.test(bare);
}

export function hostError(host: string): StorageErrors['host'] {
  if (!host) return 'host';
  return validHost(host) ? undefined : 'hostFormat';
}

/** Empty is fine (the usual port); else 1 to 65535. */
export function portError(port: string): StorageErrors['port'] {
  const n = Number(port);
  return !port || (Number.isInteger(n) && n >= 1 && n <= 65535) ? undefined : 'port';
}

/** Only the fields that have a problem. */
export function onlyErrors(e: StorageErrors): StorageErrors {
  return Object.fromEntries(Object.entries(e).filter(([, v]) => v)) as StorageErrors;
}
