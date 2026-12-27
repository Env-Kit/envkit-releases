/**
 * Node "stack" detected from a project's package.json — finer than the serving
 * framework. A NestJS app is served as a plain `node` site (its dev server is
 * proxied like any other), but the card should say NestJS and the Cron
 * templates can offer Nest-specific help. Informational only, recomputed on
 * every load, never persisted. Shared by engine + renderer (types only).
 */
export type NodeStackId = 'nestjs';

export interface NodeStackInfo {
  id: NodeStackId;
  /** Human label, e.g. "NestJS". */
  label: string;
}
