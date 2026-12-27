//! Git profiles (Tools → Git profiles, Site → Git → Identity; Env-Kit/envkit-releases#212): named
//! Git identities (user.name, user.email, an optional SSH key, an optional signing key and an
//! optional remote pattern such as `github.com/acme/*`) kept in `<data>/git-profiles.json`.
//!
//! A profile is applied to a site's repository by writing only these keys into the repository's
//! own config (`git config --local`): user.name, user.email, core.sshCommand (`ssh -i <key> -o
//! IdentitiesOnly=yes`) when it has a key, and user.signingkey / gpg.format / commit.gpgsign when
//! it has a signing key. What each key held before is recorded next to the profiles, so "Revert"
//! puts exactly those keys back and touches nothing else; a key the user changed by hand after
//! EnvKit wrote it is left as it is. The default profile does the same with `--global`
//! (`~/.gitconfig`), and only after the window has shown the before/after and the user confirmed.
//!
//! Nothing here reads a private key: a profile names the key's path, the window shows the `.pub`
//! next to it, and a generated key is made in-process (ed25519, `ssh_keys::generate_key`) into
//! `~/.ssh`, never overwriting a file. No secret goes into config.toml or the profiles file.
//!
//! A remote that matches a profile's pattern in a repository with no identity of its own is only
//! offered (`suggestion`), never applied on its own.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::engine::Engine;
use crate::api::ops::{Entitlement, OpDef, OpError};

const fn op(name: &'static str, summary: &'static str, mutates: bool, params: &'static [&'static str]) -> OpDef {
    OpDef { name, summary, mutates, entitlement: Entitlement::Free, params }
}

pub const OPS: &[OpDef] = &[
    op("gitProfiles.list", "Git profiles (Tools → Git profiles): each profile's name, user.name, user.email, SSH key path and its public key line, signing key and remote pattern, plus which one is the global default", false, &[]),
    op("gitProfiles.save", "Add or change a Git profile: {id? (empty = new), label, userName, userEmail, sshKey? (path of a private key), signingKey?, pattern? (e.g. github.com/acme/*)}; returns the list", true, &["profile:json"]),
    op("gitProfiles.remove", "Remove a Git profile (refused while a site or the global config uses it; revert those first). Its key files stay", true, &["id"]),
    op("gitProfiles.generateKey", "Make a new ed25519 SSH key in ~/.ssh (envkit_<label>_ed25519, never overwriting a file); returns its path and public key line", true, &["label", "comment?"]),
    op("gitProfiles.siteIdentity", "The identity git uses in a site's repository: user.name/user.email and where they come from, the applied profile, the origin URL and a profile whose pattern matches it (offered, never applied on its own)", false, &["name"]),
    op("gitProfiles.applyToSite", "Write a profile into the site repository's own git config (user.name, user.email, core.sshCommand, signing keys); a profile applied before is reverted first. Reversible with gitProfiles.revertSite", true, &["name", "id"]),
    op("gitProfiles.revertSite", "Put back the git config keys EnvKit set in the site's repository (a key changed by hand since is kept)", true, &["name"]),
    op("gitProfiles.setDefault", "Make a profile the global identity (~/.gitconfig). Without confirm=true only answers the before/after; with it writes the keys", true, &["id", "confirm:boolean?"]),
    op("gitProfiles.clearDefault", "Put back the global git config keys the default profile set. Without confirm=true only answers the before/after", true, &["confirm:boolean?"]),
];

pub fn is_op(name: &str) -> bool {
    OPS.iter().any(|o| o.name == name)
}

// ── the profiles file ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    #[serde(default)]
    pub id: String,
    pub label: String,
    pub user_name: String,
    pub user_email: String,
    /// The private key's path (never its contents).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
}

/// One key EnvKit wrote: what it held before (all values, in order; empty = unset) and what EnvKit set.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct KeyChange {
    pub before: Vec<String>,
    pub after: String,
}

/// A profile applied to one config file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Applied {
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    pub keys: BTreeMap<String, KeyChange>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Store {
    #[serde(default)]
    pub profiles: Vec<Profile>,
    /// By the repository's common git dir (a worktree shares its parent's config).
    #[serde(default)]
    pub applied: BTreeMap<String, Applied>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub global: Option<Applied>,
    /// The identity found in `~/.gitconfig` was taken in as a profile (`import_global`); set once,
    /// so a user who removes that profile doesn't get it back.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub imported_global: bool,
}

pub fn store_path(data_root: &Path) -> PathBuf {
    data_root.join("git-profiles.json")
}

static LOCK: Mutex<()> = Mutex::new(());

/// The stored profiles. A missing file is an empty store; a file that exists but can't be read or
/// parsed is an error (a copy goes to `git-profiles.json.bak`), so the next save can't overwrite it.
pub fn load(data_root: &Path) -> Result<Store, String> {
    let path = store_path(data_root);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Store::default()),
        Err(e) => return Err(format!("Could not read the Git profiles ({}): {e}", path.display())),
    };
    serde_json::from_str(&text).map_err(|e| {
        let mut bak = path.as_os_str().to_owned();
        bak.push(".bak");
        let kept = std::fs::write(&bak, &text).is_ok();
        format!("The Git profiles file {} is damaged ({e}).{} Fix or remove it; EnvKit won't overwrite it.", path.display(), if kept { " A copy was kept as git-profiles.json.bak." } else { "" })
    })
}

pub fn save(data_root: &Path, store: &Store) -> Result<(), String> {
    let text = serde_json::to_string_pretty(store).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic(&store_path(data_root), text.as_bytes()).map_err(|e| format!("Could not save the Git profiles: {e}"))
}

fn one_line(v: &str) -> bool {
    !v.contains(['\n', '\r', '\0'])
}

/// A profile as the user typed it, trimmed and checked. The SSH key must be a private key file
/// that exists (its `.pub` is accepted and read as the key next to it).
pub fn validate(mut p: Profile) -> Result<Profile, String> {
    let trim = |s: &mut String| *s = s.trim().to_string();
    trim(&mut p.label);
    trim(&mut p.user_name);
    trim(&mut p.user_email);
    let opt = |o: Option<String>| o.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    p.ssh_key = opt(p.ssh_key);
    p.signing_key = opt(p.signing_key);
    p.pattern = opt(p.pattern);
    if p.label.is_empty() {
        return Err("Give the profile a name.".into());
    }
    if p.user_name.is_empty() {
        return Err("Enter the name for commits (user.name).".into());
    }
    for (what, v) in [("name", Some(&p.user_name)), ("email", Some(&p.user_email)), ("signing key", p.signing_key.as_ref())] {
        if v.is_some_and(|v| v.starts_with('-')) {
            return Err(format!("The {what} can't start with a dash."));
        }
    }
    if !p.user_email.contains('@') || p.user_email.contains(char::is_whitespace) {
        return Err("Enter the email for commits (user.email).".into());
    }
    for v in [Some(&p.label), Some(&p.user_name), Some(&p.user_email), p.ssh_key.as_ref(), p.signing_key.as_ref(), p.pattern.as_ref()].into_iter().flatten() {
        if !one_line(v) {
            return Err("A profile value can't span lines.".into());
        }
    }
    if let Some(k) = &p.ssh_key {
        if key_text_not_path(k) {
            return Err("That is the key's fingerprint or public key text, not its file — pick the private key file (for example ~/.ssh/id_ed25519, the one without .pub).".into());
        }
        let mut path = PathBuf::from(k);
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pub")) {
            path.set_extension("");
        }
        if !path.is_file() {
            return Err(format!("No SSH key at {} — pick the private key file (the one without .pub).", path.display()));
        }
        p.ssh_key = Some(path.to_string_lossy().into_owned());
    }
    if p.pattern.as_ref().is_some_and(|s| s.contains(char::is_whitespace)) {
        return Err("A remote pattern has no spaces (for example github.com/acme/*).".into());
    }
    Ok(p)
}

