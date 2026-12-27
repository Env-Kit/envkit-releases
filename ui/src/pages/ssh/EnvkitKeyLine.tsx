/** The public half of EnvKit's own SSH key, to add on a server: without it "EnvKit key" can't sign in anywhere. */
import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { CopyButton } from '@/components/ui/CopyButton';
import { NewDot } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { useSeenFeature } from '@/lib/seen-feature';

export function EnvkitKeyLine() {
  const { t } = useTranslation();
  // Copying EnvKit's public key is new.
  const feature = useSeenFeature('feat-ssh-public-key');
  const [line, setLine] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    // An older envkitd has no such call: then there is nothing to show.
    envkit.ssh
      ?.publicKey?.()
      .then((r) => live && setLine(r.publicKey || null))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, []);
  if (!line) return null;
  return (
    <div className="flex flex-col gap-1.5">
      <span className="flex items-center gap-1.5 text-xs text-text-muted">
        {t('ssh.envkitKey.hint')}
        {!feature.seen && <NewDot title={t('nav.newFeature')} />}
      </span>
      <div className="flex items-start gap-2" onClick={feature.markSeen}>
        <code dir="ltr" className="block max-h-20 min-w-0 flex-1 overflow-auto rounded bg-background/60 px-2 py-1.5 font-mono text-xs [overflow-wrap:anywhere]">
          {line}
        </code>
        <CopyButton value={line} label={t('ssh.envkitKey.copy')} toast={t('ssh.envkitKey.copied')} failToast={t('ssh.envkitKey.copyFailed')} />
      </div>
    </div>
  );
}
