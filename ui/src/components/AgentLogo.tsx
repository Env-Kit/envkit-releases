import { siClaude, siCursor, siGooglegemini, siJetbrains, siOpencode, siVscodium, siWindsurf, siZedindustries, type SimpleIcon } from 'simple-icons';
import { Icon } from '@/components/Icon';

/** Brand marks for the AI clients EnvKit can register with (ids from main's MCP client list). */
const MARKS: Record<string, SimpleIcon> = {
  claudeCode: siClaude,
  claudeDesktop: siClaude,
  cursor: siCursor,
  windsurf: siWindsurf,
  gemini: siGooglegemini,
  zed: siZedindustries,
  jetbrains: siJetbrains,
  opencode: siOpencode,
  // VS Code's mark isn't in simple-icons (trademark); VSCodium's is the same shape family.
  vscode: siVscodium,
};

/** Near-black marks follow the text colour so they read on dark surfaces. */
const isInk = (hex: string) => parseInt(hex.slice(0, 2), 16) + parseInt(hex.slice(2, 4), 16) + parseInt(hex.slice(4, 6), 16) < 120;

/** Dark brand colours (Zed's blue) sink into the dark theme; lift them there only. */
const isDim = (hex: string) => {
  const [r, g, b] = [0, 2, 4].map((i) => parseInt(hex.slice(i, i + 2), 16) / 255);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b < 0.25;
};

export function agentHue(id: string): string | undefined {
  const m = MARKS[id];
  return m && !isInk(m.hex) ? `#${m.hex}` : undefined;
}

export function AgentLogo({ id, size = 20, title }: { id: string; size?: number; title?: string }) {
  // OpenAI's mark isn't in simple-icons (trademark): Codex is a terminal agent,
  // shown with the terminal glyph the Bots agent picker already uses for it.
  if (id === 'codex') return <Icon name="terminal" size={size} className="shrink-0 text-text-secondary" aria-label={title ?? 'Codex'} />;
  const m = MARKS[id];
  if (!m) return <Icon name="sparkles" size={size} className="shrink-0 text-text-secondary" aria-hidden />;
  return (
    <svg
      role="img"
      viewBox="0 0 24 24"
      width={size}
      height={size}
      className={!isInk(m.hex) && isDim(m.hex) ? 'shrink-0 dark:brightness-[1.8]' : 'shrink-0'}
      aria-label={title ?? m.title}
    >
      <path d={m.path} fill={isInk(m.hex) ? 'currentColor' : `#${m.hex}`} />
    </svg>
  );
}
