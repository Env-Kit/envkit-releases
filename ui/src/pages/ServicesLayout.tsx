import { Suspense } from 'react';
import { Outlet, useLocation } from 'react-router-dom';
import { ServicesNav } from '@/components/services/ServicesNav';

/**
 * Services as master–detail: the service list stays put on the side while the
 * overview (catalog grid) or one service's detail fills the pane. Narrow
 * windows drop the list and keep the pages as they were.
 */
export function ServicesLayout() {
  const { pathname } = useLocation();
  return (
    <div className="@container">
      <div className="grid items-start gap-6 @2xl:grid-cols-[13rem_minmax(0,1fr)] @5xl:grid-cols-[15rem_minmax(0,1fr)]">
        {/* Sticky top must match -mt-1. A larger inset (top-4) is applied as
            soon as this row is taller than the scrollport, so the list drops
            on a long Settings tab while the header stays put. */}
        <aside className="hidden @2xl:sticky @2xl:z-[var(--z-sticky)] @2xl:-top-1 @2xl:-mx-1 @2xl:-mt-1 @2xl:block @2xl:max-h-[calc(100dvh-8rem)] @2xl:overflow-y-auto @2xl:px-1 @2xl:pt-1 @2xl:pb-4">
          <ServicesNav />
        </aside>
        {/* The animated wrapper sits INSIDE the boundary: a lazy pane mounts
            it only once its content is ready, so the content animates in
            rather than popping in after an empty frame. */}
        <Suspense fallback={null}>
          <div key={pathname} className="pane-in min-w-0">
            <Outlet />
          </div>
        </Suspense>
      </div>
    </div>
  );
}
