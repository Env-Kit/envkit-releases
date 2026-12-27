/**
 * EnvKit Supporter in the renderer: the unlock state, the chosen theme and app icon, and the
 * `openSupporterPanel()` entry the support button calls. Persisted through the engine config
 * (`[general] supporter_token / supporter_theme / app_icon`, main/supporter.ts and the Rust
 * daemon's supporter.rs), so it survives a reinstall and works in both shells. The token is
 * checked by main/the daemon; the renderer only asks `envkit.supporter.status()`.
 */
import { useSyncExternalStore } from 'react';
import { envkit } from './envkit';
import {
  SUPPORTER_ICONS,
  SUPPORTER_THEMES,
  supporterIconId,
  supporterThemeId,
  type SupporterIconId,
  type SupporterThemeId,
  type SupporterVerifyResult,
} from '@shared/supporter';

export { SUPPORTER_ICONS, SUPPORTER_THEMES, type SupporterIconId, type SupporterThemeId };

/**
 * Preview swatches for the theme tiles and the preview (copied from styles/supporter-themes.css and,
 * for the default, globals.css + lib/terminal-theme.ts; lib/__tests__/supporter-themes.test.ts fails
 * when they drift): page `bg`, the sidebar `rail` (--surface-raised), a `card` (--card), a muted
 * `line` (--text-muted), `text` (--foreground), the `accent` (--primary) with its label colour
 * `onAccent`, the `second` hue (--accent), `border`, the running colour `run` (--success), the
 * signature light `washA`/`washB` (--skin-wash-a/-b), the `chart` palette (--chart-1…5) and the
 * SSH terminal (`term`: background, foreground and the 8 ANSI colours).
 */
