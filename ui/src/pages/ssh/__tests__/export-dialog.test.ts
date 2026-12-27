// Servers → ⋯ → Export: the encrypted export's form rules (passphrase of 10 characters or more,
// typed twice, no composition rules) and what the dialog draws. No i18n bundle is loaded here,
// so text reads as its keys.
import { createElement } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

vi.mock('@/lib/envkit', () => ({ envkit: {} }));
// The dialog's frame needs a DOM (focus, portal); its content is what is checked here.
vi.mock('@/components/ui/Modal', () => ({ Modal: ({ children }: { children: unknown }) => children }));

const { ExportSessionsDialog, ImportSessionsDialog, MIN_EXPORT_PASSPHRASE, exportFormError, exportOptions } = await import('../ExportSessionsDialog');

const form = (p: Partial<Parameters<typeof exportFormError>[0]> = {}) => ({ includeSecrets: true, passphrase: '', confirm: '', includeKeys: false, ...p });

describe('export dialog validation', () => {
  it('needs nothing for a plain export', () => {
    expect(exportFormError(form({ includeSecrets: false }))).toBeNull();
    expect(exportOptions(form({ includeSecrets: false, passphrase: 'ignored passphrase', includeKeys: true }))).toEqual({});
  });

  it('asks for 10 characters, counted as characters', () => {
    expect(MIN_EXPORT_PASSPHRASE).toBe(10);
    expect(exportFormError(form({ passphrase: '123456789', confirm: '123456789' }))).toBe('minLength');
    expect(exportFormError(form({ passphrase: '1234567890', confirm: '1234567890' }))).toBeNull();
    // Nine emoji are 18 UTF-16 units but nine characters.
    const nine = '🔑'.repeat(9);
    expect(exportFormError(form({ passphrase: nine, confirm: nine }))).toBe('minLength');
    // No composition rules: all lower-case letters and spaces are fine.
    expect(exportFormError(form({ passphrase: 'just words here', confirm: 'just words here' }))).toBeNull();
  });

  it('wants the passphrase twice', () => {
    expect(exportFormError(form({ passphrase: 'a long passphrase', confirm: 'a long passphrasE' }))).toBe('mismatch');
    expect(exportFormError(form({ passphrase: 'a long passphrase', confirm: '' }))).toBe('mismatch');
  });

  it('sends the passphrase and the key choice only with secrets on', () => {
    expect(exportOptions(form({ passphrase: 'a long passphrase', confirm: 'a long passphrase', includeKeys: true }))).toEqual({ passphrase: 'a long passphrase', includeSecrets: true, includeKeys: true });
    expect(exportOptions(form({ passphrase: 'a long passphrase', confirm: 'a long passphrase' }))).toEqual({ passphrase: 'a long passphrase', includeSecrets: true, includeKeys: false });
  });
});

describe('export and import dialogs as drawn', () => {
  it('starts as a plain export with secrets off', () => {
    const html = renderToStaticMarkup(createElement(ExportSessionsDialog, { onClose: () => {}, onExport: async () => true }));
    expect(html).toContain('ssh.exportDialog.includeSecrets');
    // The passphrase fields and the key choice come only with the switch on.
    expect(html).not.toContain('ssh.exportDialog.passphrase');
    expect(html).not.toContain('ssh.exportDialog.includeKeys');
  });

  it('asks for the passphrase of an encrypted file and shows a wrong one', () => {
    const html = renderToStaticMarkup(createElement(ImportSessionsDialog, { ask: { path: 'C:\\x\\servers.ekx', step: 'passphrase', error: 'Wrong passphrase, or the file is damaged.' }, onClose: () => {}, onSubmit: async () => {} }));
    expect(html).toContain('ssh.importDialog.passphraseBody');
    expect(html).toContain('type="password"');
    expect(html).toContain('Wrong passphrase, or the file is damaged.');
  });

  it('offers skip (picked), replace and copy for sessions already here', () => {
    const html = renderToStaticMarkup(createElement(ImportSessionsDialog, { ask: { path: '/x/servers.json', step: 'conflict', conflicts: 2 }, onClose: () => {}, onSubmit: async () => {} }));
    for (const c of ['skip', 'replace', 'copy']) expect(html).toContain(`ssh.importDialog.${c}`);
    expect(html.match(/type="radio"/g)).toHaveLength(3);
    // Skip is the default: the first radio is the checked one.
    expect(html.indexOf('checked=""')).toBeLessThan(html.indexOf('ssh.importDialog.skip'));
    expect(html.match(/checked=""/g)).toHaveLength(1);
  });
});