/// A key's fingerprint (`SHA256:…`, `MD5:…`, as GitHub or `ssh-add -l` show it) or its public key
/// line (`ssh-ed25519 AAAA…`) pasted where the key's file path belongs.
fn key_text_not_path(v: &str) -> bool {
    let v = v.trim();
    let fp = ["SHA256:", "MD5:"].iter().any(|p| v.len() > p.len() && v[..p.len()].eq_ignore_ascii_case(p));
    let line = ["ssh-", "ecdsa-", "sk-ssh-", "sk-ecdsa-"].iter().any(|p| v.starts_with(p)) && v.contains(' ');
    fp || line
}

/// The `.pub` line next to a private key (the only key file EnvKit reads).
pub fn public_key(private: &Path) -> Option<String> {
    let mut pubf = private.as_os_str().to_owned();
    pubf.push(".pub");
    let text = std::fs::read_to_string(PathBuf::from(pubf)).ok()?;
    let line = text.lines().next()?.trim().to_string();
    let known = ["ssh-", "ecdsa-", "sk-ssh-", "sk-ecdsa-"].iter().any(|p| line.starts_with(p));
    (known && line.len() < 16 * 1024).then_some(line)
}

fn slug(label: &str) -> String {
    let s: String = label.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let s = s.split('-').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("-");
    if s.is_empty() { "profile".into() } else { s.chars().take(40).collect() }
}

