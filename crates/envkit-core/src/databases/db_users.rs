//! Databases → Users, following the Electron app's db-users.ts: list, create, change
//! and delete the accounts of the running MariaDB/MySQL or PostgreSQL. EnvKit's own
//! and the system accounts are never touched, a grant names one database only, and a
//! password never reaches an error message (nor, for PostgreSQL, the server: it gets
//! a SCRAM verifier).

use serde_json::{json, Value};

/// The hosts a new MySQL/MariaDB user gets (LOCAL_MYSQL_HOSTS).
pub const LOCAL_MYSQL_HOSTS: &[&str] = &["localhost", "127.0.0.1", "::1"];

/// `mariadb` engine ids map to Electron's `mysql` rules.
fn is_mysql(engine: &str) -> bool {
    matches!(engine, "mariadb" | "mysql")
}

pub fn is_protected(engine: &str, name: &str) -> bool {
    let lower = name.to_lowercase();
    if lower.is_empty() {
        return true;
    }
    if is_mysql(engine) {
        matches!(lower.as_str(), "root" | "mysql" | "public") || lower.starts_with("mysql.") || lower.starts_with("mariadb.")
    } else {
        matches!(lower.as_str(), "postgres" | "public" | "none" | "current_user" | "current_role" | "session_user" | "system_user") || lower.starts_with("pg_")
    }
}

pub fn is_system_database(engine: &str, name: &str) -> bool {
    let lower = name.to_lowercase();
    if is_mysql(engine) {
        matches!(lower.as_str(), "mysql" | "information_schema" | "performance_schema" | "sys")
    } else {
        // (`Postgres` is another database there.)
        matches!(name, "postgres" | "template0" | "template1")
    }
}

/// `^[A-Za-z0-9_][A-Za-z0-9_.-]{0,31}$`
pub fn valid_user_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty() && b.len() <= 32 && (b[0].is_ascii_alphanumeric() || b[0] == b'_') && b.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
}

/// `^[A-Za-z0-9_.%:-]{1,60}$`
pub fn valid_mysql_host(host: &str) -> bool {
    !host.is_empty() && host.len() <= 60 && host.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'%' | b':' | b'-'))
}

pub fn valid_password(p: &str) -> bool {
    let n = p.chars().count();
    n > 0 && n <= 128 && !p.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub database: String,
    /// `full`, `read` or `custom` (rights EnvKit didn't set: shown and left alone).
    pub access: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct User {
    pub name: String,
    pub hosts: Vec<String>,
    pub protected: bool,
    pub kind: Option<&'static str>,
    pub grants: Vec<Grant>,
    pub server_wide: bool,
}

impl User {
    pub fn to_value(&self) -> Value {
        let mut v = json!({
            "name": self.name, "hosts": self.hosts, "protected": self.protected, "serverWide": self.server_wide,
            "grants": self.grants.iter().map(|g| json!({ "database": g.database, "access": g.access })).collect::<Vec<_>>(),
        });
        if let Some(k) = self.kind {
            v["kind"] = json!(k);
        }
        v
    }
}

/// Unique, known, non-system databases; `custom` only has to exist. A right in `current` that stays
/// as it is needs no check: MySQL keeps the rights on a database that was dropped, and the edit
/// dialog sends them back with every save, also when only the password changed.
pub fn checked_grants(engine: &str, grants: &Value, current: &[Grant], known: impl Fn(&str) -> bool) -> Result<Vec<Grant>, String> {
    let list = grants.as_array().ok_or("Choose which databases this user can access.")?;
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for g in list {
        let database = g.get("database").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("A database name is missing.")?;
        let access = g.get("access").and_then(Value::as_str).unwrap_or("");
        if !matches!(access, "full" | "read" | "custom") {
            return Err(format!("Choose an access level for \"{database}\": \"access\" is \"full\" (all rights) or \"read\" (read only)."));
        }
        let kept = current.iter().any(|c| c.database == database && c.access == access);
        if access != "custom" && !kept {
            if is_system_database(engine, database) {
                return Err(format!("\"{database}\" is a system database, so EnvKit won't grant access to it."));
            }
            if !known(database) {
                return Err(format!("There is no database named \"{database}\" on this server."));
            }
        }
        let key = if is_mysql(engine) { database.to_lowercase() } else { database.to_string() };
        if seen.insert(key) {
            out.push(Grant { database: database.into(), access: access.into() });
        }
    }
    Ok(out)
}

/// Removes every secret from a message; a password-policy refusal gets a plain sentence.
pub fn scrub(message: &str, secrets: &[&str]) -> String {
    let mut m = message.to_string();
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        m = m.replace(s, "***");
    }
    if m.contains("1819") || m.contains("does not satisfy the current policy") {
        return "The server's password policy rejected this password. Try a stronger one.".into();
    }
    m
}

