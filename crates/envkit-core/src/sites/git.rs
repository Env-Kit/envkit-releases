//! Git for the site Git panel (Electron's git.ts, git-mac.ts and git-ops.ts): which git
//! EnvKit uses (its own copy in `<data>/tools/git`, else the system one), installing that
//! copy (PortableGit on Windows, the mirrored build on macOS), and the panel's status,
//! branches, log, diff and actions. Blocking: the engine calls these off the runtime.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::services::installer::{Artifact, Fetch, Format};
use crate::base::paths::DataDir;

#[cfg(windows)]
const BUNDLED_VERSION: &str = "2.55.0";
#[cfg(not(windows))]
const BUNDLED_VERSION: &str = "2.54.0";
const PORTABLE_GIT_SHA256: &str = "dfa8cad3ce7e685b9bfbbb2125afcf7c68d4f53490426702ffac367dac62e928";
const MAC_GIT_SHA256: &str = "70f423e5eda2793a65c2c52e516562116a8392407d4fb10c307a754379d36031";

const NUL: char = '\u{0}';
const FS: char = '\u{1f}';
const RS: char = '\u{1e}';

/// repoNameFromUrl: the last path segment without `.git` (https and scp-style URLs).
pub fn repo_name_from_url(url: &str) -> String {
    let t = url.trim();
    let t = if t.to_ascii_lowercase().ends_with(".git") { &t[..t.len() - 4] } else { t };
    let t = t.trim_end_matches('/');
    t.rsplit(['/', ':']).next().unwrap_or("").to_string()
}

pub fn dir(data: &DataDir) -> PathBuf {
    data.root().join("tools").join("git")
}

/// EnvKit's own git: `cmd/git.exe` on Windows, `bin/git` elsewhere.
pub fn bundled_exe(data: &DataDir) -> PathBuf {
    if cfg!(windows) { dir(data).join("cmd").join("git.exe") } else { dir(data).join("bin").join("git") }
}

fn bash_exe(data: &DataDir) -> PathBuf {
    dir(data).join("bin").join(if cfg!(windows) { "bash.exe" } else { "bash" })
}

fn is_bundled(data: &DataDir, p: &Path) -> bool {
    let key = |p: &Path| p.to_string_lossy().to_lowercase().replace('\\', "/");
    key(p).starts_with(&key(&dir(data)))
}

/// A git the user installed (never EnvKit's copy): PATH first, then the usual places.
pub fn find_system(data: &DataDir) -> Option<PathBuf> {
    let exe = if cfg!(windows) { "git.exe" } else { "git" };
    let from_path = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).map(|d| d.join(exe)).collect::<Vec<_>>()).unwrap_or_default();
    let known: Vec<PathBuf> = if cfg!(windows) {
        vec![]
    } else {
        ["/Library/Developer/CommandLineTools/usr/bin/git", "/opt/homebrew/bin/git", "/usr/local/bin/git", "/usr/bin/git"].iter().map(PathBuf::from).collect()
    };
    from_path.into_iter().chain(known).find(|p| p.is_file() && !is_bundled(data, p))
}

fn parse_version(out: &str) -> Option<String> {
    let rest = out.to_ascii_lowercase();
    let v = rest.split("git version ").nth(1)?;
    let v: String = v.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    let v = v.trim_end_matches('.').to_string();
    (v.split('.').count() >= 2).then_some(v)
}

/// A git that hangs is one whose version isn't known, not a wait without end.
const VERSION_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

fn read_version(git: &Path) -> Option<String> {
    version_output(git, VERSION_LIMIT).ok().filter(|o| o.status.success()).and_then(|o| parse_version(&String::from_utf8_lossy(&o.stdout)))
}

fn version_output(git: &Path, limit: std::time::Duration) -> Result<std::process::Output, crate::base::process::SetupError> {
    let mut cmd = crate::base::process::std_command(git);
    cmd.arg("--version");
    crate::base::process::output_within(cmd, limit)
}

pub(crate) fn older(a: &str, b: &str) -> bool {
    let n = |v: &str| v.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let (a, b) = (n(a), n(b));
    (0..a.len().max(b.len())).map(|i| (a.get(i).copied().unwrap_or(0), b.get(i).copied().unwrap_or(0))).find(|(x, y)| x != y).is_some_and(|(x, y)| x < y)
}

/// Electron's GitStatus (Tools → Git): the git EnvKit runs and where it comes from.
pub fn status(data: &DataDir) -> Value {
    let system = find_system(data);
    let bundled = bundled_exe(data);
    let (installed, d, exe, bash, source) = if bundled.is_file() {
        (true, dir(data), bundled, bash_exe(data), Some("bundled"))
    } else if let Some(sys) = &system {
        let d = if cfg!(windows) { sys.parent().and_then(Path::parent).map(Path::to_path_buf) } else { sys.parent().map(Path::to_path_buf) }.unwrap_or_default();
        let bash = if cfg!(windows) { d.join("bin").join("bash.exe") } else { PathBuf::from("/bin/bash") };
        let bash = if bash.exists() { bash } else { sys.clone() };
        (true, d, sys.clone(), bash, Some("system"))
    } else {
        (false, dir(data), bundled, bash_exe(data), None)
    };
    let version = installed.then(|| read_version(&exe)).flatten();
    let update = source == Some("bundled") && version.as_deref().is_some_and(|v| older(v, BUNDLED_VERSION));
    json!({
        "installed": installed, "dir": d, "gitExe": exe, "bashExe": bash, "source": source, "version": version,
        "bundledVersion": BUNDLED_VERSION, "updateAvailable": update, "systemGitExe": system,
    })
}

/// The git to run, or the user-facing reason there is none.
pub fn exe(data: &DataDir) -> Result<PathBuf, String> {
    let s = status(data);
    if s["installed"] != true {
        return Err("Git is not installed — install it from Tools → Git, then try again.".into());
    }
    Ok(PathBuf::from(s["gitExe"].as_str().unwrap_or("git")))
}

static INSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The download step, with a file that is gone the moment it should be there named for what it
/// almost always is (Windows: antivirus took the installer away) instead of an os error.
fn download_installer(art: &Artifact, fetch: &dyn Fetch, dest: &Path) -> Result<(), String> {
    let gone = |detail: &str| {
        format!(
            "Git's installer disappeared right after it was downloaded ({detail}). Antivirus software may have removed it: allow {} in your antivirus, then try again.",
            dest.parent().unwrap_or(dest).display()
        )
    };
    for attempt in 0..2 {
        match crate::services::installer::download_verified(art, fetch, dest) {
            Ok(()) if dest.is_file() => return Ok(()),
            Ok(()) if attempt == 0 => continue,
            Ok(()) => return Err(gone("the file is missing")),
            Err(e) if is_missing_path(&e) && attempt == 0 => {
                // Its folder or the part file was taken away mid-download: once more, from scratch.
                if let Some(p) = dest.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
            }
            Err(e) if is_missing_path(&e) => return Err(gone(&e)),
            Err(e) => return Err(e),
        }
    }
    Err(gone("the file is missing"))
}

/// An OS "not found" for a file or folder (Windows errors 2 and 3, unix ENOENT).
fn is_missing_path(e: &str) -> bool {
    e.contains("(os error 2)") || e.contains("(os error 3)")
}

/// Installs EnvKit's own git (installGit): PortableGit on Windows (a 7-Zip SFX extracted
/// with `-y -o<dir>`), the mirrored relocatable build on macOS.
pub fn install(data: &DataDir, fetch: &dyn Fetch) -> Result<Value, String> {
    install_with(data, fetch, &|_| {})
}

