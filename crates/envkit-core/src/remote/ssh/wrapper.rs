//! The remote commands of a terminal tab.
//!
//! **Shell integration** (on by default, per session): instead of a plain login shell the PTY
//! runs a small POSIX script that starts the user's own shell with EnvKit's prompt hook, which
//! prints OSC 7 (the folder) after every command. bash gets an rc file that does what a login
//! shell does (/etc/profile, then ~/.bash_profile, ~/.bash_login or ~/.profile) and adds the
//! hook; zsh gets a ZDOTDIR whose files source the user's real ones. Both live in a `mktemp -d`
//! folder the shell deletes as soon as it has read them: nothing of the user's is edited and
//! nothing stays on the server. Other shells (fish, sh, ksh...) start as a plain login shell.
//! The message of the day is printed as sshd would for a login.
//!
//! The command reaches the server as the argument of the user's login shell (`$SHELL -c`), which
//! may be fish or csh: it is `exec /bin/sh -c '<script>'`, and the script holds no single quote.
//!
//! **Folder probe** (fallback when no OSC 7 arrives): the PTY is opened with
//! `LC_ENVKIT_TAB=<token>` (sshd's default AcceptEnv passes `LC_*`); a separate exec channel on
//! the same connection finds the oldest process carrying it and reads `/proc/<pid>/cwd`.

/// The script run under `/bin/sh` (no single quotes in it: see the module docs).
const SCRIPT: &str = r#"s=${SHELL:-/bin/sh}
[ -r /run/motd.dynamic ] && cat /run/motd.dynamic
[ -r /etc/motd ] && cat /etc/motd
d=$(mktemp -d 2>/dev/null) || d=
case "${s##*/}" in
bash)
  if [ -n "$d" ]; then
    cat > "$d/rc" <<"ENVKIT_EOF"
[ -r /etc/profile ] && . /etc/profile
if [ -r ~/.bash_profile ]; then . ~/.bash_profile; elif [ -r ~/.bash_login ]; then . ~/.bash_login; elif [ -r ~/.profile ]; then . ~/.profile; fi
__envkit_osc7() { local p="${PWD//\%/%25}"; p="${p// /%20}"; printf "\033]7;file://%s%s\007" "${HOSTNAME:-}" "$p"; }
case ";${PROMPT_COMMAND:-};" in *";__envkit_osc7;"*) ;; *) PROMPT_COMMAND="__envkit_osc7${PROMPT_COMMAND:+;$PROMPT_COMMAND}" ;; esac
rm -rf -- "${BASH_SOURCE[0]%/*}"
ENVKIT_EOF
    exec "$s" --rcfile "$d/rc" -i
  fi ;;
zsh)
  if [ -n "$d" ]; then
    cat > "$d/.zshenv" <<"ENVKIT_EOF"
__envkit_d=$ZDOTDIR; ZDOTDIR=$HOME; [ -r ~/.zshenv ] && . ~/.zshenv; ZDOTDIR=$__envkit_d
ENVKIT_EOF
    cat > "$d/.zprofile" <<"ENVKIT_EOF"
ZDOTDIR=$HOME; [ -r ~/.zprofile ] && . ~/.zprofile; ZDOTDIR=$__envkit_d
ENVKIT_EOF
    cat > "$d/.zshrc" <<"ENVKIT_EOF"
