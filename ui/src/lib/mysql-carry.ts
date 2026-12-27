// Whether a MySQL/MariaDB version can take over another one's databases (envkitd's
// mysql_upgrade::plan, the same rules): same family only, newer only, and not MySQL 5.7 → 8.x.
// 'patch' = the same line (11.8.9 → 11.8.10, what an update is), 'line' = a newer line
// (MariaDB 11.8 → 12.3, MySQL 8.0 → 8.4), offered when the user switches to it.
export type MysqlCarryKind = 'patch' | 'line';

const parse = (v: string): [number, number, number] | null => {
  const m = /^(\d+)\.(\d+)\.(\d+)$/.exec(String(v).trim());
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
};

const isMaria = (v: [number, number, number]) => v[0] >= 10;

const cmp = (a: [number, number, number], b: [number, number, number]) => a[0] - b[0] || a[1] - b[1] || a[2] - b[2];

export function mysqlCarryKind(from: string | null | undefined, to: string | null | undefined): MysqlCarryKind | null {
  const a = from ? parse(from) : null;
  const b = to ? parse(to) : null;
  if (!a || !b || isMaria(a) !== isMaria(b) || cmp(b, a) <= 0) return null;
  if (a[0] === b[0] && a[1] === b[1]) return 'patch';
  if (!isMaria(a) && a[0] < 8) return null;
  return 'line';
}
