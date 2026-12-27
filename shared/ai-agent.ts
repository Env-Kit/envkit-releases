/**
 * Phrases the one-shot AI agent errors carry (engine/ai-agent.ts), shared with
 * the renderer: the toast leaves out "Our team has been notified" for them
 * (shared/environment-errors.ts) and offers a link to the AI page. Both are
 * states the user fixes (install/pick an agent, log in to it), never EnvKit bugs.
 */

/** Start of the error thrown when no supported agent is installed. */
export const NO_AI_AGENT_MARKER = 'No AI agent is connected';

/** "<agent> could not answer: …" — the agent ran but failed (not logged in, timeout, …). */
export const AI_AGENT_FAILED_RE = /\b(?:Claude Code|Codex|OpenCode) could not answer\b/;

export function isNoAiAgentError(message: string): boolean {
  return message.includes(NO_AI_AGENT_MARKER);
}

/** Either of the above: the fix is on the AI page or in the agent itself. */
export function isAiAgentError(message: string): boolean {
  return isNoAiAgentError(message) || AI_AGENT_FAILED_RE.test(message);
}
