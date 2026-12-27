//! A site's Git/GitHub status read straight from `.git` (Electron's git-status.ts): HEAD,
//! config, loose and packed refs, linked worktrees. No `git` spawn, so it is cheap to poll
//! and works without git installed. Never fails: anything unexpected is `{isRepo:false}`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

fn resolve(base: &Path, target: &str) -> PathBuf {
    let p = Path::new(target);
    if p.is_absolute() { p.to_path_buf() } else { base.join(p) }
}

/// The gitdir for a root, following a `.git` file (a linked worktree).
fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    let meta = std::fs::metadata(&dot).ok()?;
    if meta.is_dir() {
        return Some(dot);
    }
    let text = std::fs::read_to_string(&dot).ok()?;
    let target = text.trim().strip_prefix("gitdir:")?.trim();
    Some(resolve(root, target))
}

/// The common gitdir (refs and config) of a linked worktree, else the gitdir itself.
pub(crate) fn common_dir(git_dir: &Path) -> PathBuf {
    std::fs::read_to_string(git_dir.join("commondir")).map(|t| resolve(git_dir, t.trim())).unwrap_or_else(|_| git_dir.to_path_buf())
}

fn is_sha(s: &str) -> bool {
    s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

/// A ref's sha from a loose file or packed-refs.
fn read_ref(git_dir: &Path, common: &Path, r: &str) -> Option<String> {
    for base in [git_dir, common] {
        if let Ok(t) = std::fs::read_to_string(base.join(r)) {
            if is_sha(t.trim()) {
                return Some(t.trim().to_string());
            }
        }
    }
    let packed = std::fs::read_to_string(common.join("packed-refs")).ok()?;
    packed.lines().filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('^')).find_map(|l| {
        let (sha, name) = l.split_once(' ')?;
        (name.trim() == r).then(|| sha.trim().to_string())
    })
}

/// A GitHub owner/repo from an https or ssh origin URL.
pub fn parse_github_remote(url: &str) -> Option<Value> {
    let u = url.trim();
    let lower = u.to_ascii_lowercase();
    let rest = ["https://github.com/", "http://github.com/", "git@github.com:", "ssh://git@github.com/", "ssh://git@github.com:"]
        .iter()
        .find(|p| lower.starts_with(*p))
        .map(|p| &u[p.len()..])?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (owner, repo) = rest.split_once('/')?;
    let repo = if repo.to_ascii_lowercase().ends_with(".git") { &repo[..repo.len() - 4] } else { repo };
    if owner.is_empty() || repo.is_empty() {
        return None;
    }
    Some(json!({ "owner": owner, "repo": repo, "url": format!("https://github.com/{owner}/{repo}") }))
}

/// The first `url` of `[remote "origin"]` in the repo config.
fn origin_url(common: &Path) -> Option<String> {
    let text = std::fs::read_to_string(common.join("config")).ok()?;
    let mut in_origin = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            in_origin = t.trim_start_matches('[').trim_end_matches(']').split_whitespace().collect::<Vec<_>>() == ["remote", "\"origin\""];
            continue;
        }
        if in_origin {
            if let Some((k, v)) = t.split_once('=') {
                if k.trim() == "url" {
                    return Some(v.trim().to_string());
                }
            }
        }
    }
    None
}

pub fn read(root: &Path) -> Value {
    let Some(git_dir) = git_dir(root) else { return json!({ "isRepo": false }) };
    let common = common_dir(&git_dir);
    let Ok(head) = std::fs::read_to_string(git_dir.join("HEAD")) else { return json!({ "isRepo": true }) };
    let head = head.trim();
    let head_ref = head.strip_prefix("ref:").map(str::trim).filter(|r| r.starts_with("refs/heads/"));
    let branch = head_ref.map(|r| r["refs/heads/".len()..].trim().to_string()).unwrap_or_default();
    let local = match head_ref {
        Some(r) => read_ref(&git_dir, &common, r),
        None => is_sha(head).then(|| head.to_string()),
    };
    let remote = origin_url(&common);
    let github = remote.as_deref().and_then(parse_github_remote);
    let upstream = (!branch.is_empty() && remote.is_some()).then(|| read_ref(&git_dir, &common, &format!("refs/remotes/origin/{branch}"))).flatten();
    let sync = match (&upstream, &local) {
        (Some(u), Some(l)) if u == l => "synced",
        (Some(_), Some(_)) => "out-of-sync",
        _ => "no-upstream",
    };
    let mut out = json!({ "isRepo": true, "branch": branch, "detached": head_ref.is_none(), "github": github, "sync": sync });
    for (k, v) in [("remoteUrl", remote), ("localSha", local), ("upstreamSha", upstream)] {
        if let Some(v) = v {
            out[k] = json!(v);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "1111111111111111111111111111111111111111";
    const B: &str = "2222222222222222222222222222222222222222";

    #[test]
    fn github_remotes() {
        assert_eq!(parse_github_remote("git@github.com:Env-Kit/envkit.git").unwrap()["url"], "https://github.com/Env-Kit/envkit");
        assert_eq!(parse_github_remote("https://github.com/a/b/").unwrap()["repo"], "b");
        assert_eq!(parse_github_remote("ssh://git@github.com/a/b.git").unwrap()["owner"], "a");
        assert!(parse_github_remote("https://gitlab.com/a/b").is_none());
    }

    #[test]
    fn reads_branch_sync_and_linked_worktrees() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read(d.path()), json!({ "isRepo": false }));
        let g = d.path().join(".git");
        std::fs::create_dir_all(g.join("refs/heads")).unwrap();
        std::fs::write(g.join("HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(g.join("refs/heads/main"), format!("{A}\n")).unwrap();
        let s = read(d.path());
        assert_eq!((s["branch"].clone(), s["sync"].clone(), s["localSha"].clone(), s["github"].clone()), (json!("main"), json!("no-upstream"), json!(A), json!(null)), "{s}");
        std::fs::write(g.join("config"), "[core]\n\tbare = false\n[remote \"origin\"]\n\turl = git@github.com:o/r.git\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n").unwrap();
        std::fs::write(g.join("packed-refs"), format!("# pack-refs with: peeled\n{A} refs/remotes/origin/main\n")).unwrap();
        let s = read(d.path());
        assert_eq!((s["sync"].clone(), s["remoteUrl"].clone(), s["github"]["repo"].clone()), (json!("synced"), json!("git@github.com:o/r.git"), json!("r")), "{s}");
        std::fs::write(g.join("packed-refs"), format!("{B} refs/remotes/origin/main\n")).unwrap();
        assert_eq!(read(d.path())["sync"], "out-of-sync");

        // A linked worktree: `.git` is a file, refs live in the common dir.
        let wt = d.path().join("wt");
        let wg = g.join("worktrees").join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::create_dir_all(&wg).unwrap();
        std::fs::write(wt.join(".git"), format!("gitdir: {}\n", wg.display())).unwrap();
        std::fs::write(wg.join("commondir"), "../..\n").unwrap();
        std::fs::write(wg.join("HEAD"), format!("{B}\n")).unwrap();
        let s = read(&wt);
        assert_eq!((s["detached"].clone(), s["branch"].clone(), s["localSha"].clone(), s["remoteUrl"].clone()), (json!(true), json!(""), json!(B), json!("git@github.com:o/r.git")), "{s}");
    }
}
