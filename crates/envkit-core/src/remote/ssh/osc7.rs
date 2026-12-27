//! OSC 7 ("current working directory") in a terminal's output: `ESC ] 7 ; file://<host><path>`
//! ended by BEL or ST (`ESC \`). EnvKit's shell integration prints it after every command
//! (wrapper.rs), and so do many prompts on their own (VTE's vte.sh, starship, oh-my-zsh). The
//! parser keeps its state between chunks, so a sequence split across two reads is still found.

/// Longest OSC body kept (a path longer than this is dropped, never grown without bound).
const MAX_BODY: usize = 4096;

#[derive(Debug, Default, Clone, Copy, PartialEq)]
enum St {
    #[default]
    Ground,
    Esc,
    /// Inside `ESC ]`.
    Osc,
    /// Inside `ESC ]`, after an ESC (maybe the ST's first byte).
    OscEsc,
}

#[derive(Debug, Default)]
pub struct Parser {
    st: St,
    body: Vec<u8>,
    overflow: bool,
}

/// A working directory a terminal reported: the host part of the URI (may be empty) and the
/// decoded absolute path.
#[derive(Debug, Clone, PartialEq)]
pub struct Cwd {
    pub host: String,
    pub path: String,
}

impl Parser {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds output bytes; returns the working directories reported in them, oldest first.
    pub fn feed(&mut self, data: &[u8]) -> Vec<Cwd> {
        let mut out = Vec::new();
        for &b in data {
            match self.st {
                St::Ground => {
                    if b == 0x1b {
                        self.st = St::Esc;
                    }
                }
                St::Esc => {
                    if b == b']' {
                        self.st = St::Osc;
                        self.body.clear();
                        self.overflow = false;
                    } else if b != 0x1b {
                        self.st = St::Ground;
                    }
                }
                St::Osc => match b {
                    0x07 => self.finish(&mut out),
                    0x1b => self.st = St::OscEsc,
                    // A C1 ST, or a byte no OSC can hold: the sequence was cut off.
                    0x9c => self.finish(&mut out),
                    0x18 | 0x1a => self.st = St::Ground,
                    _ => self.push(b),
                },
                St::OscEsc => {
                    if b == b'\\' {
                        self.finish(&mut out);
                    } else if b == b']' {
                        // A new OSC started without the old one ending.
                        self.st = St::Osc;
                        self.body.clear();
                        self.overflow = false;
                    } else {
                        self.st = St::Ground;
                    }
                }
            }
        }
        out
    }

    fn push(&mut self, b: u8) {
        // Only an OSC 7 is kept past its first bytes.
        if self.body.len() >= 2 && !self.body.starts_with(b"7;") {
            return;
        }
        if self.body.len() >= MAX_BODY {
            self.overflow = true;
            return;
        }
        self.body.push(b);
    }

    fn finish(&mut self, out: &mut Vec<Cwd>) {
        self.st = St::Ground;
        if self.overflow {
            return;
        }
        if let Some(rest) = self.body.strip_prefix(b"7;") {
            if let Some(cwd) = std::str::from_utf8(rest).ok().and_then(parse_uri) {
                out.push(cwd);
            }
        }
        self.body.clear();
    }
}

/// `file://host/some%20dir` → host `host`, path `/some dir`. Only `file:` URIs with an absolute
/// path; the path is percent-decoded and must be valid UTF-8 without NUL.
pub fn parse_uri(uri: &str) -> Option<Cwd> {
    let rest = uri.trim().strip_prefix("file://")?;
    let slash = rest.find('/')?;
    let (host, path) = rest.split_at(slash);
    let path = percent_decode(path)?;
    if path.contains('\0') || !path.starts_with('/') {
        return None;
    }
    Some(Cwd { host: host.to_string(), path })
}

fn percent_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = s.get(i + 1..i + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Whether a reported host is this connection's server: an empty host, `localhost`, or the name
/// the server gave (`hostname`, short or full). A different one came from another machine (an
/// `ssh` inside the terminal) and is not followed. Unknown server name: accepted.
pub fn same_host(reported: &str, server: Option<&str>) -> bool {
    let r = reported.trim().to_ascii_lowercase();
    if r.is_empty() || r == "localhost" {
        return true;
    }
    let Some(server) = server.map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) else { return true };
    let short = |s: &str| s.split('.').next().unwrap_or("").to_string();
    r == server || short(&r) == short(&server)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_bel_and_st_terminated() {
        let mut p = Parser::new();
        let got = p.feed(b"hello\x1b]7;file://box/srv/envkit\x07prompt$ \x1b]7;file://box/etc\x1b\\");
        assert_eq!(got, vec![Cwd { host: "box".into(), path: "/srv/envkit".into() }, Cwd { host: "box".into(), path: "/etc".into() }]);
    }

    #[test]
    fn sequence_split_across_chunks() {
        let mut p = Parser::new();
        assert!(p.feed(b"abc\x1b").is_empty());
        assert!(p.feed(b"]7;file://h").is_empty());
        assert!(p.feed(b"/home/a%20b").is_empty());
        assert_eq!(p.feed(b"\x1b"), vec![]);
        assert_eq!(p.feed(b"\\rest"), vec![Cwd { host: "h".into(), path: "/home/a b".into() }]);
    }

    #[test]
    fn other_oscs_and_bad_uris_ignored() {
        let mut p = Parser::new();
        // A window title (OSC 0), an OSC 7 that isn't a file URI, a relative path, bad escapes.
        assert!(p.feed(b"\x1b]0;user@box: ~\x07\x1b]7;http://x/y\x07\x1b]7;file://hrel\x07\x1b]7;file://h/%zz\x07").is_empty());
        // And the parser still works afterwards.
        assert_eq!(p.feed(b"\x1b]7;file:///tmp\x07"), vec![Cwd { host: String::new(), path: "/tmp".into() }]);
    }

    #[test]
    fn percent_decoding_and_utf8() {
        assert_eq!(parse_uri("file://h/%D9%85%D8%B1%D8%AD%D8%A8%D8%A7/100%25").map(|c| c.path), Some("/مرحبا/100%".into()));
        assert_eq!(parse_uri("file://h/a%00b"), None);
        assert_eq!(parse_uri("file://h/%ff"), None);
    }

    #[test]
    fn overlong_body_dropped() {
        let mut p = Parser::new();
        let mut seq = b"\x1b]7;file://h/".to_vec();
        seq.extend(std::iter::repeat_n(b'a', MAX_BODY + 10));
        seq.push(0x07);
        assert!(p.feed(&seq).is_empty());
        assert_eq!(p.feed(b"\x1b]7;file://h/ok\x07").len(), 1);
    }

    #[test]
    fn foreign_host_is_not_followed() {
        assert!(same_host("", Some("shop-prod")));
        assert!(same_host("localhost", Some("shop-prod")));
        assert!(same_host("shop-prod", Some("shop-prod.example.com")));
        assert!(same_host("SHOP-PROD.example.com", Some("shop-prod")));
        assert!(!same_host("other-box", Some("shop-prod")));
        assert!(same_host("other-box", None));
    }
}
