import CodeMirror from '@uiw/react-codemirror';
import { useDotenvEditorSetup } from '@/lib/tinker-editor';

/**
 * The .env file CodeMirror editor, lazily loaded (see TinkerEditor.tsx for
 * why): CodeMirror stays out of the SiteDetail route chunk.
 */
export default function DotenvEditor({
  value,
  onChange,
  onSave,
}: {
  value: string;
  onChange: (v: string) => void;
  onSave?: () => void;
}) {
  const { extensions, editorTheme } = useDotenvEditorSetup(onSave);
  return (
    <CodeMirror
      value={value}
      height="100%"
      minHeight="28rem"
      extensions={extensions}
      theme={editorTheme}
      onChange={onChange}
      basicSetup={{
        lineNumbers: true,
        foldGutter: false,
        highlightActiveLine: true,
        autocompletion: false,
      }}
      className="h-full text-xs [&_.cm-editor]:h-full [&_.cm-editor]:outline-none [&_.cm-scroller]:font-mono"
    />
  );
}
