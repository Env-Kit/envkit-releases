/**
 * Per-database snapshot types, shared by the engine (engine/db-snapshots.ts),
 * the IPC contract and the renderer. Types only — kept apart from the engine
 * module so the renderer's type-check never pulls in its Node dependencies.
 */

/** Engines a snapshot can be taken of (same set as site backups). */
export type SnapshotEngine = 'mysql' | 'postgres';

export interface DbSnapshotInfo {
  id: string;
  engine: SnapshotEngine;
  database: string;
  /** Extra MySQL/MariaDB version the dump came from; absent for the main server. */
  instance?: string;
  /** The server it was taken on ("MariaDB 11.4.2"); absent when that isn't known. */
  from?: string;
  port?: number;
  path: string;
  createdAt: string;
  size: number;
  /** What made it, when that wasn't a click: a drop, or `envkit snapshot --keep` (those get deleted again). */
  origin?: 'before-drop' | 'schedule';
}

/** What a snapshot of every database on a server did. */
export interface DbSnapshotAllResult {
  /** The server ("MariaDB 11.4.2"). */
  server: string;
  done: string[];
  failed: { name: string; error: string }[];
  /** Old copies of the same job that were deleted. */
  deleted: number;
}

export interface DbSnapshotRestoreResult {
  restored: DbSnapshotInfo;
  /** The snapshot of the data that was replaced, when one was taken. */
  safetySnapshot: DbSnapshotInfo | null;
}

/** A database that has snapshots, dropped or not. */
export interface DbSnapshotDatabase {
  database: string;
  count: number;
  /** The newest snapshot's. */
  createdAt: string;
  /** All of them together, in bytes. */
  size: number;
}
