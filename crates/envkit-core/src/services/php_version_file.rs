//! `.php-version`: the PHP a project's folder asks for (`8.4`, `8.4.12` or `php-8.4`).
//!
//! Inside a registered site the site's PHP setting is the only rule, for the browser and the
//! terminal alike. The file counts when a site is added without a version, as a hint on the
//! site's page, and for the bare `php` launcher in a folder that belongs to no site.
//!
//! The file comes with other people's projects, so its text is never trusted: it is read up to
//! [`CAP`] bytes, must be one version and nothing else, and is only ever compared with the
//! versions that are installed. The launchers do the same in their own language and start no
//! program for it on Windows. None of them prints or runs a word of it. A link is not followed:
//! on Windows one can point at another computer, which would then be sent the user's login.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::services::php_shims::{bat_run, bat_say, sh_env, sh_quote, Target};
use crate::services::site_php::pin_match;

pub const FILE: &str = ".php-version";
/// More than any version with its line end; a longer file is something else.
const CAP: u64 = 64;
/// How many folders the `.bat` looks in at a time. A working folder in cmd has under 260
/// characters, so at most 128 folders: four rounds.
const LEVELS: usize = 40;
/// What a Windows folder name can have and cmd compares as text in every code page.
const PLAIN: &str = "!#$%&'()+,-.0123456789;=@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{}~ ";
const BOM: &str = "\u{feff}";

/// The version a file's bytes ask for (`8.4` or `8.4.12`), None for anything else.
pub fn parse(bytes: &[u8]) -> Option<String> {
    if bytes.len() as u64 > CAP {
        return None;
    }
    let text = std::str::from_utf8(bytes).ok()?;
    let text = text.strip_prefix(BOM).unwrap_or(text).trim_matches([' ', '\t', '\r', '\n']);
    let text = text.strip_prefix("php-").unwrap_or(text);
    let parts: Vec<&str> = text.split('.').collect();
    let digits = parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    (digits && matches!(parts.len(), 2 | 3) && parts[0].len() == 1).then(|| text.to_string())
}

/// What the `.php-version` in `dir` asks for. None: no such file, or not one version.
pub fn read(dir: &Path) -> Option<String> {
    let path = dir.join(FILE);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > CAP {
        return None;
    }
    let mut bytes = vec![];
    std::fs::File::open(&path).ok()?.take(CAP + 1).read_to_end(&mut bytes).ok()?;
    parse(&bytes)
}

/// `8.4.27-1` → `8.4.27`, `8.5.0RC1` → `8.5.0`.
fn numbers(version: &str) -> &str {
    let end = version.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(version.len());
    version[..end].trim_end_matches('.')
}

/// `8.4.12` → `8.4`.
fn minor(version: &str) -> Option<&str> {
    let dot = version.find('.')?;
    let end = version[dot + 1..].find('.').map_or(version.len(), |i| dot + 1 + i);
    Some(&version[..end])
}

/// The installed version `wanted` (from [`parse`]) means: that exact one, else one of its
/// major.minor, chosen as a site's `8.4` is (site_php.rs). `installed` has the default last.
pub fn pick<'a>(installed: &'a [String], wanted: &str) -> Option<&'a String> {
    let exact = installed.iter().find(|v| *v == wanted).or_else(|| installed.iter().rev().find(|v| numbers(v) == wanted));
    exact.or_else(|| pin_match(installed, minor(wanted)?))
}

/// What the bare `php` launcher needs to follow the file: every registered site's folder (there
/// the file doesn't count) and, for each text that names an installed version, what to run.
#[derive(Debug, Clone, PartialEq)]
pub struct Follow {
    pub sites: Vec<PathBuf>,
    /// `8.4` (any patch of it) or `8.4.12` (that one, before its `8.4`), digits and dots only.
    pub picks: Vec<(String, Target)>,
    /// Said on stderr when the file asks for a version that isn't here.
    pub note: String,
}

impl Follow {
    pub fn new(sites: Vec<PathBuf>, installed: &[String], target: &dyn Fn(&str) -> Option<Target>) -> Option<Self> {
        let default = installed.last()?;
        let mut texts: Vec<&str> = installed.iter().flat_map(|v| [Some(numbers(v)), minor(numbers(v))]).flatten().filter(|v| v.contains('.')).collect();
        // Exact ones first: the `sh` launchers take the first that matches.
        texts.sort_by_key(|t| (std::cmp::Reverse(t.matches('.').count()), *t));
        texts.dedup();
        let picks = texts.into_iter().filter_map(|t| Some((t.to_string(), target(pick(installed, t)?)?))).collect();
        let note = format!("The {FILE} file for this folder asks for a PHP version that is not installed, so this runs on the default PHP {default}. Install it from Services → PHP.");
        Some(Self { sites, picks, note })
    }
}