// ---- MySQL / MariaDB ----

pub const MYSQL_SCRIPT_HEADER: &str = "SET SESSION sql_mode='';";

pub fn mysql_string(v: &str) -> String {
    format!("'{}'", v.replace('\\', "\\\\").replace('\'', "''"))
}

pub fn mysql_ident(v: &str) -> String {
    crate::databases::db::names::ident("mariadb", v)
}

pub fn mysql_account(user: &str, host: &str) -> String {
    format!("{}@{}", mysql_string(user), mysql_string(host))
}

/// `_` and `%` are wildcards in a GRANT's database: escaped, it covers that one only.
pub fn mysql_grant_database(db: &str) -> String {
    let mut s = String::new();
    for c in db.chars() {
        if matches!(c, '\\' | '_' | '%') {
            s.push('\\');
        }
        s.push(c);
    }
    mysql_ident(&s)
}

pub fn mysql_grant_sql(user: &str, host: &str, db: &str, access: &str) -> String {
    let privileges = if access == "full" { "ALL PRIVILEGES" } else { "SELECT, SHOW VIEW" };
    format!("GRANT {privileges} ON {}.* TO {};", mysql_grant_database(db), mysql_account(user, host))
}

pub fn mysql_create_user_sql(user: &str, password: &str, hosts: &[String], grants: &[Grant]) -> String {
    let mut lines = vec![MYSQL_SCRIPT_HEADER.to_string()];
    for host in hosts {
        lines.push(format!("CREATE USER {} IDENTIFIED BY {};", mysql_account(user, host), mysql_string(password)));
        for g in grants.iter().filter(|g| g.access != "custom") {
            lines.push(mysql_grant_sql(user, host, &g.database, &g.access));
        }
    }
    lines.join("\n")
}

pub fn mysql_drop_user_sql(user: &str, hosts: &[String]) -> String {
    hosts.iter().map(|h| format!("DROP USER IF EXISTS {};", mysql_account(user, h))).collect::<Vec<_>>().join("\n")
}

#[derive(Debug, Clone, PartialEq)]
pub struct MysqlDbRow {
    pub user: String,
    pub host: String,
    pub raw: String,
    pub database: String,
    pub access: String,
    pub grant_option: bool,
}

pub const MYSQL_GLOBAL_COLUMNS: &str = "Select_priv, Insert_priv, Update_priv, Delete_priv, Create_priv, Drop_priv, Super_priv, Grant_priv";
pub const MYSQL_DB_COLUMNS: &str = "Select_priv, Show_view_priv, Insert_priv, Update_priv, Delete_priv, Create_priv, Drop_priv, References_priv, Index_priv, Alter_priv, Create_tmp_table_priv, Lock_tables_priv, Create_view_priv, Create_routine_priv, Alter_routine_priv, Execute_priv, Event_priv, Trigger_priv, Grant_priv";

pub fn mysql_read_sql() -> String {
    format!("SELECT 'u', User, Host, {MYSQL_GLOBAL_COLUMNS} FROM mysql.user ORDER BY User, Host;\nSELECT 'd', User, Host, Db, {MYSQL_DB_COLUMNS} FROM mysql.db;")
}

/// [`mysql_read_sql`] past a broken `mysql.user`. On MariaDB 10.4+ that is a view over
/// `mysql.global_priv`, and the view can stop working while its table is fine: ERROR 1356
/// "View 'mysql.user' references invalid table(s) or column(s) or function(s) or definer/invoker
/// of view lack rights to use them" (Databases → Users), or 1446 when
/// its definer `mariadb.sys` is gone. The accounts are read from the table itself; one column
/// says whether the account holds any server-wide privilege (all that `group_mysql_users` reads
/// from the global columns).
pub fn mysql_read_sql_global_priv() -> String {
    format!(
        "SELECT 'u', User, Host, IF(IFNULL(CAST(JSON_VALUE(Priv, '$.access') AS UNSIGNED), 0) <> 0, 'Y', 'N') FROM mysql.global_priv ORDER BY User, Host;\nSELECT 'd', User, Host, Db, {MYSQL_DB_COLUMNS} FROM mysql.db;"
    )
}