export const THEME_SWATCHES: Record<SupporterThemeId, { light: Swatch; dark: Swatch }> = {
  default: {
    light: { bg: '#eef4f8', rail: '#e5eef2', card: '#ffffff', line: '#5b6b7d', text: '#0f1729', accent: '#0a6a63', onAccent: '#ffffff', second: '#2563eb', border: 'rgba(15, 23, 42, 0.1)', run: '#036a4c', washA: 'rgba(0, 0, 0, 0)', washB: 'rgba(0, 0, 0, 0)', chart: ['#0e7f76', '#2563eb', '#7c3aed', '#a14a07', '#0e7490'], term: { bg: '#eef4f8', fg: '#0f1729', ansi: ['#0f1729', '#b91c1c', '#047857', '#8a5a00', '#1d4ed8', '#7c3aed', '#0e7490', '#5b6b7d'] } },
    dark: { bg: '#06090d', rail: '#1a2532', card: '#101821', line: '#8595a6', text: '#edf5fb', accent: '#2dd4aa', onAccent: '#04130d', second: '#60a5fa', border: 'rgba(166, 183, 204, 0.14)', run: '#34d399', washA: 'rgba(0, 0, 0, 0)', washB: 'rgba(0, 0, 0, 0)', chart: ['#2dd4aa', '#60a5fa', '#c4a5fb', '#fbbf24', '#67d4e0'], term: { bg: '#06090d', fg: '#d8e2ec', ansi: ['#1a2532', '#f87171', '#4ade80', '#facc15', '#7fb4f5', '#c4a5fb', '#67d4e0', '#d8e2ec'] } },
  },
  midnight: {
    light: { bg: '#e7eaf5', rail: '#d6dcef', card: '#f9faff', line: '#4a5277', text: '#161b36', accent: '#2850bb', onAccent: '#ffffff', second: '#6d3fc4', border: 'rgba(40, 60, 150, 0.15)', run: '#2f6b1c', washA: 'rgba(47, 91, 208, 0.12)', washB: 'rgba(109, 63, 196, 0.10)', chart: ['#2f5bd0','#6d3fc4','#00728f','#2f6b1c','#b8510b'], term: { bg: '#e7eaf5', fg: '#343b58', ansi: ['#343b58','#c0254d','#3f6b1c','#8a5300','#2e5bd0','#7a3fd0','#00728f','#5a6390'] } },
    dark: { bg: '#0b0d17', rail: '#1b1f36', card: '#121526', line: '#8d96c0', text: '#dde3ff', accent: '#7aa2f7', onAccent: '#0a1024', second: '#bb9af7', border: 'rgba(122, 162, 247, 0.16)', run: '#9ece6a', washA: 'rgba(122, 162, 247, 0.22)', washB: 'rgba(187, 154, 247, 0.16)', chart: ['#7aa2f7','#bb9af7','#7dcfff','#9ece6a','#ff9e64'], term: { bg: '#0b0d17', fg: '#c0caf5', ansi: ['#1b1f36','#f7768e','#9ece6a','#e0af68','#7aa2f7','#bb9af7','#7dcfff','#a9b1d6'] } },
  },
  gold: {
    light: { bg: '#f4f0e8', rail: '#e8dfcc', card: '#fffdf9', line: '#5f5340', text: '#1f1a12', accent: '#7f5600', onAccent: '#ffffff', second: '#25685a', border: 'rgba(150, 105, 10, 0.22)', run: '#3d6b1f', washA: 'rgba(212, 160, 60, 0.18)', washB: 'rgba(150, 105, 10, 0.10)', chart: ['#7f5600','#25685a','#8f3f2a','#4d5a8a','#6b6b1f'], term: { bg: '#f4f0e8', fg: '#3c3226', ansi: ['#3c3226','#a8341f','#5b6b12','#7f5600','#2d6170','#8f3f71','#3b6e4f','#6b5d4a'] } },
    dark: { bg: '#0b0a08', rail: '#211d16', card: '#15130f', line: '#a39780', text: '#f3ead7', accent: '#e3b65c', onAccent: '#1e1404', second: '#8cc7b0', border: 'rgba(227, 182, 92, 0.18)', run: '#a9c97a', washA: 'rgba(227, 182, 92, 0.11)', washB: 'rgba(170, 110, 30, 0.09)', chart: ['#e3b65c','#8cc7b0','#e08a6a','#b4a6e0','#c9c46a'], term: { bg: '#0b0a08', fg: '#e6dcc6', ansi: ['#211d16','#ea6962','#a9b665','#e3b65c','#7daea3','#d3869b','#89b482','#d4be98'] } },
  },
  aurora: {
    light: { bg: '#eceff7', rail: '#dde1ef', card: '#fbfcff', line: '#4b5370', text: '#141a2c', accent: '#6233d0', onAccent: '#ffffff', second: '#0b6e5f', border: 'rgba(60, 50, 140, 0.14)', run: '#0b6e4a', washA: 'rgba(16, 185, 129, 0.16)', washB: 'rgba(124, 58, 237, 0.14)', chart: ['#6233d0','#0b6e5f','#0f6fa8','#b3337a','#7a6a00'], term: { bg: '#eceff7', fg: '#2a3150', ansi: ['#2a3150','#be1e4a','#0b6e4a','#8a5200','#1d5fd0','#6233d0','#0b6e5f','#5b6385'] } },
    dark: { bg: '#060b10', rail: '#142029', card: '#0c151c', line: '#91a9b0', text: '#e4f1f2', accent: '#b39dff', onAccent: '#160a33', second: '#6ee7b7', border: 'rgba(110, 231, 183, 0.13)', run: '#4ade80', washA: 'rgba(52, 211, 153, 0.24)', washB: 'rgba(139, 92, 246, 0.28)', chart: ['#b39dff','#6ee7b7','#67e8f9','#f9a8d4','#fcd34d'], term: { bg: '#060b10', fg: '#d4e4e6', ansi: ['#142029','#fb7185','#4ade80','#fcd34d','#60a5fa','#b39dff','#5eead4','#cbd5e1'] } },
  },
  mono: {
    light: { bg: '#f2f2f2', rail: '#e4e4e4', card: '#ffffff', line: '#545454', text: '#0a0a0a', accent: '#0a0a0a', onAccent: '#ffffff', second: '#c2410c', border: 'rgba(0, 0, 0, 0.16)', run: '#166534', washA: 'rgba(0, 0, 0, 0.10)', washB: 'rgba(0, 0, 0, 0.00)', chart: ['#0a0a0a','#c2410c','#6b6b6b','#1e4f8a','#a3a3a3'], term: { bg: '#f2f2f2', fg: '#1a1a1a', ansi: ['#0a0a0a','#b42318','#2f6b2f','#7a5c00','#2c4f7c','#6e3c6e','#1f6363','#545454'] } },
    dark: { bg: '#0a0a0a', rail: '#1f1f1f', card: '#141414', line: '#939393', text: '#f5f5f5', accent: '#f5f5f5', onAccent: '#0a0a0a', second: '#ff6b35', border: 'rgba(255, 255, 255, 0.14)', run: '#7ee08a', washA: 'rgba(255, 255, 255, 0.10)', washB: 'rgba(255, 255, 255, 0.00)', chart: ['#f5f5f5','#ff6b35','#8a8a8a','#9fb4cc','#525252'], term: { bg: '#0a0a0a', fg: '#e5e5e5', ansi: ['#1f1f1f','#ef8a80','#a8c7a0','#e6d39e','#9fb4cc','#c5a3c0','#9cc9c4','#d4d4d4'] } },
  },
  rose: {
    light: { bg: '#f6edf0', rail: '#ecdbe2', card: '#fffafb', line: '#694a58', text: '#2a1621', accent: '#a63d5a', onAccent: '#ffffff', second: '#5f4596', border: 'rgba(130, 40, 80, 0.15)', run: '#286b5b', washA: 'rgba(215, 130, 126, 0.18)', washB: 'rgba(144, 122, 169, 0.16)', chart: ['#a63d5a','#5f4596','#286983','#8f5310','#286b5b'], term: { bg: '#f6edf0', fg: '#4a3a52', ansi: ['#4a3a52','#b4234f','#286983','#8f5310','#3d7c87','#6f52a8','#a63d5a','#6e5a72'] } },
    dark: { bg: '#191724', rail: '#26233a', card: '#1f1d2e', line: '#a09cbb', text: '#e0def4', accent: '#ebbcba', onAccent: '#26131a', second: '#c4a7e7', border: 'rgba(235, 188, 186, 0.15)', run: '#9ccfa8', washA: 'rgba(235, 111, 146, 0.16)', washB: 'rgba(196, 167, 231, 0.16)', chart: ['#ebbcba','#c4a7e7','#9ccfd8','#f6c177','#eb6f92'], term: { bg: '#191724', fg: '#e0def4', ansi: ['#26233a','#eb6f92','#3e8fb0','#f6c177','#9ccfd8','#c4a7e7','#ebbcba','#e0def4'] } },
  },
  forest: {
    light: { bg: '#edf0e4', rail: '#dee4d1', card: '#fbfcf6', line: '#525c48', text: '#232a1f', accent: '#46661a', onAccent: '#ffffff', second: '#2a6582', border: 'rgba(60, 80, 30, 0.16)', run: '#2b6e45', washA: 'rgba(110, 140, 60, 0.18)', washB: 'rgba(60, 120, 110, 0.10)', chart: ['#46661a','#2a6582','#865400','#8a4466','#2b6e5e'], term: { bg: '#edf0e4', fg: '#3a4234', ansi: ['#3a4234','#ad3030','#4d6b1c','#865400','#2a6582','#8a4466','#2b6e5e','#646e58'] } },
    dark: { bg: '#1b2124', rail: '#2d353b', card: '#232a2e', line: '#a2a690', text: '#e2d9c2', accent: '#a7c080', onAccent: '#162008', second: '#7fbbb3', border: 'rgba(167, 192, 128, 0.15)', run: '#83c092', washA: 'rgba(167, 192, 128, 0.10)', washB: 'rgba(127, 187, 179, 0.07)', chart: ['#a7c080','#7fbbb3','#dbbc7f','#d699b6','#e69875'], term: { bg: '#1b2124', fg: '#d3c6aa', ansi: ['#2d353b','#e67e80','#a7c080','#dbbc7f','#7fbbb3','#d699b6','#83c092','#d3c6aa'] } },
  },
};