/// `if` conditions that hold in `root` and below, for a root the `.bat` can't compare as text
/// (site_routes skips it): its plain parts, at their places, and between them only letters that
/// aren't plain either. Which ones can't be told: `é` and `ü` are the same here, and the folder
/// next to the site then keeps the default PHP. `_ENVKIT_CWD` is the working folder with a `\`.
fn bat_inside(root: &Path) -> String {
    let root = root.to_string_lossy().replace('/', "\\");
    let units: Vec<u16> = format!("{}\\", root.trim_end_matches('\\')).encode_utf16().collect();
    let plain = |u: &u16| matches!(u8::try_from(*u), Ok(b' '..=b'~')) && *u != u16::from(b'"');
    // `for /f` takes the plain letters out: what is left is all of it when there were none.
    let not_plain = PLAIN.replace('%', "%%");
    let (mut out, mut at) = (String::new(), 0);
    while at < units.len() {
        let is = plain(&units[at]);
        let len = units[at..].iter().take_while(|u| plain(u) == is).count();
        let here = format!("%_ENVKIT_CWD:~{at},{len}%");
        if is {
            out.push_str(&format!("if /i \"{here}\"==\"{}\" ", String::from_utf16_lossy(&units[at..at + len]).replace('%', "%%")));
        } else {
            out.push_str(&format!("for /f \"delims={not_plain}\" %%x in (\"{here}\") do if \"%%x\"==\"{here}\" "));
        }
        at += len;
    }
    out
}

/// The `.bat` lines that go to `:envkit_file` when the working folder or one above it has the
/// file. Relative paths: no folder name gets into the command line.
pub(super) fn bat_find() -> String {
    let dirs = (0..LEVELS).map(|n| if n == 0 { ".\\".into() } else { "..\\".repeat(n) }).collect::<Vec<String>>().join(" ");
    let near = format!("for %%D in ({dirs}) do if exist \"%%D{FILE}\" (set \"_ENVKIT_DIR=%%D\"& goto envkit_file)");
    // The rest only in a folder that deep: `C:\` and 40 names of one letter are 83 characters.
    let up = (1..4).map(|n| "..\\".repeat(LEVELS * n)).collect::<Vec<String>>().join(" ");
    let far = format!("if not \"%_ENVKIT_CWD:~{},1%\"==\"\" for %%B in ({up}) do for %%D in ({dirs}) do if exist \"%%B%%D{FILE}\" (set \"_ENVKIT_DIR=%%B%%D\"& goto envkit_file)", 2 + 2 * LEVELS);
    format!("{near}\r\n{far}")
}

