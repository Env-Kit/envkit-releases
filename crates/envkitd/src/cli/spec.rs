//! The command table and an argv parser that behaves like commander 15 (what the Electron CLI
//! uses): same help text (generated from commander itself into `help/`), same `error: …` lines
//! on stderr, exit code 1 for every usage error, `Did you mean …?` suggestions.

use std::collections::HashMap;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Copy)]
pub struct ArgSpec {
    pub name: &'static str,
    pub required: bool,
    pub variadic: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct OptSpec {
    pub short: Option<char>,
    pub long: &'static str,
    /// The `<name>` of an option that takes a value.
    pub value: Option<&'static str>,
    pub default: Option<&'static str>,
}

impl OptSpec {
    fn flags(&self) -> String {
        let mut s = String::new();
        if let Some(c) = self.short {
            s.push_str(&format!("-{c}, "));
        }
        s.push_str(&format!("--{}", self.long));
        if let Some(v) = self.value {
            s.push_str(&format!(" <{v}>"));
        }
        s
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CmdSpec {
    pub name: &'static str,
    pub args: &'static [ArgSpec],
    pub opts: &'static [OptSpec],
    /// php / composer / artisan: everything after the command name belongs to the tool.
    pub passthrough: bool,
    pub subs: &'static [CmdSpec],
    pub help: &'static str,
}

const fn req(name: &'static str) -> ArgSpec {
    ArgSpec { name, required: true, variadic: false }
}
const fn opt(name: &'static str) -> ArgSpec {
    ArgSpec { name, required: false, variadic: false }
}
const fn rest(name: &'static str) -> ArgSpec {
    ArgSpec { name, required: false, variadic: true }
}
const fn req_rest(name: &'static str) -> ArgSpec {
    ArgSpec { name, required: true, variadic: true }
}

const NO_OPTS: &[OptSpec] = &[];

macro_rules! cmd {
    ($name:literal, $file:literal, args: $args:expr) => {
        cmd!($name, $file, args: $args, opts: NO_OPTS)
    };
    ($name:literal, $file:literal, args: $args:expr, opts: $opts:expr) => {
        CmdSpec { name: $name, args: $args, opts: $opts, passthrough: false, subs: &[], help: include_str!(concat!("help/", $file, ".txt")) }
    };
}

macro_rules! tool {
    ($name:literal) => {
        CmdSpec { name: $name, args: &[], opts: NO_OPTS, passthrough: true, subs: &[], help: include_str!(concat!("help/", $name, ".txt")) }
    };
}

const LOGS_SUBS: &[CmdSpec] = &[
    cmd!("list", "logs-list", args: &[]),
    cmd!("tail", "logs-tail", args: &[req("id")], opts: &[OptSpec { short: Some('n'), long: "lines", value: Some("count"), default: Some("50") }]),
    cmd!(
        "search",
        "logs-search",
        args: &[req("query"), req_rest("ids")],
        opts: &[
            OptSpec { short: Some('r'), long: "regex", value: None, default: None },
            OptSpec { short: Some('c'), long: "case-sensitive", value: None, default: None },
            OptSpec { short: Some('m'), long: "max", value: Some("count"), default: Some("200") },
        ]
    ),
];

const CA_SUBS: &[CmdSpec] = &[cmd!("untrust", "ca-untrust", args: &[])];
const PORTS_SUBS: &[CmdSpec] = &[cmd!("enable-low", "ports-enable-low", args: &[])];

/// Declaration order is the order of the root help.
pub const COMMANDS: &[CmdSpec] = &[
    tool!("php"),
    tool!("composer"),
    tool!("artisan"),
    cmd!("init", "init", args: &[]),
    cmd!("sites", "sites", args: &[]),
    cmd!("sites-link", "sites-link", args: &[req("path")], opts: &[OptSpec { short: Some('n'), long: "name", value: Some("name"), default: None }]),
    cmd!("sites-remove", "sites-remove", args: &[req("name")]),
    cmd!("sites-new", "sites-new", args: &[req("name")]),
    cmd!("apply", "apply", args: &[]),
    cmd!("start", "start", args: &[rest("services")]),
    cmd!("stop", "stop", args: &[rest("services")]),
    cmd!("status", "status", args: &[]),
    cmd!("catalog-refresh", "catalog-refresh", args: &[]),
    cmd!("install", "install", args: &[req("service"), req("version")]),
    cmd!("activate", "activate", args: &[req("service"), req("version")]),
    cmd!("update", "update", args: &[req("service"), req("version")]),
    cmd!("uninstall", "uninstall", args: &[req("service"), opt("version")]),
    cmd!("services", "services", args: &[]),
    cmd!("sleep", "sleep", args: &[req("site")]),
    cmd!("wake", "wake", args: &[req("site")], opts: &[OptSpec { short: None, long: "for", value: Some("minutes"), default: None }]),
    cmd!(
        "snapshot",
        "snapshot",
        args: &[req("engine")],
        opts: &[OptSpec { short: None, long: "keep", value: Some("n"), default: None }, OptSpec { short: None, long: "instance", value: Some("version"), default: None }]
    ),
    cmd!("doctor", "doctor", args: &[opt("site")], opts: &[OptSpec { short: None, long: "json", value: None, default: None }]),
    cmd!("boost", "boost", args: &[opt("site")], opts: &[OptSpec { short: None, long: "overwrite", value: None, default: None }]),
    cmd!(
        "task",
        "task",
        args: &[opt("name")],
        opts: &[
            OptSpec { short: Some('s'), long: "site", value: Some("site"), default: None },
            OptSpec { short: Some('y'), long: "yes", value: None, default: None },
        ]
    ),
    CmdSpec { name: "ports", args: &[], opts: NO_OPTS, passthrough: false, subs: PORTS_SUBS, help: include_str!("help/ports.txt") },
    CmdSpec { name: "ca", args: &[], opts: NO_OPTS, passthrough: false, subs: CA_SUBS, help: include_str!("help/ca.txt") },
    CmdSpec { name: "logs", args: &[], opts: NO_OPTS, passthrough: false, subs: LOGS_SUBS, help: include_str!("help/logs.txt") },
];

pub const ROOT_HELP: &str = include_str!("help/root.txt");

#[derive(Debug, Clone, Default)]
pub struct Parsed {
    /// `["sites"]`, `["logs", "tail"]`.
    pub path: Vec<&'static str>,
    pub args: Vec<String>,
    opts: HashMap<&'static str, String>,
}

impl Parsed {
    pub fn flag(&self, long: &str) -> bool {
        self.opts.contains_key(long)
    }
    pub fn value(&self, long: &str) -> Option<&str> {
        self.opts.get(long).map(String::as_str)
    }
    pub fn command(&self) -> String {
        self.path.join(" ")
    }
}

/// What parsing decided: run a command, or print something and exit.
#[derive(Debug)]
pub enum Outcome {
    Run(Parsed),
    Exit { code: i32, stdout: String, stderr: String },
}

fn out(text: &str) -> Outcome {
    Outcome::Exit { code: 0, stdout: text.to_string(), stderr: String::new() }
}
fn err_help(text: &str) -> Outcome {
    Outcome::Exit { code: 1, stdout: String::new(), stderr: text.to_string() }
}
fn error(message: String) -> Outcome {
    Outcome::Exit { code: 1, stdout: String::new(), stderr: format!("error: {message}\n") }
}

/// commander's `editDistance` (optimal string alignment).
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + cost);
            }
        }
    }
    d[a.len()][b.len()]
}