/**
 * What each skin looks like beyond its colours, for the drawn previews (ThemeWindow): where its
 * light falls on the window (the .app-shell layers in styles/supporter-themes.css), whether it has
 * the film grain, its corner radius in px (--radius) and its heading weight (--skin-h-weight).
 */
export type SkinLight = 'none' | 'glow' | 'corners' | 'ribbons' | 'dots' | 'dusk' | 'canopy';
export const THEME_SKINS: Record<SupporterThemeId, { light: SkinLight; grain: boolean; radius: number; headingWeight: number }> = {
  default: { light: 'none', grain: false, radius: 10, headingWeight: 600 },
  midnight: { light: 'glow', grain: false, radius: 10, headingWeight: 600 },
  gold: { light: 'corners', grain: true, radius: 8, headingWeight: 600 },
  aurora: { light: 'ribbons', grain: false, radius: 12, headingWeight: 600 },
  mono: { light: 'dots', grain: false, radius: 4, headingWeight: 700 },
  rose: { light: 'dusk', grain: true, radius: 14, headingWeight: 500 },
  forest: { light: 'canopy', grain: true, radius: 12, headingWeight: 600 },
};

export interface Swatch {
  bg: string;
  rail: string;
  card: string;
  line: string;
  text: string;
  accent: string;
  /** --primary-foreground: the label on an accent button. */
  onAccent: string;
  /** --accent: the theme's second hue (info, links, NEW dots). */
  second: string;
  border: string;
  /** --success: running. */
  run: string;
  /** --skin-wash-a / -b: the signature light's two colours. */
  washA: string;
  washB: string;
  /** --chart-1…5. */
  chart: string[];
  /** The SSH terminal: --term-bg, --term-fg and the 8 normal ANSI colours. */
  term: { bg: string; fg: string; ansi: string[] };
}

export interface SupporterState {
  /** The stored token verifies (main / the daemon checked it). */
  unlocked: boolean;
  theme: SupporterThemeId;
  icon: SupporterIconId;
  /** The panel is open (openSupporterPanel). */
  panelOpen: boolean;
  /** Locked panel: the inline "Already supported? Activate" email field is expanded. */
  panelActivate: boolean;
}

