import { search } from '@codemirror/search';

/**
 * The Find panel, part of every editor's own extensions. Without it the first Ctrl/Cmd+F adds
 * the panel to the running editor only (CodeMirror's appendConfig), and `@uiw/react-codemirror`
 * rebuilds the configuration on every render: the next edit (a Replace included) closed the panel
 * while its field had focus, which threw "Calls to EditorView.update are not allowed while an
 * update is in progress".
 */
export const editorSearch = search();