/// commander's `suggestSimilar`: the "(Did you mean …?)" line, with its leading newline.
fn suggest(word: &str, candidates: &[String]) -> String {
    let searching_options = word.starts_with("--");
    let word = if searching_options { &word[2..] } else { word };
    let mut seen: Vec<String> = vec![];
    for c in candidates {
        let c = if searching_options { c.get(2..).unwrap_or("").to_string() } else { c.clone() };
        if !seen.contains(&c) {
            seen.push(c);
        }
    }
    let mut similar: Vec<String> = vec![];
    let mut best = 3usize;
    for c in &seen {
        if c.chars().count() <= 1 {
            continue;
        }
        let dist = edit_distance(word, c);
        let len = word.chars().count().max(c.chars().count());
        let similarity = (len - dist.min(len)) as f64 / len as f64;
        if similarity > 0.4 {
            if dist < best {
                best = dist;
                similar = vec![c.clone()];
            } else if dist == best {
                similar.push(c.clone());
            }
        }
    }
    similar.sort();
    if searching_options {
        similar = similar.into_iter().map(|c| format!("--{c}")).collect();
    }
    match similar.len() {
        0 => String::new(),
        1 => format!("\n(Did you mean {}?)", similar[0]),
        _ => format!("\n(Did you mean one of {}?)", similar.join(", ")),
    }
}

