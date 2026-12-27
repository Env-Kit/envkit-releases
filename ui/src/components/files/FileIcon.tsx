/**
 * A remote file's or folder's icon (Material Icon Theme subset in assets/file-icons, MIT). The
 * SVGs are files the page loads as images when a row shows, not inlined into the script.
 */
import { memo } from 'react';
import { entryIconName } from '@/lib/file-icons';
import { cn } from '@/lib/utils';

const URLS = import.meta.glob('../../assets/file-icons/*.svg', { query: '?url', import: 'default', eager: true }) as Record<string, string>;
const BY_NAME: Record<string, string> = {};
for (const [path, url] of Object.entries(URLS)) BY_NAME[path.slice(path.lastIndexOf('/') + 1, -4)] = url;

export function fileIconUrl(name: string): string {
  return BY_NAME[name] ?? BY_NAME.file ?? '';
}

export const FileIcon = memo(function FileIcon({ entry, open = false, size = 16, className }: { entry: { name: string; kind: 'dir' | 'file' | 'link'; targetDir?: boolean | null }; open?: boolean; size?: number; className?: string }) {
  return <img src={fileIconUrl(entryIconName(entry, open))} width={size} height={size} alt="" draggable={false} decoding="async" className={cn('ssh-fi shrink-0', entry.kind === 'link' && 'ssh-fi-islink', className)} />;
});
