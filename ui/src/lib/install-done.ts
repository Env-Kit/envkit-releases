import i18n from 'i18next';
import { serviceDisplay } from '@/lib/mysql-engine';

/** envkitd's last step of an install that left the default version alone (engine.rs, beside_step). */
const BESIDE = /^Installed beside (\S+), which stays the default$/;

/** What the window says when an install has finished. */
export function installDoneText(p: { serviceId: string; version?: string; message: string }, serviceName?: string): string {
  const { name } = serviceDisplay(p.serviceId, serviceName ?? p.serviceId, '', p.version);
  const active = BESIDE.exec(p.message)?.[1];
  if (active && p.version) {
    return i18n.t(p.serviceId === 'php' ? 'serviceDetail.phpInstalledBeside' : 'serviceDetail.installedBeside', {
      version: `${name} ${p.version}`,
      active: `${name} ${active}`,
    });
  }
  return i18n.t('serviceDetail.installDone', { name: p.serviceId === 'mysql' && p.version ? `${name} ${p.version}` : name });
}
