/**
 * Servers → SSH, the SFTP panel's Permissions dialog: owner / group / others × read / write /
 * execute, the octal value (both ways), presets, owner and group (changeable when the login is
 * root), and for folders "Apply to what is inside" with a mode for files and one for folders.
 * Works on several items at once: a box that differs between them stays as each one has it.
 */
import { useEffect, useId, useMemo, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SftpBatchResult, SftpCaps, SftpOwners } from '@shared/ssh';
import { Combobox } from '@/components/ui/Combobox';
import { Modal } from '@/components/ui/Modal';
import { Button, Checkbox, Input } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { permString } from '@/lib/ssh';
import { applyBits, chmodGroups, commonBits, modeToBits, octalOf, parseOctal, PERM_PRESETS, formatOctal, type Bit } from '@/lib/sftp';
import { useToast } from '@/lib/toast';
import { cn } from '@/lib/utils';

/** The server's users or groups as suggestions, with the numeric id under the name. */
const ownerOptions = (list: { name: string; id: number }[] | undefined) => (list ?? []).map((o) => ({ value: o.name, hint: String(o.id) }));

export interface PermItem {
  name: string;
  path: string;
  isDir: boolean;
  perm: number | null;
  owner?: string | null;
  group?: string | null;
  uid?: number | null;
  gid?: number | null;
}

const errText = (e: unknown) => (e instanceof Error ? e.message : e && typeof e === 'object' && 'message' in e ? String((e as { message?: unknown }).message ?? '') : String(e));

/** The one value all items share, else null. */
function common<T>(vals: readonly T[]): T | null {
  return vals.length > 0 && vals.every((v) => v === vals[0]) ? vals[0] : null;
}

/** A user/group typed in the dialog: a name from the server's list, or a number. */
export function resolveId(text: string, list: readonly { name: string; id: number }[]): number | null {
  const t = text.trim();
  if (!t) return null;
  if (/^\d+$/.test(t)) return Number(t);
  return list.find((x) => x.name === t)?.id ?? null;
}

function TriBox({ value, onChange, label }: { value: Bit; onChange: (v: boolean) => void; label: string }) {
  const ref = useRef<HTMLInputElement>(null);
  useEffect(() => {
    if (ref.current) ref.current.indeterminate = value === null;
  }, [value]);
  return <Checkbox ref={ref} checked={value === true} aria-label={label} aria-checked={value === null ? 'mixed' : value} onChange={(e) => onChange(e.target.checked)} />;
}