/// A new ed25519 key `envkit_<label>_ed25519` (+ `.pub`) in `ssh_dir`; an existing file of that
/// name is never replaced (`_2`, `_3`, … instead). Answers the private key's path and the public line.
pub fn generate_key(ssh_dir: &Path, label: &str, comment: &str) -> Result<(PathBuf, String), String> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let base = format!("envkit_{}_ed25519", slug(label));
    if !ssh_dir.exists() {
        std::fs::create_dir_all(ssh_dir).map_err(|e| format!("Could not make {}: {e}", ssh_dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(ssh_dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    // Reserve both names with create_new (fails when either exists, also across processes); the
    // reserved files are then replaced by the real content. Anything we created goes on a failure.
    let reserve = |p: &Path| std::fs::OpenOptions::new().write(true).create_new(true).open(p).map(drop);
    let pub_of = |p: &Path| {
        let mut f = p.as_os_str().to_owned();
        f.push(".pub");
        PathBuf::from(f)
    };
    let mut chosen = None;
    for path in std::iter::once(ssh_dir.join(&base)).chain((2..100).map(|n| ssh_dir.join(format!("{base}_{n}")))) {
        let pubf = pub_of(&path);
        match reserve(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Could not save the SSH key: {e}")),
        }
        match reserve(&pubf) {
            Ok(()) => {
                chosen = Some((path, pubf));
                break;
            }
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                if e.kind() == std::io::ErrorKind::AlreadyExists {
                    continue;
                }
                return Err(format!("Could not save the SSH key: {e}"));
            }
        }
    }
    let (path, pubf) = chosen.ok_or("Too many keys with this name in ~/.ssh.")?;
    let cleanup = |e: String| {
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&pubf);
        e
    };
    // The key's own comment (public line and private file): the profile's email, else
    // "<label> (EnvKit)"; never the deploy keys' `envkit-deploy`.
    let comment: String = comment.chars().filter(|c| !c.is_control()).collect();
    let comment = if comment.trim().is_empty() { format!("{} (EnvKit)", label.trim()) } else { comment.trim().to_string() };
    let (private, line) = crate::base::ssh_keys::generate_key_with(&comment).map_err(cleanup)?;
    crate::base::atomic::write_atomic_mode(&path, private.as_bytes(), Some(0o600)).map_err(|e| cleanup(format!("Could not save the SSH key: {e}")))?;
    crate::base::atomic::write_atomic_mode(&pubf, format!("{line}\n").as_bytes(), Some(0o644)).map_err(|e| cleanup(format!("Could not save the SSH key: {e}")))?;
    Ok((path, line))
}

// ── which keys a profile writes ──────────────────────────────────────────────

/// `ssh -i '<key>' -o IdentitiesOnly=yes`: git runs it through sh (Git for Windows' too), so the
/// path is single-quoted with forward slashes.
pub fn ssh_command(key: &str) -> String {
    let p = key.replace('\\', "/").replace('\'', "'\\''");
    format!("ssh -i '{p}' -o IdentitiesOnly=yes")
}

/// An SSH signing key (a key file, a `key::` literal or a public key line), else a GPG key id.
fn is_ssh_signing(key: &str) -> bool {
    let k = key.trim();
    k.starts_with("key::") || k.starts_with("ssh-") || k.starts_with("ecdsa-") || k.starts_with("sk-") || k.contains('/') || k.contains('\\') || k.ends_with(".pub")
}

/// The keys a profile sets, in the order they are written.
pub fn desired(p: &Profile) -> Vec<(&'static str, String)> {
    let mut out = vec![("user.name", p.user_name.clone()), ("user.email", p.user_email.clone())];
    if let Some(k) = &p.ssh_key {
        out.push(("core.sshCommand", ssh_command(k)));
    }
    if let Some(s) = &p.signing_key {
        out.push(("user.signingkey", s.clone()));
        if is_ssh_signing(s) {
            out.push(("gpg.format", "ssh".into()));
        }
        out.push(("commit.gpgsign", "true".into()));
    }
    out
}

// ── running git config ───────────────────────────────────────────────────────

/// The git to run, and (tests only) a global config file in place of `~/.gitconfig`.
#[derive(Debug, Clone)]
pub struct Git {
    pub exe: PathBuf,
    pub global_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Scope {
    Local(PathBuf),
    Global,
}

impl Git {
    pub fn new(exe: PathBuf) -> Self {
        Self { exe, global_file: None }
    }

    fn run(&self, dir: Option<&Path>, args: &[&str]) -> Result<(Option<i32>, String, String), String> {
        let mut cmd = crate::base::process::std_command(&self.exe);
        if let Some(d) = dir {
            cmd.arg("-C").arg(d);
        }
        cmd.args(args).env("GIT_TERMINAL_PROMPT", "0").stdin(std::process::Stdio::null());
        if let Some(g) = &self.global_file {
            cmd.env("GIT_CONFIG_GLOBAL", g);
        }
        let o = cmd.output().map_err(|e| format!("Could not run git: {e}"))?;
        Ok((o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).trim().to_string()))
    }

    fn config(&self, scope: &Scope, args: &[&str]) -> Result<(Option<i32>, String, String), String> {
        match scope {
            Scope::Local(root) => self.run(Some(root), &[&["config", "--local"], args].concat()),
            Scope::Global => self.run(None, &[&["config", "--global"], args].concat()),
        }
    }

    /// Every value of `key` in this scope, in order (empty when unset).
    pub fn get_all(&self, scope: &Scope, key: &str) -> Result<Vec<String>, String> {
        match self.config(scope, &["--get-all", key])? {
            (Some(0), out, _) => Ok(out.lines().map(str::to_string).collect()),
            (Some(1), _, _) => Ok(vec![]),
            (_, _, err) => Err(if err.is_empty() { format!("git config could not read {key}") } else { err }),
        }
    }

    fn set(&self, scope: &Scope, key: &str, value: &str) -> Result<(), String> {
        match self.config(scope, &["--replace-all", "--", key, value])? {
            (Some(0), _, _) => Ok(()),
            (_, _, err) => Err(format!("git config could not set {key}: {err}")),
        }
    }

    /// Puts `values` back as all of `key`'s values (none = unset).
    fn restore(&self, scope: &Scope, key: &str, values: &[String]) -> Result<(), String> {
        if let [one] = values {
            // In place: the line keeps its spot in the file.
            return self.set(scope, key, one);
        }
        match self.config(scope, &["--unset-all", "--", key])? {
            // 5: the key wasn't there.
            (Some(0 | 5), _, _) => {}
            (_, _, err) => return Err(format!("git config could not unset {key}: {err}")),
        }
        for v in values {
            match self.config(scope, &["--add", "--", key, v])? {
                (Some(0), _, _) => {}
                (_, _, err) => return Err(format!("git config could not set {key}: {err}")),
            }
        }
        Ok(())
    }

    /// Drops `[section]` when no key is left in it (git leaves the empty header behind on unset).
    fn drop_empty_section(&self, scope: &Scope, key: &str) {
        let Some((section, _)) = key.rsplit_once('.') else { return };
        let pattern = format!("^{}\\.", section.replace('.', "\\."));
        if matches!(self.config(scope, &["--get-regexp", &pattern]), Ok((Some(1), _, _))) {
            let _ = self.config(scope, &["--remove-section", section]);
        }
    }

    /// The repository's common git dir (a worktree's is its parent's), the key its record is kept by.
    pub fn common_dir(&self, root: &Path) -> Result<String, String> {
        match self.run(Some(root), &["rev-parse", "--path-format=absolute", "--git-common-dir"])? {
            (Some(0), out, _) => Ok(normalize_path_key(out.trim())),
            (_, _, err) => Err(format!("Not a Git repository: {err}")),
        }
    }

    /// The value git uses for `key` here and the scope it comes from (`local`, `global`, `system`, …).
    pub fn effective(&self, root: &Path, key: &str) -> Option<(String, String)> {
        let (code, out, _) = self.run(Some(root), &["config", "--show-scope", "--get", key]).ok()?;
        if code != Some(0) {
            return None;
        }
        let (scope, value) = out.trim_end_matches(['\r', '\n']).split_once('\t')?;
        Some((value.to_string(), scope.to_string()))
    }

    /// Where `--global` writes.
    pub fn global_path(&self) -> PathBuf {
        self.global_file
            .clone()
            .or_else(|| std::env::var_os("GIT_CONFIG_GLOBAL").filter(|v| !v.is_empty()).map(PathBuf::from))
            .unwrap_or_else(|| crate::base::paths::home_dir().join(".gitconfig"))
    }
}

fn normalize_path_key(p: &str) -> String {
    let p = p.replace('\\', "/");
    if cfg!(windows) { p.to_lowercase() } else { p }
}

/// One line of a preview or a revert: the key, its value(s) now and after.
fn change_row(key: &str, before: &[String], after: Option<&str>) -> Value {
    json!({ "key": key, "before": (!before.is_empty()).then(|| before.join(", ")), "after": after })
}

/// What applying `p` over `prev` would change in `scope` (prev's keys go back to what they held).
pub fn preview(git: &Git, scope: &Scope, p: Option<&Profile>, prev: Option<&Applied>) -> Result<Vec<Value>, String> {
    let want = p.map(desired).unwrap_or_default();
    let mut rows = vec![];
    for (k, v) in &want {
        let now = git.get_all(scope, k)?;
        if now != [v.clone()] {
            rows.push(change_row(k, &now, Some(v)));
        }
    }
    if let Some(prev) = prev {
        for (k, ch) in &prev.keys {
            if want.iter().any(|(w, _)| w == k) {
                continue;
            }
            let now = git.get_all(scope, k)?;
            if now == [ch.after.clone()] && now != ch.before {
                rows.push(change_row(k, &now, (!ch.before.is_empty()).then(|| ch.before.join(", ")).as_deref()));
            }
        }
    }
    Ok(rows)
}

/// Puts back what `applied` recorded; a key whose value isn't EnvKit's any more is left alone.
/// Answers one row per key: `{key, restored: bool, value}`.
pub fn revert(git: &Git, scope: &Scope, applied: &Applied) -> Result<Vec<Value>, String> {
    let mut rows = vec![];
    for (k, ch) in &applied.keys {
        let now = git.get_all(scope, k)?;
        if now == [ch.after.clone()] {
            if now != ch.before {
                git.restore(scope, k, &ch.before)?;
                if ch.before.is_empty() {
                    git.drop_empty_section(scope, k);
                }
            }
            rows.push(json!({ "key": k, "restored": true, "value": (!ch.before.is_empty()).then(|| ch.before.join(", ")) }));
        } else {
            rows.push(json!({ "key": k, "restored": false, "value": (!now.is_empty()).then(|| now.join(", ")) }));
        }
    }
    Ok(rows)
}

/// Writes `p`'s keys into `scope`, recording what each held. On a failure the keys written so far
/// are put back.
pub fn apply(git: &Git, scope: &Scope, p: &Profile) -> Result<Applied, String> {
    let mut keys = BTreeMap::new();
    for (k, v) in desired(p) {
        let step = git.get_all(scope, k).and_then(|before| git.set(scope, k, &v).map(|()| before));
        match step {
            Ok(before) => {
                keys.insert(k.to_string(), KeyChange { before, after: v });
            }
            Err(e) => {
                let partial = Applied { profile: p.id.clone(), site: None, keys };
                let _ = revert(git, scope, &partial);
                return Err(e);
            }
        }
    }
    Ok(Applied { profile: p.id.clone(), site: None, keys })
}

// ── remote patterns ──────────────────────────────────────────────────────────

/// A remote URL as `host/path` without user, port, scheme or `.git`, lower-case:
/// `git@github.com:Acme/App.git` and `https://me@github.com/acme/app` are both `github.com/acme/app`.
/// A local path or `file://` remote has no host: None.
pub fn normalize_remote(url: &str) -> Option<String> {
    let u = url.trim();
    let (host, path) = if let Some(i) = u.find("://") {
        let rest = &u[i + 3..];
        let (auth, path) = rest.split_once('/').unwrap_or((rest, ""));
        let host = auth.rsplit('@').next().unwrap_or("");
        let host = if host.starts_with('[') { host.split(']').next().unwrap_or("").trim_start_matches('[') } else { host.split(':').next().unwrap_or("") };
        (host, path)
    } else {
        let (left, path) = u.split_once(':')?;
        // `C:\x` and `./a:b` are paths, not scp-style remotes.
        if left.len() < 2 || left.contains(['/', '\\']) {
            return None;
        }
        (left.rsplit('@').next().unwrap_or(""), path)
    };
    if host.is_empty() {
        return None;
    }
    let path = path.trim_matches('/');
    let path = if path.to_ascii_lowercase().ends_with(".git") { &path[..path.len() - 4] } else { path };
    let out = format!("{host}/{path}").to_lowercase();
    Some(out.trim_end_matches('/').to_string())
}

fn glob_segment(p: &[u8], s: &[u8]) -> bool {
    match (p.first(), s.first()) {
        (None, None) => true,
        (Some(b'*'), _) => glob_segment(&p[1..], s) || (!s.is_empty() && glob_segment(p, &s[1..])),
        (Some(b'?'), Some(_)) => glob_segment(&p[1..], &s[1..]),
        (Some(a), Some(b)) if a == b => glob_segment(&p[1..], &s[1..]),
        _ => false,
    }
}

fn glob_path(p: &[&str], s: &[&str]) -> bool {
    match p.first() {
        // The pattern is a prefix: `github.com/acme` and `github.com/acme/*` both match
        // `github.com/acme/app` (and a GitLab subgroup's `github.com/acme/team/app`).
        None => true,
        Some(&"**") => (0..=s.len()).any(|i| glob_path(&p[1..], &s[i..])),
        Some(seg) => !s.is_empty() && glob_segment(seg.as_bytes(), s[0].as_bytes()) && glob_path(&p[1..], &s[1..]),
    }
}

/// Whether a profile's pattern (`github.com/acme/*`, `gitlab.example.com`, `*.corp.net/**`, or a
/// pasted remote URL) matches a remote URL.
pub fn pattern_matches(pattern: &str, remote_url: &str) -> bool {
    let Some(remote) = normalize_remote(remote_url) else { return false };
    let p = pattern.trim();
    let p = if p.contains("://") || (p.contains(':') && p.contains('@')) { normalize_remote(p).unwrap_or_default() } else { p.trim_matches('/').to_lowercase() };
    let p = p.strip_suffix(".git").unwrap_or(&p).to_string();
    if p.is_empty() {
        return false;
    }
    let ps: Vec<&str> = p.split('/').filter(|s| !s.is_empty()).collect();
    let rs: Vec<&str> = remote.split('/').filter(|s| !s.is_empty()).collect();
    glob_path(&ps, &rs)
}

/// The profile whose pattern matches the remote most specifically (most literal characters).
pub fn suggest<'a>(profiles: &'a [Profile], remote_url: &str) -> Option<&'a Profile> {
    profiles
        .iter()
        .filter(|p| p.pattern.as_deref().is_some_and(|pat| pattern_matches(pat, remote_url)))
        .max_by_key(|p| p.pattern.as_deref().map(|s| s.chars().filter(|c| *c != '*' && *c != '?').count()).unwrap_or(0))
}