/// The `.bat` lines from `:envkit_file` on. What is in the file stays in `for` variables, which
/// cmd puts in after it has read the line, so nothing in it can be a command. `other_sites`: the
/// registered roots no line before this one looked at. `clean` and `exit` are the launcher's own.
pub(super) fn bat_follow(f: &Follow, other_sites: &[&Path], clean: &str, exit: &str) -> Vec<String> {
    let mut l: Vec<String> = vec![":envkit_file".into()];
    l.extend(other_sites.iter().map(|r| bat_inside(r)).filter(|c| !c.is_empty()).map(|c| format!("{c}goto envkit_default")));
    // Its size and attributes: `1` in front makes a size of 0-64 the numbers 10-164, and the
    // first and ninth attribute are `d` for a folder and `l` for a link.
    l.push("set \"_ENVKIT_A=\"".into());
    l.push("set \"_ENVKIT_P=\"".into());
    l.push("set \"_ENVKIT_V=\"".into());
    l.push(format!("for %%F in (\"%_ENVKIT_DIR%{FILE}\") do if 1%%~zF LEQ 1{CAP} set \"_ENVKIT_A=%%~aF\""));
    l.push("if not defined _ENVKIT_A goto envkit_default".into());
    l.push("if not \"%_ENVKIT_A:~0,1%%_ENVKIT_A:~8,1%\"==\"--\" goto envkit_default".into());
    // The four ways one text can start. In a console with a Chinese or Korean code page the byte
    // order mark takes the digit after it along: there such a file counts as no version.
    let ways = |texts: &[String]| ["", "php-", BOM, "\u{feff}php-"].iter().flat_map(|p| texts.iter().map(move |t| format!("{p}{t}"))).collect::<Vec<_>>().join(" ");
    let majors: Vec<String> = (0..10).map(|n| n.to_string()).collect();
    // One line with one word (P=x: anything else), which is digits with one or two dots (V).
    l.push(format!("for /f \"usebackq eol=  tokens=1,2 delims=\t \" %%a in (\"%_ENVKIT_DIR%{FILE}\") do if defined _ENVKIT_P (set \"_ENVKIT_P=x\") else ("));
    l.push("set \"_ENVKIT_P=x\"".into());
    l.push("if \"%%b\"==\"\" for /f \"eol=. tokens=1-3 delims=.\" %%p in (\"%%a\") do (".into());
    l.push(format!("for %%K in ({}) do if \"%%p\"==\"%%K\" (", ways(&majors)));
    l.push("if not \"%%q\"==\"\" if \"%%p.%%q\"==\"%%a\" set \"_ENVKIT_V=1\"".into());
    l.push("if not \"%%r\"==\"\" if \"%%p.%%q.%%r\"==\"%%a\" set \"_ENVKIT_V=1\"".into());
    l.push(")".into());
    l.push("for /f \"eol=0 delims=0123456789\" %%x in (\"%%q%%r\") do set \"_ENVKIT_V=\"".into());
    l.push("if defined _ENVKIT_V (".into());
    l.push("set \"_ENVKIT_P=n\"".into());
    // The exact ones last, so they win.
    for (i, (text, _)) in f.picks.iter().enumerate().rev() {
        let token = if text.matches('.').count() == 1 { "%%p.%%q" } else { "%%a" };
        l.push(format!("for %%K in ({}) do if \"{token}\"==\"%%K\" set \"_ENVKIT_P={}\"", ways(std::slice::from_ref(text)), i + 1));
    }
    l.extend([")", ")", ")"].map(String::from));
    l.extend((1..=f.picks.len()).map(|n| format!("if \"%_ENVKIT_P%\"==\"{n}\" goto envkit_php_{n}")));
    l.push("if not \"%_ENVKIT_P%\"==\"n\" goto envkit_default".into());
    l.push(bat_say(&f.note));
    l.push("goto envkit_default".into());
    for (i, (_, t)) in f.picks.iter().enumerate() {
        l.push(format!(":envkit_php_{}", i + 1));
        l.push(clean.into());
        l.extend(bat_run(t));
        l.push(exit.into());
    }
    l
}

