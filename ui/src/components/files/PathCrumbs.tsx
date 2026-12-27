/**
 * The path bar's folders as buttons (mono, always left to right): a server's POSIX path
 * (`/ srv / www`) or this machine's (`C: \ Users \ a`). Shared by the Servers SFTP panel and
 * the Files panes. A crumb carries `data-dropdir`, so a dragged selection can land on it.
 */
import { cn } from '@/lib/utils';

const BACKSLASH = String.fromCharCode(92);

export function PathCrumbs({ crumbs, label, title, moveTarget, onNavigate, onEdit }: { crumbs: { name: string; path: string }[]; label: string; title?: string; moveTarget?: string | null; onNavigate: (path: string) => void; onEdit?: () => void }) {
  const posix = crumbs[0]?.name === '/';
  return (
    <nav
      className="ssh-bc"
      aria-label={label}
      title={title}
      onDoubleClick={
        onEdit
          ? (e) => {
              if (e.target === e.currentTarget) onEdit();
            }
          : undefined
      }
    >
      {crumbs.map((c, i) => (
        <span key={c.path} className="inline-flex items-center">
          {(posix ? i > 1 : i > 0) && <span className="sepc">{posix ? '/' : BACKSLASH}</span>}
          {i === crumbs.length - 1 ? (
            <span className="cur" aria-current="location">
              {c.name}
            </span>
          ) : (
            <button type="button" data-dropdir={c.path} className={cn(moveTarget === c.path && 'droptarget')} onClick={() => onNavigate(c.path)}>
              {c.name}
            </button>
          )}
        </span>
      ))}
    </nav>
  );
}
