/** Mailpit's default ports (config defaults mailpit.port / mailpit.ui_port). */
const MAILPIT_SMTP_PORT_DEFAULT = 1025;
const MAILPIT_UI_PORT_DEFAULT = 8025;

/**
 * The ports Mailpit really uses: Settings → Ports can change both, so anything that shows or opens a
 * Mailpit address reads them from the config (1025 / 8025 are only the defaults).
 */
export function mailpitPorts(config: { services?: Record<string, unknown> } | null | undefined): { smtp: number; ui: number } {
  const m = (config?.services?.mailpit ?? {}) as { port?: unknown; ui_port?: unknown };
  const ok = (v: unknown): v is number => typeof v === 'number' && Number.isInteger(v) && v > 0 && v < 65536;
  return { smtp: ok(m.port) ? m.port : MAILPIT_SMTP_PORT_DEFAULT, ui: ok(m.ui_port) ? m.ui_port : MAILPIT_UI_PORT_DEFAULT };
}
