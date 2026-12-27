import { Suspense, lazy, useState, type ComponentType } from 'react';
import { extensions } from '@extensions';
import type { LoadedPart } from '@/lib/route-page';

const lazies = new WeakMap<LoadedPart<never>, ComponentType<never>>();

function lazyOf<P extends object>(part: LoadedPart<P>): ComponentType<P> {
  let c = lazies.get(part as LoadedPart<never>) as ComponentType<P> | undefined;
  if (!c) {
    c = lazy(() => part.load().then((m) => ({ default: m }))) as unknown as ComponentType<P>;
    lazies.set(part as LoadedPart<never>, c as ComponentType<never>);
  }
  return c;
}

/** A part of an extension: at once when its chunk is loaded (it comes with the page), else as soon as it is. */
export function Part<P extends object>({ of, props }: { of: LoadedPart<P>; props?: P }) {
  const [Loaded] = useState<ComponentType<P> | undefined>(() => of.loaded());
  const View = Loaded ?? lazyOf(of);
  return (
    <Suspense fallback={null}>
      <View {...(props as P)} />
    </Suspense>
  );
}

function Parts({ of }: { of: LoadedPart[] }) {
  return (
    <>
      {of.map((p, i) => (
        <Part key={i} of={p} />
      ))}
    </>
  );
}

/** What an extension keeps open in the main window. */
export const ExtensionShell = () => <Parts of={extensions.shell} />;
/** The dialogs an extension opens from a site's or a server's menu. */
export const ExtensionDialogs = () => <Parts of={extensions.dialogs} />;
/** What an extension adds to Settings → General → Appearance. */
export const ExtensionAppearance = () => <Parts of={extensions.settingsAppearance} />;
/** An extension's switches in Settings → General → About. */
export const ExtensionAboutRows = () => <Parts of={extensions.settingsAbout} />;
