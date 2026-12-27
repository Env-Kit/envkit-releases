import { useEffect, useRef, useState, type Dispatch, type SetStateAction } from 'react';

const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);
const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null && !Array.isArray(v);

/**
 * What a form shows after the saved value was read again. `base` is what the engine has, as the form
 * knows it: the value read last, or the text of the save that just went through. A draft that is
 * still that text shows the new value; anything typed since stays. A form of several boxes (an
 * object) is judged box by box.
 */
export function keepTyped<T>(draft: T, base: T, saved: T): T {
  if (isRecord(draft) && isRecord(base) && isRecord(saved)) {
    return Object.fromEntries(
      Object.keys({ ...draft, ...saved }).map((k) => [k, keepTyped(draft[k], base[k], saved[k])]),
    ) as T;
  }
  return same(draft, base) ? saved : draft;
}

/**
 * A field's text, following the saved value without overwriting what the user typed meanwhile (a
 * save takes a second or two before the page has read the value back).
 *
 * The third value is called as soon as the engine took the text, like `useDirtyFlag`'s: it stands
 * for the text of the render that started the save. `read` changes with every read of the page, for
 * a value the engine may store differently from how it was typed.
 */
export function useSavedDraft<T>(saved: T, read?: unknown): [T, Dispatch<SetStateAction<T>>, () => void] {
  const [draft, setDraft] = useState(saved);
  const base = useRef(saved);
  const key = JSON.stringify(saved);
  useEffect(() => {
    const before = base.current;
    base.current = saved;
    setDraft((now) => keepTyped(now, before, saved));
    // eslint-disable-next-line react-hooks/exhaustive-deps -- `key` stands for `saved`
  }, [key, read]);
  return [
    draft,
    setDraft,
    () => {
      base.current = draft;
    },
  ];
}
