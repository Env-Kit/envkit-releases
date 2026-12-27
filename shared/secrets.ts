// Secrets (the secrets manager; envkit-core vault.rs). Values stay in envkitd: the list carries
// only metadata, and a value comes back only from `get` on the window's own connection (every
// secrets.* op is window-only: not the CLI, not MCP).

export type SecretType = 'kv' | 'token' | 'db' | 'note';

/** The built-in environments; any other short name is a custom one. */
export const SECRET_ENVIRONMENTS = ['local', 'staging', 'production'] as const;

export interface SecretItem {
  id: string;
  name: string;
  /** A site's name, or any text; empty = Shared (no project). */
  project: string;
  environment: string;
  type: SecretType;
  createdAt: number;
  updatedAt: number;
}

export interface SecretInput {
  id?: string;
  name: string;
  project: string;
  environment: string;
  type: SecretType;
}

export interface SecretsStatus {
  /** os: the OS credential store; memory: tests; none: nothing to keep the vault key in. */
  backend: 'os' | 'memory' | 'none';
  count: number;
  /** Secrets are saved but their key is gone from the credential store. */
  keyMissing: boolean;
}

export interface EnvImportPreview {
  /** skipped: not saved because the name doesn't look like a secret (onlySecrets). */
  entries: { name: string; status: 'new' | 'changed' | 'same' | 'skipped' }[];
  /** 1-based lines that weren't comments, blanks or KEY=value. */
  skippedLines: number[];
  added: number;
  updated: number;
  unchanged: number;
  kept: number;
  /** Names left out by onlySecrets (apply with onlySecrets only). */
  notSecret?: number;
  /** The file picked (the bridge's Open dialog), passed back to apply. */
  path?: string;
  canceled?: boolean;
}

export type EnvChange = 'add' | 'change' | 'same' | 'keep' | 'remove';

export interface EnvExportPreview {
  changes: { name: string; change: EnvChange }[];
  /** Names that can't be .env keys (left out). */
  invalidNames: string[];
  fileExists: boolean;
  written: boolean;
  path?: string;
  canceled?: boolean;
}

export interface SecretsAPI {
  status: () => Promise<SecretsStatus>;
  list: (project?: string) => Promise<{ items: SecretItem[] }>;
  /** The value (window only). */
  get: (id: string) => Promise<{ value: string }>;
  /** value: required for a new secret; left out on an edit it keeps the saved one. */
  set: (item: SecretInput, value?: string) => Promise<SecretItem>;
  delete: (id: string) => Promise<{ removed: boolean }>;
  /** Picks a .env file (Open dialog) and previews it; nothing is saved. */
  previewImportEnv: (project: string, environment: string) => Promise<EnvImportPreview>;
  /**
   * Saves the previewed file's values (overwrite: changed values replace the saved ones;
   * onlySecrets: names that don't look like secrets are left out).
   */
  importEnv: (project: string, environment: string, path: string, overwrite: boolean, onlySecrets?: boolean) => Promise<EnvImportPreview>;
  /** Picks where to write (Save dialog) and previews what changes there; nothing is written. */
  previewExportEnv: (project: string, environment: string) => Promise<EnvExportPreview>;
  exportEnv: (project: string, environment: string, path: string, mode: 'merge' | 'replace') => Promise<EnvExportPreview>;
  /** Save dialog, then an encrypted backup (.ekx). */
  backup: (passphrase: string) => Promise<{ ok: boolean; path?: string; count?: number }>;
  /** The Open dialog for a backup (null: canceled). */
  pickBackup: () => Promise<string | null>;
  restore: (path: string, passphrase: string, onConflict: 'skip' | 'replace') => Promise<{ added: number; replaced: number; skipped: number }>;
}
