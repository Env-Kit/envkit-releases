/**
 * Release notes arrive as plain text from main/updater.ts `htmlToText`: from
 * the GitHub provider the HTML headings become bare lines and `<li>` becomes
 * "• ", while the platform-pinned feed passes the raw markdown body through
 * (`## New`, `- item`, `**bold**`, `` `code` ``). This turns either shape into
 * sections of bullets the update dialog can lay out.
 */

export interface NoteSection {
  /** "New", "Fixes", … — absent for text before the first heading. */
  title?: string;
  items: NoteItem[];
}

export interface NoteItem {
  /** Short "Scripts:"-style lead-in, without the colon. */
  lead?: string;
  text: string;
  /** A paragraph rather than a bullet. */
  plain?: boolean;
  /** Indented sub-bullet (markdown only — the HTML path flattens nesting). */
  nested?: boolean;
}

const BULLET = /^(\s*)(?:[•\-*+]|\d+[.)])\s+(.*)$/;
const MD_HEADING = /^#{1,6}\s+(.*)$/;
// A lead-in is a few words ending in a colon: "Scripts:", "Windows:", "AI → Connect:".
const LEAD = /^([^:.!?`]{1,28}):\s+(.+)$/;

/** Markdown emphasis that htmlToText leaves alone on the markdown path. */
function clean(s: string): string {
  return s.replace(/\*\*(.+?)\*\*/g, '$1').replace(/__(.+?)__/g, '$1').trim();
}

/** A bare line acts as a heading when it is short, has no sentence punctuation, and isn't a bullet. */
function looksLikeHeading(line: string): boolean {
  return line.length <= 32 && !/[.:;!?,]$/.test(line) && line.split(/\s+/).length <= 4;
}

function toItem(text: string, extra: Partial<NoteItem> = {}): NoteItem {
  const t = clean(text);
  const m = LEAD.exec(t);
  return m && m[1].split(/\s+/).length <= 4 ? { lead: m[1], text: m[2], ...extra } : { text: t, ...extra };
}

export function parseReleaseNotes(notes: string): NoteSection[] {
  const sections: NoteSection[] = [];
  let current: NoteSection | null = null;
  const section = (): NoteSection => {
    if (!current) {
      current = { items: [] };
      sections.push(current);
    }
    return current;
  };

  const lines = notes.replace(/\r\n?/g, '\n').split('\n');
  for (let i = 0; i < lines.length; i++) {
    const raw = lines[i].replace(/\s+$/, '');
    if (!raw.trim()) continue;

    const heading = MD_HEADING.exec(raw.trim());
    if (heading) {
      current = { title: clean(heading[1]), items: [] };
      sections.push(current);
      continue;
    }

    const bullet = BULLET.exec(raw);
    if (bullet) {
      section().items.push(toItem(bullet[2], bullet[1].length >= 2 ? { nested: true } : {}));
      continue;
    }

    const line = clean(raw);
    // A short bare line followed by a bullet (or blank line, then bullet) is a heading.
    const next = lines.slice(i + 1).find((l) => l.trim());
    if (looksLikeHeading(line) && next !== undefined && BULLET.test(next)) {
      current = { title: line, items: [] };
      sections.push(current);
      continue;
    }

    // A wrapped continuation of the previous bullet (no blank line between).
    const prevLine = lines[i - 1]?.trim();
    const items = section().items;
    const last = items[items.length - 1];
    if (last && !last.plain && prevLine) {
      last.text = `${last.text} ${line}`;
      continue;
    }
    items.push({ text: line, plain: true });
  }
  return sections.filter((s) => s.items.length > 0 || s.title);
}

/** Splits `code` spans out of a note so they can render as monospace chips. */
export function splitCode(text: string): Array<{ code: boolean; text: string }> {
  return text
    .split(/(`[^`]+`)/)
    .filter(Boolean)
    .map((part) =>
      part.length > 2 && part.startsWith('`') && part.endsWith('`')
        ? { code: true, text: part.slice(1, -1) }
        : { code: false, text: part },
    );
}