// ── the engine side ──────────────────────────────────────────────────────────

fn profile_json(p: &Profile, store: &Store) -> Value {
    let mut v = serde_json::to_value(p).unwrap_or(Value::Null);
    let key = p.ssh_key.as_deref().map(Path::new);
    v["sshKeyExists"] = json!(key.is_some_and(Path::is_file));
    v["publicKey"] = json!(key.and_then(public_key));
    v["sites"] = json!(store.applied.values().filter(|a| a.profile == p.id).filter_map(|a| a.site.clone()).collect::<Vec<_>>());
    v["isDefault"] = json!(store.global.as_ref().is_some_and(|g| g.profile == p.id));
    v
}

fn list_json(store: &Store) -> Value {
    json!({
        "profiles": store.profiles.iter().map(|p| profile_json(p, store)).collect::<Vec<_>>(),
        "defaultProfile": store.global.as_ref().map(|g| g.profile.clone()),
        "sshDir": crate::base::paths::home_dir().join(".ssh"),
    })
}

fn new_id(store: &Store) -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let mut id = format!("p{t:x}");
    let mut n = 1;
    while store.profiles.iter().any(|p| p.id == id) {
        n += 1;
        id = format!("p{t:x}-{n}");
    }
    id
}

/// The site's identity, read with the config as it is now.
pub fn identity(git: &Git, root: &Path, store: &Store, site: &str) -> Value {
    let local = Scope::Local(root.to_path_buf());
    let get = |k: &str| git.get_all(&local, k).ok().and_then(|v| v.last().cloned());
    let eff = |k: &str| git.effective(root, k);
    let (name, email) = (eff("user.name"), eff("user.email"));
    let key = git.common_dir(root).ok();
    let applied = key.as_ref().and_then(|k| store.applied.get(k));
    let profile_of = |id: &str| store.profiles.iter().find(|p| p.id == id).map(|p| json!({ "id": p.id, "label": p.label }));
    let remote = git.get_all(&local, "remote.origin.url").ok().and_then(|v| v.first().cloned());
    let has_local_identity = get("user.name").is_some() || get("user.email").is_some();
    let suggestion = match (&remote, applied, has_local_identity) {
        (Some(r), None, false) => suggest(&store.profiles, r).map(|p| json!({ "id": p.id, "label": p.label, "pattern": p.pattern })),
        _ => None,
    };
    json!({
        "repo": key.is_some(),
        "site": site,
        "userName": name.as_ref().map(|v| &v.0),
        "userEmail": email.as_ref().map(|v| &v.0),
        "source": email.as_ref().or(name.as_ref()).map(|v| &v.1),
        "local": { "userName": get("user.name"), "userEmail": get("user.email"), "sshCommand": get("core.sshCommand"), "signingKey": get("user.signingkey") },
        "applied": applied.map(|a| profile_of(&a.profile).unwrap_or_else(|| json!({ "id": a.profile, "label": null }))),
        "defaultProfile": store.global.as_ref().and_then(|g| profile_of(&g.profile)),
        "remote": remote,
        "suggestion": suggestion,
        "profiles": store.profiles.iter().map(|p| json!({ "id": p.id, "label": p.label, "userEmail": p.user_email })).collect::<Vec<_>>(),
    })
}