/// Did reading `mysql.user` fail because the view is broken (see [`mysql_read_sql_global_priv`])?
pub fn mysql_user_view_broken(err: &str) -> bool {
    let view = err.contains("'mysql.user'") || err.contains("`mysql`.`user`");
    (view && (err.contains("ERROR 1356 ") || err.contains("ERROR 1449 "))) || (err.contains("ERROR 1446 ") && err.contains("mariadb.sys"))
}

/// What the user reads when neither `mysql.user` nor `mysql.global_priv` could be read.
pub fn mysql_user_view_message(err: &str) -> String {
    format!(
        "MariaDB couldn't read its own list of accounts: the mysql.user view is broken, which happens when the data folder's system tables come from another MariaDB version. Run mariadb-upgrade --force against this server (it is in the MariaDB version's bin folder), then open Users again. MariaDB said: {err}"
    )
}

/// An unescaped `%` is a real pattern (many databases): custom.
pub fn classify_mysql_row(raw: &str, privileges: &[&str]) -> String {
    let b = raw.as_bytes();
    if b.iter().enumerate().any(|(i, c)| *c == b'%' && (i == 0 || b[i - 1] != b'\\')) {
        return "custom".into();
    }
    let yes: Vec<bool> = privileges.iter().map(|p| *p == "Y").collect();
    if yes.len() < 3 {
        return "custom".into();
    }
    let (select, show_view, grant) = (yes[0], yes[1], yes[yes.len() - 1]);
    let others = &yes[2..yes.len() - 1];
    if grant {
        "custom".into()
    } else if select && show_view && others.iter().all(|x| *x) {
        "full".into()
    } else if select && !others.iter().any(|x| *x) {
        "read".into()
    } else {
        "custom".into()
    }
}

fn unescape_db(raw: &str) -> String {
    let mut out = String::new();
    let mut it = raw.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\\' && matches!(it.peek(), Some('\\' | '_' | '%')) {
            out.push(it.next().unwrap_or(c));
        } else {
            out.push(c);
        }
    }
    out
}

pub fn parse_mysql_rows(out: &str) -> Vec<MysqlDbRow> {
    out.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
            if f.len() < 4 || f[0] != "d" {
                return None;
            }
            let privileges = &f[4..];
            Some(MysqlDbRow {
                user: f[1].into(),
                host: f[2].into(),
                raw: f[3].into(),
                database: unescape_db(f[3]),
                access: classify_mysql_row(f[3], privileges),
                grant_option: privileges.last() == Some(&"Y"),
            })
        })
        .collect()
}

/// Accounts grouped by name, each one's hosts together.
pub fn group_mysql_users(out: &str, rows: &[MysqlDbRow]) -> Vec<User> {
    let mut users: Vec<User> = vec![];
    for line in out.lines() {
        let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        if f.len() < 3 || f[0] != "u" {
            continue;
        }
        let (name, host) = (f[1], f[2]);
        if host.is_empty() && (name.is_empty() || name.eq_ignore_ascii_case("PUBLIC")) {
            continue;
        }
        let kind = if name.is_empty() {
            Some("anonymous")
        } else if host.is_empty() {
            Some("role")
        } else {
            None
        };
        let key = if name.is_empty() { "(anonymous)".to_string() } else { name.to_string() };
        let idx = match users.iter().position(|u| u.name == key) {
            Some(i) => i,
            None => {
                users.push(User { name: key.clone(), hosts: vec![], protected: kind.is_some() || is_protected("mysql", name), kind, grants: vec![], server_wide: false });
                users.len() - 1
            }
        };
        let u = &mut users[idx];
        if !host.is_empty() {
            u.hosts.push(host.into());
        }
        if f[3..].contains(&"Y") {
            u.server_wide = true;
        }
    }
    for u in &mut users {
        let mine: Vec<&MysqlDbRow> = rows.iter().filter(|r| r.user == u.name).collect();
        let mut names: Vec<String> = vec![];
        for r in &mine {
            let l = r.database.to_lowercase();
            if !names.contains(&l) {
                names.push(l);
            }
        }
        let mut grants: Vec<Grant> = names
            .iter()
            .map(|lower| {
                let same: Vec<&&MysqlDbRow> = mine.iter().filter(|r| r.database.to_lowercase() == *lower).collect();
                let uniform = same.len() == u.hosts.len() && same.iter().all(|r| r.access == same[0].access);
                Grant { database: same[0].database.clone(), access: if uniform { same[0].access.clone() } else { "custom".into() } }
            })
            .collect();
        grants.sort_by(|a, b| a.database.cmp(&b.database));
        u.grants = grants;
    }
    users
}

