export type BuildState = 'idle' | 'building' | 'built' | 'failed';

export interface BuildStatus {
  state: BuildState;
  /** Epoch ms of the last state change. */
  at?: number;
  /** Error message when state === 'failed'. */
  message?: string;
}
