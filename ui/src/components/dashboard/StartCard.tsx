/**
 * The Dashboard before anything is installed (where "Skip for now" lands): the wizard's own first
 * choices, so someone who wanted to look around first still has their project one click away.
 */
import { useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Link } from 'react-router-dom';
import { Icon } from '@/components/Icon';
import { ProjectScene } from '@/components/onboarding/OnboardMotion';
import { Button } from '@/components/ui/primitives';
import { envkit } from '@/lib/envkit';
import { openOnboarding } from '@/lib/onboarding-plan';
import { cn } from '@/lib/utils';

export function StartCard() {
  const { t } = useTranslation();
  const [over, setOver] = useState(false);
  const canOpen = !!envkit.sitesActions.inspectProject;
  return (
    <section
      aria-labelledby="start-card-title"
      className={cn(
        'flex flex-wrap items-center justify-between gap-x-8 gap-y-6 rounded-2xl border p-7 transition-colors duration-200',
        over ? 'border-primary bg-primary/[0.12]' : 'border-border bg-surface',
      )}
      onDragOver={(e) => {
        e.preventDefault();
        if (canOpen) setOver(true);
      }}
      onDragLeave={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setOver(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setOver(false);
        const file = e.dataTransfer.files?.[0];
        const folder = file && envkit.dialog.pathForFile(file);
        if (folder && canOpen) openOnboarding({ project: folder });
      }}
    >
      <div className="flex min-w-0 flex-1 basis-72 flex-col items-start gap-1">
        <h2 id="start-card-title" className="text-balance text-lg font-semibold leading-6 tracking-tight text-foreground">
          {t(canOpen ? 'dashboard.start.title' : 'dashboard.health.nothingInstalled')}
        </h2>
        {canOpen && <p className="text-pretty text-sm leading-5 text-text-secondary">{t('dashboard.start.body')}</p>}
        <div className="mt-4 flex flex-wrap items-center gap-2">
          {canOpen && (
            <Button variant="primary" onClick={() => openOnboarding({ project: true })}>
              <Icon name="folder" size={16} />
              {t('ux2.onboarding.projectChoose')}
            </Button>
          )}
          <Button variant={canOpen ? 'outline' : 'primary'} onClick={() => openOnboarding()}>
            {t('dashboard.start.new')}
          </Button>
        </div>
        <div className="mt-3 flex flex-wrap items-center gap-x-4 gap-y-1">
          <button type="button" onClick={() => openOnboarding({ import: true })} className="cursor-pointer rounded text-xs text-text-secondary underline-offset-2 hover:text-foreground hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60">
            {t('dashboard.start.import')}
          </button>
          <Link to="/services" className="rounded text-xs text-text-secondary underline-offset-2 hover:text-foreground hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring/60">
            {t('dashboard.start.services')}
          </Link>
        </div>
      </div>
      <ProjectScene state="idle" tools={['php', 'nodejs', 'mysql', 'python']} />
    </section>
  );
}
