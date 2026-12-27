import type { ITheme } from '@xterm/xterm';

/** The 8 ANSI names, in xterm order (0-7; the bright ones are 8-15). */
export const ANSI_NAMES = ['black', 'red', 'green', 'yellow', 'blue', 'magenta', 'cyan', 'white'] as const;

type Read = (name: string) => string;

/**
 * The SSH terminal's xterm theme. A supporter skin brings its own terminal palette
 * (--term-bg/-fg/-cursor, --term-<name>, --term-bright-<name> in styles/supporter-themes.css);
 * without one (the default theme) these are EnvKit's ANSI colours, tuned for #06090d dark and
 * #eef4f8 light. The selection is the theme's primary as a translucent tint.
 */
export function terminalTheme(dark: boolean, read: Read = cssReader()): ITheme {
  const v = (name: string, fallback: string) => read(name).trim() || fallback;
  const bg = v('--term-bg', v('--background', dark ? '#06090d' : '#eef4f8'));
  const fg = v('--foreground', dark ? '#edf5fb' : '#0f1729');
  const primary = v('--primary', dark ? '#2dd4aa' : '#0a6a63');
  const hex = /^#([0-9a-f]{6})$/i.exec(primary)?.[1];
  const tint = (a: number, fallback: string) =>
    hex ? `rgba(${parseInt(hex.slice(0, 2), 16)}, ${parseInt(hex.slice(2, 4), 16)}, ${parseInt(hex.slice(4, 6), 16)}, ${a})` : fallback;
  const base: ITheme = dark
    ? {
        background: bg, foreground: '#d8e2ec', cursor: primary, cursorAccent: bg, selectionBackground: tint(0.28, 'rgba(45, 212, 170, 0.28)'),
        black: '#1a2532', red: '#f87171', green: '#4ade80', yellow: '#facc15', blue: '#7fb4f5', magenta: '#c4a5fb', cyan: '#67d4e0', white: '#d8e2ec',
        brightBlack: '#8595a6', brightRed: '#fca5a5', brightGreen: '#86efac', brightYellow: '#fde68a', brightBlue: '#a5cdfb', brightMagenta: '#dccbfd', brightCyan: '#a5eef5', brightWhite: fg,
      }
    : {
        background: bg, foreground: fg, cursor: primary, cursorAccent: bg, selectionBackground: tint(0.22, 'rgba(14, 127, 118, 0.22)'),
        black: '#0f1729', red: '#b91c1c', green: '#047857', yellow: '#8a5a00', blue: '#1d4ed8', magenta: '#7c3aed', cyan: '#0e7490', white: '#5b6b7d',
        brightBlack: '#405166', brightRed: '#dc2626', brightGreen: '#15803d', brightYellow: '#a16207', brightBlue: '#2563eb', brightMagenta: '#9333ea', brightCyan: '#0891b2', brightWhite: '#1f2937',
      };
  if (!read('--term-fg').trim()) return base;
  const out: ITheme = { ...base, foreground: v('--term-fg', base.foreground!), cursor: v('--term-cursor', primary) };
  const rec = out as Record<string, string | undefined>;
  for (const n of ANSI_NAMES) {
    const bright = `bright${n[0].toUpperCase()}${n.slice(1)}`;
    rec[n] = v(`--term-${n}`, rec[n]!);
    rec[bright] = v(`--term-bright-${n}`, rec[bright]!);
  }
  return out;
}

function cssReader(): Read {
  const css = getComputedStyle(document.documentElement);
  return (name) => css.getPropertyValue(name);
}
