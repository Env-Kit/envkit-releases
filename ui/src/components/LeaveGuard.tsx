import { useContext, useEffect, useLayoutEffect, useMemo, useRef, type ReactNode } from 'react';
import { useTranslation } from 'react-i18next';
import { UNSAFE_NavigationContext as NavigationContext, useLocation, type Navigator, type To } from 'react-router-dom';
import { discardQuestion, discardUnsavedEdits, hasUnsavedEdits } from '@/lib/dirty-guard';
import { useConfirm } from '@/lib/use-confirm';

const pathOf = (hash: string) => hash.replace(/^#/, '').split(/[?#]/)[0] || '/';

/** Whether going to `to` leaves the page at `hash`; a new query or tab of the same page doesn't. */
export function leavesPage(to: To, hash: string): boolean {
  const path = typeof to === 'string' ? pathOf(to) : to.pathname;
  return path !== undefined && path !== pathOf(hash);
}

/**
 * Asks before a page with unsaved edits (lib/dirty-guard) is left: links and navigate() through
 * the router's navigator, the back button and `location.hash = …` through popstate. The router's
 * own useBlocker needs a data router; this app runs a HashRouter.
 */
export function LeaveGuard({ children }: { children: ReactNode }) {
  const { t } = useTranslation();
  const context = useContext(NavigationContext);
  const location = useLocation();
  const { confirm, dialog } = useConfirm();
  const ask = useRef(async () => false);
  ask.current = () => confirm(discardQuestion(t));

  // Where the window is, to stay there while the question is open.
  const here = useRef({ hash: '', state: null as unknown });
  useEffect(() => {
    here.current = { hash: window.location.hash, state: window.history.state };
  }, [location]);

  const guarded = useMemo(() => {
    const { navigator } = context;
    const leave = (go: () => void) =>
      void ask.current().then((ok) => {
        if (!ok) return;
        discardUnsavedEdits();
        go();
      });
    const wrap =
      (go: Navigator['push']): Navigator['push'] =>
      (to, state, opts) =>
        hasUnsavedEdits() && leavesPage(to, window.location.hash) ? leave(() => go(to, state, opts)) : go(to, state, opts);
    const guardedNavigator = Object.assign(Object.create(navigator) as Navigator, {
      push: wrap(navigator.push),
      replace: wrap(navigator.replace),
    });
    return { leave, value: { ...context, navigator: guardedNavigator } };
  }, [context]);

  // A layout effect of a child runs before the router's own: this listener sees popstate first.
  useLayoutEffect(() => {
    const onPop = (e: PopStateEvent) => {
      const target = window.location.hash;
      if (!hasUnsavedEdits() || !leavesPage(target, here.current.hash)) return;
      e.stopImmediatePropagation();
      window.history.pushState(here.current.state, '', here.current.hash || '#/');
      guarded.leave(() => context.navigator.push(target.replace(/^#/, '') || '/'));
    };
    window.addEventListener('popstate', onPop);
    return () => window.removeEventListener('popstate', onPop);
  }, [context, guarded]);

  return (
    <NavigationContext.Provider value={guarded.value}>
      {children}
      {dialog}
    </NavigationContext.Provider>
  );
}
