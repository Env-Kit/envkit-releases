import { useState, type ReactNode } from 'react';
import { cn } from '@/lib/utils';

/** Strip ANSI/OSC terminal sequences (VarDumper hyperlinks, colors, cursor moves). */
export function stripTerminalEscapes(text: string): string {
  return (
    text
      .replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)/g, '')
      .replace(/\x1b\[[0-9?;]*[ -/]*[@-~]/g, '')
      .replace(/\]?8;;[^\r\n\x1b]*(?:\x1b\\)?/g, '')
      .replace(/@\[\d+[A-Za-z]\]?8;;[^\r\n]*/g, '')
      .replace(/\[\d{3,}[A-Za-z]\]?8;;[^\r\n]*/g, '')
      .replace(/\x1b[@-Z\\-_]/g, '')
      .replace(/\r/g, '')
      .trimEnd()
  );
}

const TINKER_NOISE_LINE =
  /^\[!\]\s+Aliasing\s+'.+'\s+to\s+'.+'\s+for this Tinker session\.?\s*$/;

export function filterTinkerNoise(text: string): string {
  return text
    .split('\n')
    .filter((line) => !TINKER_NOISE_LINE.test(line.trim()))
    .join('\n')
    .trimEnd();
}

function prepareTinkerOutput(text: string): string {
  return filterTinkerNoise(stripTerminalEscapes(text));
}

function lineIndent(line: string): number {
  const m = line.match(/^(\s*)/);
  return m ? m[1]!.length : 0;
}

function isCloseLine(trimmed: string): boolean {
  return trimmed === ']' || trimmed === '}';
}

function opensBlock(line: string): boolean {
  const trimmed = line.trimEnd();
  return /\[\s*$/.test(trimmed) || /\{#\d+\s*$/.test(trimmed);
}

interface DumpLine {
  kind: 'line';
  text: string;
  index: number;
}

interface DumpBlock {
  kind: 'block';
  header: string;
  headerIndex: number;
  close: string;
  closeIndex: number;
  children: DumpNode[];
}

type DumpNode = DumpLine | DumpBlock;

function parseDumpLines(lines: string[]): DumpNode[] {
  const root: DumpNode[] = [];
  const stack: { indent: number; block: DumpBlock }[] = [];

  const currentChildren = (): DumpNode[] => {
    if (stack.length === 0) return root;
    return stack[stack.length - 1]!.block.children;
  };

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i]!;
    const indent = lineIndent(line);
    const trimmed = line.trim();

    if (isCloseLine(trimmed)) {
      while (stack.length > 0) {
        const top = stack[stack.length - 1]!;
        top.block.close = line;
        top.block.closeIndex = i;
        stack.pop();
        if (indent <= top.indent) break;
      }
      continue;
    }

    while (stack.length > 0 && indent <= stack[stack.length - 1]!.indent) {
      stack.pop();
    }

    if (opensBlock(line)) {
      const block: DumpBlock = {
        kind: 'block',
        header: line,
        headerIndex: i,
        close: '',
        closeIndex: -1,
        children: [],
      };
      currentChildren().push(block);
      stack.push({ indent, block });
      continue;
    }

    currentChildren().push({ kind: 'line', text: line, index: i });
  }

  return root;
}

function colorizeScalar(value: string): ReactNode {
  const trimmed = value.trim();
  if (!trimmed) return trimmed;
  if (trimmed === 'null') return <span className="tinker-val-null">{trimmed}</span>;
  if (trimmed === 'true' || trimmed === 'false') {
    return <span className="tinker-val-bool">{trimmed}</span>;
  }
  if (/^-?\d+(?:\.\d+)?$/.test(trimmed)) {
    return <span className="tinker-val-number">{trimmed}</span>;
  }
  if (/^".*"$/.test(trimmed) || /^'.*'$/.test(trimmed)) {
    return <span className="tinker-val-string">{trimmed}</span>;
  }
  if (
    /^\d{4}-\d{2}-\d{2}/.test(trimmed) ||
    /UTC|GMT|[+-]\d{2}:\d{2}/.test(trimmed)
  ) {
    return <span className="tinker-val-string">{trimmed}</span>;
  }
  if (/^\\\w+/.test(trimmed) || /^[\w\\]+::/.test(trimmed)) {
    return <span className="tinker-val-class">{trimmed}</span>;
  }
  if (/^#\d+/.test(trimmed) || /^@\d+/.test(trimmed)) {
    return <span className="tinker-val-ref">{trimmed}</span>;
  }
  return trimmed;
}

function colorizePropertyParts(
  indent: string,
  key: string,
  sep: string,
  value: string,
): ReactNode {
  return (
    <>
      {indent}
      <span className="tinker-val-key">{key}</span>
      {sep}
      {colorizeScalar(value)}
    </>
  );
}

