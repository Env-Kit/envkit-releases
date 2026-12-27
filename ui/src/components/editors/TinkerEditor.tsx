import CodeMirror from '@uiw/react-codemirror';
import { useTinkerEditorSetup } from '@/lib/tinker-editor';

/**
 * The Tinker REPL's CodeMirror editor, in its own module so the ~800 KB of
 * CodeMirror only loads when a tinker/env tab actually renders it (via
 * React.lazy) — not on every SiteDetail navigation.
 */
export default function TinkerEditor({
  value,
  onChange,
  onRun,
}: {
  value: string;
  onChange: (v: string) => void;
  onRun?: () => void;
}) {
  const { extensions, editorTheme } = useTinkerEditorSetup(onRun);
  return (
    <CodeMirror
      value={value}
      height="100%"
      minHeight="24rem"
      extensions={extensions}
      theme={editorTheme}
      onChange={onChange}
      basicSetup={{
        lineNumbers: true,
        foldGutter: true,
        highlightActiveLine: true,
        bracketMatching: true,
        autocompletion: true,
      }}
      className="h-full text-xs [&_.cm-editor]:h-full [&_.cm-editor]:outline-none [&_.cm-scroller]:font-mono"
    />
  );
}