fn unknown_option(arg: &str, cmd: &CmdSpec) -> Outcome {
    let hint = if arg.starts_with("--") {
        let mut names: Vec<String> = vec!["--help".to_string()];
        names.extend(cmd.opts.iter().map(|o| format!("--{}", o.long)));
        let name = arg.split('=').next().unwrap_or(arg);
        suggest(name, &names)
    } else {
        String::new()
    };
    error(format!("unknown option '{}'{hint}", arg.split('=').next().unwrap_or(arg)))
}

fn plural(n: usize, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

fn parse_command(cmd: &'static CmdSpec, path: Vec<&'static str>, args: &[String]) -> Outcome {
    if !cmd.subs.is_empty() {
        return parse_group(cmd, path, args);
    }
    if cmd.passthrough {
        // Only a leading -h/--help is the command's own; everything else (and a leading `--`) is the tool's.
        if matches!(args.first().map(String::as_str), Some("-h" | "--help")) {
            return out(cmd.help);
        }
        let rest = if args.first().map(String::as_str) == Some("--") { &args[1..] } else { args };
        return Outcome::Run(Parsed { path, args: rest.to_vec(), ..Default::default() });
    }
    let mut parsed = Parsed { path, ..Default::default() };
    for o in cmd.opts {
        if let Some(d) = o.default {
            parsed.opts.insert(o.long, d.to_string());
        }
    }
    let mut operands: Vec<String> = vec![];
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if a == "--" {
            operands.extend(args[i..].iter().cloned());
            break;
        }
        if a == "-h" || a == "--help" {
            return out(cmd.help);
        }
        if let Some(long) = a.strip_prefix("--") {
            let (name, inline) = match long.split_once('=') {
                Some((n, v)) => (n, Some(v.to_string())),
                None => (long, None),
            };
            let Some(o) = cmd.opts.iter().find(|o| o.long == name) else { return unknown_option(a, cmd) };
            if o.value.is_some() {
                let v = match inline {
                    Some(v) => v,
                    None if i < args.len() => {
                        i += 1;
                        args[i - 1].clone()
                    }
                    None => return error(format!("option '{}' argument missing", o.flags())),
                };
                parsed.opts.insert(o.long, v);
            } else {
                parsed.opts.insert(o.long, "true".to_string());
            }
        } else if a.len() > 1 && a.starts_with('-') {
            // Short options, possibly bundled (-yn 5) or with an attached value (-n5).
            let chars: Vec<char> = a[1..].chars().collect();
            let mut k = 0;
            while k < chars.len() {
                let Some(o) = cmd.opts.iter().find(|o| o.short == Some(chars[k])) else { return unknown_option(&format!("-{}", chars[k]), cmd) };
                if o.value.is_some() {
                    let attached: String = chars[k + 1..].iter().collect();
                    let v = if !attached.is_empty() {
                        attached
                    } else if i < args.len() {
                        i += 1;
                        args[i - 1].clone()
                    } else {
                        return error(format!("option '{}' argument missing", o.flags()));
                    };
                    parsed.opts.insert(o.long, v);
                    break;
                }
                parsed.opts.insert(o.long, "true".to_string());
                k += 1;
            }
        } else {
            operands.push(a.clone());
        }
    }
    // Arity, in commander's order: missing first, then too many.
    for (idx, spec) in cmd.args.iter().enumerate() {
        if spec.required && operands.len() <= idx {
            return error(format!("missing required argument '{}'", spec.name));
        }
    }
    let variadic = cmd.args.iter().any(|a| a.variadic);
    if !variadic && operands.len() > cmd.args.len() {
        return error(format!(
            "too many arguments for '{}'. Expected {} but got {}: {}.",
            cmd.name,
            plural(cmd.args.len(), "argument"),
            operands.len(),
            operands.join(", ")
        ));
    }
    parsed.args = operands;
    Outcome::Run(parsed)
}

