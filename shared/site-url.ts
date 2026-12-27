/**
 * How a person reaches a `.test` host over HTTPS: the web server's own port, with
 * no suffix on 443. Links only: what EnvKit writes into a project's `.env` or
 * `APP_URL`, and share URLs, don't go through here.
 */
export function httpsAuthority(hostname: string, httpsPort: number): string {
  return httpsPort === 443 ? hostname : `${hostname}:${httpsPort}`;
}

export function httpsUrl(hostname: string, httpsPort: number): string {
  return `https://${httpsAuthority(hostname, httpsPort)}`;
}
