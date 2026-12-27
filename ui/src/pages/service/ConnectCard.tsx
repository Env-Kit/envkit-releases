import { useEffect, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { Icon } from '@/components/Icon';
import { Button, IconButton } from '@/components/ui/primitives';
import { mailpitPorts } from '@/lib/mailpit-ports';
import { useStore } from '@/lib/store';
import { envkit } from '@/lib/envkit';
import { useToast } from '@/lib/toast';
import { copyText } from '@/lib/clipboard';

type Extras = Awaited<ReturnType<typeof envkit.services.pageExtras>>;

/** Services that get a "how do I connect to this" card. */
export const CONNECT_SERVICES = new Set(['mysql', 'postgres', 'mongodb', 'redis', 'mailpit']);

// The last answer, shown while the card reads again (on mount and after a save).
let extrasCache: Extras['connections'] | null = null;

export interface ConnectField {
  label: string;
  value: string;
  secret?: boolean;
}

function CopyField({ field }: { field: ConnectField }) {
  const { t } = useTranslation();
  const toast = useToast();
  const [shown, setShown] = useState(!field.secret);
  const empty = field.value === '';
  const copy = async () => {
    if (await copyText(field.value)) {
      toast.success(t('serviceDetail.connect.copiedField', { field: field.label }));
    } else {
      toast.error(t('dbEnv.copyFailed'), { reported: false });
    }
  };
  return (
    <div className="flex min-w-0 flex-col gap-1 rounded-lg bg-background/50 px-3 py-2 ring-1 ring-inset ring-border">
      <span className="text-xs text-text-muted">{field.label}</span>
      <div className="flex min-w-0 items-center gap-1">
        <span dir="ltr" className="min-w-0 flex-1 truncate font-mono text-sm text-foreground select-text">
          {empty ? <span className="text-text-muted">{t('dbEnv.none')}</span> : shown ? field.value : '••••••••'}
        </span>
        {field.secret && !empty && (
          <IconButton size="sm" className="size-7" label={shown ? t('serviceDetail.connect.hide') : t('serviceDetail.connect.show')} onClick={() => setShown((v) => !v)}>
            <Icon name={shown ? 'eyeOff' : 'eye'} size={13} />
          </IconButton>
        )}
        {!empty && (
          <IconButton size="sm" className="size-7" label={t('serviceDetail.connect.copy', { field: field.label })} onClick={() => void copy()}>
            <Icon name="copy" size={13} />
          </IconButton>
        )}
      </div>
    </div>
  );
}

/**
 * How an app connects to this service: host, port, credentials as copyable
 * fields, plus the same values as .env lines. Values come from the engine's
 * connection summary (the one the Services page credentials block uses).
 */
export function ConnectCard({ id }: { id: string }) {
  const { t } = useTranslation();
  const { config } = useStore();
  const mail = mailpitPorts(config);
  const [conn, setConn] = useState<Extras['connections'] | null>(extrasCache);

  useEffect(() => {
    if (id === 'mailpit') return;
    let alive = true;
    void envkit.services
      .pageExtras()
      .then((x) => {
        extrasCache = x.connections;
        if (alive) setConn(x.connections);
      })
      .catch(() => undefined);
    return () => {
      alive = false;
    };
    // The store hands out a new `config` on each full refresh, which every save (the service's own
    // settings, a port move, Settings → Ports) ends with: the old port stayed here until reopened.
  }, [id, config]);

  let fields: ConnectField[] = [];
  let env = '';
  if (id === 'mailpit') {
    fields = [
      { label: t('serviceDetail.connect.smtpHost'), value: '127.0.0.1' },
      { label: t('serviceDetail.connect.smtpPort'), value: String(mail.smtp) },
      { label: t('serviceDetail.connect.inbox'), value: `http://127.0.0.1:${mail.ui}` },
    ];
    env = `MAIL_MAILER=smtp\nMAIL_HOST=127.0.0.1\nMAIL_PORT=${mail.smtp}\nMAIL_USERNAME=null\nMAIL_PASSWORD=null\nMAIL_ENCRYPTION=null`;
  } else if (id === 'mysql' && conn?.mysql) {
    const c = conn.mysql;
    fields = [
      { label: t('dbEnv.host'), value: c.host },
      { label: t('serviceDetail.connect.port'), value: String(c.port) },
      { label: t('dbEnv.user'), value: c.username },
      { label: t('dbEnv.pass'), value: c.password, secret: true },
    ];
    env = `DB_CONNECTION=mysql\nDB_HOST=${c.host}\nDB_PORT=${c.port}\nDB_USERNAME=${c.username}\nDB_PASSWORD=${c.password}`;
  } else if (id === 'postgres' && conn?.postgres) {
    const c = conn.postgres;
    fields = [
      { label: t('dbEnv.host'), value: c.host },
      { label: t('serviceDetail.connect.port'), value: String(c.port) },
      { label: t('dbEnv.user'), value: c.username },
      { label: t('dbEnv.pass'), value: c.password, secret: true },
    ];
    env = `DB_CONNECTION=pgsql\nDB_HOST=${c.host}\nDB_PORT=${c.port}\nDB_USERNAME=${c.username}\nDB_PASSWORD=${c.password}`;
  } else if (id === 'mongodb' && conn?.mongodb) {
    const c = conn.mongodb;
    fields = [
      { label: t('dbEnv.host'), value: c.host },
      { label: t('serviceDetail.connect.port'), value: String(c.port) },
      { label: t('serviceDetail.connect.uri'), value: c.uri },
    ];
    env = `MONGODB_URI=${c.uri}`;
  } else if (id === 'redis' && conn?.redis) {
    const c = conn.redis;
    fields = [
      { label: t('dbEnv.host'), value: c.host },
      { label: t('serviceDetail.connect.port'), value: String(c.port) },
      { label: t('dbEnv.pass'), value: c.password, secret: true },
    ];
    env = `REDIS_HOST=${c.host}\nREDIS_PORT=${c.port}\nREDIS_PASSWORD=${c.password || 'null'}`;
  }
  if (fields.length === 0) return null;
  return <ConnectSection fields={fields} env={env} />;
}

/**
 * The connection block itself: copyable fields plus a "Copy .env" button.
 * Shared with services whose settings form owns the values (Valkey, Typesense).
 */
export function ConnectSection({ fields, env }: { fields: ConnectField[]; env: string }) {
  const { t } = useTranslation();
  const toast = useToast();
  const copyEnv = async () => {
    if (await copyText(env)) {
      toast.success(t('dbEnv.copied'));
    } else {
      toast.error(t('dbEnv.copyFailed'), { reported: false });
    }
  };

  return (
    <section className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-3">
        <h3 className="text-sm font-semibold text-foreground">{t('serviceDetail.connect.title')}</h3>
        <Button size="sm" variant="ghost" onClick={() => void copyEnv()}>
          <Icon name="copy" size={14} />
          {t('dbEnv.copyEnv')}
        </Button>
      </div>
      <div className="grid gap-2 sm:grid-cols-2 xl:grid-cols-4">
        {fields.map((f) => (
          <CopyField key={f.label} field={f} />
        ))}
      </div>
    </section>
  );
}
