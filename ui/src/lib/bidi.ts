/**
 * File names, paths and database names inside a translated sentence. In right-to-left text a name
 * that starts or ends with a neutral character is reordered (".env" reads "env."), so there it is
 * wrapped in a left-to-right isolate. For plain strings (toasts, aria labels); JSX uses
 * `<bdi dir="ltr">`. Left-to-right text gets the name as it is, so copying it gives a clean one.
 */
const rtl = (): boolean => typeof document !== 'undefined' && document.documentElement.dir === 'rtl';

export const ltr = (text: string): string => (rtl() ? `\u2066${text}\u2069` : text);

/**
 * The same for a date in the system's format, which can itself be Arabic: it is isolated in its own
 * direction. JSX uses `<bdi>`.
 */
export const isolate = (text: string): string => (rtl() ? `\u2068${text}\u2069` : text);

/**
 * The same for the names written inside the translations themselves: an i18next post-processor
 * (i18n.tsx), so no translator has to think of it.
 */
const NAMES = new RegExp(
  [
    /(?<![\w/\\*.\u2066-])(?:\*\.|\.)[a-z][\w-]*(?:[./][\w-]+)*/, // .env, *.test, .idea/x.xml
    /\bhttps?:\/\/[!-;=-~]*?(?=[.,:;)"']*(?:[^!-;=-~]|$))/, // https://, http://127.0.0.1/
    /\b[\w-]+\/(?=[\s.,:)،؛]|$)/, // vendor/
    /\b\w+\(\)(?:\/\w+\(\))*/, // dump()/dd()
    /\?[A-Z_]+=\w+/, // ?XDEBUG_TRIGGER=1
    /(?<![\w/\\.>\u2066-]|\w )(?:_[a-z]+\b|@[a-z][\w-]*\/[\w-]+|--[a-z][\w-]*(?:[ =][\w.,/-]*\w)*)/, // _id, @nestjs/schedule, --bun run
  ]
    .map((r) => r.source)
    .join('|'),
  'gi',
);
export const isolateDotNames = (text: string): string => (rtl() ? text.replace(NAMES, (name) => ltr(name)) : text);

export const ltrList = (names: readonly string[]): string => names.map(ltr).join(', ');