/// `install`, each step told to `say` in Electron's words (installGit / installMacGit), which
/// the Tools page shows on envkit:git:progress.
pub fn install_with(data: &DataDir, fetch: &dyn Fetch, say: &dyn Fn(&str)) -> Result<Value, String> {
    if !cfg!(any(windows, target_os = "macos")) {
        return Err("Git install is only supported on Windows and macOS.".into());
    }
    // One install at a time. Two at once (a second click, the Tools page and a site's Git tab)
    // removed each other's download folder: the first one's finished download had nowhere to
    // go, "PortableGit-2.55.0.7z.exe: The system cannot find the path specified. (os error 3)".
    // A second call waits for the first and takes its
    // result instead of starting over.
    let _one = match INSTALL.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => {
            say("Git is already being installed. Waiting for it…");
            drop(INSTALL.lock().unwrap_or_else(std::sync::PoisonError::into_inner));
            return if bundled_exe(data).is_file() {
                say(if cfg!(windows) { "Git for Windows installed." } else { "Git installed." });
                Ok(status(data))
            } else {
                Err("The Git install that was already running didn't finish. Try again.".into())
            };
        }
    };
    let d = dir(data);
    if d.exists() {
        say("Removing previous Git install…");
        std::fs::remove_dir_all(&d).map_err(|e| format!("Couldn't clear the previous Git install at {} — a file is locked. Close any terminal or app using git from that folder, then try again. ({e})", d.display()))?;
    }
    // Per process too: the CLI and the app share the data folder.
    let work = data.root().join("tools").join(format!(".git-download-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(data.root().join("tools").join(".git-download"));
    let _ = std::fs::remove_dir_all(&work);
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let result = if cfg!(windows) { install_portable(&d, &work, fetch, say) } else { install_mac(&d, &work, fetch, say) };
    let _ = std::fs::remove_dir_all(&work);
    result?;
    if !bundled_exe(data).is_file() {
        return Err(extract_blocked(&d));
    }
    say(if cfg!(windows) { "Git for Windows installed." } else { "Git installed." });
    Ok(status(data))
}

/// The extract finished but git.exe isn't there: something on the PC (antivirus) took or blocked
/// it. Names the folder to allow, as classic's installGit and gh's install do; without it the
/// message had no next step.
pub(crate) fn extract_blocked(d: &Path) -> String {
    format!("Git did not extract correctly — antivirus may have blocked it. Allow {} through your antivirus and retry.", d.display())
}

fn artifact(id: &str, format: Format, sha: &str, mirror: String) -> Artifact {
    Artifact { id: id.into(), version: BUNDLED_VERSION.into(), os: std::env::consts::OS.into(), arch: std::env::consts::ARCH.into(), format, sha256: sha.into(), mirror, urls: vec![] }
}

fn install_portable(d: &Path, work: &Path, fetch: &dyn Fetch, say: &dyn Fn(&str)) -> Result<(), String> {
    let art = artifact("git", Format::Raw, PORTABLE_GIT_SHA256, format!("https://github.com/git-for-windows/git/releases/download/v{BUNDLED_VERSION}.windows.1/PortableGit-{BUNDLED_VERSION}-64-bit.7z.exe"));
    let sfx = work.join(format!("PortableGit-{BUNDLED_VERSION}.7z.exe"));
    say("Downloading Git for Windows…");
    download_installer(&art, fetch, &sfx)?;
    say("Extracting Git (this can take a minute)…");
    std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    let mut cmd = crate::base::process::std_command(&sfx);
    cmd.arg("-y").arg(format!("-o{}", d.display()));
    let code = cmd.status().map_err(|e| format!("Could not run the Git installer: {e}"))?.code();
    // 7-Zip's codes: 0 ok, 1 a warning (some files skipped), anything else failed.
    match code {
        Some(0) | Some(1) if d.join("mingw64").join("bin").join("git.exe").is_file() => Ok(()),
        Some(0) | Some(1) => Err(extract_blocked(d)),
        c => Err(format!("The Git installer failed (exit code {}).", c.map(|c| c.to_string()).unwrap_or_else(|| "unknown".into()))),
    }
}

fn install_mac(d: &Path, work: &Path, fetch: &dyn Fetch, say: &dyn Fn(&str)) -> Result<(), String> {
    let art = artifact("git", Format::TarGz, MAC_GIT_SHA256, format!("https://github.com/Env-Kit/envkit-releases/releases/download/services/git-{BUNDLED_VERSION}-darwin-arm64.tar.gz"));
    let tarball = work.join("git.tar.gz");
    say("Downloading Git…");
    download_installer(&art, fetch, &tarball)?;
    say("Extracting Git…");
    let staging = work.join("x");
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    crate::services::installer::extract(&art, &tarball, &staging)?;
    let nested = staging.join(format!("git-{BUNDLED_VERSION}-darwin-arm64"));
    let payload = if nested.join("bin").join("git").is_file() { nested } else { staging };
    copy_tree(&payload, d)
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(from).map_err(|e| e.to_string())?.flatten() {
        let (src, dest) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if kind.is_dir() {
            copy_tree(&src, &dest)?;
        } else if kind.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(&src).map_err(|e| e.to_string())?, &dest).map_err(|e| e.to_string())?;
        } else {
            std::fs::copy(&src, &dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        }
    }
    Ok(())
}


/// One git run: stdout on success, stdout+stderr (or the spawn error) on failure. Never
/// prompts: a repo that needs credentials fails fast instead of waiting on a terminal.
pub fn run(git: &Path, root: &Path, args: &[&str]) -> (bool, String) {
    let mut cmd = crate::base::process::std_command(git);
    cmd.arg("-C").arg(root).args(args).env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never").stdin(std::process::Stdio::null());
    match cmd.output() {
        Ok(o) if o.status.success() => (true, String::from_utf8_lossy(&o.stdout).into_owned()),
        Ok(o) => {
            let text = [String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
            let text = text.trim().to_string();
            let text = if text.is_empty() { "git failed".to_string() } else { text };
            if is_refusal_status(o.status.code()) {
                note_refusal(&text);
            }
            (false, text)
        }
        Err(e) => (false, e.to_string()),
    }
}

/// The exit statuses of a git that ran and refused because of the user's repository or working
/// tree: 1 (`error:`, "Your local changes to the following files would be overwritten by
/// checkout") and 128 (`fatal:`, "cannot pull with rebase: You have unstaged changes"). git
/// words both in the user's language, so the status tells them apart, not the text
/// (German git on macOS). 129 (a usage error: EnvKit's own arguments), a
/// crash or a signal (no code) and a git that didn't start stay EnvKit's.
fn is_refusal_status(code: Option<i32>) -> bool {
    matches!(code, Some(1 | 128))
}

thread_local! {
    /// The refusals git printed during the [`action_classified`] running on this thread.
    static REFUSALS: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

fn note_refusal(text: &str) {
    REFUSALS.with(|r| {
        if let Some(seen) = r.borrow_mut().as_mut() {
            seen.push(text.to_string());
        }
    });
}

/// A failed Git-tab action: the text the user sees, and whether it is git's own refusal word for
/// word (git ran and exited 1 or 128 with exactly this output), so the user's repository state
/// and not an EnvKit bug. EnvKit's own messages (no git, a bad branch name, the index-write
/// advice, "Unknown git action") never are.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionError {
    pub message: String,
    pub git_refused: bool,
}

/// [`action`], telling git's own refusals apart from EnvKit's failures (see [`ActionError`]).
pub fn action_classified(git: &Path, root: &Path, action_name: &str, payload: &Value, backup_dir: &Path) -> Result<Value, ActionError> {
    REFUSALS.with(|r| *r.borrow_mut() = Some(vec![]));
    let res = action(git, root, action_name, payload, backup_dir);
    let seen = REFUSALS.with(|r| r.borrow_mut().take()).unwrap_or_default();
    res.map_err(|message| {
        let git_refused = seen.contains(&message);
        ActionError { message, git_refused }
    })
}

fn index_write_error(out: &str) -> bool {
    let l = out.to_lowercase();
    l.contains("unable to write new index file") || l.contains("index.lock': file exists") || (l.contains("unable to create '") && l.contains("index.lock'"))
}

/// Makes `.git/index` writable again: a stale `index.lock` (older than 10 s) is removed,
/// a read-only index made writable (repairGitIndex).
pub fn repair_index(root: &Path) -> Vec<String> {
    let mut fixed = vec![];
    let g = root.join(".git");
    if !g.is_dir() {
        return fixed;
    }
    let lock = g.join("index.lock");
    if std::fs::metadata(&lock).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age.as_secs() > 10) && std::fs::remove_file(&lock).is_ok() {
        fixed.push("removed a stale index.lock".to_string());
    }
    let index = g.join("index");
    if let Ok(meta) = std::fs::metadata(&index) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            if std::fs::set_permissions(&index, perms).is_ok() {
                fixed.push("made .git/index writable".to_string());
            }
        }
    }
    fixed
}

/// Runs git for a mutation: a failed index write is repaired and retried once.
pub fn run_or_throw(git: &Path, root: &Path, args: &[&str]) -> Result<String, String> {
    let (mut ok, mut out) = run(git, root, args);
    if !ok && index_write_error(&out) {
        repair_index(root);
        std::thread::sleep(std::time::Duration::from_millis(750));
        (ok, out) = run(git, root, args);
        if !ok && index_write_error(&out) {
            return Err(format!(
                "{out}\n\nGit couldn't write {}. Check that the disk isn't full and that the project folder is writable (a folder synced by OneDrive/Dropbox, or one an antivirus is scanning, can hold the file), then try again.",
                root.join(".git").join("index").display()
            ));
        }
    }
    if !ok {
        return Err(if out.is_empty() { format!("git {} failed", args.first().unwrap_or(&"")) } else { out });
    }
    Ok(out.trim().to_string())
}

