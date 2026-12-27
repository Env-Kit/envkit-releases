/**
 * Why the "other devices on my network" switch can't flip right now. Structured
 * so the UI can word it per locale; the engine words it for errors.
 *
 *  - `macos-privileged-port`: macOS lets an unprivileged process bind a port below
 *    1024 on the wildcard address only, so 127.0.0.1:80 fails with EACCES while
 *    0.0.0.0:80 works.
 *  - `nginx-custom-vhost`: a user-owned vhost file listens on the other kind of
 *    address. nginx picks the most specific address first, so a mix sends all
 *    127.0.0.1 traffic to the loopback servers only and misroutes sites.
 */
export type LanAccessBlocker =
  | { kind: 'macos-privileged-port'; port: number }
  | { kind: 'nginx-custom-vhost'; files: string[] };

/** The engine's refusals (lanAccessBlockerMessage): shown to the user, never reported. */
export const LAN_ACCESS_REFUSAL_PATTERNS: readonly string[] = [
  'only lets an administrator bind 127\\.0\\.0\\.1 to a port below 1024',
  "nginx can't mix them with the new address",
];
