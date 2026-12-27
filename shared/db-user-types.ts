import type { DbUserAccess } from './db-user-rules';
import type { DbEngineDetails } from './databases-types';

/** `custom` = rights EnvKit didn't set (a hand-made grant, a pattern, an owner): shown and left alone. */
export interface DbUserGrant {
  database: string;
  access: DbUserAccess | 'custom';
}

export interface ManagedDbUser {
  name: string;
  /** MySQL/MariaDB: the account hosts this name has. Empty for PostgreSQL. */
  hosts: string[];
  /** Never created, changed or deleted here (system, superuser, role, anonymous). */
  protected: boolean;
  kind?: 'anonymous' | 'role';
  grants: DbUserGrant[];
  /** Has server-wide rights, so `grants` doesn't describe everything it can reach. */
  serverWide: boolean;
}

export interface DbUsersOverview {
  users: ManagedDbUser[];
  /** The server accepts local logins without checking a password (EnvKit's PostgreSQL: trust). */
  passwordsNotChecked?: boolean;
}

/** What a change returns: the user list and the refreshed lists of the Databases page. */
export interface DbUsersChange extends DbUsersOverview {
  details: DbEngineDetails;
}

export interface NewDbUser {
  name: string;
  password: string;
  /** MySQL/MariaDB only; defaults to LOCAL_MYSQL_HOSTS. */
  hosts?: string[];
  grants: DbUserGrant[];
}

export interface DbUserPatch {
  /** Absent = keep the current password. */
  password?: string;
  /** Absent = keep the current access. */
  grants?: DbUserGrant[];
}
