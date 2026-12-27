import type { ActionBarItem } from '@/components/ui/ActionBar';

/**
 * Order of a database server's "Open" actions: the first one is the button, the rest go in
 * the "Open in ▾" menu once there are two or more. Web admins come first, desktop clients after.
 *
 * Exception: when phpMyAdmin isn't installed, its item only offers to
 * install it, so an installed desktop client (HeidiSQL, TablePlus) takes the button instead,
 * labelled "Open in <client>". phpMyAdmin's install item moves to the menu.
 */
export function orderOpenItems(
  adminItems: ActionBarItem[],
  clientItems: ActionBarItem[],
  opts: { phpMyAdminMissing: boolean; readyClientIds: string[] },
): ActionBarItem[] {
  const first = adminItems[0];
  if (!opts.phpMyAdminMissing || first?.id !== 'admin-phpmyadmin') return [...adminItems, ...clientItems];
  const ready = clientItems.find((item) => opts.readyClientIds.some((id) => item.id === `client-${id}`));
  if (!ready) return [...adminItems, ...clientItems];
  // The button says what it does ("Open in HeidiSQL"), like the menu entry did.
  const promoted: ActionBarItem = { ...ready, label: ready.hint ?? ready.label, variant: undefined };
  return [promoted, ...adminItems, ...clientItems.filter((item) => item !== ready)];
}

/** Persisted choice of the "Open" button's target (Databases). `auto` = the ordering above. */
export const OPEN_DEFAULT_KEY = 'envkit.dbOpenDefault';
export const OPEN_DEFAULT_FEATURE_ID = 'feat-db-open-default';
export const OPEN_AUTO = 'auto';

/** The target key of an Open item: `admin-phpmyadmin` -> `phpmyadmin`, `client-heidisql` -> `heidisql`. */
export function openTargetKey(item: ActionBarItem): string {
  return item.id.replace(/^(admin|client)-/, '');
}

/**
 * Targets the user can pick for this server: web admins that are installed (nothing to install first)
 * and desktop clients that are available. Order follows the items.
 */
export function pickableOpenTargets(items: ActionBarItem[], opts: { phpMyAdminMissing: boolean; readyClientIds: string[] }): ActionBarItem[] {
  return items.filter((item) => {
    if (item.id === 'admin-phpmyadmin') return !opts.phpMyAdminMissing;
    if (item.id.startsWith('admin-')) return !item.icon || item.icon !== 'download';
    return item.id.startsWith('client-') && opts.readyClientIds.some((id) => item.id === `client-${id}`);
  });
}

/**
 * Applies the chosen default: that target takes the button. A choice that isn't pickable here
 * any more (uninstalled, other engine, other OS) falls back to Automatic, i.e. `items` as given.
 */
export function applyOpenDefault(items: ActionBarItem[], choice: string, pickable: ActionBarItem[]): ActionBarItem[] {
  if (choice === OPEN_AUTO) return items;
  const target = pickable.find((item) => openTargetKey(item) === choice);
  if (!target) return items;
  const current = items.find((item) => item.id === target.id);
  if (!current) return items;
  const promoted: ActionBarItem = current.group === 'clients' ? { ...current, label: current.hint ?? current.label, variant: undefined } : current;
  return [promoted, ...items.filter((item) => item.id !== target.id)];
}