let state: SupporterState = { unlocked: false, theme: 'default', icon: 'default', panelOpen: false, panelActivate: false };
const listeners = new Set<() => void>();

function set(patch: Partial<SupporterState>): void {
  state = { ...state, ...patch };
  for (const l of listeners) l();
}

export function getSupporterState(): SupporterState {
  return state;
}

export function subscribeSupporter(cb: () => void): () => void {
  listeners.add(cb);
  return () => listeners.delete(cb);
}

export function useSupporter(): SupporterState {
  return useSyncExternalStore(subscribeSupporter, getSupporterState, getSupporterState);
}

// The last painted theme, so the next launch paints it before the config arrives (no flash of
// the default). Only a cache: loadSupporter() re-decides from the verified config.
const PAINT_KEY = 'envkit.supporterTheme';

/** Paint a theme: the default removes the attribute (globals.css tokens apply). */
export function applySupporterTheme(id: SupporterThemeId): void {
  if (typeof document === 'undefined') return;
  const el = document.documentElement;
  if (id === 'default') el.removeAttribute('data-supporter-theme');
  else el.setAttribute('data-supporter-theme', id);
  try {
    if (id === 'default') localStorage.removeItem(PAINT_KEY);
    else localStorage.setItem(PAINT_KEY, id);
  } catch {
    // no storage (tests, private mode): the config still decides
  }
}

try {
  if (typeof document !== 'undefined' && typeof localStorage !== 'undefined') {
    const cached = supporterThemeId(localStorage.getItem(PAINT_KEY));
    if (cached !== 'default') document.documentElement.setAttribute('data-supporter-theme', cached);
  }
} catch {
  // ignore
}

/**
 * Sync from the stored config (`general`) and the token check. A locked install always shows
 * the default theme; nothing that works without the unlock ever changes.
 */
export async function loadSupporter(general: Record<string, unknown> | null | undefined): Promise<SupporterState> {
  let unlocked = false;
  try {
    unlocked = (await envkit.supporter.status()).unlocked === true;
  } catch {
    unlocked = false;
  }
  const theme = unlocked ? supporterThemeId(general?.supporter_theme) : 'default';
  const icon = unlocked ? supporterIconId(general?.app_icon) : 'default';
  set({ unlocked, theme, icon });
  applySupporterTheme(theme);
  return state;
}

/** Pick a theme (needs the unlock; the default is always allowed) and store it. */
export async function chooseSupporterTheme(id: SupporterThemeId): Promise<void> {
  if (id !== 'default' && !state.unlocked) return;
  const prev = state.theme;
  set({ theme: id });
  applySupporterTheme(id);
  try {
    await envkit.settings.save({ general: { supporter_theme: id === 'default' ? null : id } });
  } catch (err) {
    set({ theme: prev });
    applySupporterTheme(prev);
    throw err;
  }
}

/** Pick an app icon; the shell answers the icon it shows now. */
export async function chooseSupporterIcon(id: SupporterIconId): Promise<SupporterIconId> {
  if (id !== 'default' && !state.unlocked) return state.icon;
  const shown = supporterIconId(await envkit.app.setIcon(id));
  set({ icon: shown });
  return shown;
}

/** The Ko-fi email check; on success the state flips to unlocked. */
export async function verifySupporterEmail(email: string): Promise<SupporterVerifyResult> {
  let result: SupporterVerifyResult;
  try {
    result = await envkit.supporter.verify(email.trim());
  } catch (err) {
    result = { state: 'offline', detail: err instanceof Error ? err.message : String(err) };
  }
  if (result.state === 'unlocked') set({ unlocked: true });
  return result;
}

/**
 * Open the supporter panel (the support button's action). It is one screen: locked, the ask with
 * an inline activation; unlocked, the pickers. `{ activate: true }` (Settings) opens it with the
 * Ko-fi email field already expanded.
 */
export function openSupporterPanel(opts: { activate?: boolean } = {}): void {
  set({ panelOpen: true, panelActivate: opts.activate === true });
}

/** Expand or fold the locked panel's inline activation. */
export function setSupporterActivateOpen(open: boolean): void {
  set({ panelActivate: open });
}

export function closeSupporterPanel(): void {
  set({ panelOpen: false, panelActivate: false });
}

/** Test seam: reset the module state. */
export function resetSupporterForTests(): void {
  state = { unlocked: false, theme: 'default', icon: 'default', panelOpen: false, panelActivate: false };
  applySupporterTheme('default');
}

// The click-through runner of our tests opens the panel without the button.
if (typeof window !== 'undefined') {
  (window as unknown as { __ekOpenSupporter?: () => void }).__ekOpenSupporter = () => openSupporterPanel();
}
