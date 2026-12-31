import { useEffect, useState, type FormEvent } from 'react';
import { useTranslation } from 'react-i18next';
import type { PhpCommands as Commands } from '@shared/ipc';
import { Icon } from '@/components/Icon';
import { Dropdown } from '@/components/ui/Dropdown';
import { Button, Hint, IconButton, Input, NewDot } from '@/components/ui/primitives';
import { ltr } from '@/lib/bidi';
import { envkit } from '@/lib/envkit';
import { prettifyError } from '@/lib/pretty-error';
import { useSeenFeature } from '@/lib/seen-feature';
import { useToast } from '@/lib/toast';

/**
 * Services → PHP → Versions: the user's own commands (`php-legacy`), each running one installed
 * version. The engine checks the names; its answer is shown under the form.
 */
export function PhpCommands({ versions }: { versions: string[] }) {
  const { t } = useTranslation();
  const toast = useToast();
  const feature = useSeenFeature('feat-php-commands');
  const [state, setState] = useState<Commands | null>(null);
  const [name, setName] = useState('');
  const [picked, setPicked] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [tries, setTries] = useState(0);
  const version = versions.includes(picked) ? picked : (versions[0] ?? '');
  const installed = versions.join(' ');

  // Again when a version comes or goes: a command may have lost its own.
  useEffect(() => {
    let gone = false;
    envkit.php.commands().then(
      (s) => {
        if (gone) return;
        setState(s);
        setLoadError(null);
      },
      (e) => !gone && setLoadError(prettifyError(e)),
    );
    return () => {
      gone = true;
    };
  }, [installed, tries]);

  // Without a PHP there is nothing to add, only saved commands to look at or remove.
  if (state ? !state.supported || (versions.length === 0 && state.commands.length === 0) : !loadError) return null;

  const change = async (key: string, run: () => Promise<Commands>, done: string) => {
    if (busy !== null) return false;
    setBusy(key);
    setError(null);
    try {
      setState(await run());
      toast.success(done);
      return true;
    } catch (e) {
      if (key === 'add') setError(prettifyError(e));
      else toast.error(prettifyError(e));
      return false;
    } finally {
      setBusy(null);
    }
  };

  const add = async (e: FormEvent) => {
    e.preventDefault();
    feature.markSeen();
    const wanted = name.trim();
    if (await change('add', () => envkit.php.addCommand(wanted, version), t('serviceDetail.phpCommands.added', { name: ltr(wanted), version }))) setName('');
  };

  return (
    <section className="mt-2 flex flex-col gap-3" aria-labelledby="php-commands-title">
      <div className="flex flex-col gap-1">
        <h3 id="php-commands-title" className="flex items-center gap-1.5 text-sm font-semibold text-foreground">
          {t('serviceDetail.phpCommands.title')}
          {!feature.seen && <NewDot title={t('nav.newFeature')} />}
        </h3>
        <Hint className="text-xs">{t('serviceDetail.phpCommands.hint')}</Hint>
      </div>
      {loadError && (
        <div role="alert" className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
          <p className="min-w-0 break-words text-xs text-danger">{loadError}</p>
          <Button size="sm" variant="outline" onClick={() => setTries((n) => n + 1)}>
            {t('common.retry')}
          </Button>
        </div>
      )}
      {state && state.commands.length > 0 && (
        <ul className="flex flex-col divide-y divide-border">
          {state.commands.map((c) => (
            <li key={c.name} className="flex flex-col gap-1.5 py-2">
              <div className="flex items-center gap-3">
                <span className="min-w-0 flex-1 truncate font-mono text-sm text-foreground" title={c.name}>
                  <bdi dir="ltr">{c.name}</bdi>
                </span>
                <Dropdown
                  className="w-52 max-w-[50%]"
                  controlSize="sm"
                  ariaLabel={t('serviceDetail.phpCommands.versionOf', { name: ltr(c.name) })}
                  value={c.version}
                  disabled={busy !== null}
                  options={[
                    ...(versions.includes(c.version) ? [] : [{ value: c.version, label: `PHP ${c.version} · ${t('serviceDetail.suffixMissing')}`, disabled: true }]),
                    ...versions.map((v) => ({ value: v, label: `PHP ${v}` })),
                  ]}
                  onChange={(v) => void change(`row:${c.name}`, () => envkit.php.setCommand(c.name, v), t('serviceDetail.phpCommands.added', { name: ltr(c.name), version: v }))}
                />
                <IconButton
                  size="sm"
                  tone="danger"
                  label={t('serviceDetail.phpCommands.remove', { name: ltr(c.name) })}
                  busy={busy === `row:${c.name}`}
                  disabled={busy !== null && busy !== `row:${c.name}`}
                  onClick={() => void change(`row:${c.name}`, () => envkit.php.removeCommand(c.name), t('serviceDetail.phpCommands.removed', { name: ltr(c.name) }))}
                >
                  <Icon name="trash" size={14} />
                </IconButton>
              </div>
              {!c.installed && <Hint className="text-xs text-warning">{t('serviceDetail.phpCommands.missing', { name: ltr(c.name), version: c.version })}</Hint>}
              {c.foreign && <Hint className="break-words text-xs text-warning">{t('serviceDetail.phpCommands.foreign', { path: ltr(c.foreign) })}</Hint>}
            </li>
          ))}
        </ul>
      )}
      {state && versions.length > 0 && <form className="flex flex-col gap-1.5" onSubmit={(e) => void add(e)}>
        <div className="flex flex-wrap items-center gap-2">
          <Input
            className="min-w-40 flex-1 font-mono"
            controlSize="sm"
            dir="ltr"
            value={name}
            onChange={(e) => {
              setName(e.target.value);
              setError(null);
            }}
            placeholder="php-legacy"
            aria-label={t('serviceDetail.phpCommands.name')}
            aria-invalid={error ? true : undefined}
            aria-describedby={error ? 'php-commands-error' : undefined}
            maxLength={32}
            autoComplete="off"
            autoCapitalize="off"
            spellCheck={false}
          />
          <Dropdown
            className="w-52"
            controlSize="sm"
            ariaLabel={t('serviceDetail.phpCommands.version')}
            value={version}
            options={versions.map((v) => ({ value: v, label: `PHP ${v}` }))}
            onChange={setPicked}
          />
          <Button type="submit" size="sm" variant="outline" busy={busy === 'add'} disabled={!name.trim() || (busy !== null && busy !== 'add')}>
            {t('serviceDetail.phpCommands.add')}
          </Button>
        </div>
        {error && (
          <p id="php-commands-error" role="alert" className="text-xs text-danger">
            {error}
          </p>
        )}
      </form>}
      {state && !state.onPath && <Hint className="text-xs">{t('serviceDetail.phpCommands.notOnPath')}</Hint>}
    </section>
  );
}
