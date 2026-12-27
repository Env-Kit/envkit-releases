/**
 * Files → S3-compatible storage: the providers the editor knows. A preset fills the endpoint,
 * region and addressing style; "Other" takes them as typed.
 */
export type S3Preset = 'aws' | 'gcs' | 'r2' | 'spaces' | 'b2' | 'wasabi' | 'minio' | 'custom';

export interface S3PresetInfo {
  id: S3Preset;
  /** A brand name, the same in every language. */
  label: string;
  /** The provider's own mark (ServiceLogo id); none: a neutral icon. */
  logo?: string;
  defaultRegion: string;
  /** Region choices offered (any other can be typed). */
  regions: string[];
  /** `bucket` in the path instead of the host name. */
  pathStyle: boolean;
  /** The endpoint for a region (and R2's account id); null: typed by hand. */
  endpoint: ((region: string, account: string) => string) | null;
  /** Needs a Cloudflare account id. */
  account?: boolean;
  /** Where its keys come from, when that isn't obvious (a locale key). */
  keysHint?: 'files.store.s3.gcsKeys';
  /** Plain HTTP on this computer (EnvKit's own MinIO / SILO). */
  local?: boolean;
}

export const S3_PRESETS: S3PresetInfo[] = [
  {
    id: 'aws',
    label: 'Amazon S3',
    logo: 'aws',
    defaultRegion: 'us-east-1',
    regions: ['us-east-1', 'us-east-2', 'us-west-1', 'us-west-2', 'ca-central-1', 'eu-west-1', 'eu-west-2', 'eu-west-3', 'eu-central-1', 'eu-north-1', 'eu-south-1', 'me-south-1', 'me-central-1', 'ap-south-1', 'ap-southeast-1', 'ap-southeast-2', 'ap-northeast-1', 'ap-northeast-2', 'sa-east-1', 'af-south-1'],
    pathStyle: false,
    endpoint: (r) => `s3.${r}.amazonaws.com`,
  },
  // Its S3-compatible XML API: HMAC keys, and any region signs (Google's own samples use `auto`).
  { id: 'gcs', label: 'Google Cloud Storage', logo: 'google-cloud', defaultRegion: 'auto', regions: ['auto'], pathStyle: true, endpoint: () => 'storage.googleapis.com', keysHint: 'files.store.s3.gcsKeys' },
  { id: 'r2', label: 'Cloudflare R2', logo: 'cloudflare', defaultRegion: 'auto', regions: ['auto'], pathStyle: true, endpoint: (_r, a) => (a ? `${a}.r2.cloudflarestorage.com` : ''), account: true },
  { id: 'spaces', label: 'DigitalOcean Spaces', logo: 'digitalocean', defaultRegion: 'nyc3', regions: ['nyc3', 'sfo3', 'ams3', 'sgp1', 'fra1', 'syd1', 'blr1', 'tor1', 'lon1', 'atl1'], pathStyle: false, endpoint: (r) => `${r}.digitaloceanspaces.com` },
  { id: 'b2', label: 'Backblaze B2', logo: 'backblaze', defaultRegion: 'us-west-004', regions: ['us-west-000', 'us-west-001', 'us-west-002', 'us-west-004', 'us-east-005', 'eu-central-003'], pathStyle: true, endpoint: (r) => `s3.${r}.backblazeb2.com` },
  { id: 'wasabi', label: 'Wasabi', logo: 'wasabi', defaultRegion: 'us-east-1', regions: ['us-east-1', 'us-east-2', 'us-central-1', 'us-west-1', 'ca-central-1', 'eu-central-1', 'eu-central-2', 'eu-west-1', 'eu-west-2', 'ap-northeast-1', 'ap-southeast-1', 'ap-southeast-2'], pathStyle: true, endpoint: (r) => `s3.${r}.wasabisys.com` },
  { id: 'minio', label: 'MinIO / SILO', logo: 'minio', defaultRegion: 'us-east-1', regions: ['us-east-1'], pathStyle: true, endpoint: null, local: true },
  { id: 'custom', label: '', defaultRegion: 'us-east-1', regions: [], pathStyle: true, endpoint: null },
];

export function presetInfo(id: string | undefined): S3PresetInfo {
  // `local-minio` / `local-silo`: made by "Browse buckets".
  const key = id?.startsWith('local-') ? 'minio' : id;
  return S3_PRESETS.find((p) => p.id === key) ?? S3_PRESETS[S3_PRESETS.length - 1];
}

/** The mark of a saved S3 connection's provider (null: none, a neutral icon). */
export function presetLogo(preset: string | undefined): string | null {
  // SILO has no mark of its own, and MinIO's is not it.
  return preset === 'local-silo' ? null : (presetInfo(preset).logo ?? null);
}

/** R2's account id back out of its endpoint (with the jurisdiction, `<id>.eu`, when it has one). */
export function r2Account(host: string): string {
  return /^([0-9a-f]{32}(?:\.[a-z]+)?)\.r2\.cloudflarestorage\.com$/i.exec(host)?.[1] ?? '';
}

/** A host as typed for S3: the scheme and a trailing slash dropped; whether it said http://. */
export function cleanS3Host(h: string): { host: string; http: boolean | null } {
  const t = h.trim();
  const http = /^http:\/\//i.test(t) ? true : /^https:\/\//i.test(t) ? false : null;
  return { host: t.replace(/^https?:\/\//i, '').replace(/\/+$/, ''), http };
}

/** This computer: plain HTTP to it is not a warning. */
export function isLoopback(host: string): boolean {
  const h = host.replace(/:\d+$/, '').replace(/^\[|\]$/g, '').toLowerCase();
  return h === 'localhost' || h === '::1' || h.startsWith('127.');
}

export type LocalS3Service = 'minio' | 'silo';

/** The service behind a connection "Browse buckets" made (`local-minio` / `local-silo`), else null. */
export function localServiceOf(preset: string | undefined): LocalS3Service | null {
  return preset === 'local-minio' ? 'minio' : preset === 'local-silo' ? 'silo' : null;
}

/** The connection was refused: nothing listens there (a stopped service), not a sign-in or TLS failure. */
export function refusedConnection(reason: string | undefined): boolean {
  return !!reason && /os error (10061|111|61)|actively refused|connection refused/i.test(reason);
}

/**
 * The MinIO / SILO preset: EnvKit's own S3 server and the API port it is configured on (9500 / 9510
 * and so on, from config), never a constant. SILO when it stands in for MinIO or MinIO isn't
 * installed; else MinIO. Null: neither has settings.
 */
export function localS3Port(
  silo: { installed: boolean; replacesMinio: boolean; minioInstalled: boolean } | null,
  minio: { port: number } | null,
  siloSettings: { port: number } | null,
): { service: LocalS3Service; port: number } | null {
  const siloFirst = !!silo?.installed && !!siloSettings && (silo.replacesMinio || !silo.minioInstalled);
  if (siloFirst && siloSettings) return { service: 'silo', port: siloSettings.port };
  if (minio?.port) return { service: 'minio', port: minio.port };
  if (siloSettings?.port) return { service: 'silo', port: siloSettings.port };
  return null;
}
