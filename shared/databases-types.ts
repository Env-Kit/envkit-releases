/** A database user/role for display: a name plus an optional detail (host/role). */
export interface DbUser {
  name: string;
  detail?: string;
  /**
   * MySQL/MariaDB only: `anonymous` = an account with an empty user name
   * (MariaDB's install-db creates `''@localhost` and `''@<hostname>`), `role` =
   * a MariaDB role (empty host). Absent for ordinary accounts and other engines.
   */
  kind?: 'anonymous' | 'role';
}

/** The database engines the Databases page can manage. */
export type DbEngine = 'mysql' | 'postgres' | 'mongodb' | 'redis';

interface LegacyDbAdminUi {
  kind: 'phpmyadmin' | 'pgadmin' | 'mongo-express';
  label: string;
  hostname: string;
  /** Whether the admin UI is currently enabled/serving. */
  enabled: boolean;
  /** phpMyAdmin only: whether it is installed at all (opening installs it when false). */
  installed?: boolean;
}

export interface AdminerDbAdminUi {
  kind: 'adminer';
  id: 'adminer';
  label: 'Adminer';
  url: string;
  installed: boolean;
  enabled: boolean;
}

/** A web admin UI associated with an engine. */
export type DbAdminUi = LegacyDbAdminUi | AdminerDbAdminUi;

/** Per-engine snapshot for the Databases page. */
export interface DbEngineOverview {
  engine: DbEngine;
  /**
   * Set for an extra MySQL/MariaDB server running next to the active one (#105):
   * its full version. Absent for the main server of each engine.
   */
  instance?: string;
  /** Display name ("MySQL / MariaDB", "PostgreSQL", "MongoDB", "Redis"). */
  label: string;
  installed: boolean;
  running: boolean;
  databases: string[];
  users: DbUser[];
  /** Legacy primary UI; mirrors the first entry in adminUis. Absent for Redis (no web admin UI). */
  adminUi?: DbAdminUi;
  /** Ordered web admin UIs, with the legacy primary UI first. */
  adminUis: DbAdminUi[];
  /** Populated when listing failed (e.g. client error) but the engine is up. */
  error?: string;
}

export interface DatabasesOverview {
  engines: DbEngineOverview[];
}

/** Live database/user lists for one engine (Databases page progressive load). */
export interface DbEngineDetails {
  engine: DbEngine;
  /** The extra MySQL/MariaDB instance these lists came from (#105); absent for the main server. */
  instance?: string;
  databases: string[];
  users: DbUser[];
  error?: string;
}
