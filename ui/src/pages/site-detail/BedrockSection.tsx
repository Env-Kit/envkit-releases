import { useState } from 'react';
import { useTranslation } from 'react-i18next';

import type { BedrockPrepareResult } from '@shared/bedrock';
import { Button, Hint, Section, Spinner } from '@/components/ui/primitives';
import { Icon } from '@/components/Icon';
import { useAction } from '@/lib/action';
import { envkit } from '@/lib/envkit';
import { siteAuthority } from '@/lib/site-url';
import { useStore } from '@/lib/store';
import { useToast } from '@/lib/toast';

/**
 * Explicit "Prepare Bedrock" for a Roots Bedrock site: writes .env when it is
 * missing (database, WP_ENV, WP_HOME/WP_SITEURL, salts) and creates the
 * database. An existing .env is never edited — the lines to set are shown here.
 */
export function BedrockSection({
  name,
  hostname,
  onPrepared,
}: {
  name: string;
  hostname: string;
  onPrepared: () => void;
}) {
  const { t } = useTranslation();
  const toast = useToast();
  const { config } = useStore();
  const { runAction } = useAction();
  const [busy, setBusy] = useState(false);
  const [result, setResult] = useState<BedrockPrepareResult | null>(null);

  const prepare = () =>
    runAction({
      key: `bedrock-prepare-${name}`,
      label: t('siteDetail.env.brPrepare'),
      successToast: false,
      run: async () => {
        setBusy(true);
        try {
          const res = await envkit.sitesActions.prepareBedrock(name);
          setResult(res);
          if (!res.dbCreated) {
            toast.error(t('siteDetail.env.brDbFailed', { error: res.dbError ?? '' }), { reported: false });
          } else if (res.envCreated) {
            toast.success(t('siteDetail.env.brPrepared', { db: res.dbName }));
          } else {
            toast.success(t('siteDetail.env.brKept', { db: res.dbName }));
          }
          onPrepared();
        } finally {
          setBusy(false);
        }
      },
    });

  return (
    <Section
      title={t('siteDetail.env.brTitle')}
      actions={
        <Button variant="primary" size="sm" disabled={busy} onClick={() => void prepare()}>
          {busy ? <Spinner /> : <Icon name="check" size={14} />}
          <span>{t('siteDetail.env.brPrepare')}</span>
        </Button>
      }
    >
      <Hint>{t('siteDetail.env.brBody', { url: `https://${siteAuthority(hostname, config)}` })}</Hint>
      {result && !result.envCreated && (
        <div className="mt-3 flex flex-col gap-2">
          <p className="text-sm text-foreground">
            {result.suggestions.length ? t('siteDetail.env.brSuggest') : t('siteDetail.env.brMatches')}
          </p>
          {result.suggestions.length > 0 && (
            <pre
              dir="ltr"
              className="max-h-56 select-text overflow-auto rounded-lg border border-border bg-background/60 p-3 font-mono text-xs text-text-secondary"
            >
              {result.suggestions.map((s) => s.line).join('\n')}
            </pre>
          )}
        </div>
      )}
    </Section>
  );
}
