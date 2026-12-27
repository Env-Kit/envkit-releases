/**
 * Open terminal on a Sites card (without opening the site first). The site page
 * hides Terminal on a reverse proxy (no project folder): its `isProxy` is "no command and a proxy port",
 * which the list item carries as `proxy_port`; a proxy site's framework is `proxy`. The card hides it on
 * either, so it never shows a button the site page doesn't.
 */
export function cardHasTerminal(site: { framework?: string | null; proxy_port?: number | null }): boolean {
  return site.framework !== 'proxy' && !site.proxy_port;
}

/**
 * The card that carries the page's one "new" dot: the first visible card with the button, groups first
 * (in order, skipping collapsed ones), then the ungrouped list, like the dev control's dot. With no groups
 * the page draws the ungrouped list without a header, so a remembered collapsed state doesn't hide it.
 */
export function firstTerminalCard<S extends { name: string; framework?: string | null; proxy_port?: number | null }>(
  groups: { title: string; sites: S[] }[],
  ungrouped: S[],
  isCollapsed: (key: string) => boolean,
  ungroupedKey: string,
): string | undefined {
  if (groups.length === 0) return ungrouped.find(cardHasTerminal)?.name;
  for (const g of groups) {
    if (isCollapsed(g.title)) continue;
    const hit = g.sites.find(cardHasTerminal);
    if (hit) return hit.name;
  }
  return isCollapsed(ungroupedKey) ? undefined : ungrouped.find(cardHasTerminal)?.name;
}