/// The statements taking ONE account from `current` to `desired` (database rows only).
pub fn mysql_access_statements(user: &str, host: &str, current: &[&MysqlDbRow], desired: &[Grant]) -> Vec<String> {
    let account = mysql_account(user, host);
    let mut out = vec![];
    let revoke = |row: &MysqlDbRow, out: &mut Vec<String>| {
        out.push(format!("REVOKE ALL PRIVILEGES ON {}.* FROM {account};", mysql_ident(&row.raw)));
        if row.grant_option {
            out.push(format!("REVOKE GRANT OPTION ON {}.* FROM {account};", mysql_ident(&row.raw)));
        }
    };
    for row in current {
        if !desired.iter().any(|g| g.database.to_lowercase() == row.database.to_lowercase()) {
            revoke(row, &mut out);
        }
    }
    for g in desired.iter().filter(|g| g.access != "custom") {
        let row = current.iter().find(|r| r.database.to_lowercase() == g.database.to_lowercase());
        if row.is_some_and(|r| r.access == g.access) {
            continue;
        }
        if let Some(r) = row {
            revoke(r, &mut out);
        }
        out.push(mysql_grant_sql(user, host, &g.database, &g.access));
    }
    out
}

// ---- PostgreSQL ----

pub fn pg_ident(v: &str) -> String {
    crate::databases::db::names::pg_ident(v)
}

pub fn pg_string(v: &str) -> String {
    format!("'{}'", v.replace('\'', "''"))
}

/// Standard base64 with padding.
pub(crate) fn b64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// The stored form of a password (what psql's \password sends).
pub fn pg_scram_verifier(password: &str, salt: &[u8; 16]) -> String {
    use ring::{digest, hmac, pbkdf2};
    let iterations = 4096u32;
    let mut salted = [0u8; 32];
    let iters = std::num::NonZeroU32::new(iterations).unwrap_or(std::num::NonZeroU32::MIN);
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, iters, salt, password.as_bytes(), &mut salted);
    let key = hmac::Key::new(hmac::HMAC_SHA256, &salted);
    let client = hmac::sign(&key, b"Client Key");
    let stored = digest::digest(&digest::SHA256, client.as_ref());
    let server = hmac::sign(&key, b"Server Key");
    format!("SCRAM-SHA-256${iterations}:{}${}:{}", b64(salt), b64(stored.as_ref()), b64(server.as_ref()))
}

pub fn random_salt() -> [u8; 16] {
    use ring::rand::SecureRandom;
    let mut s = [0u8; 16];
    let _ = ring::rand::SystemRandom::new().fill(&mut s);
    s
}

const PG_KINDS: &[&str] = &["TABLES", "SEQUENCES", "FUNCTIONS"];

pub fn pg_grant_sql(role: &str, database: &str, schemas: &[String], access: &str) -> String {
    let r = pg_ident(role);
    let mut lines = vec![if access == "full" {
        format!("GRANT ALL PRIVILEGES ON DATABASE {} TO {r};", pg_ident(database))
    } else {
        format!("GRANT CONNECT ON DATABASE {} TO {r};", pg_ident(database))
    }];
    for name in schemas {
        let s = pg_ident(name);
        if access == "full" {
            lines.push(format!("GRANT ALL ON SCHEMA {s} TO {r};"));
            for k in PG_KINDS {
                lines.push(format!("GRANT ALL ON ALL {k} IN SCHEMA {s} TO {r};"));
                lines.push(format!("ALTER DEFAULT PRIVILEGES IN SCHEMA {s} GRANT ALL ON {k} TO {r};"));
            }
        } else {
            lines.push(format!("GRANT USAGE ON SCHEMA {s} TO {r};"));
            for k in ["TABLES", "SEQUENCES"] {
                lines.push(format!("GRANT SELECT ON ALL {k} IN SCHEMA {s} TO {r};"));
                lines.push(format!("ALTER DEFAULT PRIVILEGES IN SCHEMA {s} GRANT SELECT ON {k} TO {r};"));
            }
        }
    }
    lines.join("\n")
}

