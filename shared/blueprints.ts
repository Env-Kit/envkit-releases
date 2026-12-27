/**
 * Project blueprints — a zip the user keeps (WordPress base theme, Laravel
 * skeleton, …) that becomes a new site in one step. The zip stays where the
 * user put it (path reference); re-zipping updates the blueprint automatically.
 */
import { sanitizeDbName, type WordPressAdmin, type WordPressCreateResult } from './wordpress';

export type BlueprintKind = 'wordpress' | 'laravel' | 'generic';

export interface Blueprint {
  id: string;
  name: string;
  /** Absolute path to the user's zip — not copied into the data dir. */
  zipPath: string;
  kind: BlueprintKind;
  /** When true, create a MySQL database before rewriting config. */
  createDatabase: boolean;
  /** Defaults to `{{name}}` → sanitizeDbName(siteName). */
  dbNameTemplate?: string;
  /** Optional shell command run in the new project root (site PATH env). */
  postCreate?: string;
  createdAt: string;
}

export interface BlueprintInspectResult {
  kind: BlueprintKind;
  /** When set, extract strips this single top-level folder (WordPress-style). */
  stripTopLevelFolder: string | null;
  /** True when the zip contains `db/*.sql` (after any strip). */
  hasSqlDump: boolean;
}

export interface BlueprintCreateOptions {
  name: string;
  dbName?: string;
  /**
   * WordPress blueprints without a db/*.sql dump only: finish WordPress's own
   * install over loopback (same as WordPressCreateOptions.admin). Ignored for
   * other kinds and when the blueprint ships a dump.
   */
  admin?: WordPressAdmin | null;
  /**
   * Rust app only (issue #262): the `$table_prefix` written to wp-config.php for a WordPress
   * blueprint without a db/*.sql dump (a dump brings its own). Omit / blank = the `wp_` of the zip.
   */
  tablePrefix?: string;
}

/** How far the WordPress install got for a dump-less WordPress blueprint. */
export type BlueprintWordPressResult = Pick<
  WordPressCreateResult,
  'outcome' | 'adminUrl' | 'installUrl' | 'detail' | 'reason' | 'status'
>;

export interface BlueprintCreateResult {
  name: string;
  hostname: string;
  url: string;
  dbName: string | null;
  kind: BlueprintKind;
  notes: string[];
  /** Present only when the WordPress no-dump path ran (outcome 'wizard' when no admin was given). */
  wordpress?: BlueprintWordPressResult;
}

/**
 * The one decision point for "does this blueprint finish WordPress's own
 * install?" — engine, renderer and tests all agree on it. The admin is used
 * only when the blueprint is WordPress, creates a database, ships no
 * db/*.sql dump (a dump is an already-installed site) and an admin was given.
 */
export function resolveBlueprintAdmin(input: {
  kind: BlueprintKind;
  createDatabase: boolean;
  hasSqlDump: boolean;
  admin?: WordPressAdmin | null;
}): WordPressAdmin | null {
  if (input.kind !== 'wordpress' || !input.createDatabase || input.hasSqlDump) return null;
  return input.admin ?? null;
}

/** Resolve the DB name from a template (`{{name}}` → sanitized site name). */
export function resolveBlueprintDbName(
  template: string | undefined,
  siteName: string,
): string {
  const raw = (template ?? '{{name}}').replace(/\{\{\s*name\s*\}\}/gi, siteName.trim());
  return sanitizeDbName(raw);
}

export const BLUEPRINT_KINDS: BlueprintKind[] = ['wordpress', 'laravel', 'generic'];

export function isBlueprintKind(value: unknown): value is BlueprintKind {
  return value === 'wordpress' || value === 'laravel' || value === 'generic';
}
