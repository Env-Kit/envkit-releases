/** The bot roster as the UI shows it (the engine owns what each bot does). */
import type { IconName } from '@/components/Icon';
import type { BotId, PackId } from '@shared/ai-ops';
import { isNewApp } from '@/lib/shell';

export type RosterBotId = BotId | 'upgrader' | 'shipper';

export interface BotDef {
  id: RosterBotId;
  /** Persona name — a product name, not translated. */
  name: string;
  icon: IconName;
  /** Avatar glyph tint (Tailwind text color). */
  tint: string;
  packs: PackId[];
  soon?: boolean;
}

export const BOTS: BotDef[] = [
  { id: 'detective', name: 'Detective', icon: 'search', tint: 'text-sky-600 dark:text-sky-300', packs: ['laravel', 'wordpress'] },
  { id: 'doctor', name: 'Doctor', icon: 'pulse', tint: 'text-rose-600 dark:text-rose-300', packs: ['laravel', 'wordpress', 'node'] },
  { id: 'packer', name: 'Packer', icon: 'box', tint: 'text-violet-600 dark:text-violet-300', packs: ['laravel', 'wordpress', 'node'] },
  { id: 'upgrader', name: 'Upgrader', icon: 'arrowUp', tint: 'text-text-muted', packs: [], soon: true },
  { id: 'shipper', name: 'Shipper', icon: 'rocket', tint: 'text-text-muted', packs: [], soon: true },
];

/**
 * Bots the new app's daemon does not run yet (aiops.start refuses them: Detective is not
 * ported, crates/envkit-core/src/ai/aiops.rs). Shown there as "coming soon" rather than as a
 * Run button that only fails. Remove an id once the daemon runs that bot.
 */
export const NOT_IN_NEW_APP_BOTS: readonly RosterBotId[] = ['detective'];

/** The roster for this shell: classic runs every ready bot, the new app only the ported ones. */
export function rosterFor(newApp: boolean = isNewApp()): BotDef[] {
  if (!newApp) return BOTS;
  return BOTS.map((b) => (NOT_IN_NEW_APP_BOTS.includes(b.id) ? { ...b, soon: true } : b));
}

export function botDef(id: string): BotDef {
  return BOTS.find((b) => b.id === id) ?? BOTS[0];
}

export const PACK_LABEL: Record<PackId, string> = {
  laravel: 'Laravel',
  wordpress: 'WordPress',
  node: 'Node',
};

const NODE_FRAMEWORKS = new Set(['nextjs', 'nuxtjs', 'vite', 'angular', 'node']);

/** Mirrors the engine's packForSite. */
export function packFor(framework: string): PackId | null {
  if (framework === 'laravel') return 'laravel';
  if (framework === 'wordpress') return 'wordpress';
  if (NODE_FRAMEWORKS.has(framework)) return 'node';
  return null;
}
