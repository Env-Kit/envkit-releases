//! The name of a database that is there, made by any program: `my-shop`, `a b`, `متجر`, `--help`.
//! A new database gets one that needs none of this ([`super::validate_name`]). Each place a name
//! goes to has its one writer here: a statement ([`ident`], [`text`]), a program's arguments
//! ([`mysql_client_arg`], [`mysql_dump_args`], [`pg_uri`]) and the disk ([`file_name`]).

use std::path::Path;

fn is_mysql(engine: &str) -> bool {
    matches!(engine, "mariadb" | "mysql")
}

/// What no server gives back as it is, or no list can show on one line, is refused.
pub fn check(engine: &str, name: &str) -> Result<(), String> {
    let why = if name.is_empty() {
        "is empty"
    } else if name.chars().any(char::is_control) {
        "has a line break or another control character"
    } else if (is_mysql(engine) && name.chars().count() > 64) || (!is_mysql(engine) && name.len() > 63) {
        "is longer than a database name can be"
    } else if is_mysql(engine) && name.ends_with(' ') {
        // (The server takes it for the name without the space.)
        "ends with a space"
    } else {
        return Ok(());
    };
    Err(format!("invalid database name {name:?}: it {why}"))
}

/// The name in a statement.
pub fn ident(engine: &str, name: &str) -> String {
    if is_mysql(engine) { format!("`{}`", name.replace('`', "``")) } else { pg_ident(name) }
}