fn parse_group(cmd: &'static CmdSpec, path: Vec<&'static str>, args: &[String]) -> Outcome {
    let Some(first) = args.first() else { return err_help(cmd.help) };
    if first == "-h" || first == "--help" {
        return out(cmd.help);
    }
    if first == "help" {
        return match args.get(1).and_then(|n| cmd.subs.iter().find(|s| s.name == n)) {
            Some(s) => out(s.help),
            None => out(cmd.help),
        };
    }
    if first.starts_with('-') && first != "--" {
        return unknown_option(first, cmd);
    }
    match cmd.subs.iter().find(|s| s.name == first) {
        Some(sub) => {
            let mut p = path;
            p.push(sub.name);
            parse_command(sub, p, &args[1..])
        }
        None => {
            let names: Vec<String> = cmd.subs.iter().map(|s| s.name.to_string()).collect();
            error(format!("unknown command '{first}'{}", suggest(first, &names)))
        }
    }
}

/// Parses argv without the program name.
pub fn parse(argv: &[String]) -> Outcome {
    // The only global options exit at once, so just the first argument can be one.
    let mut i = 0;
    if let Some(a) = argv.first() {
        match a.as_str() {
            "-V" | "--version" => return out(&format!("{VERSION}\n")),
            "-h" | "--help" => return out(ROOT_HELP),
            "--" => i = 1,
            s if s.starts_with('-') && s.len() > 1 => {
                let hint = if s.starts_with("--") { suggest(s.split('=').next().unwrap_or(s), &["--version".to_string(), "--help".to_string()]) } else { String::new() };
                return error(format!("unknown option '{}'{hint}", s.split('=').next().unwrap_or(s)));
            }
            _ => {}
        }
    }
    let Some(name) = argv.get(i) else { return err_help(ROOT_HELP) };
    let rest = &argv[i + 1..];
    if name == "help" {
        return match rest.first() {
            None => out(ROOT_HELP),
            Some(n) => match COMMANDS.iter().find(|c| c.name == n) {
                Some(c) => out(c.help),
                None => err_help(ROOT_HELP),
            },
        };
    }
    match COMMANDS.iter().find(|c| c.name == name) {
        Some(cmd) => parse_command(cmd, vec![cmd.name], rest),
        None => {
            if rest.iter().any(|a| a == "-h" || a == "--help") {
                return out(ROOT_HELP);
            }
            let mut names: Vec<String> = COMMANDS.iter().map(|c| c.name.to_string()).collect();
            names.push("help".to_string());
            error(format!("unknown command '{name}'{}", suggest(name, &names)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Outcome {
        parse(&args.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    fn exit(args: &[&str]) -> (i32, String, String) {
        match run(args) {
            Outcome::Exit { code, stdout, stderr } => (code, stdout, stderr),
            Outcome::Run(p) => panic!("{args:?} ran {p:?}"),
        }
    }

    fn parsed(args: &[&str]) -> Parsed {
        match run(args) {
            Outcome::Run(p) => p,
            other => panic!("{args:?}: {other:?}"),
        }
    }

    // The expected strings below were recorded from commander 15 running the same command table.

    #[test]
    fn version_and_help() {
        assert_eq!(exit(&["-V"]), (0, format!("{VERSION}\n"), String::new()));
        assert_eq!(exit(&["--version"]).1, format!("{VERSION}\n"));
        assert_eq!(exit(&["--help"]), (0, ROOT_HELP.to_string(), String::new()));
        assert_eq!(exit(&["help"]).1, ROOT_HELP);
        assert_eq!(exit(&["sit", "--help"]).1, ROOT_HELP);
        // No command: the help goes to stderr and the exit code is 1.
        assert_eq!(exit(&[]), (1, String::new(), ROOT_HELP.to_string()));
        assert_eq!(exit(&["help", "bogus"]), (1, String::new(), ROOT_HELP.to_string()));
    }

    #[test]
    fn every_command_has_its_help() {
        for c in COMMANDS {
            let (code, stdout, _) = exit(&[c.name, "--help"]);
            assert_eq!(code, 0);
            assert!(stdout.starts_with(&format!("Usage: envkit {}", c.name)), "{}: {stdout}", c.name);
            assert_eq!(exit(&["help", c.name]).1, stdout);
            for s in c.subs {
                assert!(exit(&[c.name, s.name, "-h"]).1.starts_with(&format!("Usage: envkit {} {}", c.name, s.name)));
            }
        }
        assert_eq!(COMMANDS.len(), 27, "24 commands plus the ports, ca and logs groups");
        // The root help lists exactly the commands in the table, in order.
        let listed: Vec<&str> = ROOT_HELP.lines().skip_while(|l| *l != "Commands:").skip(1).filter(|l| l.starts_with("  ") && !l.starts_with("   ")).map(|l| l.split_whitespace().next().unwrap_or("")).collect();
        let mut expected: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
        expected.push("help");
        assert_eq!(listed, expected);
    }

    #[test]
    fn usage_errors() {
        assert_eq!(exit(&["bogus"]), (1, String::new(), "error: unknown command 'bogus'\n(Did you mean logs?)\n".into()));
        assert_eq!(exit(&["bogus2"]).2, "error: unknown command 'bogus2'\n(Did you mean one of boost, logs?)\n");
        assert_eq!(exit(&["logn"]).2, "error: unknown command 'logn'\n(Did you mean logs?)\n");
        assert_eq!(exit(&["sit"]).2, "error: unknown command 'sit'\n(Did you mean one of init, sites?)\n");
        assert_eq!(exit(&["sites-link"]).2, "error: missing required argument 'path'\n");
        assert_eq!(exit(&["install", "a"]).2, "error: missing required argument 'version'\n");
        assert_eq!(exit(&["wake"]).2, "error: missing required argument 'site'\n");
        assert_eq!(exit(&["sites", "--bogus"]).2, "error: unknown option '--bogus'\n");
        assert_eq!(exit(&["start", "-x"]).2, "error: unknown option '-x'\n");
        assert_eq!(exit(&["--bogus", "sites"]).2, "error: unknown option '--bogus'\n");
        assert_eq!(exit(&["-x"]).2, "error: unknown option '-x'\n");
        assert_eq!(exit(&["wake", "x", "--fo"]).2, "error: unknown option '--fo'\n(Did you mean --for?)\n");
        assert_eq!(exit(&["wake", "x", "--for"]).2, "error: option '--for <minutes>' argument missing\n");
        assert_eq!(exit(&["sites-link", "-n"]).2, "error: option '-n, --name <name>' argument missing\n");
        assert_eq!(exit(&["sites", "extra"]).2, "error: too many arguments for 'sites'. Expected 0 arguments but got 1: extra.\n");
        assert_eq!(exit(&["sites-link", "a", "b"]).2, "error: too many arguments for 'sites-link'. Expected 1 argument but got 2: a, b.\n");
        assert_eq!(exit(&["uninstall", "a", "b", "c"]).2, "error: too many arguments for 'uninstall'. Expected 2 arguments but got 3: a, b, c.\n");
        assert_eq!(exit(&["logs", "tail", "a", "b"]).2, "error: too many arguments for 'tail'. Expected 1 argument but got 2: a, b.\n");
        assert_eq!(exit(&["logs", "tail"]).2, "error: missing required argument 'id'\n");
        assert_eq!(exit(&["logs", "search", "q"]).2, "error: missing required argument 'ids'\n");
        assert_eq!(exit(&["logs", "tail", "x", "--lines"]).2, "error: option '-n, --lines <count>' argument missing\n");
        assert_eq!(exit(&["logs", "bogus"]).2, "error: unknown command 'bogus'\n");
        // What EnvKit's own message about ports 80/443 on Linux tells people to run.
        assert_eq!(parsed(&["ports", "enable-low"]).command(), "ports enable-low");
        assert_eq!(parsed(&["ca", "untrust"]).command(), "ca untrust");
        // A command group alone prints its help on stderr.
        let (code, stdout, stderr) = exit(&["logs"]);
        assert_eq!((code, stdout.as_str()), (1, ""));
        assert!(stderr.starts_with("Usage: envkit logs [options] [command]"));
    }

    #[test]
    fn options_and_arguments() {
        let p = parsed(&["wake", "blog", "--for", "5"]);
        assert_eq!((p.command().as_str(), p.args.as_slice(), p.value("for")), ("wake", &["blog".to_string()][..], Some("5")));
        assert_eq!(parsed(&["wake", "blog", "--for=7"]).value("for"), Some("7"));
        assert_eq!(parsed(&["wake", "blog"]).value("for"), None);
        let p = parsed(&["logs", "tail", "nginx.log"]);
        assert_eq!((p.command().as_str(), p.value("lines")), ("logs tail", Some("50")), "default line count");
        assert_eq!(parsed(&["logs", "tail", "x", "-n", "9"]).value("lines"), Some("9"));
        assert_eq!(parsed(&["logs", "tail", "x", "-n9"]).value("lines"), Some("9"));
        let p = parsed(&["logs", "search", "-r", "-c", "-m", "5", "q", "a", "b"]);
        assert!(p.flag("regex") && p.flag("case-sensitive"));
        assert_eq!((p.value("max"), p.args.as_slice()), (Some("5"), &["q".to_string(), "a".to_string(), "b".to_string()][..]));
        assert_eq!(parsed(&["logs", "search", "q", "a"]).value("max"), Some("200"));
        let p = parsed(&["task", "-ys", "blog", "build"]);
        assert!(p.flag("yes"), "bundled short flags");
        assert_eq!((p.value("site"), p.args.as_slice()), (Some("blog"), &["build".to_string()][..]));
        assert!(parsed(&["doctor", "--json", "."]).flag("json"));
        assert!(parsed(&["boost", "--overwrite"]).flag("overwrite"));
        assert_eq!(parsed(&["start"]).args.len(), 0);
        assert_eq!(parsed(&["start", "nginx", "php"]).args, vec!["nginx", "php"]);
        assert_eq!(parsed(&["uninstall", "php"]).args, vec!["php"]);
        // `--` ends option parsing.
        assert_eq!(parsed(&["sites-link", "--", "-weird"]).args, vec!["-weird"]);
    }

    #[test]
    fn php_composer_artisan_pass_everything_through() {
        assert_eq!(parsed(&["php", "-v"]).args, vec!["-v"]);
        assert_eq!(parsed(&["php", "--", "-v"]).args, vec!["-v"], "a leading -- is dropped");
        assert_eq!(parsed(&["composer", "require", "--dev", "x/y"]).args, vec!["require", "--dev", "x/y"]);
        assert_eq!(parsed(&["artisan", "migrate", "--help"]).args, vec!["migrate", "--help"]);
        assert_eq!(exit(&["php", "-h"]).1, exit(&["help", "php"]).1);
        assert_eq!(parsed(&["php"]).args.len(), 0);
    }
}
