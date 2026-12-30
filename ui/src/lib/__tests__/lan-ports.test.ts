import { describe, expect, it } from 'vitest';
import { formatLanPorts, parseLanPorts } from '../lan-ports';

describe('parseLanPorts', () => {
  it('reads one port or several, whatever separates them', () => {
    expect(parseLanPorts(' 8081 ')).toEqual([8081]);
    expect(parseLanPorts('8081, 8082;8083 8081')).toEqual([8081, 8082, 8083]);
    expect(parseLanPorts('8081، 8082')).toEqual([8081, 8082]);
    expect(parseLanPorts(' , ')).toEqual([]);
    expect(parseLanPorts(formatLanPorts([8081, 8082]))).toEqual([8081, 8082]);
  });

  it('refuses the whole text when a part is no port', () => {
    for (const text of ['0', '65536', '8081, x', '80.5', '-1', '8081-8083', '1e3']) expect(parseLanPorts(text)).toBeNull();
  });
});
