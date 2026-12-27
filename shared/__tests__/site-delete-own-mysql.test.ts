// Remove site: a site made with "Use my own MySQL" offered "Drop the database this site uses",
// and the engine then kept the database (only the toast said so). The plan now carries the
// port of the user's own MySQL, and the dialog offers only what a delete really drops.
import { describe, expect, it } from 'vitest';
import { droppableDatabases } from '../site-delete';

const mysql = { engine: 'mysql' as const, name: 'shop' };
const pg = { engine: 'postgres' as const, name: 'shop' };

describe('droppableDatabases', () => {
  it('keeps a MySQL database on the user\'s own MySQL out of the drop', () => {
    expect(droppableDatabases({ databases: [mysql], ownMysqlPort: 3306 })).toEqual([]);
    expect(droppableDatabases({ databases: [mysql, pg], ownMysqlPort: 3306 })).toEqual([pg]);
  });
  it('offers every database when EnvKit runs the MySQL server', () => {
    expect(droppableDatabases({ databases: [mysql, pg] })).toEqual([mysql, pg]);
    expect(droppableDatabases(null)).toEqual([]);
  });
});
