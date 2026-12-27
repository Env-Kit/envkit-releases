import { describe, expect, it } from 'vitest';
import { keepTyped } from '../saved-draft';

/** The form's side of a save, step by step: what `useSavedDraft` does with its state. */
class Form<T> {
  private base: T;
  constructor(public draft: T) {
    this.base = draft;
  }
  type(draft: T) {
    this.draft = draft;
  }
  stored(sent: T) {
    this.base = sent;
  }
  read(saved: T) {
    this.draft = keepTyped(this.draft, this.base, saved);
    this.base = saved;
  }
}

describe('a refreshed saved value and the text in the box', () => {
  it('text typed while the save runs stays when the saved value is read back', () => {
    const notes = new Form('');
    notes.type('call Mona');
    const sent = notes.draft;
    notes.type('call Mona on Sunday');
    notes.stored(sent);
    notes.read('call Mona');
    expect(notes.draft).toBe('call Mona on Sunday');
    // And saving that one works the same way.
    notes.stored(notes.draft);
    notes.read('call Mona on Sunday');
    expect(notes.draft).toBe('call Mona on Sunday');
  });

  it('text that was sent takes the form the engine stored it in', () => {
    const port = new Form('3000');
    port.type(' 4000 ');
    port.stored(' 4000 ');
    port.read('4000');
    expect(port.draft).toBe('4000');
  });

  it('a box nobody typed in follows the saved value', () => {
    const port = new Form('');
    port.read('5173');
    port.read('5174');
    expect(port.draft).toBe('5174');
  });

  it('a value changed elsewhere does not take unsaved text away', () => {
    const root = new Form('public');
    root.type('web');
    root.read('public_html');
    expect(root.draft).toBe('web');
  });

  it('a form of several boxes is judged box by box', () => {
    const ports = new Form<Record<string, string>>({});
    ports.read({ nginxHttp: '80', mysql: '3306' });
    ports.type({ nginxHttp: '8080', mysql: '3306' });
    const sent = ports.draft;
    ports.type({ nginxHttp: '8080', mysql: '3307' });
    ports.stored(sent);
    ports.read({ nginxHttp: '8080', mysql: '3306', redis: '6379' });
    expect(ports.draft).toEqual({ nginxHttp: '8080', mysql: '3307', redis: '6379' });
  });

  it('a list of rows is one value', () => {
    const rows = new Form([{ key: 'saved-0', path: '/api' }]);
    rows.type([{ key: 'saved-0', path: '/api' }, { key: 'x1', path: '/u' }]);
    rows.read([{ key: 'saved-0', path: '/v2' }]);
    expect(rows.draft).toHaveLength(2);
  });
});