/// A PostgreSQL name. What isn't ASCII goes as `U&"\+01F600"`: psql on Windows reads its command
/// line in the computer's code page.
pub fn pg_ident(name: &str) -> String {
    if name.is_ascii() {
        return format!("\"{}\"", name.replace('"', "\"\""));
    }
    let mut out = String::from("U&\"");
    for c in name.chars() {
        match c {
            '"' => out.push_str("\"\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_ascii() => out.push(c),
            c => out.push_str(&format!("\\+{:06X}", u32::from(c))),
        }
    }
    out + "\""
}

/// The name as a value in a MySQL/MariaDB statement, whatever the server's sql_mode says about
/// backslashes.
pub fn text(name: &str) -> String {
    format!("_utf8mb4 0x{}", hex(name))
}

fn hex(name: &str) -> String {
    name.bytes().map(|b| format!("{b:02x}")).collect()
}

/// A name the server gave as the hex of its UTF-8.
pub fn from_hex(hex: &str) -> String {
    let bytes: Vec<u8> = hex.trim().as_bytes().as_chunks::<2>().0.iter().filter_map(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The database `mysql` / `mariadb` opens. (On its own, `--help` would be an option.)
pub fn mysql_client_arg(name: &str) -> String {
    format!("--database={name}")
}

/// The database `mysqldump` / `mariadb-dump` writes: the last arguments, `name` as
/// [`mysql_dump_name`] gave it.
pub fn mysql_dump_args(name: &str) -> [String; 2] {
    ["--".into(), name.into()]
}

/// How a dump program gets `name`. On Windows some read their command line in the computer's code
/// page (MySQL's, MariaDB's before 10.8): `é` is another name there, and `Ā` is the database `A`.
/// So each way to write one that isn't ASCII is tried with a dump of nothing, whose first lines say
/// which database it opened. `dump`: the program with all its arguments but the name.
pub fn mysql_dump_name(dump: impl Fn() -> std::process::Command, name: &str) -> Result<String, String> {
    if !cfg!(windows) || name.is_ascii() {
        return Ok(name.into());
    }
    let mut said = String::new();
    for spelled in [name.to_string(), in_code_page(name)] {
        let mut cmd = dump();
        cmd.args(["--no-data", "--no-create-info", "--skip-triggers", "--skip-routines", "--skip-events"]).args(mysql_dump_args(&spelled));
        let o = cmd.stdin(std::process::Stdio::null()).output().map_err(|e| super::client_not_started(Path::new(cmd.get_program()), &e))?;
        if o.status.success() && is_dump_of(&String::from_utf8_lossy(&o.stdout), name) {
            return Ok(spelled);
        }
        said = String::from_utf8_lossy(&o.stderr).trim().to_string();
    }
    Err(format!("this version's dump program can't open a database with the name {name:?} {said}").trim_end().into())
}

/// The text whose bytes in this computer's code page are the UTF-8 of `name`.
fn in_code_page(name: &str) -> String {
    crate::base::process::code_page_text(name.as_bytes())
}

/// Whether a mysqldump that starts with `head` says it is of `name`.
fn is_dump_of(head: &str, name: &str) -> bool {
    let of = head.lines().find_map(|l| l.strip_prefix("-- Host: ")?.split_once("Database: ")).map(|(_, d)| d);
    of.is_some_and(|d| d.to_lowercase() == name.to_lowercase())
}

/// The database `psql` / `pg_dump` opens (`-d`), where `a=b` would be a setting and what isn't
/// ASCII would go through the computer's code page. The host, port and user stay their own.
pub fn pg_uri(name: &str) -> String {
    let path: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("postgresql:///{path}")
}

/// The most of a name that is kept readable in a file name.
const LONGEST: usize = 120;

/// The name as one file or folder name, a different one for each database, on every system. A
/// plain name is its own (so 1.0.15's snapshots stay where they are); in others every byte but
/// letters, digits, `-` and `_` is `%XX`: no `..`, no `aux.`, no trailing dot. What differs only by
/// case shares a folder where the disk says so, and is told apart by the sidecar.
pub fn file_name(name: &str) -> String {
    if is_device(name) {
        return format!("%{:02X}{}", name.as_bytes()[0], &name[1..]);
    }
    let mut out = String::new();
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() || b == b'-' || b == b'_' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    if out.len() <= LONGEST {
        return out;
    }
    // (`%x` is no escape, so no other name gives this.)
    let sum = ring::digest::digest(&ring::digest::SHA256, name.as_bytes());
    let sum: String = sum.as_ref()[..12].iter().map(|b| format!("{b:02x}")).collect();
    let mut keep = LONGEST;
    while out.as_bytes()[keep - 2..keep].contains(&b'%') {
        keep -= 1;
    }
    format!("{}%x{sum}", &out[..keep])
}

/// Names Windows keeps for its devices, in every folder and any case.
fn is_device(name: &str) -> bool {
    let l = name.to_ascii_lowercase();
    matches!(l.as_str(), "con" | "prn" | "aux" | "nul") || l.strip_prefix("com").or(l.strip_prefix("lpt")).is_some_and(|n| n.len() == 1 && n.as_bytes()[0].is_ascii_digit())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// Names a server takes, each a trap for a statement, a command line or a disk.
    pub(crate) const NASTY: &[&str] = &[
        "my-shop", "--help", "-e", "a b", " lead", "a.b", "..", ".", "end.", "a`b", "a\"b", "a'b", "a%b", "%2E", "a\\b", "a\\", "a/b", "../../x", "a;b", "$HOME", "%PATH%", "=x", "host=evil", "postgresql://evil/x", "a#b", "a/*b", "aux", "NUL", "com1",
        "Shop.V2", "2048", "متجر", "日本", "é", "Ā",
    ];

    #[test]
    fn a_name_that_exists_is_taken_and_one_no_line_can_show_is_not() {
        for n in NASTY {
            assert_eq!(check("mariadb", n), Ok(()), "{n}");
            assert_eq!(check("postgres", n), Ok(()), "{n}");
        }
        for bad in ["", "a\nb", "a\0b", "a\tb", &"x".repeat(65)] {
            assert!(check("mariadb", bad).is_err() && check("postgres", bad).is_err(), "{bad:?}");
        }
        assert!(check("mariadb", "a ").is_err() && check("postgres", "a ").is_ok());
        assert!(check("mariadb", &"é".repeat(64)).is_ok() && check("postgres", &"é".repeat(32)).is_err());
    }

    #[test]
    fn a_name_never_ends_its_place_in_a_statement() {
        assert_eq!(ident("mariadb", "a`; DROP DATABASE x"), "`a``; DROP DATABASE x`");
        assert_eq!(ident("postgres", "a\"; DROP DATABASE x"), "\"a\"\"; DROP DATABASE x\"");
        assert_eq!(ident("postgres", "é\"\\"), "U&\"\\+0000E9\"\"\\\\\"");
        assert_eq!(ident("postgres", "a\\b"), "\"a\\b\"");
        assert_eq!(text("a'\\"), "_utf8mb4 0x61275c");
        for n in NASTY {
            assert!(pg_ident(n).is_ascii() && text(n).is_ascii());
            assert_eq!(from_hex(&hex(n)), *n);
        }
    }

    #[test]
    fn a_name_is_never_an_option_or_a_setting() {
        for n in NASTY {
            assert!(mysql_client_arg(n).starts_with("--database="));
            assert_eq!(mysql_dump_args(n)[0], "--");
            let uri = pg_uri(n);
            assert!(uri.strip_prefix("postgresql:///").unwrap().bytes().all(|b| b.is_ascii_alphanumeric() || b"-_%".contains(&b)), "{uri}");
        }
        assert_eq!(pg_uri("a b?host=x"), "postgresql:///a%20b%3Fhost%3Dx");
    }

    #[test]
    fn every_name_has_a_file_name_of_its_own() {
        assert_eq!(file_name("shop_1"), "shop_1", "1.0.15's folders");
        assert_eq!(file_name("my-shop"), "my-shop");
        assert_eq!(file_name(".."), "%2E%2E");
        assert_eq!(file_name("aux"), "%61ux");
        assert_eq!(file_name("a b."), "a%20b%2E");
        let long: Vec<String> = ["日".repeat(64), "日".repeat(63), format!("{}本", "日".repeat(63)), "é".repeat(64)].to_vec();
        let all: Vec<&str> = NASTY.iter().copied().chain(long.iter().map(String::as_str)).chain(["a_b", "a-b"]).collect();
        let mut seen = std::collections::BTreeSet::new();
        for n in &all {
            let f = file_name(n);
            assert!(f.len() < 160 && f.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_%".contains(&b)) && !is_device(&f), "{n}: {f}");
            assert!(seen.insert(f.to_lowercase()), "{n}: {f} is another one's too");
        }
    }

    #[test]
    fn a_dump_of_another_database_is_seen() {
        let head = |d: &str| format!("-- MariaDB dump\r\n--\r\n-- Host: 127.0.0.1    Database: {d}\r\n-- ----\r\n");
        assert!(is_dump_of(&head("Ā"), "Ā") && is_dump_of(&head("shop é"), "Shop É"));
        assert!(!is_dump_of(&head("A"), "Ā") && !is_dump_of("-- MySQL dump", "Ā"));
        // (Nothing is started for a plain name.)
        assert_eq!(mysql_dump_name(|| std::process::Command::new("no-such-program"), "my-shop"), Ok("my-shop".into()));
    }
}
