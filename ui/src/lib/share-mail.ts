/**
 * The list of email addresses a share lets in (Site → Share online). Kept out of the dialog so it
 * can be tested without a DOM.
 */
import type { TFunction } from 'i18next';
import { prettifyError } from './pretty-error';

/** The engine's limit (share_tunnel.rs MAIL_MAX). */
export const MAIL_MAX = 50;

const NAME = /^(?:\*|[a-z0-9!#$%&'+/=?^_`{|}~-]+(?:\.[a-z0-9!#$%&'+/=?^_`{|}~-]+)*)$/;
const LABEL = /^(?!-)[a-z0-9-]{1,63}(?<!-)$/;

/** `a@b.co` or `*@b.co`, in lower case: the same rule as the engine's (share_tunnel.rs is_mail). */
export function isMail(text: string): boolean {
  const at = text.indexOf('@');
  const labels = text.slice(at + 1).split('.');
  return at > 0 && text.length <= 254 && NAME.test(text.slice(0, at)) && labels.length > 1 && labels.every((l) => LABEL.test(l));
}

/** What was typed, one address per line; a pasted list with commas or spaces counts too. */
export function parseMail(text: string): { list: string[]; bad: string | null } {
  const typed = text.split(/[\s,;]+/).filter(Boolean);
  return {
    list: [...new Set(typed.map((m) => m.toLowerCase()))],
    bad: typed.find((m) => !isMail(m.toLowerCase())) ?? null,
  };
}

/** The engine's own words about the list, in the app's language; null for any other failure. */
function mailError(message: string, t: TFunction): string | null {
  const K = 'siteDetail.share.mail';
  const client = /The email list needs a newer tunnel client\. EnvKit could not download it: ([\s\S]+)\. Nothing was shared\.$/.exec(message);
  if (client) return t(`${K}.needsClient`, { error: client[1] });
  if (/The tunnel client didn't take the email list/.test(message)) return t(`${K}.ignored`);
  const bad = /This is not an email address: ([\s\S]*)$/.exec(message);
  if (bad) return t(`${K}.bad`, { value: bad[1] });
  if (/The list takes up to \d+ email addresses\./.test(message)) return t(`${K}.tooMany`, { max: MAIL_MAX });
  if (/The email list works with a Cloudflare quick tunnel\./.test(message)) return t(`${K}.quickOnly`);
  return null;
}

/** A failed or ended share, for people. */
export function shareError(err: unknown, t: TFunction): string {
  const message = err instanceof Error ? err.message : String(err ?? '');
  // prettifyError also notes what was reported already, so it always runs.
  const text = prettifyError(err);
  return mailError(message.trim(), t) ?? text;
}