pub fn pg_revoke_sql(role: &str, database: &str, schemas: &[String]) -> String {
    let r = pg_ident(role);
    let mut lines = vec![format!("REVOKE ALL PRIVILEGES ON DATABASE {} FROM {r};", pg_ident(database))];
    for name in schemas {
        let s = pg_ident(name);
        lines.push(format!("REVOKE ALL ON SCHEMA {s} FROM {r};"));
        for k in PG_KINDS {
            lines.push(format!("REVOKE ALL ON ALL {k} IN SCHEMA {s} FROM {r};"));
            lines.push(format!("ALTER DEFAULT PRIVILEGES IN SCHEMA {s} REVOKE ALL ON {k} FROM {r};"));
        }
    }
    lines.join("\n")
}

/// REASSIGN first: what the user owns is kept; DROP OWNED then only removes its rights.
pub fn pg_disown_sql(role: &str) -> String {
    format!("REASSIGN OWNED BY {0} TO CURRENT_USER;\nDROP OWNED BY {0};", pg_ident(role))
}

pub const PG_READ_USERS: &str = "SELECT 'r', rolname, rolsuper, rolcanlogin FROM pg_roles ORDER BY rolname;\n\
SELECT 'a', d.datname, r.rolname, a.privilege_type FROM pg_database d CROSS JOIN LATERAL aclexplode(d.datacl) a JOIN pg_roles r ON r.oid = a.grantee WHERE NOT d.datistemplate AND a.grantee <> d.datdba;\n\
SELECT 'o', d.datname, r.rolname FROM pg_database d JOIN pg_roles r ON r.oid = d.datdba WHERE NOT d.datistemplate;";

pub const PG_TRUSTS_LOGINS: &str = "SELECT 'trust' FROM pg_hba_file_rules WHERE auth_method = 'trust' AND type LIKE 'host%' LIMIT 1;";

pub const PG_SCHEMAS: &str = "SELECT nspname FROM pg_namespace WHERE nspname NOT LIKE 'pg\\_%' AND nspname <> 'information_schema' ORDER BY nspname;";

pub fn classify_pg(privileges: &[&str]) -> String {
    let has = |p: &str| privileges.contains(&p);
    if has("CONNECT") && has("CREATE") && has("TEMPORARY") {
        "full".into()
    } else if has("CONNECT") && privileges.len() == 1 {
        "read".into()
    } else {
        "custom".into()
    }
}