ZDOTDIR=$HOME; [ -r ~/.zshrc ] && . ~/.zshrc; ZDOTDIR=$__envkit_d
__envkit_osc7() { local p=${PWD//\%/%25}; p=${p// /%20}; printf "\033]7;file://%s%s\007" "${HOST:-}" "$p"; }
typeset -ga precmd_functions; precmd_functions+=(__envkit_osc7)
ENVKIT_EOF
    cat > "$d/.zlogin" <<"ENVKIT_EOF"
ZDOTDIR=$HOME; [ -r ~/.zlogin ] && . ~/.zlogin; rm -rf -- "$__envkit_d"; unset __envkit_d
ENVKIT_EOF
    ZDOTDIR=$d exec "$s" -l
  fi ;;
esac
[ -n "$d" ] && rm -rf -- "$d"
exec "$s" -l"#;

/// The PTY command with shell integration (`startup_dir`: `cd` there first, when it exists).
pub fn integrated_command(startup_dir: Option<&str>) -> String {
    let cd = startup_dir.map(cd_line).unwrap_or_default();
    format!("exec /bin/sh -c '{cd}{SCRIPT}'")
}

/// The PTY command without integration but with a startup folder (`None`: no command at all,
/// the server's normal login shell is requested).
pub fn plain_command(startup_dir: Option<&str>) -> Option<String> {
    let dir = startup_dir?;
    Some(format!("exec /bin/sh -c '{}[ -r /etc/motd ] && cat /etc/motd; exec \"${{SHELL:-/bin/sh}}\" -l'", cd_line(dir)))
}

/// `cd` into a folder before the shell starts (`~/x` stays relative to the home folder). The
/// folder is a double-quoted word inside the single-quoted script, so `"`, `\`, `$` and
/// backticks are escaped and a single quote is refused (None).
fn cd_line(dir: &str) -> String {
    if dir.contains('\'') || dir.contains('\n') || dir.contains('\0') {
        return String::new();
    }
    let (prefix, rest) = match dir.strip_prefix("~/") {
        Some(r) => ("$HOME/", r),
        None if dir == "~" => ("$HOME", ""),
        None => ("", dir),
    };
    let esc: String = rest.chars().flat_map(|c| if matches!(c, '"' | '\\' | '$' | '`') { vec!['\\', c] } else { vec![c] }).collect();
    format!("cd \"{prefix}{esc}\" 2>/dev/null\n")
}

/// The env var the PTY gets so the probe can find its shell.
pub const TAB_ENV: &str = "LC_ENVKIT_TAB";

/// The probe: the folder of the oldest process carrying `LC_ENVKIT_TAB=<token>` (Linux /proc).
/// `token` is EnvKit's own hex string.
pub fn cwd_probe(token: &str) -> String {
    let token: String = token.chars().filter(char::is_ascii_alphanumeric).collect();
    format!("p=$(grep -lsz \"^{TAB_ENV}={token}$\" /proc/[0-9]*/environ 2>/dev/null | sed -n \"s#^/proc/\\([0-9]*\\)/environ\\$#\\1#p\" | sort -n | head -n 1); [ -n \"$p\" ] && readlink \"/proc/$p/cwd\"")
}

/// The probe's answer: an absolute path on its first line.
pub fn parse_probe(out: &str) -> Option<String> {
    let line = out.lines().next()?.trim_end_matches('\r');
    (line.starts_with('/') && !line.contains('\0')).then(|| line.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_survives_single_quoting() {
        assert!(!SCRIPT.contains('\''));
        let c = integrated_command(Some("/srv/envkit/shop"));
        assert!(c.starts_with("exec /bin/sh -c 'cd \"/srv/envkit/shop\" 2>/dev/null\n"));
        assert!(c.ends_with("exec \"$s\" -l'"));
        // Exactly the two single quotes around the script.
        assert_eq!(c.matches('\'').count(), 2);
    }

    #[test]
    fn startup_folder_quoting() {
        assert_eq!(cd_line("~/my app"), "cd \"$HOME/my app\" 2>/dev/null\n");
        assert_eq!(cd_line("/srv/$x/`y`\"z"), "cd \"/srv/\\$x/\\`y\\`\\\"z\" 2>/dev/null\n");
        assert_eq!(cd_line("/it's"), "");
        assert_eq!(plain_command(None), None);
        assert_eq!(plain_command(Some("/it's")).map(|c| c.matches('\'').count()), Some(2));
    }

    #[test]
    fn probe_is_quoted_and_parsed() {
        let p = cwd_probe("ab12'; rm -rf /");
        assert!(p.contains("LC_ENVKIT_TAB=ab12rmrf$"));
        assert_eq!(parse_probe("/srv/envkit/shop\n"), Some("/srv/envkit/shop".into()));
        assert_eq!(parse_probe("/root\r\n"), Some("/root".into()));
        assert_eq!(parse_probe(""), None);
        assert_eq!(parse_probe("readlink: missing operand"), None);
    }
}
