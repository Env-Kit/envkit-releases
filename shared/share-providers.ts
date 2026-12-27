/**
 * The public-sharing providers a site can be shared through, and what each one
 * can and cannot do. Shared by the engine (validation, supervision policy), the
 * MCP tools and the renderer (the provider picker), so the three never disagree
 * about, say, which provider takes a password.
 *
 * Adding a provider (ngrok was asked for in #100) means: a new id here, its
 * traits, a tunnel spec in engine/share/ (see quick-tunnel.ts for the shape of an
 * ephemeral one), a logo + strings in the picker, and the cases the compiler then
 * asks for in the exhaustive switches on ShareProvider.
 *
 * NOT used by the broker: it only ever sees EnvKit Share.
 */
import { SHARE_DOMAIN } from './share-subdomain';
import { shareAuthRequestFromArgs, type ShareAuthRequest } from './share-auth';

export type ShareProvider = 'envkit' | 'cloudflare' | 'own-domain';

/** Picker order. EnvKit Share first: it is the recommended one. */
export const SHARE_PROVIDERS: readonly ShareProvider[] = ['envkit', 'cloudflare', 'own-domain'];

export const DEFAULT_SHARE_PROVIDER: ShareProvider = 'envkit';

/** The apex Cloudflare hands quick tunnels out under (`<random>.trycloudflare.com`). */
export const QUICK_TUNNEL_DOMAIN = 'trycloudflare.com';

export interface ShareProviderTraits {
  /** The same public URL every time the site is shared (a name the user keeps). */
  stableUrl: boolean;
  /** The share URL can be put behind a username + password. */
  supportsPassword: boolean;
  /** Cloudflare lets in only the email addresses of a list (ShareStartRequest.allowedMail). */
  supportsEmailList: boolean;
  /** The user picks the subdomain. */
  customSubdomain: boolean;
  /** An example of the public host, for the picker. */
  exampleHost: string;
  /** How long a share runs unless asked otherwise, in hours. 0: until it is stopped. */
  defaultDurationHours: number;
  /** A share can run with no end. EnvKit Share can't: the broker's lease ends at 24 hours. */
  runsUntilStopped: boolean;
}

export const SHARE_PROVIDER_TRAITS: Record<ShareProvider, ShareProviderTraits> = {
  envkit: {
    stableUrl: true,
    supportsPassword: true,
    supportsEmailList: false,
    customSubdomain: true,
    exampleHost: `yourname.${SHARE_DOMAIN}`,
    defaultDurationHours: 24,
    runsUntilStopped: false,
  },
  cloudflare: {
    // A quick tunnel mints a new random hostname on every start — there is no
    // account to hold a name, which is also why there is no password in v1: the
    // basic-auth block is rendered for the envkit.net host only.
    stableUrl: false,
    supportsPassword: false,
    supportsEmailList: true,
    customSubdomain: false,
    exampleHost: `random-words.${QUICK_TUNNEL_DOMAIN}`,
    defaultDurationHours: 0,
    runsUntilStopped: true,
  },
  'own-domain': {
    // The name is typed in the provider's own step (ShareStartRequest.hostname),
    // not as an envkit.net subdomain, so customSubdomain stays false.
    stableUrl: true,
    supportsPassword: true,
    supportsEmailList: false,
    customSubdomain: false,
    exampleHost: 'demo.yourdomain.com',
    defaultDurationHours: 24,
    runsUntilStopped: true,
  },
};

/** What the user can pick from, in hours. 0: until it is stopped. */
export function shareDurationChoices(provider: ShareProvider): number[] {
  return SHARE_PROVIDER_TRAITS[provider].runsUntilStopped ? [1, 6, 24, 0] : [1, 6, 24];
}

/**
 * How long EnvKit itself has to keep time for, in ms. Null when nothing has to: the
 * share runs until stopped, or EnvKit Share's 24 hours, which its lease already ends.
 */
export function shareLifetimeMs(provider: ShareProvider, durationHours: number | undefined): number | null {
  const hours = durationHours ?? SHARE_PROVIDER_TRAITS[provider].defaultDurationHours;
  if (hours === 0 || (provider === 'envkit' && hours === 24)) return null;
  return hours * 60 * 60 * 1000;
}

export function isShareProvider(value: unknown): value is ShareProvider {
  return typeof value === 'string' && (SHARE_PROVIDERS as readonly string[]).includes(value);
}