fn kind_for(index: char, worktree: char) -> &'static str {
    if index == '?' && worktree == '?' {
        return "untracked";
    }
    if index == 'U' || worktree == 'U' || (index == worktree && (index == 'A' || index == 'D')) {
        return "conflict";
    }
    match if index != ' ' && index != '?' { index } else { worktree } {
        'A' => "added",
        'D' => "deleted",
        'R' => "renamed",
        'C' => "copied",
        _ => "modified",
    }
}

fn track_count(track: &str, word: &str) -> u64 {
    track.split(word).nth(1).and_then(|r| r.trim_start().split(|c: char| !c.is_ascii_digit()).next()).and_then(|n| n.parse().ok()).unwrap_or(0)
}

/// `git status --porcelain=v1 -b -z` as the panel's GitDetail.
pub fn parse_status(out: &str) -> Value {
    let parts: Vec<&str> = out.split(NUL).filter(|p| !p.is_empty()).collect();
    let (mut branch, mut detached, mut upstream, mut ahead, mut behind) = (String::new(), false, Value::Null, 0, 0);
    let mut files = vec![];
    let mut i = 0;
    while i < parts.len() {
        let entry = parts[i];
        i += 1;
        if let Some(head) = entry.strip_prefix("## ") {
            if head.contains("(no branch)") {
                detached = true;
                continue;
            }
            let (head, track) = match head.rfind(" [") {
                Some(at) if head.ends_with(']') => (&head[..at], &head[at + 2..head.len() - 1]),
                _ => (head, ""),
            };
            let (name, up) = match head.split_once("...") {
                Some((n, u)) if !u.contains(char::is_whitespace) => (n, Some(u)),
                _ => (head, None),
            };
            branch = name.strip_prefix("No commits yet on ").unwrap_or(name).to_string();
            upstream = up.map(|u| json!(u)).unwrap_or(Value::Null);
            ahead = track_count(track, "ahead ");
            behind = track_count(track, "behind ");
            continue;
        }
        let mut chars = entry.chars();
        let (index, worktree) = (chars.next().unwrap_or(' '), chars.next().unwrap_or(' '));
        files.push(json!({ "path": entry.get(3..).unwrap_or(""), "index": index.to_string(), "worktree": worktree.to_string(), "staged": index != ' ' && index != '?', "kind": kind_for(index, worktree) }));
        // A rename or copy is followed by its old name as a separate record.
        if index == 'R' || index == 'C' {
            i += 1;
        }
    }
    let clean = files.is_empty();
    json!({ "isRepo": true, "branch": branch, "detached": detached, "upstream": upstream, "ahead": ahead, "behind": behind, "files": files, "clean": clean })
}

pub fn empty_detail() -> Value {
    json!({ "isRepo": false, "branch": "", "detached": false, "upstream": null, "ahead": 0, "behind": 0, "files": [], "clean": true })
}

pub fn detailed_status(git: &Path, root: &Path) -> Value {
    match run(git, root, &["status", "--porcelain=v1", "-b", "-z"]) {
        (true, out) => parse_status(&out),
        _ => empty_detail(),
    }
}

pub fn recent_log(git: &Path, root: &Path, limit: usize) -> Vec<Value> {
    let n = format!("-{}", limit.clamp(1, 100));
    let (ok, out) = run(git, root, &["log", &n, "--pretty=format:%H%x1f%h%x1f%s%x1f%an%x1f%cr"]);
    if !ok {
        return vec![];
    }
    out.trim().lines().filter(|l| !l.is_empty()).map(|l| {
        let f: Vec<&str> = l.split(FS).collect();
        json!({ "hash": f.first(), "shortHash": f.get(1), "subject": f.get(2), "author": f.get(3), "relDate": f.get(4) })
    }).collect()
}

const BRANCH_REF_FORMAT: &str = "%(refname)%1f%(symref)%1f%(upstream)%1f%(upstream:track,nobracket)%1f%(HEAD)%1f%(worktreepath)%1f%(committerdate:unix)%1e";

struct RawRef {
    refname: String,
    symref: String,
    upstream: String,
    track: String,
    head: bool,
    worktree_path: String,
    committed_at: i64,
}

fn parse_branch_refs(out: &str) -> Vec<RawRef> {
    out.split(RS)
        .filter_map(|rec| {
            let f: Vec<&str> = rec.trim_start_matches(['\r', '\n']).split(FS).collect();
            (f.len() >= 7 && f[0].starts_with("refs/")).then(|| RawRef {
                refname: f[0].into(),
                symref: f[1].into(),
                upstream: f[2].into(),
                track: f[3].trim().into(),
                head: f[4].trim() == "*",
                worktree_path: f[5].trim().into(),
                committed_at: f[6].trim().parse().unwrap_or(0),
            })
        })
        .collect()
}

/// `refs/remotes/<remote>/<branch>`, the longest configured remote name winning.
pub fn split_remote_ref(refname: &str, remotes: &[String]) -> Option<(String, String)> {
    let short = refname.strip_prefix("refs/remotes/")?;
    if let Some(r) = remotes.iter().filter(|r| short.len() > r.len() + 1 && short.starts_with(&format!("{r}/"))).max_by_key(|r| r.len()) {
        return Some((r.clone(), short[r.len() + 1..].to_string()));
    }
    let (r, b) = short.split_once('/')?;
    (!r.is_empty() && !b.is_empty()).then(|| (r.to_string(), b.to_string()))
}

/// Local and remote-tracking branches in one list (mergeBranchRefs): current first, other
/// local branches, then remote branches no local one tracks, each most recent first.
fn merge_branch_refs(refs: &[RawRef], remotes: &[String]) -> Vec<Value> {
    let mut locals = vec![];
    let mut remote_refs = vec![];
    for r in refs {
        if let Some(name) = r.refname.strip_prefix("refs/heads/") {
            let up = r.upstream.starts_with("refs/remotes/").then(|| split_remote_ref(&r.upstream, remotes)).flatten();
            let upstream = (!r.upstream.is_empty()).then(|| r.upstream.trim_start_matches("refs/remotes/").trim_start_matches("refs/heads/").to_string());
            locals.push((r.committed_at, json!({
                "ref": name, "name": name, "local": true, "current": r.head, "remote": up.map(|u| u.0), "upstream": upstream,
                "upstreamGone": r.track.split(|c: char| !c.is_alphanumeric()).any(|w| w == "gone"),
                "ahead": track_count(&r.track, "ahead "), "behind": track_count(&r.track, "behind "),
                "worktreePath": (!r.head && !r.worktree_path.is_empty()).then(|| r.worktree_path.clone()), "committedAt": r.committed_at,
            })));
        } else if r.refname.starts_with("refs/remotes/") && r.symref.is_empty() {
            if let Some((remote, branch)) = split_remote_ref(&r.refname, remotes).filter(|(_, b)| b != "HEAD") {
                remote_refs.push((r.committed_at, remote, branch));
            }
        }
    }
    let tracked: Vec<String> = locals.iter().filter_map(|(_, b)| b["upstream"].as_str().map(str::to_string)).collect();
    let mut remote_only: Vec<(i64, Value)> = remote_refs
        .into_iter()
        .filter(|(_, r, b)| !tracked.contains(&format!("{r}/{b}")))
        .map(|(t, r, b)| (t, json!({ "ref": format!("{r}/{b}"), "name": b, "local": false, "current": false, "remote": r, "upstream": null, "upstreamGone": false, "ahead": 0, "behind": 0, "worktreePath": null, "committedAt": t })))
        .collect();
    let recent = |v: &mut Vec<(i64, Value)>| v.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1["ref"].as_str().cmp(&b.1["ref"].as_str())));
    let (mut current, mut others): (Vec<_>, Vec<_>) = locals.into_iter().partition(|(_, b)| b["current"] == true);
    recent(&mut others);
    recent(&mut remote_only);
    current.append(&mut others);
    current.append(&mut remote_only);
    current.into_iter().map(|(_, b)| b).collect()
}

fn last_fetch(git: &Path, root: &Path) -> Option<u64> {
    let (ok, out) = run(git, root, &["rev-parse", "--git-path", "FETCH_HEAD"]);
    let rel = out.trim();
    if !ok || rel.is_empty() {
        return None;
    }
    let p = if Path::new(rel).is_absolute() { PathBuf::from(rel) } else { root.join(rel) };
    std::fs::metadata(p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_millis() as u64)
}

