import { useId, useRef, type KeyboardEvent } from 'react';
import { useTranslation } from 'react-i18next';
import { EnvKitLogo } from '@/components/EnvKitLogo';
import { ServiceLogo } from '@/components/ServiceLogo';
import { Icon } from '@/components/Icon';
import { Button, NewDot } from '@/components/ui/primitives';
import { cn } from '@/lib/utils';
import { providerFacts, radioKeyTarget } from '@/lib/share-provider-pick';
import { useSeenFeature } from '@/lib/seen-feature';
import { SHARE_PROVIDERS, type ShareProvider } from '@shared/share-providers';

/** A provider's part of its translation keys: an id with a hyphen isn't one word in a key. */
const PROVIDER_KEY: Record<ShareProvider, string> = {
  envkit: 'envkit',
  cloudflare: 'cloudflare',
  'own-domain': 'ownDomain',
};

/** Translation key of a provider's display name. */
export function providerNameKey(provider: ShareProvider): string {
  return `siteDetail.share.provider.${PROVIDER_KEY[provider]}Name`;
}

/** The provider's mark, in a square box so both logos line up. */
export function ShareProviderLogo({ provider, size = 20 }: { provider: ShareProvider; size?: number }) {
  if (provider === 'cloudflare') return <ServiceLogo id="cloudflare" size={size} title="Cloudflare" />;
  if (provider === 'own-domain') return <Icon name="language" size={size} className="shrink-0 text-text-secondary" />;
  // The EnvKit mark is wider than tall (384×285); fit it to the box width.
  return (
    <span className="inline-flex shrink-0 items-center justify-center" style={{ width: size, height: size }}>
      <EnvKitLogo style={{ width: size, height: Math.round((size * 285) / 384) }} />
    </span>
  );
}

/**
 * Step one of the Share dialog: which provider carries the link. A WAI-ARIA
 * radio group of cards — one tab stop, arrows move and select (wrapping,
 * reading-direction aware), Enter continues. The selection is the one place
 * the brand color appears here, paired with a filled
 * radio mark so it never relies on color alone.
 */