/**
 * A provider from untrusted input (IPC, MCP). Absent → the default; anything
 * else that is not a known id is refused rather than silently falling back, so
 * an assistant asking for "ngrok" is told it isn't available instead of getting
 * an envkit.net link it did not ask for.
 */
export function parseShareProvider(value: unknown): ShareProvider {
  if (value === undefined || value === null || value === '') return DEFAULT_SHARE_PROVIDER;
  const normalized = typeof value === 'string' ? value.trim().toLowerCase() : value;
  if (isShareProvider(normalized)) return normalized;
  throw new Error(
    `Unknown share provider "${String(value)}". Use one of: ${SHARE_PROVIDERS.join(', ')}.`,
  );
}

/** What the renderer / MCP ask for when starting a share. Every field optional. */
export interface ShareStartRequest {
  /** Default `envkit`. */
  provider?: ShareProvider;
  /** EnvKit Share only: the subdomain under envkit.net. */
  subdomain?: string;
  /** Your own domain only: the full public hostname, a connected domain or one label under it. */
  hostname?: string;
  /** Hours until the share stops by itself, one of shareDurationChoices. 0: until it is stopped. */
  durationHours?: number;
  /**
   * Omitted keeps the site's stored setting; `{ enabled: false }` removes it. A
   * provider without password support refuses `enabled`.
   */
  auth?: ShareAuthRequest;
  /**
   * What visitors may open all the same: tool ids of ShareCheck, `vite`, `debug`. Omitted keeps
   * what the site has; an empty list closes everything (Rust app).
   */
  allow?: string[];
  /**
   * Cloudflare quick tunnel only: the email addresses let in (`a@b.co`, `*@b.co`). Omitted keeps the
   * saved list, empty clears it (Rust app).
   */
  allowedMail?: string[];
}

/**
 * Refuse options the chosen provider cannot honour, with a message the Share
 * panel can show as-is. A password on a quick tunnel would be claimed and not
 * enforced — the one failure mode a password option must never have.
 */
export function assertShareRequestSupported(
  provider: ShareProvider,
  request: Pick<ShareStartRequest, 'subdomain' | 'hostname' | 'auth' | 'durationHours'>,
): void {
  const traits = SHARE_PROVIDER_TRAITS[provider];
  if (request.durationHours !== undefined && !shareDurationChoices(provider).includes(request.durationHours)) {
    throw new Error(
      traits.runsUntilStopped
        ? 'A share can run for 1, 6 or 24 hours, or until it is stopped (0).'
        : 'EnvKit Share can run for 1, 6 or 24 hours. Use Your own domain or a Cloudflare quick tunnel for a share with no end.',
    );
  }
  if (!traits.supportsPassword && request.auth?.enabled) {
    throw new Error(
      "Cloudflare quick tunnels can't be password-protected. Use EnvKit Share for a password, or share without one.",
    );
  }
  if (!traits.customSubdomain && request.subdomain && request.subdomain.trim() !== '') {
    throw new Error(
      provider === 'own-domain'
        ? 'Your own domain takes a hostname, not an envkit.net subdomain.'
        : `Cloudflare quick tunnels can't use a chosen subdomain — they always get a random ${QUICK_TUNNEL_DOMAIN} address. Use EnvKit Share for a name of your own.`,
    );
  }
  if (provider !== 'own-domain' && request.hostname && request.hostname.trim() !== '') {
    throw new Error('Only Your own domain takes a hostname.');
  }
}

/**
 * The MCP `share_site` arguments as a start request, validated up front so an
 * assistant gets the provider's own refusal ("can't be password-protected")
 * rather than a half-started share.
 */
export function shareStartRequestFromArgs(args: {
  provider?: unknown;
  subdomain?: unknown;
  hostname?: unknown;
  duration_hours?: unknown;
  require_password?: unknown;
  username?: unknown;
  password?: unknown;
}): ShareStartRequest {
  const provider = parseShareProvider(args.provider);
  const subdomain =
    typeof args.subdomain === 'string' && args.subdomain.trim() !== '' ? args.subdomain : undefined;
  const hostname = typeof args.hostname === 'string' && args.hostname.trim() !== '' ? args.hostname : undefined;
  if (hostname && provider !== 'own-domain') {
    throw new Error('hostname is only for provider "own-domain". Use subdomain for EnvKit Share.');
  }
  const durationHours = args.duration_hours === undefined || args.duration_hours === null ? undefined : Number(args.duration_hours);
  const request: ShareStartRequest = { provider, subdomain, hostname, durationHours, auth: shareAuthRequestFromArgs(args) };
  assertShareRequestSupported(provider, request);
  return request;
}
