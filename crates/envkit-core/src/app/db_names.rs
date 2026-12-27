//! The names in a user's databases, taken out of an error text before it is reported. Database
//! servers and their tools quote what they talk about (`View 'shop.v_orders' references invalid
//! table(s)`), and a rejected row comes with its values. The kind of thing and the error stay, the
//! name becomes `…`. The servers' own names (`mysql.plugin`) stay: they say what is broken.

use regex::{Captures, Regex};
use std::sync::OnceLock;

/// A text about a database: nothing is changed in any other (`Failed to load view "x"` of a page).
const ABOUT: &str = r"(?i)mysql|mariadb|maria|innodb|postgres|psql|\bpg_|mongo|sqlstate|\bdatabases?\b|\brelations?\b|\bsnapshot|\bdump|\bERROR \d{3,4}\b|envkit:(?:db|mongo|snapshots?|databases)";

/// A quoted name, and more after it (`a`.`b`, "a", "b").
const QUOTED: &str = r#"(?:"(?:[^"\n]|"")*"|'[^'\n]*'|`[^`\n]*`)"#;

fn system(name: &str) -> bool {
    let first = name.trim_start_matches(['.', '/', '\\']).split(['.', '/', '\\', '`', '"']).find(|p| !p.is_empty()).unwrap_or_default().to_lowercase();
    matches!(first.as_str(), "mysql" | "information_schema" | "performance_schema" | "sys" | "postgres" | "template0" | "template1" | "public" | "primary" | "…") || first.starts_with("pg_")
}

/// Not a name: a file's full path (the home folder in it is the caller's), Rust code in a panic.
fn other(name: &str) -> bool {
    let b = name.as_bytes();
    name.starts_with('/') || name.starts_with(r"\\") || (b.len() > 2 && b[1] == b':' && matches!(b[2], b'\\' | b'/')) || name.contains("::")
}

fn hidden(quoted: &str) -> String {
    let Some(q) = quoted.chars().next().filter(|c| matches!(c, '"' | '\'' | '`')) else { return if system(quoted) { quoted.into() } else { "…".into() } };
    let inner = quoted.trim_matches(q);
    // `mysql`.`db` is the server's own; `shop`.`orders` are two names.
    if !system(inner) {
        if let Some((a, b)) = inner.split_once(&format!("{q}.{q}")) {
            return format!("{}.{}", hidden(&format!("{q}{a}{q}")), hidden(&format!("{q}{b}{q}")));
        }
    }
    if inner.is_empty() || system(inner) || other(inner) {
        return quoted.into();
    }
    format!("{q}…{q}")
}

struct Rules {
    about: Regex,
    /// (1: what stays before)(2: quoted names, one or more).
    named: Regex,
    quoted: Regex,
    /// `a` or `a`.`b`.
    backticks: Regex,
    /// (1: stays)(name: the name)(3: stays).
    bare: Vec<Regex>,
    /// (1: stays), and the rest of what matched goes.
    rest: Vec<Regex>,
}