function colorizeDumpLineContent(line: string): ReactNode {
  const commentOnly = line.match(/^(\s*)(\/\/.*)$/);
  if (commentOnly) {
    return (
      <>
        {commentOnly[1]}
        <span className="tinker-val-comment">{commentOnly[2]}</span>
      </>
    );
  }

  const inlineComment = line.match(/^(.+?)(\s+\/\/.+)$/);
  if (inlineComment) {
    return (
      <>
        {colorizeDumpLineContent(inlineComment[1]!)}
        <span className="tinker-val-comment">{inlineComment[2]}</span>
      </>
    );
  }

  const hashProp = line.match(/^(\s*)(#\w+)(:\s*)(.*)$/);
  if (hashProp) {
    return colorizePropertyParts(hashProp[1]!, hashProp[2]!, hashProp[3]!, hashProp[4]!);
  }

  const plusProp = line.match(/^(\s*)(\+\w+)(:\s*)(.*)$/);
  if (plusProp) {
    return colorizePropertyParts(plusProp[1]!, plusProp[2]!, plusProp[3]!, plusProp[4]!);
  }

  const typedHeader = line.match(/^(\s*)(array|object|Closure|resource)\(([^)]*)\)(.*)$/);
  if (typedHeader) {
    return (
      <>
        {typedHeader[1]}
        <span className="tinker-val-type">{typedHeader[2]}</span>({typedHeader[3]})
        <span className="tinker-val-muted">{typedHeader[4]}</span>
      </>
    );
  }

  const classCount = line.match(/^(\s*)([\w\\]+):(\d+)(\s+\[)$/);
  if (classCount) {
    return (
      <>
        {classCount[1]}
        <span className="tinker-val-class">{classCount[2]}</span>
        <span className="tinker-val-muted">:{classCount[3]}</span>
        {classCount[4]}
      </>
    );
  }

  const classHeader = line.match(/^(\s*)([\w\\]+)(\s+\{#\d+.*)$/);
  if (classHeader) {
    return (
      <>
        {classHeader[1]}
        <span className="tinker-val-class">{classHeader[2]}</span>
        <span className="tinker-val-ref">{classHeader[3]}</span>
      </>
    );
  }

  const classAt = line.match(/^(\s*)([\w\\]+)(\s+@\d+.*)$/);
  if (classAt) {
    return (
      <>
        {classAt[1]}
        <span className="tinker-val-class">{classAt[2]}</span>
        <span className="tinker-val-ref">{classAt[3]}</span>
      </>
    );
  }

  const kv = line.match(/^(\s*)("(?:\\.|[^"\\])*")(\s*=>\s*)(.+)$/);
  if (kv) {
    return colorizePropertyParts(kv[1]!, kv[2]!, kv[3]!, kv[4]!);
  }

  const unquotedKv = line.match(/^(\s*)([a-zA-Z_][\w]*)(\s*=>\s*)(.+)$/);
  if (unquotedKv) {
    return colorizePropertyParts(
      unquotedKv[1]!,
      unquotedKv[2]!,
      unquotedKv[3]!,
      unquotedKv[4]!,
    );
  }

  const colonProp = line.match(/^(\s*)([a-zA-Z_]\w*)(:\s+)(.+)$/);
  if (colonProp) {
    return colorizePropertyParts(
      colonProp[1]!,
      colonProp[2]!,
      colonProp[3]!,
      colonProp[4]!,
    );
  }

  if (/^\s*[\]}]\s*$/.test(line) || /^\s*\[\s*$/.test(line)) {
    return <span className="tinker-val-muted">{line}</span>;
  }

  return line;
}

function CollapsibleBlock({
  block,
  depth,
}: {
  block: DumpBlock;
  depth: number;
}) {
  const [open, setOpen] = useState(depth < 1);
  const childCount = block.children.length;

  return (
    <div className="tinker-block">
      <button
        type="button"
        className="tinker-block-toggle rounded-sm focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
      >
        <span className={cn('tinker-chevron', open && 'tinker-chevron-open')} aria-hidden>
          ▸
        </span>
        <span className="min-w-0 flex-1 text-start">{colorizeDumpLineContent(block.header)}</span>
        {!open && childCount > 0 ? (
          <span className="tinker-block-ellipsis">{childCount} …</span>
        ) : null}
      </button>
      {open ? (
        <div className="tinker-block-body">
          {renderDumpNodes(block.children, depth + 1)}
          {block.close ? (
            <span className="block tinker-val-muted">{block.close}</span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}

function renderDumpNodes(nodes: DumpNode[], depth: number): ReactNode {
  return nodes.map((node) => {
    if (node.kind === 'block') {
      return <CollapsibleBlock key={`b-${node.headerIndex}`} block={node} depth={depth} />;
    }
    return (
      <span key={`l-${node.index}`} className="block">
        {colorizeDumpLineContent(node.text)}
      </span>
    );
  });
}

function renderVarDumper(text: string): ReactNode {
  const lines = text.split('\n');
  const tree = parseDumpLines(lines);
  if (tree.length === 0) return null;
  return renderDumpNodes(tree, 0);
}

export function TinkerOutput({
  text,
  placeholder,
  muted = false,
}: {
  text: string | null;
  placeholder: string;
  muted?: boolean;
}) {
  if (!text) {
    return <span className="text-text-muted">{placeholder}</span>;
  }

  if (muted) {
    return <span className="text-text-muted">{text}</span>;
  }

  const clean = prepareTinkerOutput(text);
  if (!clean) {
    return <span className="text-text-muted">{placeholder}</span>;
  }

  const body = renderVarDumper(clean);

  return (
    <code className="tinker-output block font-mono text-xs leading-relaxed whitespace-pre-wrap wrap-anywhere">
      {body}
    </code>
  );
}
