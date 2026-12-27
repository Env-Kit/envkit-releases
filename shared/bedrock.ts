/**
 * "Prepare Bedrock" — shared between the engine, IPC and the renderer.
 * See engine/bedrock.ts for what the action writes.
 */

/** A `.env` line the user should set by hand (their existing `.env` is never edited). */
export interface BedrockEnvSuggestion {
  key: string;
  /** The full line to put in `.env`, e.g. `DB_HOST='127.0.0.1:3306'`. */
  line: string;
}

export interface BedrockPrepareResult {
  /**
   * `.env` was written: it did not exist (or was an untouched copy of
   * `.env.example`, as older Bedrock scaffolds leave it).
   */
  envCreated: boolean;
  /**
   * When `.env` already existed it is left alone; these are the values that
   * differ from what EnvKit would set (empty when it already matches).
   */
  suggestions: BedrockEnvSuggestion[];
  /** The `WP_HOME` for this site, e.g. `https://blog.test`. */
  homeUrl: string;
  /** Database name created / suggested. */
  dbName: string;
  /** The database was created (or already existed) on the main MySQL server. */
  dbCreated: boolean;
  /** Why the database step was skipped/failed (MySQL not installed, …). */
  dbError?: string;
}

export interface BedrockCreateResult {
  name: string;
  hostname: string;
  url: string;
  /** null when the scaffold worked but preparing failed (see prepareError). */
  prepare: BedrockPrepareResult | null;
  prepareError?: string;
}

/** roots/bedrock's composer.json requires `"php": ">=8.3"`. */
export const BEDROCK_MIN_PHP = '8.3';

function majorMinor(version: string): [number, number] | null {
  const m = /^(\d+)\.(\d+)/.exec(version.trim());
  return m ? [Number(m[1]), Number(m[2])] : null;
}

function meetsBedrockPhp(version: string): boolean {
  const v = majorMinor(version);
  const min = majorMinor(BEDROCK_MIN_PHP)!;
  return !!v && (v[0] > min[0] || (v[0] === min[0] && v[1] >= min[1]));
}

/**
 * Why `composer create-project roots/bedrock` would fail with the default PHP,
 * or null when it is new enough. Composer runs with the default PHP, and its
 * own refusal ("roots/bedrock requires php >=8.3") doesn't say what to change.
 */
export function bedrockPhpBlocker(defaultPhp: string | null, installed: readonly string[]): string | null {
  if (!defaultPhp || meetsBedrockPhp(defaultPhp)) return null;
  const newer = installed.filter(meetsBedrockPhp).sort((a, b) => b.localeCompare(a, undefined, { numeric: true }));
  const fix = newer.length
    ? `Make PHP ${newer[0]} the default in Services → PHP, then try again.`
    : `Install PHP ${BEDROCK_MIN_PHP} or newer in Services → PHP and make it the default, then try again.`;
  return `Bedrock needs PHP ${BEDROCK_MIN_PHP} or newer, and your default PHP is ${defaultPhp}. ${fix}`;
}
