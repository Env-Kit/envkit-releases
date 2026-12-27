import { describe, expect, it } from 'vitest';
import { mailpitPorts } from '../mailpit-ports';

describe('mailpitPorts', () => {
  it('reads the configured ports', () => {
    expect(mailpitPorts({ services: { mailpit: { port: 11025, ui_port: 18025 } } })).toEqual({ smtp: 11025, ui: 18025 });
  });
  it('falls back to the defaults per port', () => {
    expect(mailpitPorts(null)).toEqual({ smtp: 1025, ui: 8025 });
    expect(mailpitPorts({ services: {} })).toEqual({ smtp: 1025, ui: 8025 });
    expect(mailpitPorts({ services: { mailpit: { port: 2525 } } })).toEqual({ smtp: 2525, ui: 8025 });
    expect(mailpitPorts({ services: { mailpit: { port: '11025', ui_port: 0 } } })).toEqual({ smtp: 1025, ui: 8025 });
  });
});