pub fn parse_pg_users(out: &str) -> Vec<User> {
    let mut users: Vec<User> = vec![];
    let mut acls: Vec<(String, String, String)> = vec![];
    let mut owners: Vec<(String, String)> = vec![];
    for line in out.lines() {
        let f: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        match f.as_slice() {
            ["r", a, b, c, ..] if !a.is_empty() => {
                let (superuser, login) = (*b == "t", *c == "t");
                users.push(User { name: a.to_string(), hosts: vec![], protected: superuser || !login || is_protected("postgres", a), kind: (!login).then_some("role"), grants: vec![], server_wide: superuser });
            }
            ["a", a, b, c, ..] if !a.is_empty() && !b.is_empty() && !c.is_empty() => acls.push((a.to_string(), b.to_string(), c.to_string())),
            ["o", a, b, ..] if !a.is_empty() && !b.is_empty() => owners.push((a.to_string(), b.to_string())),
            _ => {}
        }
    }
    for u in &mut users {
        let mut grants: Vec<Grant> = vec![];
        let mine: Vec<&(String, String, String)> = acls.iter().filter(|x| x.1 == u.name).collect();
        let mut dbs: Vec<&String> = mine.iter().map(|x| &x.0).collect();
        dbs.dedup();
        let mut seen = std::collections::HashSet::new();
        for db in dbs {
            if !seen.insert(db.clone()) {
                continue;
            }
            let privileges: Vec<&str> = mine.iter().filter(|x| &x.0 == db).map(|x| x.2.as_str()).collect();
            grants.push(Grant { database: db.clone(), access: classify_pg(&privileges) });
        }
        for (db, role) in &owners {
            if *role == u.name {
                grants.retain(|g| &g.database != db);
                grants.push(Grant { database: db.clone(), access: "custom".into() });
            }
        }
        grants.sort_by(|a, b| a.database.cmp(&b.database));
        u.grants = grants;
    }
    users
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_broken_mysql_user_view_is_read_from_global_priv() {
        // The server's answer, after the client's statement echo is dropped.
        let e = "ERROR 1356 (HY000) at line 1: View 'mysql.user' references invalid table(s) or column(s) or function(s) or definer/invoker of view lack rights to use them";
        assert!(mysql_user_view_broken(e));
        assert!(mysql_user_view_broken("ERROR 1446 (HY000) at line 1: The user specified as a definer ('mariadb.sys'@'localhost') does not exist"));
        assert!(!mysql_user_view_broken("ERROR 1356 (HY000): View 'shop.orders' references invalid table(s)"), "a user's own view");
        assert!(!mysql_user_view_broken("ERROR 2002 (HY000): Can't connect to server on '127.0.0.1'"));
        let sql = mysql_read_sql_global_priv();
        assert!(sql.contains("FROM mysql.global_priv ORDER BY User, Host;") && sql.contains("FROM mysql.db;") && !sql.contains("mysql.user"), "{sql}");
        // What MariaDB 12.3.3 printed for it (checked on a scratch server), plus one db row.
        let out = "u	PUBLIC		N
u	app	localhost	Y
u	devs		N
u	ro	localhost	N
u	root	127.0.0.1	Y
u	root	localhost	Y
d	ro	localhost	shop	Y	Y	N	N	N	N	N	N	N	N	N	N	N	N	N	N	N	N	N
";
        let rows = parse_mysql_rows(out);
        let users = group_mysql_users(out, &rows);
        let names: Vec<&str> = users.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["app", "devs", "ro", "root"], "PUBLIC skipped, the role kept");
        assert!(users[0].server_wide && !users[2].server_wide);
        assert_eq!(users[1].kind, Some("role"));
        assert_eq!(users[2].grants, vec![Grant { database: "shop".into(), access: "read".into() }]);
        assert_eq!(users[3].hosts, ["127.0.0.1", "localhost"]);
        assert!(mysql_user_view_message(e).contains("mariadb-upgrade --force") && mysql_user_view_message(e).ends_with(e));
    }

    #[test]
    fn rules_match_electron() {
        assert!(is_protected("mariadb", "Root") && is_protected("mariadb", "mariadb.sys") && is_protected("postgres", "pg_monitor"));
        assert!(!is_protected("mariadb", "app"));
        assert!(valid_user_name("app_1.x-y") && !valid_user_name(".x") && !valid_user_name(&"a".repeat(33)));
        assert!(valid_mysql_host("192.168.1.%") && !valid_mysql_host("a b"));
        assert!(valid_password("s3cret'\\") && !valid_password("a\nb") && !valid_password(""));
    }

    #[test]
    fn a_user_with_rights_on_a_dropped_database_can_be_saved() {
        let current = [Grant { database: "old_shop".into(), access: "full".into() }];
        let known = |db: &str| db == "blog";
        let both = json!([{ "database": "old_shop", "access": "full" }, { "database": "blog", "access": "read" }]);
        for engine in ["mariadb", "postgres"] {
            let kept = checked_grants(engine, &both, &current, known).unwrap();
            assert_eq!(kept.iter().map(|g| g.database.as_str()).collect::<Vec<_>>(), ["old_shop", "blog"]);
            // A new right, or another level, still needs the database.
            let refused = "There is no database named \"old_shop\" on this server.";
            assert_eq!(checked_grants(engine, &both, &[], known).unwrap_err(), refused);
            assert_eq!(checked_grants(engine, &json!([{ "database": "old_shop", "access": "read" }]), &current, known).unwrap_err(), refused);
        }
    }

    #[test]
    fn a_missing_or_unknown_access_level_names_the_ones_there_are() {
        let said = "Choose an access level for \"shop\": \"access\" is \"full\" (all rights) or \"read\" (read only).";
        for grant in [json!({ "database": "shop" }), json!({ "database": "shop", "access": "ALL" }), json!({ "database": "shop", "privileges": ["SELECT"] })] {
            for engine in ["mariadb", "postgres"] {
                assert_eq!(checked_grants(engine, &json!([grant]), &[], |_| true).unwrap_err(), said, "{grant}");
            }
        }
    }

    #[test]
    fn mysql_sql_and_parsing() {
        assert_eq!(mysql_string(r"a'b\c"), r"'a''b\\c'");
        assert_eq!(mysql_grant_database("abc_dev"), r"`abc\_dev`");
        let out = "u\tapp\tlocalhost\tN\tN\tN\tN\tN\tN\tN\tN\nu\tapp\t127.0.0.1\tN\tN\tN\tN\tN\tN\tN\tN\nu\troot\tlocalhost\tY\tY\tY\tY\tY\tY\tY\tY\nu\t\t\tN\nd\tapp\tlocalhost\tabc\\_dev\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tN\nd\tapp\t127.0.0.1\tabc\\_dev\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tY\tN\nd\tapp\tlocalhost\tshop\tY\tN\tN\tN\tN\tN\tN\tN\tN\tN\tN\tN\tN\tN\tN\tN\tN\tN\tN\n";
        let rows = parse_mysql_rows(out);
        assert_eq!(rows[0].database, "abc_dev");
        let users = group_mysql_users(out, &rows);
        let app = users.iter().find(|u| u.name == "app").unwrap();
        assert_eq!(app.hosts, ["localhost", "127.0.0.1"]);
        assert_eq!(app.grants, [Grant { database: "abc_dev".into(), access: "full".into() }, Grant { database: "shop".into(), access: "custom".into() }], "shop is read on one host only");
        assert!(users.iter().find(|u| u.name == "root").unwrap().protected);
        assert_eq!(users.len(), 2, "MariaDB's PUBLIC/empty role row is skipped");
        let cur: Vec<&MysqlDbRow> = rows.iter().filter(|r| r.host == "localhost").collect();
        // shop is already read on localhost: nothing to do for it; abc_dev is revoked.
        let st = mysql_access_statements("app", "localhost", &cur, &[Grant { database: "shop".into(), access: "read".into() }]);
        assert_eq!(st, ["REVOKE ALL PRIVILEGES ON `abc\\_dev`.* FROM 'app'@'localhost';"]);
        let st = mysql_access_statements("app", "localhost", &cur, &[Grant { database: "shop".into(), access: "full".into() }, Grant { database: "abc_dev".into(), access: "full".into() }]);
        assert_eq!(st, ["REVOKE ALL PRIVILEGES ON `shop`.* FROM 'app'@'localhost';", "GRANT ALL PRIVILEGES ON `shop`.* TO 'app'@'localhost';"]);
        assert_eq!(classify_mysql_row("abc%", &["Y"; 19]), "custom");
    }

    #[test]
    fn pg_parsing_and_scram() {
        let out = "r\tapp\tf\tt\nr\tpostgres\tt\tt\nr\tgrp\tf\tf\na\tshop\tapp\tCONNECT\na\tblog\tapp\tCONNECT\na\tblog\tapp\tCREATE\na\tblog\tapp\tTEMPORARY\no\towned\tapp\n";
        let users = parse_pg_users(out);
        let app = users.iter().find(|u| u.name == "app").unwrap();
        assert!(!app.protected);
        let g: Vec<(&str, &str)> = app.grants.iter().map(|g| (g.database.as_str(), g.access.as_str())).collect();
        assert_eq!(g, [("blog", "full"), ("owned", "custom"), ("shop", "read")]);
        assert!(users.iter().find(|u| u.name == "grp").unwrap().protected);
        // The same verifier Node's crypto gives Electron's pgScramVerifier for this salt.
        let v = pg_scram_verifier("pencil", &[0u8; 16]);
        assert_eq!(v, "SCRAM-SHA-256$4096:AAAAAAAAAAAAAAAAAAAAAA==$cYb24178IFPJfwkjIWWOe5UyMYsPha0jpvVheOzD7fM=:VwyhxkJCO8QGAizhocQO03bRswvgJ9KCi+BMFMz6uvY=");
        assert_eq!(b64(b"ab"), "YWI=");
        assert_eq!(scrub("bad pw s3cret here", &["s3cret"]), "bad pw *** here");
    }
}
