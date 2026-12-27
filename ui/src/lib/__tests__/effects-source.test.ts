import fs from 'fs';
import path from 'path';
import ts from 'typescript';
import { describe, expect, it } from 'vitest';

/**
 * Faults of an effect that neither tsc nor a render without a browser shows, looked for in the
 * source of every component.
 */
const ROOT = path.resolve(__dirname, '../..');

function sources(dir: string): string[] {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
    const p = path.join(dir, e.name);
    if (e.isDirectory()) return e.name === '__tests__' ? [] : sources(p);
    return /\.tsx?$/.test(e.name) ? [p] : [];
  });
}

type Callback = ts.ArrowFunction | ts.FunctionExpression;

const parse = (name: string, text: string) => ts.createSourceFile(name, text, ts.ScriptTarget.Latest, true, ts.ScriptKind.TSX);

function walk(node: ts.Node, visit: (n: ts.Node) => void): void {
  visit(node);
  ts.forEachChild(node, (n) => walk(n, visit));
}

/** The callback when `node` is a useEffect / useLayoutEffect / useInsertionEffect call. */
function effectCallback(node: ts.Node): Callback | null {
  if (!ts.isCallExpression(node) || !/(^|\.)use(Layout|Insertion)?Effect$/.test(node.expression.getText())) return null;
  const cb = node.arguments[0];
  return cb && (ts.isArrowFunction(cb) || ts.isFunctionExpression(cb)) ? cb : null;
}

/** What the callback itself returns, not the functions inside it. */
function returned(cb: Callback): ts.Expression[] {
  if (!ts.isBlock(cb.body)) return [cb.body];
  const out: ts.Expression[] = [];
  const look = (n: ts.Node) => {
    if (ts.isFunctionLike(n)) return;
    if (ts.isReturnStatement(n) && n.expression) out.push(n.expression);
    ts.forEachChild(n, look);
  };
  ts.forEachChild(cb.body, look);
  return out;
}

/** The values an expression can end up as: both sides of `a ? b : c`, `a && b`, `a ?? b`. */
function outcomes(e: ts.Expression): ts.Expression[] {
  if (ts.isParenthesizedExpression(e) || ts.isAsExpression(e) || ts.isNonNullExpression(e)) return outcomes(e.expression);
  if (ts.isConditionalExpression(e)) return [...outcomes(e.whenTrue), ...outcomes(e.whenFalse)];
  if (ts.isBinaryExpression(e) && ['&&', '||', '??'].includes(e.operatorToken.getText())) return [...outcomes(e.left), ...outcomes(e.right)];
  if (ts.isBinaryExpression(e) && e.operatorToken.getText() === ',') return outcomes(e.right);
  return [e];
}

/** Browser methods an effect calls for what they do. Some return a Promise, and any may one day. */
const BROWSER_CALL =
  /^(scroll|scrollTo|scrollBy|scrollIntoView|focus|blur|select|setSelectionRange|click|play|pause|load|animate|showModal|show|close|showPopover|hidePopover|togglePopover|requestFullscreen|exitFullscreen|requestPointerLock|setPointerCapture|releasePointerCapture|setAttribute|removeAttribute|remove|append|appendChild|dispatchEvent|submit|reset|write|writeText|setItem|removeItem|getItem|setTimeout|setInterval|requestAnimationFrame|then|catch|finally)$/;

/** The effects of `text` that give React something other than nothing or a clean-up function. */
function badReturns(name: string, text: string): string[] {
  const out: string[] = [];
  const file = parse(name, text);
  walk(file, (n) => {
    const cb = effectCallback(n);
    if (!cb) return;
    const at = (x: ts.Node) => `${name}:${file.getLineAndCharacterOfPosition(x.getStart()).line + 1} ${x.getText().replace(/\s+/g, ' ').slice(0, 90)}`;
    if (cb.modifiers?.some((m) => m.kind === ts.SyntaxKind.AsyncKeyword)) out.push(at(cb));
    for (const e of returned(cb).flatMap(outcomes)) {
      if (ts.isAwaitExpression(e) || ts.isNewExpression(e) || ts.isLiteralExpression(e) || ts.isObjectLiteralExpression(e) || ts.isArrayLiteralExpression(e)) out.push(at(e));
      if (!ts.isCallExpression(e)) continue;
      const callee = e.expression;
      const method = ts.isPropertyAccessExpression(callee) ? callee.name.text : ts.isIdentifier(callee) ? callee.text : '';
      const onRef = ts.isPropertyAccessExpression(callee) && /\.current!?$/.test(callee.expression.getText());
      if (BROWSER_CALL.test(method) || onRef) out.push(at(e));
    }
  });
  return out;
}