export function PermissionsDialog({ open, tab, items, caps, onClose, onDone }: { open: boolean; tab: string; items: PermItem[]; caps: SftpCaps; onClose: () => void; onDone: () => void }) {
  const { t } = useTranslation();
  const toast = useToast();
  const api = envkit.ssh;
  const ids = useId();
  const perms = useMemo(() => items.map((i) => i.perm).filter((p): p is number => typeof p === 'number'), [items]);
  const startBits = useMemo(() => commonBits(perms), [perms]);
  const startSpecial = useMemo(() => common(perms.map((p) => p & 0o7000)) ?? 0, [perms]);
  const [bits, setBits] = useState<Bit[]>(startBits);
  const [special, setSpecial] = useState<number | null>(null);
  const [octal, setOctal] = useState(octalOf(startBits, startSpecial));
  const [recursive, setRecursive] = useState(false);
  const [fileOctal, setFileOctal] = useState('644');
  const [dirOctal, setDirOctal] = useState('755');
  const [owners, setOwners] = useState<SftpOwners | null>(null);
  const startOwner = common(items.map((i) => i.owner ?? (typeof i.uid === 'number' ? String(i.uid) : '')));
  const startGroup = common(items.map((i) => i.group ?? (typeof i.gid === 'number' ? String(i.gid) : '')));
  const [owner, setOwner] = useState(startOwner ?? '');
  const [group, setGroup] = useState(startGroup ?? '');
  const [busy, setBusy] = useState(false);
  const hasDir = items.some((i) => i.isDir);

  // A fresh start each time it opens (another selection).
  useEffect(() => {
    if (!open) return;
    setBits(startBits);
    setSpecial(null);
    setOctal(octalOf(startBits, startSpecial));
    setRecursive(false);
    setFileOctal('644');
    setDirOctal('755');
    setOwner(startOwner ?? '');
    setGroup(startGroup ?? '');
    // eslint-disable-next-line react-hooks/exhaustive-deps -- reset on open / new items only
  }, [open, items]);

  useEffect(() => {
    if (!open || !caps.owners || !api?.sftp.owners) return;
    let live = true;
    api.sftp.owners(tab).then((o) => live && setOwners(o)).catch(() => live && setOwners(null));
    return () => {
      live = false;
    };
  }, [open, caps.owners, api, tab]);

  const setBit = (i: number, v: boolean) => {
    const next = bits.slice();
    next[i] = v;
    setBits(next);
    setOctal(octalOf(next, special ?? startSpecial));
  };
  const setFromOctal = (text: string) => {
    setOctal(text);
    const m = parseOctal(text);
    if (m === null) return;
    setBits(modeToBits(m));
    setSpecial(text.trim().length === 4 ? m & 0o7000 : null);
  };

  const canChown = !!owners?.root && caps.chmod;
  const bitsChanged = bits.some((b, i) => b !== startBits[i]) || (special !== null && special !== startSpecial);
  const ownerId = canChown && owner.trim() !== (startOwner ?? '') ? resolveId(owner, owners?.users ?? []) : null;
  const groupId = canChown && group.trim() !== (startGroup ?? '') ? resolveId(group, owners?.groups ?? []) : null;
  const ownerBad = canChown && owner.trim() !== (startOwner ?? '') && owner.trim() !== '' && ownerId === null;
  const groupBad = canChown && group.trim() !== (startGroup ?? '') && group.trim() !== '' && groupId === null;
  const fileMode = parseOctal(fileOctal);
  const dirMode = parseOctal(dirOctal);
  const innerBad = recursive && (fileMode === null || dirMode === null);
  const octalBad = octal.trim() !== '' && parseOctal(octal) === null;
  const nothing = !bitsChanged && !recursive && ownerId === null && groupId === null;

  const apply = async () => {
    if (!api?.sftp.chmod || nothing) return onClose();
    setBusy(true);
    const extra = {
      ...(recursive ? { recursive: true, fileMode: fileMode ?? undefined, dirMode: dirMode ?? undefined } : {}),
      ...(ownerId !== null ? { uid: ownerId } : {}),
      ...(groupId !== null ? { gid: groupId } : {}),
    };
    const calls = bitsChanged
      ? chmodGroups(items, bits, special).map((g) => ({ paths: g.paths, change: { mode: g.mode, ...extra } }))
      : [{ paths: items.map((i) => i.path), change: extra }];
    const total: SftpBatchResult = { changed: 0, skipped: 0, failed: [], failedCount: 0, truncated: false };
    try {
      for (const c of calls) {
        const r = await api.sftp.chmod(tab, c.paths, c.change);
        total.changed += r.changed;
        total.skipped += r.skipped;
        total.failedCount += r.failedCount;
        total.failed.push(...r.failed);
        total.truncated ||= r.truncated;
      }
      if (total.failedCount > 0) toast.error(t('ssh.perm.failed', { count: total.failedCount, error: total.failed[0]?.error ?? '' }), { reported: false });
      else toast.success(t('ssh.perm.done', { count: total.changed }));
      onDone();
      onClose();
    } catch (e) {
      toast.error(errText(e), { reported: false });
    } finally {
      setBusy(false);
    }
  };

  const rows = [t('ssh.perm.owner'), t('ssh.perm.group'), t('ssh.perm.others')];
  const cols = [t('ssh.perm.read'), t('ssh.perm.write'), t('ssh.perm.execute')];
  const preview = bits.some((b) => b === null) ? '' : permString(applyBits(0, bits, 0));
  const title = items.length === 1 ? items[0].name : t('ssh.sel.count', { count: items.length });
  const currentOctal = parseOctal(octal);

  return (
    <Modal open={open} onClose={onClose} title={t('ssh.perm.title')} className="max-w-md">
      <form
        className="ssh-perm flex flex-col gap-4"
        onSubmit={(e) => {
          e.preventDefault();
          void apply();
        }}
      >
        <p className="m-0 -mt-1 truncate text-sm text-text-secondary" dir="auto" title={items.map((i) => i.path).join('\n')}>
          {title}
        </p>
        <div className="ssh-perm-grid" role="group" aria-label={t('ssh.perm.title')}>
          <span />
          {cols.map((c) => (
            <span key={c} className="ssh-perm-col">
              {c}
            </span>
          ))}
          {rows.map((r, ri) => (
            <div key={r} className="contents">
              <span className="ssh-perm-row">{r}</span>
              {cols.map((c, ci) => (
                <label key={c} className="ssh-perm-cell">
                  <TriBox value={bits[ri * 3 + ci]} label={`${r} ${c}`} onChange={(v) => setBit(ri * 3 + ci, v)} />
                </label>
              ))}
            </div>
          ))}
        </div>
        <div className="flex flex-wrap items-center gap-3">
          <label className="flex items-center gap-2 text-sm text-text-secondary" htmlFor={`${ids}-oct`}>
            {t('ssh.perm.numeric')}
          </label>
          <Input
            id={`${ids}-oct`}
            dir="ltr"
            inputMode="numeric"
            controlSize="sm"
            className={cn('w-20 font-mono tabular-nums', octalBad && 'border-danger')}
            value={octal}
            placeholder={t('ssh.perm.mixed')}
            maxLength={4}
            onChange={(e) => setFromOctal(e.target.value.replace(/[^0-7]/g, ''))}
            aria-invalid={octalBad || undefined}
          />
          <code className="ssh-perm-sym" dir="ltr">
            {preview || '·········'}
          </code>
        </div>
        <div className="flex flex-wrap gap-1.5" role="group" aria-label={t('ssh.perm.presets')}>
          {PERM_PRESETS.map((m) => (
            <button key={m} type="button" className={cn('ssh-chip', currentOctal === m && 'on')} aria-pressed={currentOctal === m} onClick={() => setFromOctal(formatOctal(m))} title={permString(m)}>
              {formatOctal(m)}
            </button>
          ))}
        </div>
        <div className="grid grid-cols-2 gap-3">
          <label className="flex flex-col gap-1.5 text-sm">
            <span className="text-text-secondary">{t('ssh.perm.ownerName')}</span>
            <Combobox dir="ltr" controlSize="sm" value={owner} placeholder={startOwner === null ? t('ssh.perm.mixed') : ''} disabled={!canChown} options={ownerOptions(owners?.users)} onChange={setOwner} aria-invalid={ownerBad || undefined} className={cn(ownerBad && 'border-danger')} spellCheck={false} />
          </label>
          <label className="flex flex-col gap-1.5 text-sm">
            <span className="text-text-secondary">{t('ssh.perm.groupName')}</span>
            <Combobox dir="ltr" controlSize="sm" value={group} placeholder={startGroup === null ? t('ssh.perm.mixed') : ''} disabled={!canChown} options={ownerOptions(owners?.groups)} onChange={setGroup} aria-invalid={groupBad || undefined} className={cn(groupBad && 'border-danger')} spellCheck={false} />
          </label>
        </div>
        {!canChown && <p className="m-0 -mt-2 text-xs text-text-muted">{t('ssh.perm.ownerRootOnly')}</p>}
        {(ownerBad || groupBad) && <p className="m-0 -mt-2 text-xs text-danger">{t('ssh.perm.unknownOwner')}</p>}
        {hasDir && (
          <div className="ssh-perm-rec flex flex-col gap-2.5">
            <label className="flex items-center gap-2.5 text-sm">
              <Checkbox checked={recursive} onChange={(e) => setRecursive(e.target.checked)} />
              <span>{t('ssh.perm.recursive')}</span>
            </label>
            {recursive && (
              <div className="flex flex-wrap items-center gap-3 ps-7">
                <label className="flex items-center gap-2 text-sm text-text-secondary">
                  {t('ssh.perm.files')}
                  <Input dir="ltr" controlSize="sm" className={cn('w-16 font-mono tabular-nums', fileMode === null && 'border-danger')} value={fileOctal} maxLength={4} onChange={(e) => setFileOctal(e.target.value.replace(/[^0-7]/g, ''))} />
                </label>
                <label className="flex items-center gap-2 text-sm text-text-secondary">
                  {t('ssh.perm.folders')}
                  <Input dir="ltr" controlSize="sm" className={cn('w-16 font-mono tabular-nums', dirMode === null && 'border-danger')} value={dirOctal} maxLength={4} onChange={(e) => setDirOctal(e.target.value.replace(/[^0-7]/g, ''))} />
                </label>
                <button
                  type="button"
                  className={cn('ssh-chip', fileOctal === '644' && dirOctal === '755' && 'on')}
                  onClick={() => {
                    setFileOctal('644');
                    setDirOctal('755');
                  }}
                >
                  644 / 755
                </button>
              </div>
            )}
            {recursive && <p className="m-0 text-xs text-text-muted">{t('ssh.perm.recursiveHint')}</p>}
          </div>
        )}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" onClick={onClose}>
            {t('ssh.cancel')}
          </Button>
          <Button type="submit" variant="primary" busy={busy} disabled={busy || octalBad || innerBad || ownerBad || groupBad}>
            {t('ssh.perm.apply')}
          </Button>
        </div>
      </form>
    </Modal>
  );
}
