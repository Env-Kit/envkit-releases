import { useDirtyFlag } from './dirty-guard';
import { useSavedDraft } from './saved-draft';

type Boxes = Record<string, string | boolean>;

/**
 * The boxes of a form whose page reads the saved values itself (the service pages): what is typed
 * follows `useSavedDraft`, and leaving with unsaved text asks (`useDirtyFlag`).
 *
 * `saved` is what the engine has, written the way the boxes show it, or null until it is read.
 * `read` changes with every read. Call `stored` as soon as the engine took the values, before the
 * page shows its answer: it stands for the text of the render that started the save.
 */
export function useSavedForm<T extends Boxes>(saved: T | null, read?: unknown) {
  const [draft, setDraft, draftStored] = useSavedDraft<Partial<T>>(saved ?? {}, read);
  // The draft follows one render later: until then the saved values stand in for it.
  const form = { ...saved, ...draft } as T;
  const dirty = saved !== null && Object.keys(saved).some((k) => form[k] !== saved[k]);
  const kept = useDirtyFlag(dirty, undefined, JSON.stringify(form));
  return {
    form,
    dirty,
    set: <K extends keyof T>(key: K, value: T[K]) => setDraft((now) => ({ ...now, [key]: value })),
    stored: () => {
      kept();
      draftStored();
    },
  };
}
