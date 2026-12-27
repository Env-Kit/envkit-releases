/**
 * AI Ops ("bots") — types shared by the engine (src/engine/ai-ops), the IPC
 * bridge and the renderer. A bot runs one capability against one site through
 * the same pipeline: sandbox → scan → agent → verify → report.
 */

export type BotId = 'detective' | 'doctor' | 'packer';
export type PackId = 'laravel' | 'wordpress' | 'node';
/** Coding agents a bot can hand changes to (CLIs the user already has). */
export const AGENT_IDS = ['claudeCode', 'codex', 'opencode'] as const;
export type AgentId = (typeof AGENT_IDS)[number];

export function isAgentId(v: unknown): v is AgentId {
  return typeof v === 'string' && (AGENT_IDS as readonly string[]).includes(v);
}

/**
 * The agent EnvKit's AI features (commit messages, "Explain with AI") run on:
 * the one picked in AI → Connect when it is installed, else the first installed
 * one in AGENT_IDS order (Claude Code, Codex, OpenCode). Null when none is.
 * The stored pick alone is not enough: settings default to Claude Code even on
 * a machine that only has Codex.
 */
export function activeAgent<T extends { id: AgentId; installed: boolean }>(agents: readonly T[], picked: AgentId | null | undefined): T | null {
  const installed = (id: AgentId) => agents.find((a) => a.id === id && a.installed) ?? null;
  if (picked) {
    const hit = installed(picked);
    if (hit) return hit;
  }
  for (const id of AGENT_IDS) {
    const hit = installed(id);
    if (hit) return hit;
  }
  return null;
}

export type RunStatus = 'running' | 'done' | 'cancelled';
/**
 * How a finished run ended:
 * - verified: changes were made and EnvKit proved they work;
 * - clean: nothing to fix (healthy site / no findings);
 * - analyzed: findings reported, nothing changed (no agent, or analyze-only);
 * - unverified: changes were made but could not be proven (e.g. no Docker);
 * - failed: the run or its verification failed — the reason is in `error`.
 */
export type RunOutcome = 'verified' | 'clean' | 'analyzed' | 'unverified' | 'failed';

export type StepStatus = 'todo' | 'running' | 'done' | 'skipped' | 'failed';

export interface RunStep {
  id: string;
  status: StepStatus;
  /** One line about what happened (English; data-driven). */
  detail?: string;
  startedAt?: number;
  finishedAt?: number;
}

export type FindingKind = 'n+1' | 'slow' | 'error' | 'env' | 'info';

export interface Finding {
  kind: FindingKind;
  /** Short subject: route, file, service… */
  target: string;
  /** Human sentence. */
  message: string;
  /** Measurements, before/after when verified. */
  before?: number;
  after?: number;
  ms?: number;
  /** Representative SQL / log line. */
  detail?: string;
  /** Source location when known. */
  source?: string;
}

export interface Evidence {
  ok: boolean;
  label: string;
}

/** Something the user can trigger from the report (never automatic). */
export interface RunAction {
  id: string;
  label: string;
  /** start-service: an EnvKit environment fix · docker-verify: build + run Packer's files. */
  kind: 'start-service' | 'docker-verify';
  service: string;
}

export interface RunRecord {
  id: string;
  bot: BotId;
  site: string;
  hostname: string;
  pack: PackId | null;
  status: RunStatus;
  outcome?: RunOutcome;
  /** One-line verdict shown at the top of the report. */
  summary?: string;
  error?: string;
  steps: RunStep[];
  findings: Finding[];
  evidence: Evidence[];
  actions: RunAction[];
  /** Agent activity lines (tool calls), newest last; capped. */
  activity: { verb: string; text: string }[];
  agent?: AgentId;
  /** User's branch when the run started (merge target). */
  baseBranch?: string;
  /** Sandbox branch + worktree, while they exist. */
  sandboxBranch?: string;
  worktree?: string;
  /** Unified diff of the sandbox commit (capped). */
  diff?: string;
  diffStat?: { files: number; added: number; removed: number };
  /** What happened to the sandbox after the report. */
  resolution?: 'merged' | 'discarded';
  createdAt: number;
  finishedAt?: number;
}

export interface AgentInfo {
  id: AgentId;
  name: string;
  installed: boolean;
  /** Path of the CLI when found. */
  path?: string;
  /** Where the CLI came from when it isn't a standalone install (OpenChamber's bundled OpenCode). */
  via?: 'openchamber';
  /** Models the agent offers (its own list when it has one), for the model picker. */
  models: { id: string; label: string; description?: string }[];
  /** The lookup didn't finish in time: not known yet whether it's installed. */
  checking?: boolean;
  /** OpenCode's model list is being refreshed in the background; `models` is the last one. */
  modelsLoading?: boolean;
}

export interface AiOpsSettings {
  agent: AgentId;
  /** Optional model per agent (passed as --model). */
  models: Partial<Record<AgentId, string>>;
}

export interface AiOpsAPI {
  /** `fresh` ("Check again") also re-lists the models an agent reports (OpenCode). */
  agents: (opts?: { fresh?: boolean }) => Promise<AgentInfo[]>;
  settings: () => Promise<AiOpsSettings>;
  setSettings: (patch: Partial<AiOpsSettings>) => Promise<AiOpsSettings>;
  start: (bot: BotId, site: string) => Promise<RunRecord>;
  cancel: (id: string) => Promise<void>;
  runs: () => Promise<RunRecord[]>;
  run: (id: string) => Promise<RunRecord | null>;
  merge: (id: string) => Promise<RunRecord>;
  discard: (id: string) => Promise<RunRecord>;
  openWorktree: (id: string) => Promise<void>;
  applyAction: (id: string, actionId: string) => Promise<RunRecord>;
  /**
   * Delete finished runs. A run in progress, or one whose sandbox still waits for
   * Merge / Discard, is skipped with the reason.
   */
  delete: (ids: string[]) => Promise<DeleteRunsResult>;
  onRun: (callback: (run: RunRecord) => void) => () => void;
  /** Runs were deleted (from any window). */
  onRunsRemoved: (callback: (ids: string[]) => void) => () => void;
}

export interface DeleteRunsResult {
  deleted: string[];
  skipped: { id: string; reason: string }[];
}
