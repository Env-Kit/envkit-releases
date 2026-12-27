/**
 * A hyperlink in terminal output (OSC 8) may show one text and point somewhere else, so the
 * SSH terminal asks before opening it, in its own dialog. xterm's built-in fallback calls
 * `window.confirm`, which Tauri's dialog plugin replaces with an async IPC call the window
 * isn't allowed to make (and whose Promise is always truthy, so the link opened anyway).
 *
 * Returns the URL to open, or null for anything but http(s).
 */
export function terminalLinkTarget(uri: string): string | null {
  try {
    const u = new URL(uri.trim());
    return u.protocol === 'http:' || u.protocol === 'https:' ? u.href : null;
  } catch {
    return null;
  }
}

const URL_RE = /https?:\/\/[^\s"'<>`]+/g;

/**
 * The http(s) URL that covers column `col` (0-based) of a terminal line, or null. Trailing
 * punctuation that usually ends a sentence (".", ",", ")" without a matching "(" …) is not
 * part of it. Used for Ctrl+click, which reads the buffer itself rather than relying on xterm
 * having detected the link on hover (it doesn't while a program such as tmux tracks the mouse).
 */
export function urlAtColumn(line: string, col: number): string | null {
  for (const m of line.matchAll(URL_RE)) {
    let url = m[0];
    while (/[.,;:!?'")\]}>]$/.test(url)) {
      const last = url.slice(-1);
      const open = { ')': '(', ']': '[', '}': '{' }[last];
      if (open && url.split(open).length - 1 >= url.split(last).length - 1) break;
      url = url.slice(0, -1);
    }
    const start = m.index ?? 0;
    if (col >= start && col < start + url.length) return terminalLinkTarget(url);
  }
  return null;
}
