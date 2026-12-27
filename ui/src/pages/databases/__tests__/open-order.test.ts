import { describe, expect, it } from 'vitest';
import type { ActionBarItem } from '@/components/ui/ActionBar';
import { applyOpenDefault, orderOpenItems, pickableOpenTargets } from '../open-order';

// Without phpMyAdmin installed but with HeidiSQL or TablePlus, that
// client should be the main button ("Open in HeidiSQL"), not an entry of the "Open in" menu.

const pma: ActionBarItem = { id: 'admin-phpmyadmin', label: 'Install phpMyAdmin and open', icon: 'download' };
const adminer: ActionBarItem = { id: 'admin-adminer', label: 'Open Adminer', icon: 'external' };
const heidi: ActionBarItem = { id: 'client-heidisql', label: 'HeidiSQL', hint: 'Open in HeidiSQL', variant: 'ghost', group: 'clients' };
const tableplus: ActionBarItem = { id: 'client-tableplus', label: 'TablePlus', hint: 'Install TablePlus', variant: 'ghost', group: 'clients' };

const ids = (items: ActionBarItem[]) => items.map((i) => i.id);

describe('orderOpenItems', () => {
  it('puts an installed HeidiSQL first, as "Open in HeidiSQL", when phpMyAdmin is not installed', () => {
    const out = orderOpenItems([pma, adminer], [heidi, tableplus], { phpMyAdminMissing: true, readyClientIds: ['heidisql'] });
    expect(ids(out)).toEqual(['client-heidisql', 'admin-phpmyadmin', 'admin-adminer', 'client-tableplus']);
    expect(out[0].label).toBe('Open in HeidiSQL');
    expect(out[0].variant).toBeUndefined();
  });

  it('keeps phpMyAdmin first when it is installed', () => {
    const out = orderOpenItems([{ ...pma, label: 'Open phpMyAdmin' }, adminer], [heidi], { phpMyAdminMissing: false, readyClientIds: ['heidisql'] });
    expect(ids(out)).toEqual(['admin-phpmyadmin', 'admin-adminer', 'client-heidisql']);
    expect(out[2].label).toBe('HeidiSQL');
  });

  it('keeps phpMyAdmin first when no desktop client is installed (only installable)', () => {
    const out = orderOpenItems([pma], [heidi, tableplus], { phpMyAdminMissing: true, readyClientIds: [] });
    expect(ids(out)).toEqual(['admin-phpmyadmin', 'client-heidisql', 'client-tableplus']);
  });

  it('promotes TablePlus when it is the installed client', () => {
    const tp = { ...tableplus, hint: 'Open in TablePlus' };
    const out = orderOpenItems([pma], [heidi, tp], { phpMyAdminMissing: true, readyClientIds: ['tableplus'] });
    expect(ids(out)).toEqual(['client-tableplus', 'admin-phpmyadmin', 'client-heidisql']);
    expect(out[0].label).toBe('Open in TablePlus');
  });

  it('leaves engines without phpMyAdmin (PostgreSQL) alone', () => {
    const pg: ActionBarItem = { id: 'admin-pgadmin', label: 'Open pgAdmin' };
    const out = orderOpenItems([pg], [heidi], { phpMyAdminMissing: false, readyClientIds: ['heidisql'] });
    expect(ids(out)).toEqual(['admin-pgadmin', 'client-heidisql']);
  });
});

describe('default Open target', () => {
  const pmaOk: ActionBarItem = { id: 'admin-phpmyadmin', label: 'Open phpMyAdmin', icon: 'external' };
  const pro: ActionBarItem = { id: 'client-tablepro', label: 'TablePro', hint: 'Open in TablePro', variant: 'ghost', group: 'clients' };
  const opts = { phpMyAdminMissing: false, readyClientIds: ['heidisql', 'tablepro'] };
  const base = orderOpenItems([pmaOk, adminer], [heidi, tableplus, pro], opts);
  const pickable = pickableOpenTargets(base, opts);

  it('offers only installed web admins and available clients', () => {
    expect(ids(pickable)).toEqual(['admin-phpmyadmin', 'admin-adminer', 'client-heidisql', 'client-tablepro']);
    const missing = pickableOpenTargets(orderOpenItems([pma], [heidi], { phpMyAdminMissing: true, readyClientIds: [] }), { phpMyAdminMissing: true, readyClientIds: [] });
    expect(missing).toEqual([]);
  });

  it('Automatic keeps today\'s order', () => {
    expect(applyOpenDefault(base, 'auto', pickable)).toBe(base);
  });

  it('a chosen client takes the button as "Open in <client>"', () => {
    const out = applyOpenDefault(base, 'tablepro', pickable);
    expect(out[0].id).toBe('client-tablepro');
    expect(out[0].label).toBe('Open in TablePro');
    expect(ids(out)).toHaveLength(base.length);
  });

  it('a chosen web admin takes the button', () => {
    expect(ids(applyOpenDefault(base, 'adminer', pickable)).slice(0, 2)).toEqual(['admin-adminer', 'admin-phpmyadmin']);
  });

  it('falls back to Automatic when the choice is not available any more', () => {
    expect(applyOpenDefault(base, 'tableplus', pickable)).toBe(base);
    expect(applyOpenDefault(base, 'gone', pickable)).toBe(base);
  });
});