/// The branch picker's list (listAllBranches).
pub fn list_all_branches(git: &Path, root: &Path) -> Value {
    let (ok, refs) = run(git, root, &["for-each-ref", &format!("--format={BRANCH_REF_FORMAT}"), "refs/heads", "refs/remotes"]);
    let remotes: Vec<String> = match run(git, root, &["remote"]) {
        (true, out) => out.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect(),
        _ => vec![],
    };
    let list = if ok { merge_branch_refs(&parse_branch_refs(&refs), &remotes) } else { vec![] };
    let locals: Vec<&Value> = list.iter().filter(|b| b["local"] == true).collect();
    json!({
        "current": locals.iter().find(|b| b["current"] == true).map(|b| b["name"].clone()).unwrap_or(json!("")),
        "all": locals.iter().map(|b| b["name"].clone()).collect::<Vec<_>>(),
        "list": list,
        "remotes": remotes,
        "lastFetchedAt": last_fetch(git, root),
    })
}

pub fn assert_safe_ref(name: &str) -> Result<&str, String> {
    let n = name.trim();
    if n.is_empty() || n.starts_with('-') {
        return Err(format!("Invalid branch name: \"{name}\""));
    }
    Ok(n)
}

/// How to check out a local branch or a remote one (planBranchCheckout): never a name git
/// could read as a pathspec. `(branch, remote ref when tracking, git args)`.
pub fn plan_checkout(target: &str, branches: &[Value]) -> Result<(String, Option<String>, Vec<String>), String> {
    let t = assert_safe_ref(target)?;
    let switch_to = |b: &Value| -> Result<(String, Option<String>, Vec<String>), String> {
        let name = b["name"].as_str().unwrap_or_default().to_string();
        if let Some(wt) = b["worktreePath"].as_str() {
            return Err(format!("Branch \"{name}\" is checked out in another worktree ({wt}). Open it there, or remove that worktree first."));
        }
        Ok((name.clone(), None, vec!["checkout".into(), "-B".into(), name.clone(), format!("refs/heads/{name}")]))
    };
    if let Some(b) = branches.iter().find(|b| b["local"] == true && b["name"] == t) {
        return switch_to(b);
    }
    if let Some(b) = branches.iter().find(|b| b["local"] == true && b["upstream"] == t) {
        return switch_to(b);
    }
    if let Some(remote) = branches.iter().find(|b| b["local"] == false && b["ref"] == t) {
        let name = remote["name"].as_str().unwrap_or_default().to_string();
        if let Some(clash) = branches.iter().find(|b| b["local"] == true && b["name"] == name.as_str()) {
            let tracks = clash["upstream"].as_str().map(|u| format!("tracks {u}")).unwrap_or_else(|| "has no upstream".into());
            return Err(format!("A local branch \"{name}\" already exists and {tracks}, so {t} can't be checked out under the same name. Switch to \"{name}\" instead."));
        }
        return Ok((name.clone(), Some(t.to_string()), vec!["checkout".into(), "-b".into(), name, "--track".into(), format!("refs/remotes/{t}")]));
    }
    Err(format!("No branch named \"{t}\". Checkout only switches to a local branch, or a remote-tracking branch such as origin/feature."))
}

