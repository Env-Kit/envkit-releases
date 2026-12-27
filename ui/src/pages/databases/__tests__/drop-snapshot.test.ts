// Dropping a database keeps a snapshot first, unless the box in the dialog is unticked. A copy
// that could not be made means nothing was dropped, and the dialog says exactly that.
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { createElement, type ReactNode } from 'react';
import { renderToStaticMarkup } from 'react-dom/server';
import { describe, expect, it, vi } from 'vitest';

vi.mock('react-i18next', () => ({ useTranslation: () => ({ t: (k: string) => k }) }));
vi.mock('@/components/ui/Modal', () => ({
  Modal: ({ open, children }: { open: boolean; children: ReactNode }) => (open ? createElement('div', null, children) : null),
}));
import { snapshotFailed } from '../bulk-drop';
import { BulkDropModal } from '../BulkDropModal';
import { DropDatabaseModal } from '../DropDatabaseModal';
import { SnapshotFirst } from '../SnapshotFirst';

const drop = (engine: 'mysql' | 'postgres' | 'mongodb') =>
  renderToStaticMarkup(createElement(DropDatabaseModal, { name: 'shop', engine, engineLabel: engine, onCancel: () => {}, onConfirm: async () => {} }));
const bulk = (engine: string) =>
  renderToStaticMarkup(
    createElement(BulkDropModal, { names: ['shop', 'blog'], engine, engineLabel: engine, onClose: () => {}, dropOne: async () => null, onFinished: () => {} }),
  );
const box = /<input[^>]*type="checkbox"[^>]*>/;

describe('the snapshot box in the drop dialogs', () => {
  it('is there and ticked for MySQL and PostgreSQL', () => {
    for (const html of [drop('mysql'), drop('postgres'), bulk('mysql'), bulk('postgres')]) {
      expect(html.match(box)?.[0]).toContain('checked');
      expect(html).toContain('databases.dropSnapshot.first');
      expect(html).toContain('databases.dropSnapshot.hint');
    }
  });

  it('is not there for MongoDB, which says why', () => {
    for (const html of [drop('mongodb'), bulk('mongodb')]) {
      expect(html).not.toMatch(box);
      expect(html).toContain('databases.dropSnapshot.mongo');
    }
  });

  it('ties its hint to the box, also when two dialogs are on the page', () => {
    const both = renderToStaticMarkup(createElement('div', null, ...['a', 'b'].map((key) => createElement(SnapshotFirst, { key, engine: 'mysql', checked: true, onChange: () => {} }))));
    const hints = [...both.matchAll(/aria-describedby="([^"]+)"/g)].map((m) => m[1]);
    expect(new Set(hints).size).toBe(2);
    for (const id of hints) expect(both).toContain(`<p id="${id}"`);
  });

  it('comes before Cancel, which has the focus, and no form lets Enter drop', () => {
    const html = drop('mysql');
    expect(html.search(box)).toBeGreaterThan(-1);
    expect(html.search(box)).toBeLessThan(html.indexOf('common.cancel'));
    expect(html).toMatch(/<button[^>]*autofocus=""[^>]*>(?:(?!<\/button>).)*common\.cancel/i);
    expect(html).not.toContain('<form');
  });

  it('leads to the copy: the toast opens its snapshots, and the page lists dropped databases', () => {
    const read = (file: string) => readFileSync(resolve(__dirname, '..', file), 'utf8');
    expect(read('server-actions.ts')).toMatch(/dbViewPath\(s\.engine, s\.instance, name\)[\s\S]*dropSnapshot\.kept[\s\S]*snapshots\.open/);
    expect(read('EnginePage.tsx')).toContain('<DroppedDatabases');
  });

  it('is what the page sends to the engine', () => {
    const read = (f: string) => readFileSync(resolve(__dirname, '..', f), 'utf8');
    expect(read('server-actions.ts')).toMatch(/databases\.drop\(s\.engine, name, s\.instance, snapshotFirst\)/);
    expect(read('EnginePage.tsx')).toMatch(/databases\.drop\(engine, name, instance, snapshotFirst\)/);
  });
});

it('a failed copy is told apart from a failed drop', () => {
  expect(snapshotFailed('The snapshot failed, so nothing was dropped: disk full')).toBe('disk full');
  expect(snapshotFailed('db.drop: The snapshot failed, so nothing was dropped: no answer')).toBe('no answer');
  expect(snapshotFailed('Access denied')).toBeNull();
  expect(snapshotFailed(undefined)).toBeNull();
});
