import fs from 'fs';
import path from 'path';
import { createInstance, type TFunction } from 'i18next';
import { afterEach, beforeAll, describe, expect, it, vi } from 'vitest';
import type { SiteDeleteProblem, SiteDeleteResult } from '@shared/site-delete';
import { resources } from '../locales';
import { removedNotice } from '../site-removed';

const ROOT = 'C:\\projects\\shop';
let t: TFunction;
beforeAll(async () => {
  const i18n = createInstance();
  await i18n.init({ lng: 'en', resources, interpolation: { escapeValue: false } });
  t = i18n.t;
});

const result = (over: Partial<SiteDeleteResult>): SiteDeleteResult => ({
  name: 'shop',
  deletedRoot: null,
  droppedDatabases: [],
  problems: [],
  errors: [],
  ...over,
});
const emptyFolder = (programs: string[]): SiteDeleteProblem => ({
  code: 'emptyFolder',
  params: { path: ROOT, programs },
  message: 'engine text',
});
const said = (r: SiteDeleteResult | null) => removedNotice('shop', r, t);
afterEach(() => vi.unstubAllGlobals());

describe('the one toast after a site was removed', () => {
  it('is a plain success when nothing is left', () => {
    expect(said(null)).toEqual({ tone: 'success', text: t('sites.removeDialog.removed', { name: 'shop' }) });
    expect(said(result({ deletedRoot: ROOT }))).toEqual({ tone: 'success', text: t('sites.removeDialog.deleted', { name: 'shop' }) });
    expect(said(result({ deleting: true })).text).toBe('Removed shop. Its files are being deleted in the background.');
  });

  // It was an error ("Some files … could not be removed") plus a success, for a folder with nothing in it.
  it('says only the empty folder is left, names the program, and is not an error', () => {
    expect(said(result({ problems: [emptyFolder(['node.exe', 'cmd.exe'])], errors: ['engine text'] }))).toEqual({
      tone: 'info',
      text: 'Removed shop. Its files are deleted. The empty folder is still open in node.exe, cmd.exe; EnvKit removes it once it is closed there.',
    });
  });

  it('does not guess a program that is not known', () => {
    const { text } = said(result({ problems: [emptyFolder([])] }));
    expect(text).toContain('still open in a program;');
    expect(text).not.toContain('{{');
  });

  it('says a snapshot of the database was kept and leads to it', () => {
    const shop = { engine: 'mysql' as const, name: 'shop', snapshotId: '20261224-101500' };
    const one = said(result({ droppedDatabases: [shop] }));
    expect(one).toEqual({ tone: 'success', text: 'Removed shop from EnvKit. A snapshot of its database was kept.', snapshots: '/databases/mysql?snapshots=shop' });
    expect(said(result({ droppedDatabases: [shop, { ...shop, name: 'blog' }] })).snapshots).toBe('/databases/mysql');
    expect(said(result({ droppedDatabases: [{ engine: 'mysql', name: 'shop' }] })).snapshots).toBeUndefined();
  });

  it('names the server a database was kept on', () => {
    const kept: SiteDeleteProblem = { code: 'dbOtherVersion', params: { database: 'shop', server: 'MySQL 5.7.44' }, message: 'engine text' };
    const n = said(result({ problems: [kept] }));
    expect(n.tone).toBe('warning');
    expect(n.text.replace(/[\u2066-\u2069]/g, '')).toContain('Database shop is on MySQL 5.7.44, so it was kept.');
  });

  it('is a warning that stays when files are left: the site itself is gone', () => {
    const held: SiteDeleteProblem = { code: 'filesHeld', params: { path: ROOT, programs: ['node.exe'] }, message: 'engine text' };
    const kept: SiteDeleteProblem = { code: 'dbShared', params: { database: 'shop', site: 'blog' }, message: 'engine text' };
    const n = said(result({ problems: [kept, held] }));
    expect(n.tone).toBe('warning');
    expect(n.sticky).toBe(true);
    expect(n.text).toContain(ROOT);
    expect(n.text).toContain('node.exe');
    expect(n.text).toContain('blog');
    expect(said(result({ deletedRoot: ROOT, problems: [kept] }))).toMatchObject({ tone: 'warning' });
    expect(said(result({ deletedRoot: ROOT, problems: [kept] })).sticky).toBeUndefined();
  });

  it('keeps the words of an engine that only has sentences, or a newer code', () => {
    expect(said(result({ problems: undefined, errors: ['Kept the database.'] }))).toEqual({
      tone: 'error',
      sticky: true,
      text: 'Removed shop from EnvKit. Kept the database.',
    });
    const newer = { code: 'later', params: {}, message: 'Something new.' } as unknown as SiteDeleteProblem;
    expect(said(result({ problems: [newer] })).text).toContain('Something new.');
  });

  it('keeps paths and program names left to right in a right-to-left language', () => {
    vi.stubGlobal('document', { documentElement: { dir: 'rtl' } });
    const held: SiteDeleteProblem = { code: 'filesHeld', params: { path: ROOT, programs: ['node.exe'] }, message: '' };
    const { text } = said(result({ problems: [held] }));
    expect(text).toContain(`\u2066${ROOT}\u2069`);
    expect(text).toContain('\u2066node.exe\u2069');
  });
});

/** No DOM in this suite: pins that one place tells the outcome, before the page reads everything again. */
describe('RemoveSiteModal', () => {
  const read = (rel: string) => fs.readFileSync(path.join(__dirname, '..', '..', rel), 'utf8');

  it('shows one toast and closes before the page refreshes', () => {
    const src = read('components/RemoveSiteModal.tsx');
    expect(src).not.toContain('result.errors');
    expect(src.indexOf('onClose();\n      await onRemoved();'.replace(/\n/g, src.includes('\r\n') ? '\r\n' : '\n'))).toBeGreaterThan(
      src.indexOf('removedNotice(site.name'),
    );
  });

  it('leaves the toast to the dialog on both pages', () => {
    for (const page of ['pages/Sites.tsx', 'pages/SiteDetail.tsx']) {
      expect(read(page), page).not.toMatch(/removeDialog\.(removed|deleted)/);
    }
  });
});
