import { useMemo } from 'react';
import { extensions } from '@extensions';
import type { MenuSite, SiteMenuExtra } from '@/extensions/slots';

type Item = NonNullable<ReturnType<SiteMenuExtra['itemFor']>>;

/** The items an extension adds to every site's ⋯ menu. */
export interface SiteMenuExtras {
  items: (site: MenuSite, openSection?: (id: string) => void) => Item[];
  onOpen: (() => void) | undefined;
}

/** Stable while the extension's items are unchanged (the Sites cards are memoized on it). */
export function useSiteMenuExtras(): SiteMenuExtras {
  // The list is fixed when the app is built, so its hooks run in the same order on every render.
  const extras: SiteMenuExtra[] = extensions.siteMenu.map((use) => use());
  return useMemo(() => {
    const opens = extras.flatMap((e) => (e.onOpen ? [e.onOpen] : []));
    return {
      items: (site, openSection) => extras.map((e) => e.itemFor(site, openSection)).filter((i) => i !== null),
      onOpen: opens.length ? () => opens.forEach((open) => open()) : undefined,
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, extras);
}
