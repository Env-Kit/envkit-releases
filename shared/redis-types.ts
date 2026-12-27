export type RedisKeyType = 'string' | 'hash' | 'list' | 'set' | 'zset' | 'stream';

export type RedisWritableType = Exclude<RedisKeyType, 'stream'>;

export interface RedisInfo {
  keys: number;
  usedMemoryBytes: number;
  /** 0–1; null until the server has served a lookup. */
  hitRatio: number | null;
  /** Databases holding at least one key, ascending. */
  dbsWithKeys: number[];
}

export interface RedisScanPage {
  keys: string[];
  /** '0' when the scan is complete. */
  cursor: string;
}

export interface RedisStreamEntry {
  id: string;
  fields: [string, string][];
}

export type RedisValue =
  | { type: 'string'; value: string }
  | { type: 'hash'; value: [string, string][] }
  | { type: 'list'; value: string[] }
  | { type: 'set'; value: string[] }
  | { type: 'zset'; value: [string, string][] }
  | { type: 'stream'; value: RedisStreamEntry[] };

export type RedisKeyDetails = RedisValue & {
  /** null = no expiry. */
  ttlSeconds: number | null;
  /** Byte length (string) or member count (collections). */
  length: number;
  /** Only part of the value was read — shown read-only. */
  truncated: boolean;
  /** Some of the value isn't text and arrived with replacement characters — shown read-only. */
  binary?: boolean;
};

/** What the UI writes: the whole value of one key. */
export type RedisWriteValue =
  | { type: 'string'; value: string }
  | { type: 'hash'; value: [string, string][] }
  | { type: 'list'; value: string[] }
  | { type: 'set'; value: string[] }
  | { type: 'zset'; value: [string, number][] };