export function ShareProviderPicker({
  value,
  onChange,
  onContinue,
}: {
  value: ShareProvider;
  onChange: (provider: ShareProvider) => void;
  onContinue: () => void;
}) {
  const { t } = useTranslation();
  const baseId = useId();
  const headingId = `${baseId}-heading`;
  const refs = useRef<(HTMLDivElement | null)[]>([]);
  const ownDomainFeature = useSeenFeature('feat-share-own-domain');

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>, index: number) => {
    if (e.key === ' ' || e.key === 'Enter') {
      e.preventDefault();
      onChange(SHARE_PROVIDERS[index]);
      if (e.key === 'Enter') onContinue();
      return;
    }
    const rtl = document.documentElement.dir === 'rtl';
    const target = radioKeyTarget(e.key, index, SHARE_PROVIDERS.length, rtl);
    if (target === null) return;
    e.preventDefault();
    onChange(SHARE_PROVIDERS[target]);
    refs.current[target]?.focus();
  };

  return (
    <div className="flex flex-col gap-5">
      <div>
        <p id={headingId} className="text-sm font-semibold text-foreground">
          {t('siteDetail.share.provider.pickTitle')}
        </p>
        <p className="mt-1 text-sm text-text-secondary">{t('siteDetail.share.provider.pickHint')}</p>
      </div>

      {/* Three equal cards side by side (the dialog widens for this step), stacked when narrow. */}
      <div role="radiogroup" aria-labelledby={headingId} data-choice-no-loss className="grid gap-3 sm:grid-cols-3">
        {SHARE_PROVIDERS.map((provider, index) => {
          const selected = value === provider;
          const descId = `${baseId}-${provider}-desc`;
          return (
            <div
              key={provider}
              ref={(el) => {
                refs.current[index] = el;
              }}
              role="radio"
              aria-checked={selected}
              aria-describedby={descId}
              tabIndex={selected ? 0 : -1}
              onClick={() => {
                onChange(provider);
                if (provider === 'own-domain') ownDomainFeature.markSeen();
              }}
              onDoubleClick={() => {
                onChange(provider);
                onContinue();
              }}
              onKeyDown={(e) => onKeyDown(e, index)}
              className={cn(
                'group relative isolate flex cursor-pointer select-none flex-col overflow-hidden rounded-xl border p-4 text-start',
                'transition-[border-color,background-color,box-shadow,transform] duration-200 ease-out motion-safe:hover:-translate-y-0.5',
                'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60',
                selected
                  ? 'border-primary/70 bg-primary/[0.06] shadow-lg shadow-primary/10 ring-1 ring-primary/30'
                  : 'border-border bg-surface/40 hover:border-text-muted/40 hover:bg-surface/70 hover:shadow-md hover:shadow-black/10',
              )}
            >
              {/* A soft wash from the top of the selected card; rounded with it (no jagged corners). */}
              <span
                aria-hidden
                className={cn(
                  'pointer-events-none absolute inset-0 -z-10 rounded-[inherit] bg-gradient-to-b from-primary/[0.10] to-transparent transition-opacity duration-200',
                  selected ? 'opacity-100' : 'opacity-0',
                )}
              />

              <div className="flex items-start justify-between gap-2">
                <span
                  className={cn(
                    'flex size-11 shrink-0 items-center justify-center rounded-xl border bg-background/70 shadow-sm transition-colors',
                    selected ? 'border-primary/40' : 'border-border',
                  )}
                >
                  <ShareProviderLogo provider={provider} size={24} />
                </span>
                {/* Radio mark: a check in a filled circle when selected (shape, not just color). */}
                <span
                  aria-hidden
                  className={cn(
                    'flex size-5 shrink-0 items-center justify-center rounded-full border-2 transition-colors',
                    selected ? 'border-primary bg-primary text-primary-foreground' : 'border-text-muted/50 bg-background/40',
                  )}
                >
                  {selected && <Icon name="check" size={12} strokeWidth={3} />}
                </span>
              </div>

              <div className="mt-3 flex flex-wrap items-center gap-x-2 gap-y-1">
                <span className="text-sm font-semibold text-foreground">{t(providerNameKey(provider))}</span>
                {provider === 'own-domain' && !ownDomainFeature.seen && <NewDot title={t('nav.newFeature')} />}
                {provider === 'envkit' && (
                  // A plain span, not a Badge: it sits inside the radio's name.
                  <span className="inline-flex items-center rounded-full border border-accent/40 bg-accent/10 px-2 py-0.5 text-2xs font-medium leading-none text-accent">
                    {t('siteDetail.share.provider.recommended')}
                  </span>
                )}
              </div>
              <p id={descId} className="mt-1 flex-1 text-sm leading-snug text-text-secondary">
                {t(`siteDetail.share.provider.${PROVIDER_KEY[provider]}Tagline`)}
              </p>

              <ul className="mt-3 flex flex-col gap-2 border-t border-border/60 pt-3">
                {providerFacts(provider).map((fact) => {
                  const good = fact.key === 'siteDetail.share.provider.factStable' || fact.key === 'siteDetail.share.provider.factPassword';
                  return (
                    <li key={fact.key ?? fact.literal} className="flex min-w-0 items-center gap-2 text-xs text-text-secondary">
                      {fact.key ? (
                        <>
                          <Icon name={fact.icon} size={13} className={cn('shrink-0', good ? 'text-success' : 'text-text-muted')} />
                          <span>{t(fact.key)}</span>
                        </>
                      ) : (
                        // A hostname is a literal: a mono chip, always LTR even in Arabic/Farsi.
                        <span
                          dir="ltr"
                          className="min-w-0 truncate rounded-md border border-border/70 bg-background/60 px-2 py-1 font-mono text-2xs text-text-secondary"
                          title={fact.literal ?? undefined}
                        >
                          {fact.literal}
                        </span>
                      )}
                    </li>
                  );
                })}
              </ul>
            </div>
          );
        })}
      </div>

      <div className="flex flex-wrap items-center justify-end gap-3 border-t border-border/60 pt-4">
        <Button variant="primary" className="min-w-36" onClick={onContinue}>
          {t('siteDetail.share.provider.continue')}
          <Icon name="chevronRight" size={14} className="rtl:rotate-180" />
        </Button>
      </div>
    </div>
  );
}

/** "Back" to the provider picker, from a provider's own step. */
export function BackToPicker({ onClick }: { onClick: () => void }) {
  const { t } = useTranslation();
  return (
    <button
      type="button"
      onClick={onClick}
      className="inline-flex items-center gap-1 self-start rounded-md text-xs font-medium text-text-secondary transition-colors hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60"
    >
      <Icon name="chevronLeft" size={14} className="rtl:rotate-180" />
      {t('siteDetail.share.provider.back')}
    </button>
  );
}