fn checkout(git: &Path, root: &Path, target: &str) -> Result<String, String> {
    let list = list_all_branches(git, root)["list"].as_array().cloned().unwrap_or_default();
    let (branch, track, args) = plan_checkout(target, &list)?;
    if track.is_some() {
        let (ok, out) = run(git, root, &["check-ref-format", "--branch", &branch]);
        if !ok {
            return Err(out);
        }
    }
    let out = run_or_throw(git, root, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let said = match track {
        Some(r) => format!("Switched to new branch \"{branch}\", tracking {r}."),
        None => format!("Switched to branch \"{branch}\"."),
    };
    Ok(if out.is_empty() { said } else { format!("{out}\n{said}") })
}

/// The branch origin/HEAD points at, from `git ls-remote --symref origin HEAD`.
pub fn parse_remote_head_branch(out: &str) -> String {
    out.lines()
        .find_map(|l| {
            let rest = l.strip_prefix("ref:")?.trim_start().strip_prefix("refs/heads/")?;
            let (b, tail) = rest.split_once(char::is_whitespace)?;
            (tail.trim() == "HEAD").then(|| b.to_string())
        })
        .unwrap_or_default()
}

fn pull(git: &Path, root: &Path) -> Result<String, String> {
    let (ok, first) = run(git, root, &["pull", "--ff-only"]);
    if ok {
        return Ok(first.trim().to_string());
    }
    let unborn = first.contains("Cannot merge multiple branches into empty head")
        || (first.contains("There is no tracking information for the current branch") && !run(git, root, &["rev-parse", "--verify", "--quiet", "HEAD"]).0);
    if unborn {
        let branch = parse_remote_head_branch(&run(git, root, &["ls-remote", "--symref", "origin", "HEAD"]).1);
        if !branch.is_empty() {
            let out = run_or_throw(git, root, &["pull", "--ff-only", "origin", assert_safe_ref(&branch)?])?;
            run(git, root, &["branch", &format!("--set-upstream-to=origin/{branch}")]);
            return Ok(out);
        }
    }
    if let Some(at) = first.find("merge with the ref 'refs/heads/") {
        let rest = &first[at + "merge with the ref 'refs/heads/".len()..];
        if let Some((gone, tail)) = rest.split_once('\'') {
            if tail.contains("no such ref was fetched") {
                return Err(format!("Can't pull: the remote no longer has the branch \"{gone}\" that this branch tracks. Switch to another branch, or push this one to create it on the remote again."));
            }
        }
    }
    if first.contains("Cannot rebase onto multiple branches") || first.contains("Cannot fast-forward to multiple branches") {
        let (ok, cur) = run(git, root, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let cur = cur.trim();
        if ok && !cur.is_empty() && cur != "HEAD" && !cur.contains(char::is_whitespace) {
            let merges: Vec<String> = run(git, root, &["config", "--get-all", &format!("branch.{cur}.merge")]).1.lines().map(str::trim).filter(|l| !l.is_empty() && !l.contains(char::is_whitespace)).map(str::to_string).collect();
            let (rok, remote) = run(git, root, &["config", "--get", &format!("branch.{cur}.remote")]);
            let remote = if rok && !remote.trim().is_empty() { remote.trim().to_string() } else { "origin".into() };
            let pick = merges.iter().find(|m| **m == format!("refs/heads/{cur}")).or(merges.first());
            if let Some(pick) = pick.filter(|_| !remote.contains(char::is_whitespace) && !remote.starts_with('-')) {
                return run_or_throw(git, root, &["pull", "--ff-only", &remote, assert_safe_ref(pick.trim_start_matches("refs/heads/"))?]);
            }
        }
    }
    Err(if first.is_empty() { "git pull failed".into() } else { first })
}

fn push(git: &Path, root: &Path) -> Result<String, String> {
    let (ok, first) = run(git, root, &["push"]);
    if ok {
        return Ok(first.trim().to_string());
    }
    if first.contains("has no upstream branch") {
        let (ok, head) = run(git, root, &["rev-parse", "--abbrev-ref", "HEAD"]);
        let branch = if ok { head.trim().to_string() } else { String::new() };
        if !branch.is_empty() && branch != "HEAD" && !branch.contains(char::is_whitespace) {
            return run_or_throw(git, root, &["push", "--set-upstream", "origin", assert_safe_ref(&branch)?]);
        }
        return Err("Can't push: this branch has no upstream, and HEAD isn't on a named branch (detached HEAD, or the repository has no commits yet). Commit first, or check out a branch.".into());
    }
    Err(if first.is_empty() { "git push failed".into() } else { first })
}

/// Local branches whose remote upstream is gone (goneBranches): `(name, upstream, remote,
/// protected reason, worktree path)`. The current branch and one open in another worktree
/// are listed but protected.
type Gone = (String, String, String, Option<&'static str>, Option<String>);

fn gone_branches(list: &[Value]) -> Vec<Gone> {
    list.iter()
        .filter(|b| b["local"] == true && b["upstreamGone"] == true && b["remote"].is_string() && b["upstream"].is_string())
        .map(|b| {
            let wt = b["worktreePath"].as_str().map(str::to_string);
            let protect = if b["current"] == true { Some("current") } else if wt.is_some() { Some("worktree") } else { None };
            (b["name"].as_str().unwrap_or_default().to_string(), b["upstream"].as_str().unwrap_or_default().to_string(), b["remote"].as_str().unwrap_or_default().to_string(), protect, wt)
        })
        .collect()
}


/// The gate every clean-up delete goes through, against a fresh list (assertGoneBranchDeletable).
fn assert_gone_deletable(name: &str, list: &[Value]) -> Result<Gone, String> {
    let n = assert_safe_ref(name)?;
    let Some(gone) = gone_branches(list).into_iter().find(|g| g.0 == n) else {
        return Err(if list.iter().any(|b| b["local"] == true && b["name"] == n) {
            format!("Branch \"{n}\" still has its upstream on the remote (or never had one), so it isn't part of the cleanup.")
        } else {
            format!("No local branch named \"{n}\".")
        });
    };
    match gone.3 {
        Some("current") => Err(format!("Branch \"{n}\" is the current branch. Switch to another branch first.")),
        Some(_) => Err(format!("Branch \"{n}\" is checked out in another worktree ({}), so it can't be deleted.", gone.4.clone().unwrap_or_default())),
        None => Ok(gone),
    }
}

/// Commits on a gone branch that its upstream, the remote's default branch or the current
/// branch don't have (countUnmerged): `(base, count)`, best effort.
fn count_unmerged(git: &Path, root: &Path, gone: &Gone) -> (Option<String>, Option<u64>) {
    let resolves = |r: &str| run(git, root, &["rev-parse", "--verify", "--quiet", &format!("{r}^{{commit}}")]).0;
    let base = if resolves(&format!("refs/remotes/{}", gone.1)) {
        Some(gone.1.clone())
    } else {
        let (ok, head) = run(git, root, &["symbolic-ref", "--quiet", "--short", &format!("refs/remotes/{}/HEAD", gone.2)]);
        let head = head.trim().to_string();
        if ok && !head.is_empty() && resolves(&format!("refs/remotes/{head}")) {
            Some(head)
        } else {
            let (ok, cur) = run(git, root, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
            (ok && !cur.trim().is_empty()).then(|| cur.trim().to_string())
        }
    };
    let Some(base) = base else { return (None, None) };
    let (ok, out) = run(git, root, &["rev-list", "--count", &format!("{base}..refs/heads/{}", gone.0)]);
    let count = if ok { out.trim().parse().ok() } else { None };
    (Some(base), count)
}

fn delete_result(branch: &str, deleted: bool, unmerged: bool, count: Option<u64>, base: Option<String>, output: &str) -> Value {
    json!({ "branch": branch, "deleted": deleted, "unmerged": unmerged, "unmergedCount": count, "base": base, "output": output })
}

/// `git branch -d` on gone-upstream branches (all deletable ones when `names` is empty); a
/// branch with unmerged commits is kept with its count. Remote branches are never touched.
pub fn delete_gone_branches(git: &Path, root: &Path, names: &[String]) -> Vec<Value> {
    let list = list_all_branches(git, root)["list"].as_array().cloned().unwrap_or_default();
    let mut targets: Vec<String> = vec![];
    if names.is_empty() {
        targets = gone_branches(&list).into_iter().filter(|g| g.3.is_none()).map(|g| g.0).collect();
    } else {
        for n in names.iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
            if !targets.contains(&n) {
                targets.push(n);
            }
        }
    }
    targets
        .iter()
        .map(|name| {
            let gone = match assert_gone_deletable(name, &list) {
                Ok(g) => g,
                Err(e) => return delete_result(name, false, false, None, None, &e),
            };
            let (ok, out) = run(git, root, &["branch", "-d", "--", &gone.0]);
            if ok {
                return delete_result(&gone.0, true, false, Some(0), None, out.trim());
            }
            let (base, count) = count_unmerged(git, root, &gone);
            delete_result(&gone.0, false, out.to_lowercase().contains("not fully merged") || count.unwrap_or(0) > 0, count, base, out.trim())
        })
        .collect()
}

/// Deletes ONE gone-upstream branch with its unmerged commits (`git branch -D`), counted first.
pub fn force_delete_gone_branch(git: &Path, root: &Path, name: &str) -> Result<Value, String> {
    let list = list_all_branches(git, root)["list"].as_array().cloned().unwrap_or_default();
    let gone = assert_gone_deletable(name, &list)?;
    let (base, count) = count_unmerged(git, root, &gone);
    let out = run_or_throw(git, root, &["branch", "-D", "--", &gone.0])?;
    Ok(delete_result(&gone.0, true, count.unwrap_or(0) > 0, count, base, &out))
}

/// One line per branch for the toast and MCP text.
pub fn summarize_deletes(results: &[Value]) -> String {
    if results.is_empty() {
        return "No local branches with a deleted upstream to clean up.".into();
    }
    results
        .iter()
        .map(|x| {
            let b = x["branch"].as_str().unwrap_or_default();
            if x["deleted"] == true {
                format!("Deleted {b}.")
            } else if x["unmerged"] == true {
                let n = x["unmergedCount"].as_u64().map(|n| n.to_string()).unwrap_or_else(|| "some".into());
                let into = x["base"].as_str().map(|b| format!(" into {b}")).unwrap_or_default();
                format!("Kept {b}: {n} commit(s) not merged{into}. Delete it anyway only if those commits are not needed.")
            } else {
                format!("Kept {b}: {}", x["output"].as_str().unwrap_or_default())
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Copies `<root>/<file>` into `backup_dir` before a discard; refuses paths outside the repo.
pub fn backup_working_file(root: &Path, file: &str, backup_dir: &Path) -> Result<Option<PathBuf>, String> {
    let rel = Path::new(file);
    let escapes = rel.is_absolute() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir | std::path::Component::Prefix(_) | std::path::Component::RootDir));
    if file.trim().is_empty() || escapes {
        return Err(format!("Refusing to discard a path outside the repository: {file}"));
    }
    let src = root.join(rel);
    if !src.is_file() {
        return Ok(None);
    }
    let dest = backup_dir.join(rel);
    if let Some(p) = dest.parent() {
        std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
    }
    std::fs::copy(&src, &dest).map_err(|e| e.to_string())?;
    Ok(Some(dest))
}

/// The unified diff of one file: staged against the index, unstaged against the working
/// tree, an untracked file as all added.
pub fn diff_file(git: &Path, root: &Path, file: &str, staged: bool) -> String {
    let args: Vec<&str> = if staged { vec!["diff", "--cached", "--", file] } else { vec!["diff", "--", file] };
    let (_, out) = run(git, root, &args);
    if !out.trim().is_empty() {
        return out;
    }
    run(git, root, &["diff", "--no-index", "--", "/dev/null", file]).1
}

/// The actions that lose work need `payload.confirm = true`: the window sends it after its own
/// dialog, an AI client after telling the user. Checked here, in the op, so no caller (an MCP
/// tool, the CLI, another op) reaches them without it.
pub fn confirm_gate(action: &str, payload: &Value) -> Result<(), String> {
    if payload["confirm"] == true {
        return Ok(());
    }
    let msg = match action {
        "discardFile" => "discardFile overwrites uncommitted changes. Confirm with the user, then call again with payload.confirm = true.",
        "deleteGoneBranches" => "deleteGoneBranches deletes local branches whose upstream was deleted on the remote (git branch -d; branches with unmerged commits are kept). Tell the user which branches, then call again with payload.confirm = true.",
        "forceDeleteGoneBranch" => "forceDeleteGoneBranch deletes a branch WITH its unmerged commits (git branch -D). Tell the user the branch and how many commits are lost (deleteGoneBranches reports unmergedCount), then call again with payload.confirm = true.",
        _ => return Ok(()),
    };
    Err(msg.to_string())
}

/// What `git clone` may be given (sites.cloneGit): https://, ssh://, scp-style `user@host:path`,
/// file:// and an absolute local path; http:// only for this machine. Everything else is refused:
/// a leading `-` is an option to git, and `<helper>::<address>` runs a remote helper (`ext::` runs
/// any command).
pub fn check_clone_url(url: &str) -> Result<(), String> {
    const HELP: &str = "Use an https://, ssh://, git@host:path or file:// URL (http:// only for localhost).";
    let refuse = |why: &str| Err(format!("{why} {HELP}"));
    if url.starts_with('-') {
        return refuse("A repository URL can't start with a dash.");
    }
    if url.chars().any(char::is_control) {
        return refuse("The repository URL has control characters.");
    }
    let lower = url.to_ascii_lowercase();
    // `scheme://[user[:pass]@]host[:port]/…`: the host, never empty or an option.
    let host_of = |rest: &str| -> Option<String> {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let host = authority.rsplit('@').next().unwrap_or("");
        let host = match host.strip_prefix('[') {
            Some(v6) => format!("[{}]", v6.split(']').next().unwrap_or("")),
            None => host.split(':').next().unwrap_or("").to_string(),
        };
        (!host.is_empty() && !host.starts_with('-') && !authority.starts_with('-')).then_some(host)
    };
    if let Some(rest) = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("ssh://")) {
        return match host_of(rest) {
            Some(_) => Ok(()),
            None => refuse("The repository URL has no valid host."),
        };
    }
    if let Some(rest) = lower.strip_prefix("http://") {
        return match host_of(rest).as_deref() {
            Some("localhost" | "127.0.0.1" | "[::1]") => Ok(()),
            _ => refuse("Plain http:// is only cloned from this machine."),
        };
    }
    if lower.starts_with("file://") {
        return Ok(());
    }
    if url.contains("::") {
        return refuse("Git remote helpers (helper::address) are not cloned.");
    }
    // A local repository by its absolute path (C:/repos/x.git, /srv/git/x.git).
    let b = url.as_bytes();
    let drive_path = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\');
    if url.starts_with('/') || (cfg!(windows) && (drive_path || url.starts_with(r"\\"))) {
        return Ok(());
    }
    // scp-style: user@host:path.
    if !lower.contains("://") {
        if let Some((login, path)) = url.split_once(':') {
            if let Some((user, host)) = login.split_once('@') {
                let word = |s: &str, extra: &str| !s.is_empty() && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c));
                if word(user, "._-") && word(host, ".-") && !path.is_empty() {
                    return Ok(());
                }
            }
        }
    }
    refuse("This repository URL is not supported.")
}

/// Adds `rule` on a line of its own to an ignore file that doesn't have it. Only ever appended to:
/// what is in the file stays as it is, whatever its encoding.
pub(crate) fn add_ignore_rule(file: &Path, rule: &str) -> Result<(), String> {
    use std::io::Write;
    let failed = |e: std::io::Error| format!("{}: {e}", file.display());
    let text = crate::base::atomic::read_to_edit_or_new(file).map_err(failed)?.unwrap_or_default();
    if text.lines().any(|l| l.trim() == rule) {
        return Ok(());
    }
    let sep = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(file).map_err(failed)?;
    f.write_all(format!("{sep}{rule}\n").as_bytes()).map_err(failed)
}

/// The ignore list of `dir`'s repository that only this computer has (`.git/info/exclude`), also
/// when the repository starts further up or `.git` is a file (a worktree: its repository's list).
/// None without a repository. Doesn't need git.
pub(crate) fn local_exclude(dir: &Path) -> Option<PathBuf> {
    let dir = std::fs::canonicalize(dir).ok()?;
    let top = dir.ancestors().find(|a| a.join(".git").exists())?;
    let mut own = top.join(".git");
    if own.is_file() {
        let text = std::fs::read_to_string(&own).ok()?;
        own = top.join(text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim());
    }
    let common = std::fs::read_to_string(own.join("commondir")).map(|t| own.join(t.trim())).unwrap_or(own);
    common.join("HEAD").is_file().then(|| common.join("info").join("exclude"))
}

/// One Git panel action (siteGitAction). `backup_dir` is where a discard keeps the file.
pub fn action(git: &Path, root: &Path, action: &str, payload: &Value, backup_dir: &Path) -> Result<Value, String> {
    confirm_gate(action, payload)?;
    let s = |k: &str| payload[k].as_str().map(str::trim).filter(|v| !v.is_empty());
    let output = |o: String| Ok(json!({ "output": o }));
    match action {
        "pull" => output(pull(git, root)?),
        "push" => output(push(git, root)?),
        "fetch" => output(run_or_throw(git, root, &["fetch", "--all", "--prune"])?),
        "fetchQuiet" => output(run(git, root, &["fetch", "--all", "--prune"]).1.trim().to_string()),
        "fetchTry" => {
            let (ok, out) = run(git, root, &["fetch", "--all", "--prune"]);
            Ok(json!({ "output": out.trim(), "ok": ok }))
        }
        "stageAll" => output(run_or_throw(git, root, &["add", "-A"])?),
        "stage" => output(run_or_throw(git, root, &["add", "--", s("file").ok_or("No file specified to stage.")?])?),
        "unstage" => output(run_or_throw(git, root, &["restore", "--staged", "--", s("file").ok_or("No file specified to unstage.")?])?),
        "discardFile" => {
            let file = s("file").ok_or("No file specified to discard.")?;
            let backup = backup_working_file(root, file, backup_dir)?;
            run_or_throw(git, root, &["checkout", "--", file])?;
            output(match backup {
                Some(b) => format!("Discarded changes to {file}. A copy was saved to {}", b.display()),
                None => format!("Discarded changes to {file}."),
            })
        }
        "ignore" => {
            let rel = s("file").ok_or("No file specified to ignore.")?;
            add_ignore_rule(&root.join(".gitignore"), rel)?;
            output(format!("Added \"{rel}\" to .gitignore"))
        }
        "commit" => {
            let message = s("message").ok_or("A commit message is required.")?;
            if payload["all"] != false {
                run_or_throw(git, root, &["add", "-A"])?;
            }
            output(run_or_throw(git, root, &["commit", "-m", message])?)
        }
        "checkout" => output(checkout(git, root, payload["branch"].as_str().filter(|b| !b.is_empty()).ok_or("No branch specified.")?)?),
        "createBranch" => output(run_or_throw(git, root, &["checkout", "-b", assert_safe_ref(s("branch").ok_or("A branch name is required.")?)?])?),
        "deleteGoneBranches" => {
            let names: Vec<String> = payload["branches"].as_array().map(|a| a.iter().map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).collect()).unwrap_or_default();
            let results = delete_gone_branches(git, root, &names);
            Ok(json!({ "output": summarize_deletes(&results), "ok": results.iter().all(|r| r["deleted"] == true), "results": results }))
        }
        "forceDeleteGoneBranch" => {
            let r = force_delete_gone_branch(git, root, s("branch").ok_or("No branch specified.")?)?;
            let lost = match r["unmergedCount"].as_u64().filter(|n| *n > 0) {
                Some(n) => format!(" {n} unmerged commit(s) were dropped{}.", r["base"].as_str().map(|b| format!(" (not in {b})")).unwrap_or_default()),
                None => String::new(),
            };
            Ok(json!({ "output": format!("Deleted {}.{lost}", r["branch"].as_str().unwrap_or_default()), "ok": true, "results": [r] }))
        }
        other => Err(format!("Unknown git action: {other}")),
    }
}

#[cfg(test)]
mod tests {
    /// A git that hangs, and the file it makes once it runs. Written by a child `sh`: on Linux an
    /// exec fails with "Text file busy" when another test thread forked while this process still
    /// held the script open for writing.
    #[cfg(unix)]
    fn hanging_git(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let (git, started) = (dir.join("git"), dir.join("started"));
        let made = std::process::Command::new("/bin/sh")
            .args(["-c", "printf '%s' \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh"])
            .arg(format!("#!/bin/sh\n: > '{}'\nsleep 60\necho git version 2.55.0\n", started.display()))
            .arg(&git)
            .status()
            .unwrap();
        assert!(made.success());
        (git, started)
    }

    #[cfg(unix)]
    #[test]
    fn a_git_that_hangs_is_ended_at_the_limit() {
        let _one = crate::base::process::setup_test_lock();
        let t = tempfile::tempdir().unwrap();
        let (git, started) = hanging_git(t.path());
        let began = std::time::Instant::now();
        let out = super::version_output(&git, std::time::Duration::from_secs(2));
        assert!(matches!(out, Err(crate::base::process::SetupError::TimedOut)), "{out:?}");
        assert!(began.elapsed() < std::time::Duration::from_secs(6), "{:?}", began.elapsed());
        assert!(started.exists(), "the stand-in ran");
    }

    #[cfg(unix)]
    #[test]
    fn a_git_that_hangs_has_no_known_version() {
        let _one = crate::base::process::setup_test_lock();
        let t = tempfile::tempdir().unwrap();
        let (git, started) = hanging_git(t.path());
        let began = std::time::Instant::now();
        assert_eq!(super::read_version(&git), None);
        assert!(began.elapsed() < super::VERSION_LIMIT + std::time::Duration::from_secs(4), "{:?}", began.elapsed());
        assert!(started.exists(), "the stand-in ran");
    }

    #[test]
    fn repo_names_from_urls() {
        use super::repo_name_from_url as r;
        assert_eq!(r("https://github.com/laravel/laravel.git"), "laravel");
        assert_eq!(r("git@github.com:me/My-App.GIT"), "My-App");
        assert_eq!(r("https://example.com/a/b/"), "b");
        assert_eq!(r("file:///tmp/repo"), "repo");
    }

    use super::*;

    /// Removes the download's folder while it is being written (what a second install did),
    /// the first `vanish` times.
    struct Racing {
        body: &'static [u8],
        dir: PathBuf,
        vanish: std::sync::atomic::AtomicUsize,
    }

    impl Fetch for Racing {
        fn fetch(&self, _url: &str, out: &mut dyn std::io::Write) -> Result<u64, String> {
            out.write_all(self.body).map_err(|e| e.to_string())?;
            if self.vanish.load(std::sync::atomic::Ordering::SeqCst) > 0 {
                self.vanish.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
                std::fs::remove_dir_all(&self.dir).map_err(|e| e.to_string())?;
            }
            Ok(self.body.len() as u64)
        }
    }

    #[test]
    fn a_download_whose_folder_vanished_is_fetched_again_then_explained() {
        // ".git-download/PortableGit-2.55.0.7z.exe: The
        // system cannot find the path specified. (os error 3)".
        use sha2::Digest;
        let body: &'static [u8] = b"portable git";
        let sha: String = sha2::Sha256::digest(body).iter().map(|b| format!("{b:02x}")).collect();
        let art = artifact("git", Format::Raw, &sha, "https://mirror.invalid/PortableGit.7z.exe".into());
        let t = tempfile::tempdir().unwrap();
        let work = t.path().join(".git-download-1");
        std::fs::create_dir_all(&work).unwrap();
        let dest = work.join("PortableGit.7z.exe");
        let once = Racing { body, dir: work.clone(), vanish: 1.into() };
        download_installer(&art, &once, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), body, "fetched again into a new folder");

        let always = Racing { body, dir: work.clone(), vanish: 9.into() };
        let e = download_installer(&art, &always, &dest).unwrap_err();
        assert!(e.starts_with("Git's installer disappeared right after it was downloaded") && e.contains("antivirus"), "{e}");
        assert!(!is_missing_path("could not download git: https://x: HTTP 404"));
    }

    #[cfg(any(windows, target_os = "macos"))]
    #[test]
    fn a_second_install_waits_for_the_first_and_takes_its_result() {
        struct NoFetch;
        impl Fetch for NoFetch {
            fn fetch(&self, url: &str, _out: &mut dyn std::io::Write) -> Result<u64, String> {
                panic!("the second install downloaded {url}");
            }
        }
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path());
        let first = INSTALL.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let d2 = data.clone();
        let second = std::thread::spawn(move || install_with(&d2, &NoFetch, &|_| {}));
        std::thread::sleep(std::time::Duration::from_millis(200));
        // The first one finishes: git is there.
        std::fs::create_dir_all(bundled_exe(&data).parent().unwrap()).unwrap();
        std::fs::write(bundled_exe(&data), b"git").unwrap();
        drop(first);
        let v = second.join().unwrap().unwrap();
        assert_eq!(v["installed"], true, "{v}");
    }

    /// `git clone` gets a repository address, never an option or a remote helper.
    #[test]
    fn clone_urls_are_checked() {
        for ok in [
            "https://github.com/laravel/laravel.git",
            "HTTPS://github.com/laravel/laravel",
            "https://user:token@gitlab.example.com:8443/group/app.git",
            "ssh://git@github.com/laravel/laravel.git",
            "ssh://git@[2001:db8::1]:2222/app.git",
            "git@github.com:laravel/laravel.git",
            "deploy.user@git.example-host.com:group/app",
            "file:///srv/git/app.git",
            "file:///C:/repos/app.git",
            "http://localhost/app.git",
            "http://127.0.0.1:3000/me/app.git",
            "http://[::1]:3000/me/app.git",
            "/srv/git/app.git",
        ] {
            assert_eq!(check_clone_url(ok), Ok(()), "{ok}");
        }
        if cfg!(windows) {
            assert_eq!(check_clone_url("C:/repos/app.git"), Ok(()));
            assert_eq!(check_clone_url(r"C:\repos\app.git"), Ok(()));
            assert_eq!(check_clone_url(r"\\nas\git\app.git"), Ok(()));
        } else {
            assert!(check_clone_url("C:/repos/app.git").is_err());
        }
        for (bad, why) in [
            ("--upload-pack=calc.exe", "dash"),
            ("-oProxyCommand=calc", "dash"),
            ("-c core.sshCommand=calc https://x/y", "dash"),
            ("ext::sh -c 'touch /tmp/pwned'", "remote helpers"),
            ("EXT::sh -c id", "remote helpers"),
            ("fd::17/foo", "remote helpers"),
            ("testgit::/srv/x", "remote helpers"),
            ("http://example.com/app.git", "only cloned from this machine"),
            ("http://localhost.evil.com/app.git", "only cloned from this machine"),
            ("http://127.0.0.1@evil.com/app.git", "only cloned from this machine"),
            ("ssh://-oProxyCommand=calc/x", "no valid host"),
            ("ssh://git@-oProxyCommand=calc/x", "no valid host"),
            ("https:///app.git", "no valid host"),
            ("git://github.com/laravel/laravel.git", "not supported"),
            ("ftp://example.com/app.git", "not supported"),
            ("github.com/laravel/laravel", "not supported"),
            ("relative/path", "not supported"),
            ("-evil@host:path", "dash"),
            ("user@-evil:path", "not supported"),
            ("git@github.com:", "not supported"),
            ("https://github.com/a.git\n--upload-pack=x", "control characters"),
        ] {
            let e = check_clone_url(bad).unwrap_err();
            assert!(e.contains(why), "{bad:?}: {e}");
            assert!(e.contains("Use an https://"), "{e}");
        }
    }

    /// The actions that lose work are refused by the action itself without confirm.
    #[test]
    fn destructive_actions_need_confirm() {
        for a in ["discardFile", "deleteGoneBranches", "forceDeleteGoneBranch"] {
            assert!(confirm_gate(a, &json!({})).unwrap_err().starts_with(a), "{a}");
            assert!(confirm_gate(a, &json!({ "confirm": false })).is_err(), "{a}");
            assert!(confirm_gate(a, &json!({ "confirm": "true" })).is_err(), "{a}: only the boolean counts");
            assert!(confirm_gate(a, &Value::Null).is_err(), "{a}");
            assert_eq!(confirm_gate(a, &json!({ "confirm": true })), Ok(()), "{a}");
            // Refused before git runs: the paths here don't exist.
            let nowhere = Path::new("/nonexistent/envkit-test");
            assert!(action(nowhere, nowhere, a, &json!({ "file": "a.txt", "branch": "x" }), nowhere).unwrap_err().starts_with(a), "{a}");
        }
        for a in ["pull", "push", "fetch", "stage", "unstage", "commit", "checkout", "createBranch", "ignore"] {
            assert_eq!(confirm_gate(a, &json!({})), Ok(()), "{a}");
        }
    }

    #[test]
    fn porcelain_status_parses_like_electron() {
        let out = "## main...origin/main [ahead 2, behind 1]\0 M a.php\0A  b.php\0?? c.log\0R  new.txt\0old.txt\0UU d\0";
        let d = parse_status(out);
        assert_eq!((d["branch"].clone(), d["upstream"].clone(), d["ahead"].clone(), d["behind"].clone(), d["clean"].clone()), (json!("main"), json!("origin/main"), json!(2), json!(1), json!(false)));
        let kinds: Vec<_> = d["files"].as_array().unwrap().iter().map(|f| (f["path"].as_str().unwrap(), f["kind"].as_str().unwrap(), f["staged"].as_bool().unwrap())).collect();
        assert_eq!(kinds, [("a.php", "modified", false), ("b.php", "added", true), ("c.log", "untracked", false), ("new.txt", "renamed", true), ("d", "conflict", true)]);
        let d = parse_status("## No commits yet on main\0");
        assert_eq!((d["branch"].clone(), d["upstream"].clone(), d["clean"].clone()), (json!("main"), json!(null), json!(true)));
        assert_eq!(parse_status("## HEAD (no branch)\0")["detached"], true);
    }

    #[test]
    fn branches_merge_local_and_remote() {
        let rec = |f: [&str; 7]| f.join("\u{1f}") + "\u{1e}";
        let out = [
            rec(["refs/heads/main", "", "refs/remotes/origin/main", "ahead 1", "*", "/r", "300"]),
            rec(["refs/heads/old", "", "refs/remotes/origin/old", "gone", " ", "", "100"]),
            rec(["refs/heads/wt", "", "", "", " ", "/r/.worktrees/wt", "200"]),
            rec(["refs/remotes/origin/HEAD", "refs/remotes/origin/main", "", "", " ", "", "300"]),
            rec(["refs/remotes/origin/main", "", "", "", " ", "", "300"]),
            rec(["refs/remotes/origin/feature/x", "", "", "", " ", "", "250"]),
        ]
        .concat();
        let list = merge_branch_refs(&parse_branch_refs(&out), &["origin".into()]);
        let refs: Vec<&str> = list.iter().map(|b| b["ref"].as_str().unwrap()).collect();
        assert_eq!(refs, ["main", "wt", "old", "origin/feature/x"]);
        assert_eq!((list[0]["ahead"].clone(), list[0]["remote"].clone(), list[2]["upstreamGone"].clone(), list[1]["worktreePath"].clone()), (json!(1), json!("origin"), json!(true), json!("/r/.worktrees/wt")));
        assert!(plan_checkout("wt", &list).unwrap_err().contains("checked out in another worktree"));
        assert_eq!(plan_checkout("origin/main", &list).unwrap().2, ["checkout", "-B", "main", "refs/heads/main"]);
        assert_eq!(plan_checkout("origin/feature/x", &list).unwrap().2, ["checkout", "-b", "feature/x", "--track", "refs/remotes/origin/feature/x"]);
        assert!(plan_checkout(".", &list).unwrap_err().starts_with("No branch named \".\""));
        assert_eq!(plan_checkout("-f", &list).unwrap_err(), "Invalid branch name: \"-f\"");
        assert_eq!(split_remote_ref("refs/remotes/my/fork/b", &["my/fork".into(), "my".into()]), Some(("my/fork".into(), "b".into())));
    }

    #[test]
    fn small_parsers() {
        assert_eq!(parse_version("git version 2.39.5 (Apple Git-154)"), Some("2.39.5".into()));
        assert_eq!(parse_version("git version 2.55.0.windows.1"), Some("2.55.0".into()));
        assert!(older("2.47.1", "2.54.0") && !older("2.54.0", "2.54.0"));
        assert_eq!(parse_remote_head_branch("ref: refs/heads/trunk\tHEAD\nabc\tHEAD\n"), "trunk");
        let d = tempfile::tempdir().unwrap();
        assert!(backup_working_file(d.path(), "../x", d.path()).is_err());
        assert_eq!(backup_working_file(d.path(), "gone.txt", d.path()).unwrap(), None);
    }

    /// A stand-in git that prints `msg` on stderr and exits with `code`, whatever it is asked.
    fn fake_git(dir: &Path, msg: &str, code: i32) -> PathBuf {
        let text = dir.join("says.txt");
        std::fs::write(&text, msg).unwrap();
        if cfg!(windows) {
            let exe = dir.join("git.cmd");
            std::fs::write(&exe, format!("@echo off\r\ntype \"{}\" 1>&2\r\nexit /b {code}\r\n", text.display())).unwrap();
            exe
        } else {
            let exe = dir.join("git");
            std::fs::write(&exe, format!("#!/bin/sh\ncat '{}' >&2\nexit {code}\n", text.display())).unwrap();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            exe
        }
    }

    fn classified(git: &Path, root: &Path, action_name: &str, payload: Value) -> ActionError {
        action_classified(git, root, action_name, &payload, &root.join("backup")).unwrap_err()
    }

    /// A real message (0.34, macOS, German git): the Git tab's refusals from the
    /// user's own working tree were reported, as classic's benign patterns are English. git's own
    /// refusal is now told apart by its exit status, so the user keeps the text in their language
    /// and it stays out of error telemetry.
    #[test]
    fn a_git_refusal_in_any_language_is_the_users_not_reported() {
        let rebase = "error: Pull mit Rebase nicht möglich: Sie haben Änderungen, die nicht zum Commit vorgemerkt sind.\nerror: Bitte committen Sie die Änderungen oder benutzen Sie \"stash\".";
        let checkout = "error: Ihre lokalen Änderungen in den folgenden Dateien würden beim Auschecken überschrieben werden:\n\tREADME.md\nBitte committen oder stashen Sie Ihre Änderungen, bevor Sie Branches wechseln.\nAbbruch";
        let unmerged = "database/seeders/data/version-history.json: needs merge\n\nerror: you need to resolve your current index first";
        let english = "error: Your local changes to the following files would be overwritten by checkout:\n\tREADME.md\nPlease commit your changes or stash them before you switch branches.\nAborting";
        for (msg, code, action_name, payload) in [
            (rebase, 128, "pull", json!({})),
            (rebase, 1, "pull", json!({})),
            (checkout, 1, "createBranch", json!({ "branch": "feature" })),
            (english, 1, "createBranch", json!({ "branch": "feature" })),
            (checkout, 1, "commit", json!({ "message": "wip", "all": false })),
            // An unmerged index.
            (unmerged, 128, "pull", json!({})),
            (unmerged, 1, "createBranch", json!({ "branch": "feature" })),
        ] {
            let d = tempfile::tempdir().unwrap();
            let git = fake_git(d.path(), msg, code);
            let e = classified(&git, d.path(), action_name, payload);
            assert_eq!(e, ActionError { message: msg.to_string(), git_refused: true }, "{action_name} exit {code}");
        }
        // The text alone doesn't say it (what was reported), English does through classic's list.
        for msg in [rebase, checkout] {
            assert!(!crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:sites:gitRun': Error: {msg}")));
        }
        assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:sites:gitRun': Error: {english}")));
    }

    /// Failures that are EnvKit's stay reported: git's usage error (EnvKit's own arguments), a git
    /// that doesn't start, EnvKit's own messages, and the index-write advice EnvKit adds.
    #[test]
    fn envkit_side_git_failures_stay_reported() {
        let d = tempfile::tempdir().unwrap();
        let usage = fake_git(d.path(), "error: unknown option `frobnicate'\nusage: git pull [<options>]", 129);
        assert!(!classified(&usage, d.path(), "pull", json!({})).git_refused, "exit 129");

        let missing = d.path().join("no-such-git").join(if cfg!(windows) { "git.exe" } else { "git" });
        assert!(!classified(&missing, d.path(), "pull", json!({})).git_refused, "spawn error");

        let refusing = fake_git(d.path(), "fatal: something", 128);
        assert!(!classified(&refusing, d.path(), "frobnicate", json!({})).git_refused, "unknown action");
        assert!(!classified(&refusing, d.path(), "createBranch", json!({ "branch": "-x" })).git_refused, "bad branch name");

        let index = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(index.path().join(".git")).unwrap();
        let locked = fake_git(index.path(), "fatal: Unable to create '/r/.git/index.lock': File exists.", 128);
        let e = classified(&locked, index.path(), "stageAll", json!({}));
        assert!(!e.git_refused && e.message.contains("Git couldn't write"), "{e:?}");

        // Outside action_classified nothing is collected (no thread-local left behind).
        let (ok, _) = run(&refusing, d.path(), &["status"]);
        assert!(!ok && REFUSALS.with(|r| r.borrow().is_none()));
    }

    /// The same with the real git: a checkout over a changed file exits 1 and is git's refusal.
    #[test]
    fn a_real_checkout_over_local_changes_is_a_git_refusal() {
        if !crate::test_tools::git() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let git = Path::new("git");
        let sh = |args: &[&str]| assert!(run(git, r, args).0, "git {args:?}");
        sh(&["init", "-q", "-b", "main"]);
        sh(&["config", "user.email", "t@example.com"]);
        sh(&["config", "user.name", "t"]);
        sh(&["config", "core.autocrlf", "false"]);
        std::fs::write(r.join("a.txt"), "one\n").unwrap();
        sh(&["add", "-A"]);
        sh(&["commit", "-q", "-m", "one"]);
        sh(&["checkout", "-q", "-b", "other"]);
        std::fs::write(r.join("a.txt"), "two\n").unwrap();
        sh(&["commit", "-q", "-am", "two"]);
        sh(&["checkout", "-q", "main"]);
        std::fs::write(r.join("a.txt"), "mine\n").unwrap();
        let e = classified(git, r, "checkout", json!({ "branch": "other" }));
        assert!(e.git_refused && e.message.contains("a.txt"), "{e:?}");
    }

    #[test]
    fn unreadable_as_utf8_gitignore_keeps_its_bytes() {
        let d = tempfile::tempdir().unwrap();
        let gi = d.path().join(".gitignore");
        let mine: &[u8] = b"/vendor\n# caf\xe9";
        std::fs::write(&gi, mine).unwrap();
        let ignore = |f: &str| action(Path::new("git"), d.path(), "ignore", &json!({ "file": f }), d.path());
        ignore("a.log").unwrap();
        assert_eq!(std::fs::read(&gi).unwrap(), [mine, b"\na.log\n"].concat());
        ignore("a.log").unwrap();
        assert_eq!(std::fs::read(&gi).unwrap(), [mine, b"\na.log\n"].concat(), "added once");
        // UTF-16: a line of plain text in it would break it for git.
        let utf16 = [0xFFu8, 0xFE, b'v', 0, b'\n', 0];
        std::fs::write(&gi, utf16).unwrap();
        assert!(ignore("a.log").unwrap_err().contains(".gitignore"));
        assert_eq!(std::fs::read(&gi).unwrap(), utf16);
        std::fs::remove_file(&gi).unwrap();
        ignore("a.log").unwrap();
        assert_eq!(std::fs::read(&gi).unwrap(), b"a.log\n");
    }
}
