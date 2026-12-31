import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import type { SitePhpFile } from '@shared/ipc';
import { Button, Hint } from '@/components/ui/primitives';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { phpFileDiffers } from '@/lib/site-php';

/**
 * Under a site's PHP version: the project's `.php-version` asks for another one, with a button
 * when that one is installed. The site changes only on that click. The file is read when the page
 * opens, when the site's PHP or folder changes, and when the user comes back to the window.
 */
export function PhpFileHint({ name, root, runs, onUsed }: { name: string; root: string; runs: string | undefined; onUsed: () => Promise<void> }) {
  const { t } = useTranslation();
  const { runAction, isBusy } = useAction();
  const [file, setFile] = useState<SitePhpFile | null>(null);

  useEffect(() => {
    let gone = false;
    setFile(null); // what another folder's file said
    const read = () =>
      envkit.sitesActions.phpFile(name).then(
        (f) => !gone && setFile(f),
        () => !gone && setFile(null),
      );
    void read();
    window.addEventListener('focus', read);
    return () => {
      gone = true;
      window.removeEventListener('focus', read);
    };
  }, [name, root, runs]);

  const said = phpFileDiffers(file, t);
  if (!said) return null;
  const version = file?.version;
  const key = `site-php-file-${name}`;
  return (
    <div className="flex flex-wrap items-center gap-x-3 gap-y-1.5">
      <Hint className="min-w-0 text-warning">{said}</Hint>
      {version && (
        <Button
          size="sm"
          variant="outline"
          busy={isBusy(key)}
          onClick={() =>
            void runAction({
              key,
              label: t('siteDetail.setPhpVersion'),
              successMessage: t('siteDetail.phpVersionUpdated'),
              run: async () => {
                await envkit.sitesActions.setPhpVersion(name, version);
                await onUsed();
              },
            })
          }
        >
          {t('siteDetail.phpFile.use', { version })}
        </Button>
      )}
    </div>
  );
}
