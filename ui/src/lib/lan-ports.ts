/**
 * The ports typed into a LAN port field ("8081, 8082"), in the order given and each once; null when
 * something in there is no port. Commas (Arabic and Persian ones too), semicolons and spaces separate.
 */
export function parseLanPorts(text: string): number[] | null {
  const ports = text
    .split(/[\s,;،؛]+/)
    .filter(Boolean)
    .map((p) => (/^\d{1,5}$/.test(p) ? Number(p) : 0));
  return ports.every((p) => p >= 1 && p <= 65535) ? [...new Set(ports)] : null;
}

export const formatLanPorts = (ports: readonly number[]): string => ports.join(', ');
