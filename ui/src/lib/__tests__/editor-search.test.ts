import fs from 'node:fs';
import path from 'node:path';
import { openSearchPanel, searchPanelOpen } from '@codemirror/search';
import { EditorState, StateEffect, type Extension, type TransactionSpec } from '@codemirror/state';
import type { EditorView } from '@codemirror/view';
import { describe, expect, it } from 'vitest';
import { editorSearch } from '@/lib/editor-search';

/** Ctrl/Cmd+F, then what `@uiw/react-codemirror` does on every render: the same extensions again. */
function findThenRender(extensions: Extension[]): { opened: boolean; after: boolean } {
  let state = EditorState.create({ doc: 'APP_ENV=local', extensions });
  const view = {
    get state() {
      return state;
    },
    dispatch: (...specs: TransactionSpec[]) => {
      state = state.update(...specs).state;
    },
  } as unknown as EditorView;
  openSearchPanel(view);
  const opened = searchPanelOpen(state);
  state = state.update({ effects: StateEffect.reconfigure.of([...extensions]) }).state;
  return { opened, after: searchPanelOpen(state) };
}

// "Calls to EditorView.update are not allowed while an update is in
// progress", thrown from the panel plugin's destroy: a render took the open Find panel away.
describe('the Find panel in the editors', () => {
  it('stays open when the editor is configured again', () => {
    expect(findThenRender([editorSearch])).toEqual({ opened: true, after: true });
  });

  it('is lost without the shared extension (what the editors did)', () => {
    expect(findThenRender([])).toEqual({ opened: true, after: false });
  });

  it('is in every file that builds a CodeMirror editor', () => {
    const root = path.resolve(__dirname, '../..');
    const files = (fs.readdirSync(root, { recursive: true }) as string[]).filter((f) => /\.tsx$/.test(f));
    const editors = files.filter((f) => fs.readFileSync(path.join(root, f), 'utf8').includes("from '@uiw/react-codemirror'"));
    expect(editors.length).toBeGreaterThanOrEqual(4);
    const setup = fs.readFileSync(path.join(root, 'lib/tinker-editor.ts'), 'utf8');
    expect(setup.match(/^\s+editorSearch,$/gm)).toHaveLength(2);
    for (const f of editors) {
      const text = fs.readFileSync(path.join(root, f), 'utf8');
      expect(/^\s+editorSearch,$/m.test(text) || text.includes("from '@/lib/tinker-editor'"), f).toBe(true);
    }
  });
});
