import { describe, expect, it } from 'vitest';
import { adminUiNotServed } from '../admin-ui-served';

describe('admin UIs the web server has no address for', () => {
  it('pgAdmin and mongo-express on Apache only', () => {
    const on = (server: string | undefined) => ['pgadmin', 'mongo-express', 'phpmyadmin', 'adminer'].filter((kind) => adminUiNotServed(kind, server));
    expect(on('apache')).toEqual(['pgadmin', 'mongo-express']);
    for (const server of ['nginx', 'caddy', 'frankenphp', undefined]) expect(on(server)).toEqual([]);
  });
});
