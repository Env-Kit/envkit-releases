import { Fragment, type ReactNode } from 'react';

/**
 * Stand-in for a filesystem path inside a translated sentence. Pass it as the
 * interpolation value (`t(key, { dir: PATH_SLOT })`), then hand the result to
 * {@link withIsolatedPath}, which swaps it for the real path rendered
 * left-to-right and breakable. Invisible separators, so it can never collide
 * with real text.
 */
export const PATH_SLOT = '\u2063envkit-path\u2063';

/**
 * Render `text` with every {@link PATH_SLOT} replaced by `path` in a
 * `<bdi dir="ltr">` that may break anywhere. A long Windows path
 * (`C:\Users\…\services\mongodb\7.0.16\data`) has no spaces, so without this it
 * neither wraps nor keeps its own direction: in Arabic it reordered and ran out
 * past the dialog's edge.
 */
export function withIsolatedPath(text: string, path: string): ReactNode {
  const parts = text.split(PATH_SLOT);
  if (parts.length === 1) return text;
  return parts.map((part, i) => (
    <Fragment key={i}>
      {part}
      {i < parts.length - 1 && (
        <bdi dir="ltr" className="font-mono text-[0.95em] break-all [overflow-wrap:anywhere] select-text">
          {path}
        </bdi>
      )}
    </Fragment>
  ));
}