fn rules() -> Option<&'static Rules> {
    static R: OnceLock<Option<Rules>> = OnceLock::new();
    R.get_or_init(|| {
        let all = |list: &[&str]| list.iter().map(|p| Regex::new(p).ok()).collect::<Option<Vec<_>>>();
        let kind = "databases?|schemas?|tables?|views?|relations?|columns?|fields?|constraints?|triggers?|procedures?|functions?|routines?|events?|index|indexes|sequences?|tablespaces?|keys?|collections?|namespaces?|value|exists|from|into|join|update|only|copy|snapshot|export|restore|of";
        Some(Rules {
            about: Regex::new(ABOUT).ok()?,
            named: Regex::new(&format!(r"(?i)(\b(?:{kind})(?: named)?:?\s+)({QUOTED}(?:\s*(?:\.|,|and)\s*{QUOTED})*)")).ok()?,
            quoted: Regex::new(&format!(r"{QUOTED}(?:\.{QUOTED})*")).ok()?,
            backticks: Regex::new(r"`[^`\n]*`(?:\.`[^`\n]*`)*").ok()?,
            bare: all(&[
                // PostgreSQL: permission denied for table orders; must be owner of view v.
                r#"(?i)(\b(?:for|of) (?:table|view|materialized view|foreign table|relation|schema|database|sequence|function|procedure) )(?P<name>[^\s"'`:;,]+)()"#,
                r"(?i)(\bcolumn )(?P<name>[\w.]+)( does not exist)",
                // EnvKit's own lines.
                r"(?i)(\b(?:no|in|roll-back|project|creating|exporting) database )(?P<name>[^\s:…]+)( on | before|:|…)",
                r"(?i)((?:^|[\n:] ?)database )(?P<name>[^\s:]+)( \(|: )",
                // The server's files: ./shop/orders.ibd.
                r#"(?i)()(?P<name>(?:\.[\\/])?[^\s"'`\\/]+[\\/][^\s"'`\\/]+)(\.(?:ibd|frm|sdi|MY[DI]|MA[DI]|TR[GN]|cfg)\b)"#,
                r#"(?i)(['"])(?P<name>\.[\\/][^"'\n]+)(['"])"#,
                // <data>/snapshots/mysql/shop/<id>.sql
                r#"(?i)([\\/]snapshots[\\/]+(?:mysql|mariadb|postgres|postgresql)[\\/]+)(?P<name>[^\\/\n"]+)()"#,
                r#"(?i)(\b(?:mysql|mariadb|postgres|postgresql|mongodb|mongodb\+srv)://[^\s/"']+/)(?P<name>[^\s?"']+)()"#,
                r"(?i)(\b(?:ns|collection|index): )(?P<name>[^\s,}]+)()",
            ])?,
            // SQL and rows, which hold any name and any value.
            rest: all(&[
                r"(?is)(\bnear )'.*?'( at line\b)",
                r"(?i)(\bentry )'.*?'( for key\b)",
                r"(?i)(\bimport )[^\n]*?( into \S)",
                r"(?i)(\bKey )\([^\n]*?\)=\([^\n]*?\)( |$)",
                r"(?i)(\bdup key: )\{[^}\n]*\}()",
                r"(?i)(\bFailing row contains )[^\n]+()",
                r"(?i)(\bCONTEXT:\s+COPY )[^\n]+()",
                r"(?i)(\b(?:LINE \d+|STATEMENT|QUERY|Query was|Command was|Statement):\s*)[^\n]+()",
            ])?,
        })
    })
    .as_ref()
}

