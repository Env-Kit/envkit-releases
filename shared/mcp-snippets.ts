/**
 * Copy-paste MCP config snippets shown on the AI page's "Manual setup".
 *
 * Claude Desktop and the HTTP clients need DIFFERENT shapes (envkit-releases
 * #129): claude_desktop_config.json only launches local servers as a stdio
 * command, while Cursor / Windsurf / JetBrains / VS Code take the local
 * Streamable-HTTP endpoint (Codex takes the same endpoint, written as TOML).
 * Pure so every shape is unit-tested.
 */

/** A stdio `mcpServers` entry: EnvKit's own binary running the sidecar as Node. */
export interface McpStdioEntry {
  command: string;
  args: string[];
  env: Record<string, string>;
}

/** `{ "mcpServers": { "envkit": { command, args, env } } }` for Claude Desktop. */
export function renderClaudeDesktopSnippet(entry: McpStdioEntry): string {
  return JSON.stringify(
    { mcpServers: { envkit: { command: entry.command, args: entry.args, env: entry.env } } },
    null,
    2,
  );
}

/**
 * A TOML basic string. JSON's string escapes (\" \\ \b \f \n \r \t \uXXXX) are
 * all valid TOML basic-string escapes, so JSON.stringify is an exact encoder.
 */
export function tomlString(s: string): string {
  return JSON.stringify(s);
}

/**
 * The `[mcp_servers.envkit]` table for OpenAI Codex (~/.codex/config.toml), as
 * lines without line endings. Codex speaks Streamable HTTP (`url`) with static
 * `http_headers`, so it gets the same url + bearer as the other HTTP clients.
 */
export function codexTomlLines(url: string, token: string): string[] {
  return [
    '[mcp_servers.envkit]',
    `url = ${tomlString(url)}`,
    `http_headers = { Authorization = ${tomlString(`Bearer ${token}`)} }`,
  ];
}

/** The Codex table as copy-paste text for the AI page's manual setup. */
export function renderCodexSnippet(url: string, token: string): string {
  return codexTomlLines(url, token).join('\n');
}

/** `{ "mcpServers": { "envkit": { url, headers } } }` for HTTP-capable clients. */
export function renderHttpSnippet(url: string, token: string): string {
  return JSON.stringify(
    { mcpServers: { envkit: { url, headers: { Authorization: `Bearer ${token}` } } } },
    null,
    2,
  );
}