/// The same for the `sh` launchers. `inside`: the lines that leave `_envkit_f` empty in a
/// registered site. `windows`: Git Bash's `/` is its own folder, not a drive, and isn't looked in.
pub(super) fn sh_follow(f: &Follow, inside: Vec<String>, windows: bool, path: &dyn Fn(&Path) -> String) -> Vec<String> {
    let mut l: Vec<String> = vec![
        // `//host` alone would ask the network for a computer of that name.
        "_envkit_f= _envkit_v= _envkit_d=\"${PWD%/}\"".into(),
        "while :; do".into(),
    ];
    let stop = "  [ -n \"$_envkit_d\" ] || break".to_string();
    // `-L` first: `-e` asks for what a link points at.
    let look = format!("  if [ -L \"$_envkit_d/{FILE}\" ] || [ -e \"$_envkit_d/{FILE}\" ]; then _envkit_f=\"$_envkit_d/{FILE}\"; break; fi");
    l.extend(if windows { [stop, look] } else { [look, stop] });
    l.push("  _envkit_d=\"${_envkit_d%/*}\"".into());
    l.push("  case \"$_envkit_d\" in //*/*) ;; //*) break ;; esac".into());
    l.push("done".into());
    if !inside.is_empty() {
        l.push("if [ -n \"$_envkit_f\" ]; then".into());
        l.extend(inside);
        l.push("fi".into());
    }
    l.push("if [ -n \"$_envkit_f\" ] && [ ! -L \"$_envkit_f\" ] && [ -f \"$_envkit_f\" ] && [ -r \"$_envkit_f\" ]; then".into());
    // bash (Git Bash's and macOS's `sh`) reads the few bytes itself: its `read` succeeds only when
    // it got them all or met a NUL, and both mean this is no version file.
    l.push(format!("  if [ -n \"$BASH_VERSION\" ]; then if LC_ALL=C IFS= read -r -d '' -n {} _envkit_v < \"$_envkit_f\"; then _envkit_v=; fi", CAP + 1));
    // dash has no such `read`. The `x` at the end keeps `$( )` from dropping line ends, and a NUL
    // becomes one too.
    l.push(format!("  elif [ \"$(head -c {} \"$_envkit_f\" | wc -c)\" -le {CAP} ]; then _envkit_v=\"$(head -c {CAP} \"$_envkit_f\" | tr '\\000' x; echo x)\"; _envkit_v=\"${{_envkit_v%x}}\"; fi", CAP + 1));
    l.push(format!("  _envkit_v=\"${{_envkit_v#'{BOM}'}}\""));
    l.push("  _envkit_v=\"${_envkit_v#\"${_envkit_v%%[![:space:]]*}\"}\"".into());
    l.push("  _envkit_v=\"${_envkit_v%\"${_envkit_v##*[![:space:]]}\"}\"".into());
    l.push("  _envkit_v=\"${_envkit_v#php-}\"".into());
    l.push("  case \"$_envkit_v\" in".into());
    l.push("    *[!0123456789.]*|*.*.*.*|*..*|.*|*.) ;;".into());
    for (text, t) in &f.picks {
        let any_patch = if text.matches('.').count() == 1 { format!("|{text}.*") } else { String::new() };
        l.push(format!("    {text}{any_patch}) {}exec {} \"$@\" ;;", sh_env(t, path), sh_quote(&path(&t.exe))));
    }
    l.push(format!("    [0123456789].*) printf '%s\\n' {} >&2 ;;", sh_quote(&f.note)));
    l.push("  esac".into());
    l.push("fi".into());
    l
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_version_is_a_version() {
        for (text, want) in [
            ("8.4", "8.4"),
            ("8.4.12\n", "8.4.12"),
            ("php-8.4\r\n", "8.4"),
            (" \t 8.4 \r\n\r\n", "8.4"),
            ("\u{feff}8.4\r\n", "8.4"),
            ("\u{feff}php-8.4.12", "8.4.12"),
        ] {
            assert_eq!(parse(text.as_bytes()).as_deref(), Some(want), "{text:?}");
        }
        for text in ["", "8", "8.", ".8.4", "8..4", "8.4.", concat!("8.4.1", ".2"), "8.4 8.3", "8.4\n8.3", "system", "8.4-dev", "8.4&calc", "%PATH%", "$(id)", "../8.4", "10.1", "８.4", "8.4\0"] {
            assert_eq!(parse(text.as_bytes()), None, "{text:?}");
        }
        assert_eq!(parse(&[0xff, 0xfe, b'8', 0, b'.', 0, b'4', 0]), None, "UTF-16");
        assert_eq!(parse(format!("8.4{}", " ".repeat(62)).as_bytes()), None, "over the cap");
    }

    #[test]
    fn a_file_is_read_and_a_folder_is_not() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(read(tmp.path()), None);
        std::fs::write(tmp.path().join(FILE), "8.4\n").unwrap();
        assert_eq!(read(tmp.path()).as_deref(), Some("8.4"));
        std::fs::remove_file(tmp.path().join(FILE)).unwrap();
        std::fs::create_dir(tmp.path().join(FILE)).unwrap();
        assert_eq!(read(tmp.path()), None);
        #[cfg(unix)]
        {
            std::fs::remove_dir(tmp.path().join(FILE)).unwrap();
            std::fs::write(tmp.path().join("other"), "8.4\n").unwrap();
            std::os::unix::fs::symlink(tmp.path().join("other"), tmp.path().join(FILE)).unwrap();
            assert_eq!(read(tmp.path()), None);
        }
    }

    #[test]
    fn the_exact_patch_comes_before_the_branch() {
        let here = ["8.3.9", "8.4.10", "8.4.27-1", "8.4.3", "8.5.0RC1", "8.3.2"].map(String::from);
        for (wanted, want) in [
            ("8.4.10", Some("8.4.10")),
            ("8.4.27", Some("8.4.27-1")),
            ("8.4.99", Some("8.4.27-1")),
            ("8.4", Some("8.4.27-1")),
            // The default PHP is an 8.3.
            ("8.3", Some("8.3.2")),
            ("8.3.9", Some("8.3.9")),
            ("8.3.50", Some("8.3.2")),
            ("8.5", Some("8.5.0RC1")),
            ("8.2", None),
            ("7.4.33", None),
        ] {
            assert_eq!(pick(&here, wanted).map(String::as_str), want, "{wanted}");
        }
        // Linux's own PHPs.
        assert_eq!(pick(&["8.2", "8.4"].map(String::from), "8.2.30").map(String::as_str), Some("8.2"));
        assert_eq!(pick(&[], "8.4"), None);
    }

    /// A folder the `.bat` can't compare as text is still known to be a site.
    #[test]
    fn a_root_with_other_letters_is_compared_by_its_plain_parts() {
        let other = format!("for /f \"delims={}\" %%x in (\"%_ENVKIT_CWD:~7,2%\") do if \"%%x\"==\"%_ENVKIT_CWD:~7,2%\" ", PLAIN.replace('%', "%%"));
        assert_eq!(bat_inside(Path::new(r"C:\www\éü%x\ab")), format!("if /i \"%_ENVKIT_CWD:~0,7%\"==\"C:\\www\\\" {other}if /i \"%_ENVKIT_CWD:~9,6%\"==\"%%x\\ab\\\" "));
        assert_eq!(bat_inside(Path::new("D:\\")), "if /i \"%_ENVKIT_CWD:~0,3%\"==\"D:\\\" ");
    }

    /// The unix launcher in this system's `sh` (dash on Linux, bash on macOS): `sh` stands in for PHP.
    #[cfg(unix)]
    #[test]
    fn the_unix_launcher_reads_the_file_in_any_sh() {
        use crate::services::php_shims::render_unix;
        let tmp = tempfile::tempdir().unwrap();
        let top = tmp.path().canonicalize().unwrap();
        let (deep, site) = (top.join("a $(id) 'b").join("deep"), top.join("site"));
        for d in [&deep, &site] {
            std::fs::create_dir_all(d).unwrap();
        }
        let target = |v: &str| Some(Target { exe: "/bin/sh".into(), ini: Some(v.into()) });
        let installed = ["8.3.12", "8.3.20", "8.5.1"].map(String::from);
        let follow = Follow::new(vec![site.clone()], &installed, &target).unwrap();
        let launcher = top.join("php");
        std::fs::write(&launcher, render_unix(&target("8.5.1").unwrap(), &[], Some(&follow))).unwrap();
        let run = |cwd: &Path| {
            let out = std::process::Command::new("/bin/sh").arg(&launcher).args(["-c", "echo \"$PHPRC $1\"; exit 3", "x", "a  b"]).current_dir(cwd).env("PWD", cwd).output().unwrap();
            assert_eq!(out.status.code(), Some(3), "{out:?}");
            (String::from_utf8(out.stdout).unwrap(), String::from_utf8(out.stderr).unwrap())
        };
        let ran = |v: &str| format!("{v} a  b\n");
        assert_eq!(run(&deep), (ran("8.5.1"), String::new()));
        for (text, on, noted) in [
            ("8.3.12\n", "8.3.12", false),
            ("php-8.3\r\n", "8.3.20", false),
            ("\u{feff} 8.3.9 \r\n\n", "8.3.20", false),
            ("8.1", "8.5.1", true),
            ("system", "8.5.1", false),
            ("8.3\n8.5", "8.5.1", false),
            ("$(echo 8.3)", "8.5.1", false),
            ("8.3;echo HACKED", "8.5.1", false),
            ("*", "8.5.1", false),
            ("-n", "8.5.1", false),
            ("", "8.5.1", false),
            ("8.3\0junk", "8.5.1", false),
            ("8.3\0", "8.5.1", false),
            (&format!("8.3{}", "\n".repeat(61)), "8.3.20", false),
            (&format!("8.3{}", "\n".repeat(62)), "8.5.1", false),
            (&format!("\u{feff}8.3{}", "\n".repeat(59)), "8.5.1", false),
        ] {
            std::fs::write(top.join(FILE), text).unwrap();
            let said = if noted { format!("{}\n", follow.note) } else { String::new() };
            assert_eq!(run(&deep), (ran(on), said), "{text:?}");
            assert_eq!(run(&site), (ran("8.5.1"), String::new()), "{text:?} above a site");
        }
        std::fs::write(top.join(FILE), "8.3".repeat(100_000)).unwrap();
        assert_eq!(run(&deep), (ran("8.5.1"), String::new()));
        // A link ends the search, wherever it points.
        std::fs::write(top.join(FILE), "8.3").unwrap();
        for to in ["../.php-version", "nowhere"] {
            std::os::unix::fs::symlink(to, deep.join(FILE)).unwrap();
            assert_eq!(run(&deep), (ran("8.5.1"), String::new()), "a link to {to}");
            std::fs::remove_file(deep.join(FILE)).unwrap();
        }
    }
}