/// `text` without the names of the user's databases, tables, views and what is in them.
pub(crate) fn hide(text: &str) -> String {
    let Some(r) = rules() else { return text.to_string() };
    if !r.about.is_match(text) {
        return text.to_string();
    }
    let mut out = text.to_string();
    for re in &r.rest {
        out = re.replace_all(&out, "${1}…${2}").into_owned();
    }
    out = r.named.replace_all(&out, |c: &Captures| format!("{}{}", &c[1], r.quoted.replace_all(&c[2], |q: &Captures| hidden(&q[0])))).into_owned();
    out = r.backticks.replace_all(&out, |c: &Captures| hidden(&c[0])).into_owned();
    for re in &r.bare {
        out = re.replace_all(&out, |c: &Captures| format!("{}{}{}", &c[1], hidden(&c["name"]), &c[3])).into_owned();
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::app::error_report::scrub;

    /// What MySQL, MariaDB, PostgreSQL, MongoDB and EnvKit say, with names nobody else has.
    #[test]
    fn no_name_from_a_database_is_in_a_report() {
        let told = [
            r#"Error occurred in handler for 'envkit:db:drop': Error: The snapshot failed, so nothing was dropped: mariadb-dump.exe: Got error: 1356: "View 'zebra.owl' references invalid table(s) or column(s) or function(s) or definer/invoker of view lack rights to use them" when using LOCK TABLES"#,
            r#"mysqldump: Couldn't execute 'SHOW FIELDS FROM `owl`': View 'zebra.owl' references invalid table(s) or column(s) (1356)"#,
            r"mariadb-dump: Couldn't execute 'show create table `owl`': Table 'zebra.owl' doesn't exist in engine (1932)",
            r"mysqldump: Error 2013: Lost connection to MySQL server during query when dumping table `owl` at row: 12",
            r"ERROR 1049 (42000): Unknown database 'zebra'",
            r"ERROR 1044 (42000): Access denied for user 'root'@'localhost' to database 'zebra'",
            r"ERROR 1062 (23000) at line 4: Duplicate entry 'finch@example.com' for key 'owl.finch'",
            r"ERROR 1062 (23000) at line 4: Duplicate entry 'O'finch' for key 'finch'",
            r"ERROR 1452 (23000) at line 9: Cannot add or update a child row: a foreign key constraint fails (`zebra`.`owl`, CONSTRAINT `finch` FOREIGN KEY (`finch_id`) REFERENCES `owl` (`id`))",
            "ERROR 1064 (42000) at line 2: You have an error in your SQL syntax; check the manual for the right syntax to use near 'zebra VALUES\n('finch', 'owl')' at line 1",
            r"ERROR 1114 (HY000) at line 908293: The table 'owl' is full",
            r"ERROR 1010 (HY000) at line 1: Error dropping database (can't rmdir './zebra', errno: 41 'Directory not empty')",
            r"[ERROR] InnoDB: Cannot open datafile for read-only: './zebra/owl.ibd' OS error: 71",
            r"[ERROR] InnoDB: Operating system error number 2 in a file operation. .\zebra\owl.ibd",
            r#"Error occurred in handler for 'envkit:db:import': Error: Failed to import zebra (1).sql into "zebra": ERROR 1050 (42S01) at line 3: Table 'owl' already exists"#,
            r#"Failed to snapshot "zebra": pg_dump: error: query failed: ERROR:  permission denied for table owl"#,
            "pg_dump: detail: Query was: LOCK TABLE public.owl IN ACCESS SHARE MODE",
            r#"pg_dump: error: connection to server at "127.0.0.1", port 5432 failed: FATAL:  database "zebra" does not exist"#,
            r#"psql:x.sql:3: ERROR:  relation "owl" already exists"#,
            "psql:x.sql:9: ERROR:  duplicate key value violates unique constraint \"finch\"\nDETAIL:  Key (finch)=(finch@example.com) already exists.\nCONTEXT:  COPY owl, line 3, column finch: \"finch\"",
            "psql: ERROR:  column owl.finch does not exist\nLINE 1: SELECT finch FROM owl",
            r#"DROP DATABASE IF EXISTS "zebra": ERROR:  database "zebra" is being accessed by other users"#,
            r#"Snapshot 20261224-101500 of "zebra" can't be restored: the dump ends before the database does (its last line is missing). Nothing was changed. What it has can still be imported from C:\ProgramData\envkit\snapshots\mysql\zebra\20261224-101500.sql"#,
            r#"Couldn't copy "zebra" into "owl": the dump ends before the database does (its last line is missing)"#,
            "/data/snapshots/postgres/zebra/20261224.sql.part: No space left on device",
            "There is no database zebra on MySQL.",
            "database zebra: ERROR 1045 (28000): Access denied",
            "SQLSTATE[HY000] [1045] mysql://root@127.0.0.1:3306/zebra",
            "MongoServerError: E11000 duplicate key error collection: zebra.owl index: finch_1 dup key: { finch: \"finch@example.com\" }",
        ];
        for text in told {
            let out = scrub(text);
            assert!(!["zebra", "owl", "finch"].iter().any(|n| out.contains(n)), "{text}\n→ {out}");
        }
    }

    /// What is wrong stays readable, and no other text changes.
    #[test]
    fn the_error_itself_stays() {
        assert_eq!(scrub("ERROR 1356 (HY000): View 'shop.v' references invalid table(s)"), "ERROR 1356 (HY000): View '…' references invalid table(s)");
        for same in [
            "[ERROR] Can't open and lock privilege tables: Table 'mysql.servers' doesn't exist",
            "[ERROR] Fatal error: Can't open and lock privilege tables: Table `mysql`.`db` doesn't exist",
            r#"[ERROR] unknown variable 'default-character-set=utf8'"#,
            r"mysqld: Can't create directory 'C:\ProgramData\envkit\data\mysql\' (OS errno 17 - File exists)",
            "FATAL:  data directory \"/data/postgres\" has invalid permissions\nDETAIL:  Permissions should be u=rwx (0700) or u=rwx,g=rx (0750).",
            "FATAL:  the database system is starting up",
            "panic: called `Option::unwrap()` on a `None` value",
            r#"Failed to load view "Settings" from 'index.js'"#,
            "MySQL is not running; start it first",
        ] {
            assert_eq!(scrub(same), same);
        }
    }
}
