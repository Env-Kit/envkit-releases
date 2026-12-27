/**
 * A safe Markdown renderer: `parseMarkdown` (lib/file-viewer) builds a tree and this turns it into
 * React elements, never raw HTML. Links open in the browser (http(s) and mailto only; anything else
 * is shown as dead text). Used by the SSH file viewer and the server announcements.
 */
import { Fragment, useMemo, type ReactNode } from 'react';
import { envkit } from '@/lib/envkit';
import { parseInline, parseMarkdown, type MdBlock, type MdInline } from '@/lib/file-viewer';
import { Checkbox } from '@/components/ui/primitives';
import { cn } from '@/lib/utils';

const openLink = (href: string) => void envkit.shell?.openExternal(href);

function Inline({ nodes }: { nodes: MdInline[] }): ReactNode {
  return nodes.map((n, i) => {
    switch (n.t) {
      case 'text':
        return <Fragment key={i}>{n.v}</Fragment>;
      case 'code':
        return <code key={i} dir="ltr">{n.v}</code>;
      case 'strong':
        return (
          <strong key={i}>
            <Inline nodes={n.c} />
          </strong>
        );
      case 'em':
        return (
          <em key={i}>
            <Inline nodes={n.c} />
          </em>
        );
      case 'del':
        return (
          <del key={i}>
            <Inline nodes={n.c} />
          </del>
        );
      case 'br':
        return <br key={i} />;
      case 'link':
        return n.href ? (
          <a
            key={i}
            href={n.href}
            title={n.href}
            onClick={(e) => {
              e.preventDefault();
              openLink(n.href as string);
            }}
          >
            <Inline nodes={n.c} />
          </a>
        ) : (
          <span key={i} className="ssh-md-deadlink">
            <Inline nodes={n.c} />
          </span>
        );
    }
  });
}

function Blocks({ blocks }: { blocks: MdBlock[] }): ReactNode {
  return blocks.map((b, i) => {
    switch (b.t) {
      case 'h': {
        const H = `h${b.level}` as 'h1';
        return (
          <H key={i}>
            <Inline nodes={b.c} />
          </H>
        );
      }
      case 'p':
        return (
          <p key={i}>
            <Inline nodes={b.c} />
          </p>
        );
      case 'code':
        return (
          <pre key={i} dir="ltr">
            <code>{b.v}</code>
          </pre>
        );
      case 'quote':
        return (
          <blockquote key={i}>
            <Blocks blocks={b.c} />
          </blockquote>
        );
      case 'hr':
        return <hr key={i} />;
      case 'list': {
        const L = b.ordered ? 'ol' : 'ul';
        return (
          <L key={i} start={b.ordered && b.start !== 1 ? b.start : undefined} className={cn(b.items.some((x) => x.task !== null) && 'tasks')}>
            {b.items.map((it, j) => (
              <li key={j}>
                {it.task !== null && <Checkbox className="disabled:cursor-default disabled:opacity-100" checked={it.task} readOnly disabled aria-hidden />}
                {it.c.length === 1 && it.c[0].t === 'p' ? <Inline nodes={it.c[0].c} /> : <Blocks blocks={it.c} />}
              </li>
            ))}
          </L>
        );
      }
      case 'table':
        return (
          <div key={i} className="ssh-md-table">
            <table>
              <thead>
                <tr>
                  {b.head.map((c, j) => (
                    <th key={j} style={{ textAlign: b.align[j] ?? undefined }}>
                      <Inline nodes={c} />
                    </th>
                  ))}
                </tr>
              </thead>
              <tbody>
                {b.rows.map((r, j) => (
                  <tr key={j}>
                    {b.head.map((_, k) => (
                      <td key={k} style={{ textAlign: b.align[k] ?? undefined }}>
                        <Inline nodes={r[k] ?? []} />
                      </td>
                    ))}
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        );
    }
  });
}

/** One line of Markdown inside other text: `code`, **bold**, links. No blocks. Isolated: agents answer in English in any language. */
export function InlineMarkdown({ text }: { text: string }) {
  const nodes = useMemo(() => parseInline(text), [text]);
  return (
    <bdi className="md-inline">
      <Inline nodes={nodes} />
    </bdi>
  );
}

/** Markdown as elements. `className` adds to the base `ssh-md` styles (e.g. a compact variant). */
export function Markdown({ text, className, empty }: { text: string; className?: string; empty?: ReactNode }) {
  const blocks = useMemo(() => parseMarkdown(text), [text]);
  return (
    <article className={cn('ssh-md', className)} dir="auto">
      {blocks.length ? <Blocks blocks={blocks} /> : empty}
    </article>
  );
}