/// The label of the profile made from `~/.gitconfig`.
pub const IMPORTED_LABEL: &str = "My Git identity";

/// The first time the list is opened with no profiles, the user.name/user.email already in the
/// global config (`~/.gitconfig`, set up before EnvKit or by another Git) become a profile marked
/// as the default. Nothing is written to git's config: the record says each key held its own value
/// before, so changing or clearing the default later leaves these keys as the user had them.
/// Answers whether a profile was made.
pub fn import_global(git: &Git, data_root: &Path) -> Result<bool, String> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load(data_root)?;
    if store.imported_global || !store.profiles.is_empty() || store.global.is_some() {
        return Ok(false);
    }
    let last = |k: &str| git.get_all(&Scope::Global, k).map(|v| v.last().cloned());
    let (Some(name), Some(email)) = (last("user.name")?, last("user.email")?) else { return Ok(false) };
    let Ok(p) = validate(Profile { id: new_id(&store), label: IMPORTED_LABEL.into(), user_name: name, user_email: email, ..Profile::default() }) else {
        // An identity EnvKit can't keep as a profile (no valid email): the user makes one by hand.
        return Ok(false);
    };
    let mut keys = BTreeMap::new();
    for (k, v) in desired(&p) {
        let before = git.get_all(&Scope::Global, k)?;
        keys.insert(k.to_string(), KeyChange { before, after: v });
    }
    store.global = Some(Applied { profile: p.id.clone(), site: None, keys });
    store.profiles.push(p);
    store.imported_global = true;
    save(data_root, &store)?;
    Ok(true)
}

fn find<'a>(store: &'a Store, id: &str) -> Result<&'a Profile, String> {
    store.profiles.iter().find(|p| p.id == id).ok_or_else(|| format!("No Git profile {id:?}."))
}

pub fn apply_to_repo(git: &Git, data_root: &Path, root: &Path, site: &str, id: &str) -> Result<Value, String> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load(data_root)?;
    let p = find(&store, id)?.clone();
    let key = git.common_dir(root)?;
    let scope = Scope::Local(root.to_path_buf());
    if let Some(prev) = store.applied.remove(&key) {
        revert(git, &scope, &prev)?;
        // Reverted for real: record that before applying, so a failed apply leaves no stale record.
        save(data_root, &store)?;
    }
    let mut a = apply(git, &scope, &p)?;
    a.site = Some(site.to_string());
    store.applied.insert(key, a);
    save(data_root, &store)?;
    Ok(identity(git, root, &store, site))
}

pub fn revert_repo(git: &Git, data_root: &Path, root: &Path, site: &str) -> Result<Value, String> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load(data_root)?;
    let key = git.common_dir(root)?;
    let Some(prev) = store.applied.get(&key).cloned() else {
        return Err("EnvKit hasn't applied a Git profile to this repository.".into());
    };
    let rows = revert(git, &Scope::Local(root.to_path_buf()), &prev)?;
    store.applied.remove(&key);
    save(data_root, &store)?;
    Ok(json!({ "keys": rows, "identity": identity(git, root, &store, site) }))
}

/// The default profile: a preview without `confirm`, the write with it.
pub fn set_default(git: &Git, data_root: &Path, id: Option<&str>, confirm: bool) -> Result<Value, String> {
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load(data_root)?;
    let p = id.map(|id| find(&store, id).cloned()).transpose()?;
    let changes = preview(git, &Scope::Global, p.as_ref(), store.global.as_ref())?;
    let path = git.global_path();
    if !confirm {
        return Ok(json!({ "applied": false, "configPath": path, "changes": changes }));
    }
    let mut rows = vec![];
    if let Some(prev) = store.global.take() {
        rows = revert(git, &Scope::Global, &prev)?;
        save(data_root, &store)?;
    }
    if let Some(p) = &p {
        store.global = Some(apply(git, &Scope::Global, p)?);
    }
    save(data_root, &store)?;
    Ok(json!({ "applied": true, "configPath": path, "changes": changes, "reverted": rows, "defaultProfile": p.map(|p| p.id) }))
}

fn local_git(engine: &Engine, site: &str) -> Result<(PathBuf, Git), String> {
    let (root, exe) = engine.site_git(site)?;
    Ok((root, Git::new(exe)))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, OpError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| OpError::new("FAILED", e.to_string()))?.map_err(|e| OpError::new("FAILED", e))
}