/** An effect that writes a value into a box the user types in: `useEffect(() => setPort(saved), [saved])`. */
function draftOverwrites(name: string, text: string): string[] {
  const out = new Set<string>();
  const file = parse(name, text);
  walk(file, (fn) => {
    if (!(ts.isFunctionDeclaration(fn) || ts.isArrowFunction(fn) || ts.isFunctionExpression(fn)) || !fn.body || !ts.isBlock(fn.body)) return;
    const setters = new Set<string>();
    for (const s of fn.body.statements) {
      if (!ts.isVariableStatement(s)) continue;
      for (const d of s.declarationList.declarations) {
        if (!ts.isArrayBindingPattern(d.name) || !d.initializer || !ts.isCallExpression(d.initializer) || !/(^|\.)useState$/.test(d.initializer.expression.getText())) continue;
        const setter = d.name.elements[1];
        if (setter && ts.isBindingElement(setter)) setters.add(setter.name.getText());
      }
    }
    const typed = new Set<string>();
    walk(fn.body, (n) => {
      if (ts.isJsxAttribute(n) && n.name.getText() === 'onChange' && n.initializer) {
        walk(n.initializer, (m) => {
          if (ts.isIdentifier(m) && setters.has(m.text)) typed.add(m.text);
        });
      }
    });
    for (const s of fn.body.statements) {
      const cb = ts.isExpressionStatement(s) ? effectCallback(s.expression) : null;
      if (!cb) continue;
      const calls = ts.isBlock(cb.body) ? cb.body.statements.filter(ts.isExpressionStatement).map((x) => x.expression) : [cb.body];
      for (const c of calls) {
        const e = ts.isVoidExpression(c) ? c.expression : c;
        if (!ts.isCallExpression(e) || !ts.isIdentifier(e.expression) || !typed.has(e.expression.text)) continue;
        // Emptying a box, or closing something, is no saved value.
        if (/^('[^']*'|null|true|false|\[\]|\{\}|\d+)?$/.test(e.arguments.map((a) => a.getText()).join())) continue;
        out.add(`${name} ${e.expression.text}`);
      }
    }
  });
  return [...out];
}

const files = sources(ROOT).map((p) => ({ name: path.relative(ROOT, p).replace(/\\/g, '/'), text: fs.readFileSync(p, 'utf8') }));

describe('what an effect returns', () => {
  it('is nothing or a clean-up function, in every component', () => {
    expect(files.length).toBeGreaterThan(200);
    expect(files.flatMap((f) => badReturns(f.name, f.text))).toEqual([]);
  });

  // WebView2 159: scrollIntoView() returns a Promise, React called it as the clean-up and the
  // window went white ("destroy is not a function").
  it('the check sees the ways to get it wrong', () => {
    const bad = (body: string) => badReturns('x.tsx', `useEffect(${body}, []);`).length;
    expect(bad("() => ref.current?.scrollIntoView({ block: 'nearest' })")).toBe(1);
    expect(bad('() => { if (open) return el.focus(); }')).toBe(1);
    expect(bad('() => open && (video.play())')).toBe(1);
    expect(bad('() => (open ? ref.current!.anything() : undefined)')).toBe(1);
    expect(bad('async () => { await load(); }')).toBe(1);
    expect(bad('() => { ref.current?.scrollIntoView(); }')).toBe(0);
    expect(bad('() => { const id = setTimeout(go, 5); return () => clearTimeout(id); }')).toBe(0);
    expect(bad('() => envkit.site.onProgress(show)')).toBe(0);
    expect(bad('() => void ref.current?.focus()')).toBe(0);
  });
});

describe('a box the user types in', () => {
  /** Each of these starts over on purpose, not because a saved value was read again. */
  const STARTS_OVER = [
    'components/DbImportModal.tsx setName', // the dialog opens for another database
    'components/SystemPathCleanup.tsx setPicked', // ticks over a list that changed
    'components/logs/LogEntryTable.tsx setPage', // the page an entry is on
    'pages/Sites.tsx setWpVersion', // a constant, when the version list is off
    'pages/ai/bots/agents.tsx setCustom', // saved when the box is left; there is no Save button
    'pages/ai/bots/agents.tsx setText',
    'pages/databases/MongoBrowser.tsx setColl', // the dialog opens
    'pages/databases/MongoBrowser.tsx setDb',
    'pages/databases/MongoBrowser.tsx setText',
    'pages/ssh/PermissionsDialog.tsx setGroup', // the dialog opens for other files
    'pages/ssh/PermissionsDialog.tsx setOwner',
    'pages/ssh/SnippetPicker.tsx setValues', // another snippet is picked
  ];

  it('is not overwritten by an effect: lib/saved-draft.ts keeps what was typed since the save', () => {
    expect(files.flatMap((f) => draftOverwrites(f.name, f.text)).sort()).toEqual([...STARTS_OVER].sort());
  });

  it('the check sees the old form of the notes', () => {
    const old = `function Notes({ notes }) {
      const [draft, setDraft] = useState(notes ?? '');
      useEffect(() => setDraft(notes ?? ''), [notes]);
      return <Textarea value={draft} onChange={(e) => setDraft(e.target.value)} />;
    }`;
    expect(draftOverwrites('x.tsx', old)).toEqual(['x.tsx setDraft']);
  });
});