pub async fn call(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    let data = engine.data.root().to_path_buf();
    let s = |k: &str| params.get(k).and_then(Value::as_str).map(str::to_string).ok_or_else(|| OpError::new("BAD_PARAMS", format!("missing string parameter {k:?}")));
    let confirm = params.get("confirm").is_some_and(|v| v == &json!(true) || v == "true");
    match name {
        "gitProfiles.list" => {
            // Best effort: without Git (or with an unreadable ~/.gitconfig) the list is just what's stored.
            if let Ok(exe) = crate::sites::git::exe(&engine.data) {
                let (git, d) = (Git::new(exe), data.clone());
                if let Err(e) = blocking(move || import_global(&git, &d)).await {
                    tracing::warn!("git profiles: could not read the global identity: {}", e.message);
                }
            }
            Ok(list_json(&load(&data).map_err(|e| OpError::new("FAILED", e))?))
        }
        "gitProfiles.save" => {
            let raw: Profile = serde_json::from_value(params.get("profile").cloned().unwrap_or(Value::Null)).map_err(|e| OpError::new("BAD_PARAMS", format!("profile: {e}")))?;
            let p = validate(raw).map_err(|e| OpError::new("FAILED", e))?;
            let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let mut store = load(&data).map_err(|e| OpError::new("FAILED", e))?;
            match store.profiles.iter_mut().find(|x| !p.id.is_empty() && x.id == p.id) {
                Some(x) => *x = p,
                None => {
                    let id = new_id(&store);
                    store.profiles.push(Profile { id, ..p });
                }
            }
            save(&data, &store).map_err(|e| OpError::new("FAILED", e))?;
            Ok(list_json(&store))
        }
        "gitProfiles.remove" => {
            let id = s("id")?;
            let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
            let mut store = load(&data).map_err(|e| OpError::new("FAILED", e))?;
            let users: Vec<String> = store.applied.values().filter(|a| a.profile == id).map(|a| a.site.clone().unwrap_or_else(|| "a repository".into())).collect();
            if !users.is_empty() {
                return Err(OpError::new("FAILED", format!("This profile is applied to {}: revert it there first (Site → Git → Identity).", users.join(", "))));
            }
            if store.global.as_ref().is_some_and(|g| g.profile == id) {
                return Err(OpError::new("FAILED", "This profile is the global default: clear the default first."));
            }
            store.profiles.retain(|p| p.id != id);
            save(&data, &store).map_err(|e| OpError::new("FAILED", e))?;
            Ok(list_json(&store))
        }
        "gitProfiles.generateKey" => {
            let label = s("label")?;
            let comment = params.get("comment").and_then(Value::as_str).unwrap_or_default().to_string();
            let dir = crate::base::paths::home_dir().join(".ssh");
            let (path, line) = blocking(move || generate_key(&dir, &label, &comment)).await?;
            Ok(json!({ "path": path, "publicKey": line }))
        }
        "gitProfiles.siteIdentity" => {
            let site = s("name")?;
            let Ok((root, git)) = local_git(engine, &site) else {
                return Ok(json!({ "repo": false, "site": site, "profiles": [] }));
            };
            blocking(move || Ok(identity(&git, &root, &load(&data)?, &site))).await
        }
        "gitProfiles.applyToSite" => {
            let (site, id) = (s("name")?, s("id")?);
            let (root, git) = local_git(engine, &site).map_err(|e| OpError::new("FAILED", e))?;
            blocking(move || apply_to_repo(&git, &data, &root, &site, &id)).await
        }
        "gitProfiles.revertSite" => {
            let site = s("name")?;
            let (root, git) = local_git(engine, &site).map_err(|e| OpError::new("FAILED", e))?;
            blocking(move || revert_repo(&git, &data, &root, &site)).await
        }
        "gitProfiles.setDefault" | "gitProfiles.clearDefault" => {
            let id = if name == "gitProfiles.setDefault" { Some(s("id")?) } else { None };
            let git = Git::new(crate::sites::git::exe(&engine.data).map_err(|e| OpError::new("FAILED", e))?);
            blocking(move || set_default(&git, &data, id.as_deref(), confirm)).await
        }
        _ => Err(OpError::new("UNKNOWN_OP", format!("{name} is registered but has no handler"))),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn profile(id: &str, pattern: Option<&str>) -> Profile {
        Profile { id: id.into(), label: id.into(), user_name: format!("{id} dev"), user_email: format!("{id}@example.com"), ssh_key: None, signing_key: None, pattern: pattern.map(Into::into) }
    }

    #[test]
    fn remotes_normalize_to_host_and_path() {
        for (url, want) in [
            ("git@github.com:Acme/App.git", Some("github.com/acme/app")),
            ("https://github.com/acme/app.git", Some("github.com/acme/app")),
            ("https://me:tok@github.com/acme/app/", Some("github.com/acme/app")),
            ("ssh://git@gitea.example.com:2222/team/app.git", Some("gitea.example.com/team/app")),
            ("gitlab.com:group/sub/app", Some("gitlab.com/group/sub/app")),
            ("C:\\repos\\app", None),
            ("file:///srv/app.git", None),
            ("../app", None),
        ] {
            assert_eq!(normalize_remote(url).as_deref(), want, "{url}");
        }
    }

    #[test]
    fn patterns_match_by_prefix_and_glob() {
        let r = "git@github.com:acme/app.git";
        for (p, want) in [
            ("github.com/acme/*", true),
            ("github.com/acme", true),
            ("github.com/ACME/", true),
            ("github.com/other/*", false),
            ("github.com", true),
            ("gitlab.com", false),
            ("*.com/acme/app", true),
            ("github.com/acme/ap?", true),
            ("github.com/**/app", true),
            ("https://github.com/acme/app.git", true),
            ("git@github.com:acme/*", true),
            ("github.com/acme/app/extra", false),
            ("", false),
        ] {
            assert_eq!(pattern_matches(p, r), want, "{p}");
        }
        assert!(pattern_matches("gitlab.com/group/*", "https://gitlab.com/group/sub/app.git"), "a subgroup is under its group");
        assert!(!pattern_matches("github.com/acme/*", "/local/path"));
    }

    #[test]
    fn the_most_specific_pattern_is_suggested() {
        let ps = vec![profile("personal", Some("github.com")), profile("work", Some("github.com/acme/*")), profile("none", None)];
        assert_eq!(suggest(&ps, "git@github.com:acme/app.git").map(|p| p.id.as_str()), Some("work"));
        assert_eq!(suggest(&ps, "git@github.com:me/blog.git").map(|p| p.id.as_str()), Some("personal"));
        assert_eq!(suggest(&ps, "git@gitlab.com:me/blog.git"), None);
    }

    #[test]
    fn desired_keys_follow_the_profile() {
        let mut p = profile("w", None);
        assert_eq!(desired(&p).iter().map(|(k, _)| *k).collect::<Vec<_>>(), ["user.name", "user.email"]);
        p.ssh_key = Some(r"C:\Users\me\.ssh\it's_key".into());
        p.signing_key = Some("~/.ssh/id_ed25519.pub".into());
        let d: BTreeMap<_, _> = desired(&p).into_iter().collect();
        assert_eq!(d["core.sshCommand"], r"ssh -i 'C:/Users/me/.ssh/it'\''s_key' -o IdentitiesOnly=yes");
        assert_eq!((d["gpg.format"].as_str(), d["commit.gpgsign"].as_str()), ("ssh", "true"));
        p.signing_key = Some("3AA5C34371567BD2".into());
        assert!(!desired(&p).iter().any(|(k, _)| *k == "gpg.format"), "a GPG key id keeps git's default format");
    }

    #[test]
    fn validation_trims_and_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let key = tmp.path().join("id_work");
        std::fs::write(&key, "x").unwrap();
        let mut p = profile("w", Some(" github.com/acme/* "));
        p.ssh_key = Some(format!("{}.pub", key.display()));
        let v = validate(p.clone()).unwrap();
        assert_eq!(v.ssh_key.as_deref(), Some(key.to_string_lossy().as_ref()), "the .pub names its private key");
        assert_eq!(v.pattern.as_deref(), Some("github.com/acme/*"));
        assert!(validate(Profile { user_email: "nope".into(), ..p.clone() }).is_err());
        assert!(validate(Profile { user_name: "a\nb".into(), ..p.clone() }).is_err());
        assert!(validate(Profile { ssh_key: Some(tmp.path().join("missing").to_string_lossy().into()), ..p }).unwrap_err().contains("No SSH key"));
    }

    #[test]
    fn a_pasted_fingerprint_or_public_line_asks_for_the_key_file() {
        // A real message: the key's fingerprint was entered as its path.
        let mut p = profile("w", None);
        for v in ["SHA256:AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEf", "MD5:16:27:ac:a5", "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAA me@acme.com"] {
            p.ssh_key = Some(v.into());
            let e = validate(p.clone()).unwrap_err();
            assert!(e.contains("fingerprint or public key text") && !e.contains("No SSH key"), "{v}: {e}");
            assert!(crate::app::error_report::is_benign(&e), "their input, not reported: {e}");
        }
        assert!(crate::app::error_report::is_benign(
            "No SSH key at SHA256:AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEf — pick the private key file (the one without .pub)."
        ));
        // A real path that merely starts like one still gets the path check.
        p.ssh_key = Some("ssh-keys/id_work".into());
        assert!(validate(p).unwrap_err().contains("No SSH key"));
    }

    #[test]
    fn generated_keys_never_overwrite_and_show_the_public_line() {
        let tmp = tempfile::tempdir().unwrap();
        let ssh = tmp.path().join(".ssh");
        let (a, line) = generate_key(&ssh, "Work GitHub", "me@acme.com").unwrap();
        assert_eq!(a.file_name().unwrap(), "envkit_work-github_ed25519");
        assert!(line.starts_with("ssh-ed25519 ") && line.ends_with(" me@acme.com"), "{line}");
        assert_eq!(public_key(&a).as_deref(), Some(line.as_str()));
        // The profile's email is the key's only comment (1.0.7 wrote `envkit-deploy me@acme.com`).
        assert_eq!(line.split(' ').count(), 3, "{line}");
        assert!(!line.contains("envkit-deploy"), "{line}");
        let (b, line_b) = generate_key(&ssh, "Work GitHub", "").unwrap();
        assert_eq!(b.file_name().unwrap(), "envkit_work-github_ed25519_2");
        assert!(line_b.ends_with(" Work GitHub (EnvKit)") && !line_b.contains("envkit-deploy"), "{line_b}");
        let pem = std::fs::read_to_string(&a).unwrap();
        assert!(pem.starts_with("-----BEGIN OPENSSH PRIVATE KEY-----"));
        // The private key file carries the same comment (what ssh-keygen -l prints).
        use base64::Engine as _;
        let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
        let raw = base64::engine::general_purpose::STANDARD.decode(body).unwrap();
        let has = |needle: &[u8]| raw.windows(needle.len()).any(|w| w == needle);
        assert!(has(b"me@acme.com") && !has(b"envkit-deploy"));
    }

    #[test]
    fn a_damaged_store_is_an_error_and_never_overwritten() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(load(tmp.path()).unwrap(), Store::default(), "missing file = empty");
        std::fs::write(store_path(tmp.path()), "{ not json").unwrap();
        let err = load(tmp.path()).unwrap_err();
        assert!(err.contains("damaged"), "{err}");
        assert_eq!(std::fs::read_to_string(tmp.path().join("git-profiles.json.bak")).unwrap(), "{ not json");
        assert_eq!(std::fs::read_to_string(store_path(tmp.path())).unwrap(), "{ not json", "the file itself is untouched");
        // A path that exists but can't be read as a file (a directory) is an error too, not an empty store.
        let tmp2 = tempfile::tempdir().unwrap();
        std::fs::create_dir(store_path(tmp2.path())).unwrap();
        assert!(load(tmp2.path()).is_err());
    }

    #[test]
    fn a_leading_dash_is_refused_and_git_reads_it_as_a_value() {
        let p = profile("work", None);
        assert!(validate(Profile { user_name: "-evil".into(), ..p.clone() }).unwrap_err().contains("dash"));
        assert!(validate(Profile { signing_key: Some("--gpg-sign".into()), ..p }).unwrap_err().contains("dash"));
        let Some((_tmp, git, repo)) = real_git() else {
            crate::test_tools::skip("no git on PATH");
            return;
        };
        let scope = Scope::Local(repo);
        git.set(&scope, "user.name", "-x y").unwrap();
        assert_eq!(git.get_all(&scope, "user.name").unwrap(), ["-x y"]);
        git.restore(&scope, "user.name", &["-a".into(), "--b".into()]).unwrap();
        assert_eq!(git.get_all(&scope, "user.name").unwrap(), ["-a", "--b"]);
    }

    #[test]
    fn key_generation_never_replaces_an_existing_file_and_cleans_up() {
        let tmp = tempfile::tempdir().unwrap();
        let ssh = tmp.path().join(".ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        // Only the .pub name is taken: that slot is skipped, and its content stays.
        std::fs::write(ssh.join("envkit_k_ed25519.pub"), "mine").unwrap();
        let (a, _) = generate_key(&ssh, "k", "").unwrap();
        assert_eq!(a.file_name().unwrap(), "envkit_k_ed25519_2");
        assert_eq!(std::fs::read_to_string(ssh.join("envkit_k_ed25519.pub")).unwrap(), "mine");
        assert!(!ssh.join("envkit_k_ed25519").exists(), "the half-reserved private name was released");
        // Concurrent calls get distinct keys.
        let hs: Vec<_> = (0..4).map(|_| { let d = ssh.clone(); std::thread::spawn(move || generate_key(&d, "race", "").unwrap().0) }).collect();
        let mut paths: Vec<_> = hs.into_iter().map(|h| h.join().unwrap()).collect();
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), 4);
        for p in &paths {
            assert!(std::fs::read_to_string(p).unwrap().starts_with("-----BEGIN OPENSSH PRIVATE KEY-----"));
        }
    }

    #[test]
    fn a_failed_apply_leaves_a_consistent_record() {
        let Some((tmp, git, repo)) = real_git() else {
            crate::test_tools::skip("no git on PATH");
            return;
        };
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        let mut bad = profile("bad", None);
        bad.signing_key = Some("ok".into());
        save(&data, &Store { profiles: vec![profile("one", None), bad], ..Default::default() }).unwrap();
        apply_to_repo(&git, &data, &repo, "app", "one").unwrap();
        // Make the next apply fail: a read-only config makes git refuse to write.
        let cfg = repo.join(".git").join("config");
        let mut perms = std::fs::metadata(&cfg).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&cfg, perms).unwrap();
        let r = apply_to_repo(&git, &data, &repo, "app", "bad");
        let mut perms = std::fs::metadata(&cfg).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&cfg, perms).unwrap();
        if r.is_ok() {
            crate::test_tools::note("a read-only config did not stop git");
            return;
        }
        // Whatever happened, the record never claims a profile whose keys are not there.
        let store = load(&data).unwrap();
        let scope = Scope::Local(repo);
        match store.applied.values().next() {
            Some(a) => assert_eq!(git.get_all(&scope, "user.email").unwrap(), [format!("{}@example.com", a.profile)]),
            None => assert!(git.get_all(&scope, "user.email").unwrap().is_empty()),
        }
    }

    #[test]
    fn global_path_follows_git_config_global() {
        let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let git = Git::new(PathBuf::from("git"));
        let want = std::env::temp_dir().join("elsewhere.gitconfig");
        std::env::set_var("GIT_CONFIG_GLOBAL", &want);
        let got = git.global_path();
        std::env::remove_var("GIT_CONFIG_GLOBAL");
        assert_eq!(got, want);
    }

    fn real_git() -> Option<(tempfile::TempDir, Git, PathBuf)> {
        let tmp = tempfile::tempdir().unwrap();
        let exe = crate::sites::git::find_system(&crate::base::paths::DataDir::new(tmp.path().join("data")))?;
        let git = Git { exe, global_file: Some(tmp.path().join("global.gitconfig")) };
        let repo = tmp.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        assert_eq!(git.run(Some(&repo), &["init", "-q"]).unwrap().0, Some(0));
        Some((tmp, git, repo))
    }

    /// The identity in ~/.gitconfig becomes the default profile once, with nothing written; moving
    /// the default to another profile and clearing it gives the file back byte for byte.
    #[test]
    fn the_global_identity_is_taken_in_once_without_writing() {
        let Some((tmp, git, _repo)) = real_git() else {
            crate::test_tools::skip("no git on PATH");
            return;
        };
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        // No identity yet: nothing made, and a later one is still picked up.
        assert!(!import_global(&git, &data).unwrap());
        let global = git.global_file.clone().unwrap();
        std::fs::write(&global, "[user]
	name = Frank Stein
	email = frank@example.com
").unwrap();
        let before = std::fs::read(&global).unwrap();
        assert!(import_global(&git, &data).unwrap());
        let store = load(&data).unwrap();
        let p = &store.profiles[0];
        assert_eq!((p.label.as_str(), p.user_name.as_str(), p.user_email.as_str()), (IMPORTED_LABEL, "Frank Stein", "frank@example.com"));
        assert_eq!(store.global.as_ref().map(|g| g.profile.as_str()), Some(p.id.as_str()));
        assert_eq!(std::fs::read(&global).unwrap(), before, "nothing written");
        // Once only, even after the profile is gone.
        let mut gone = store.clone();
        gone.profiles.clear();
        gone.global = None;
        save(&data, &gone).unwrap();
        assert!(!import_global(&git, &data).unwrap());
        save(&data, &store).unwrap();
        // Another default, then none: the file ends as it started.
        let mut s = load(&data).unwrap();
        s.profiles.push(profile("work", None));
        save(&data, &s).unwrap();
        let preview = set_default(&git, &data, Some("work"), false).unwrap();
        assert_eq!(preview["changes"].as_array().unwrap().len(), 2, "{preview}");
        set_default(&git, &data, Some("work"), true).unwrap();
        assert!(std::fs::read_to_string(&global).unwrap().contains("work@example.com"));
        set_default(&git, &data, None, true).unwrap();
        assert_eq!(std::fs::read_to_string(&global).unwrap(), String::from_utf8(before.clone()).unwrap());
        // Clearing the imported default itself changes nothing either.
        let mut s = load(&data).unwrap();
        s.global = store.global.clone();
        save(&data, &s).unwrap();
        let preview = set_default(&git, &data, None, false).unwrap();
        assert_eq!(preview["changes"], json!([]), "{preview}");
        set_default(&git, &data, None, true).unwrap();
        assert_eq!(std::fs::read(&global).unwrap(), before);
    }

    #[test]
    fn an_existing_profile_list_is_never_added_to() {
        let Some((tmp, git, _repo)) = real_git() else {
            crate::test_tools::skip("no git on PATH");
            return;
        };
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(git.global_file.as_ref().unwrap(), "[user]
	name = A
	email = a@example.com
").unwrap();
        save(&data, &Store { profiles: vec![profile("mine", None)], ..Store::default() }).unwrap();
        assert!(!import_global(&git, &data).unwrap());
        assert_eq!(load(&data).unwrap().profiles.len(), 1);
    }

    /// Apply writes the keys, revert leaves `.git/config` byte for byte as it was, and a key the
    /// user changed by hand after EnvKit wrote it is kept.
    #[test]
    fn apply_and_revert_with_real_git() {
        let Some((_tmp, git, repo)) = real_git() else {
            crate::test_tools::skip("no git on PATH");
            return;
        };
        let scope = Scope::Local(repo.clone());
        git.set(&scope, "user.email", "old@example.com").unwrap();
        let cfg = repo.join(".git").join("config");
        let before = std::fs::read(&cfg).unwrap();
        let mut p = profile("work", None);
        p.ssh_key = Some("/keys/work".into());
        let a = apply(&git, &scope, &p).unwrap();
        assert_eq!(git.get_all(&scope, "user.email").unwrap(), ["work@example.com"]);
        assert_eq!(git.get_all(&scope, "core.sshCommand").unwrap(), ["ssh -i '/keys/work' -o IdentitiesOnly=yes"]);
        assert_eq!(a.keys["user.email"].before, ["old@example.com"]);
        let rows = revert(&git, &scope, &a).unwrap();
        assert!(rows.iter().all(|r| r["restored"] == true), "{rows:?}");
        assert_eq!(String::from_utf8_lossy(&std::fs::read(&cfg).unwrap()), String::from_utf8_lossy(&before));

        let a = apply(&git, &scope, &p).unwrap();
        git.set(&scope, "user.name", "Hand Edit").unwrap();
        let rows = revert(&git, &scope, &a).unwrap();
        assert!(rows.iter().any(|r| r["key"] == "user.name" && r["restored"] == false), "{rows:?}");
        assert_eq!(git.get_all(&scope, "user.name").unwrap(), ["Hand Edit"]);
        assert_eq!(git.get_all(&scope, "user.email").unwrap(), ["old@example.com"]);
        assert!(git.get_all(&scope, "core.sshCommand").unwrap().is_empty());
    }

    #[test]
    fn the_default_profile_previews_then_writes_the_global_file() {
        let Some((tmp, git, repo)) = real_git() else {
            crate::test_tools::skip("no git on PATH");
            return;
        };
        let data = tmp.path().join("data");
        std::fs::create_dir_all(&data).unwrap();
        save(&data, &Store { profiles: vec![profile("home", Some("github.com/me/*"))], ..Default::default() }).unwrap();
        let global = git.global_path();
        std::fs::write(&global, "[user]\n\tname = Before\n").unwrap();
        let pv = set_default(&git, &data, Some("home"), false).unwrap();
        assert_eq!(pv["applied"], false);
        assert_eq!(pv["changes"][0], json!({ "key": "user.name", "before": "Before", "after": "home dev" }));
        assert_eq!(std::fs::read_to_string(&global).unwrap(), "[user]\n\tname = Before\n", "a preview writes nothing");
        set_default(&git, &data, Some("home"), true).unwrap();
        assert_eq!(git.effective(&repo, "user.email"), Some(("home@example.com".into(), "global".into())));
        set_default(&git, &data, None, true).unwrap();
        assert_eq!(git.get_all(&Scope::Global, "user.name").unwrap(), ["Before"]);
        assert!(git.get_all(&Scope::Global, "user.email").unwrap().is_empty());
        assert!(load(&data).unwrap().global.is_none());
    }

    #[test]
    fn a_matching_remote_is_only_suggested() {
        let Some((tmp, git, repo)) = real_git() else {
            crate::test_tools::skip("no git on PATH");
            return;
        };
        let scope = Scope::Local(repo.clone());
        git.set(&scope, "remote.origin.url", "git@github.com:acme/app.git").unwrap();
        let store = Store { profiles: vec![profile("work", Some("github.com/acme/*"))], ..Default::default() };
        let id = identity(&git, &repo, &store, "app");
        assert_eq!(id["suggestion"]["id"], "work");
        assert!(id["local"]["userEmail"].is_null(), "nothing written");
        git.set(&scope, "user.email", "own@example.com").unwrap();
        assert!(identity(&git, &repo, &store, "app")["suggestion"].is_null(), "a repo with its own identity gets no offer");
        drop(tmp);
    }
}
