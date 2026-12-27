//! The AI Ops sandbox (Electron's ai-ops/sandbox.ts): a git worktree of the site on its own
//! branch under `<data>/ai-ops/worktrees/<run id>`, with the project's git-ignored runtime files
//! (.env, vendor/, node_modules/, wp-config.php…) copied in so it runs like the original. Bots
//! only change files there; the user merges or discards.

use std::path::{Path, PathBuf};

use crate::sites::git::run as run_git;

pub struct Sandbox {
    pub dir: PathBuf,
    pub branch: String,
    pub base_branch: String,
    /// Commit the worktree started from.
    pub base_sha: String,
}

pub fn worktrees_dir(data: &Path) -> PathBuf {
    data.join("ai-ops").join("worktrees")
}

fn git(git_exe: &Path, root: &Path, args: &[&str]) -> Result<String, String> {
    let (ok, out) = run_git(git_exe, root, args);
    if !ok {
        let lines: Vec<&str> = out.trim().split('\n').collect();
        return Err(format!("git {} failed: {}", args[0], lines[lines.len().saturating_sub(2)..].join(" ")));
    }
    Ok(out)
}

/// Two paths name the same folder (realpath on both sides, case-insensitive on Windows).
fn same_dir(a: &Path, b: &Path) -> bool {
    let canon = |p: &Path| {
        let c = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = c.to_string_lossy().trim_start_matches(r"\\?\").to_string();
        if cfg!(windows) {
            s.to_lowercase().replace('/', "\\")
        } else {
            s
        }
    };
    canon(a) == canon(b)
}

pub fn is_git_repo(git_exe: &Path, root: &Path) -> bool {
    let (ok, out) = run_git(git_exe, root, &["rev-parse", "--show-toplevel"]);
    ok && same_dir(Path::new(out.trim()), root)
}

pub fn current_branch(git_exe: &Path, root: &Path) -> String {
    let (ok, out) = run_git(git_exe, root, &["symbolic-ref", "--quiet", "--short", "HEAD"]);
    if ok {
        out.trim().to_string()
    } else {
        String::new()
    }
}

/// Never copy these ignored paths into the sandbox.
const SKIP_COPY: [&str; 6] = [".worktrees", ".git", ".DS_Store", "storage/logs", ".idea", ".vscode"];

/// Git-ignored entries of `root` (`--directory` collapses fully ignored folders to one entry).
pub fn ignored_entries(git_exe: &Path, root: &Path) -> Vec<String> {
    let (ok, out) = run_git(git_exe, root, &["ls-files", "--others", "--ignored", "--exclude-standard", "--directory", "-z"]);
    if !ok {
        return vec![];
    }
    out.split('\0').map(|e| e.trim_end_matches('/').to_string()).filter(|e| !e.is_empty() && !SKIP_COPY.contains(&e.as_str()) && !e.split('/').any(|p| p == ".worktrees")).collect()
}

/// Copy a file or folder; copy-on-write clones on macOS (APFS) so vendor/ is cheap.
pub fn clone_copy(src: &Path, dest: &Path) -> std::io::Result<()> {
    if let Some(p) = dest.parent() {
        std::fs::create_dir_all(p)?;
    }
    if cfg!(target_os = "macos") {
        let ok = crate::base::process::std_command("cp").arg("-Rc").arg(src).arg(dest).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        if ok {
            return Ok(());
        }
    }
    copy_rec(src, dest)
}

fn copy_rec(src: &Path, dest: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(src)?;
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, dest);
        #[cfg(windows)]
        return if src.is_dir() { std::os::windows::fs::symlink_dir(target, dest) } else { std::os::windows::fs::symlink_file(target, dest) };
    }
    if meta.is_dir() {
        std::fs::create_dir_all(dest)?;
        for e in std::fs::read_dir(src)? {
            let e = e?;
            copy_rec(&e.path(), &dest.join(e.file_name()))?;
        }
        return Ok(());
    }
    std::fs::copy(src, dest).map(|_| ())
}

pub fn create_sandbox(git_exe: &Path, data: &Path, root: &Path, run_id: &str, prefix: &str) -> Result<Sandbox, String> {
    let base_branch = current_branch(git_exe, root);
    let base_sha = git(git_exe, root, &["rev-parse", "HEAD"])?.trim().to_string();
    let dir = worktrees_dir(data).join(run_id);
    let branch = format!("envkit/{prefix}-{run_id}");
    std::fs::create_dir_all(worktrees_dir(data)).map_err(|e| e.to_string())?;
    let _ = crate::sites::worktree::forget(git_exe, root, &dir);
    let dir_s = dir.to_string_lossy().to_string();
    git(git_exe, root, &["worktree", "add", "-b", &branch, &dir_s, &base_sha])?;
    for entry in ignored_entries(git_exe, root) {
        let (src, dest) = (root.join(&entry), dir.join(&entry));
        if !src.exists() || dest.exists() {
            continue;
        }
        // best-effort: a missing cache file must not stop the run
        let _ = clone_copy(&src, &dest);
    }
    Ok(Sandbox { dir, branch, base_branch, base_sha })
}

/// Files changed in the worktree (tracked + new, respecting .gitignore).
pub fn changed_files(git_exe: &Path, dir: &Path) -> Result<Vec<String>, String> {
    let out = git(git_exe, dir, &["status", "--porcelain", "-z", "--untracked-files=all"])?;
    Ok(out.split('\0').filter(|l| l.len() > 3).map(|l| l[3..].to_string()).collect())
}

/// Commit everything the bot changed; false when nothing changed.
pub fn commit_sandbox(git_exe: &Path, dir: &Path, message: &str) -> Result<bool, String> {
    if changed_files(git_exe, dir)?.is_empty() {
        return Ok(false);
    }
    git(git_exe, dir, &["add", "-A"])?;
    git(git_exe, dir, &["-c", "user.name=EnvKit", "-c", "user.email=bots@envkit.local", "-c", "commit.gpgsign=false", "commit", "--no-verify", "-m", message])?;
    Ok(true)
}

pub struct DiffResult {
    pub diff: String,
    pub files: u64,
    pub added: u64,
    pub removed: u64,
}

const MAX_DIFF: usize = 200_000;

pub fn sandbox_diff(git_exe: &Path, dir: &Path, base_sha: &str) -> Result<DiffResult, String> {
    let range = format!("{base_sha}..HEAD");
    let diff = git(git_exe, dir, &["diff", "--no-color", &range])?;
    let stat = git(git_exe, dir, &["diff", "--numstat", &range])?;
    let (mut files, mut added, mut removed) = (0, 0, 0);
    for line in stat.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(a), Some(r), Some(_)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let num = |s: &str| if s == "-" { Some(0) } else { s.parse::<u64>().ok() };
        let (Some(a), Some(r)) = (num(a), num(r)) else { continue };
        files += 1;
        added += a;
        removed += r;
    }
    let diff = if diff.len() > MAX_DIFF {
        let mut cut = MAX_DIFF;
        while !diff.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}\n… (diff truncated)", &diff[..cut])
    } else {
        diff
    };
    Ok(DiffResult { diff, files, added, removed })
}

const UNCOMMITTED_OVERLAP: &str = "Your uncommitted changes touch the same files. Commit or stash them, then merge again.";

/// Merge the sandbox branch into the branch the user is on. Refuses when they switched
/// branches, or when their uncommitted work touches a file the sandbox changed; on a conflict
/// the merge is aborted and nothing changes.
pub fn merge_sandbox(git_exe: &Path, root: &Path, branch: &str, base_branch: &str) -> Result<(), String> {
    let now = current_branch(git_exe, root);
    if !base_branch.is_empty() && now != base_branch {
        return Err(format!("You're on \"{}\" now; switch back to \"{base_branch}\" to merge.", if now.is_empty() { "a detached HEAD" } else { &now }));
    }
    let touched: std::collections::HashSet<String> = git(git_exe, root, &["diff", "--name-only", "-z", &format!("HEAD...{branch}")])?.split('\0').filter(|s| !s.is_empty()).map(str::to_string).collect();
    if changed_files(git_exe, root)?.iter().any(|f| touched.contains(f)) {
        return Err(UNCOMMITTED_OVERLAP.into());
    }
    let msg = format!("Merge {branch}");
    let (ok, out) = run_git(git_exe, root, &["-c", "user.name=EnvKit", "-c", "user.email=bots@envkit.local", "merge", "--no-ff", "--no-edit", "-m", &msg, branch]);
    if !ok {
        let _ = run_git(git_exe, root, &["merge", "--abort"]);
        let reason = if out.contains("would be overwritten") {
            UNCOMMITTED_OVERLAP.to_string()
        } else if out.contains("CONFLICT") {
            "The changes conflict with newer commits on your branch. Nothing was merged.".to_string()
        } else {
            let lines: Vec<&str> = out.trim().split('\n').collect();
            lines[lines.len().saturating_sub(2)..].join(" ")
        };
        return Err(reason);
    }
    Ok(())
}

/// Remove the worktree; `delete_branch` also drops the sandbox branch.
pub fn remove_sandbox(git_exe: &Path, root: &Path, dir: &Path, branch: &str, delete_branch: bool) {
    let _ = run_git(git_exe, root, &["worktree", "remove", "--force", &dir.to_string_lossy()]);
    if dir.exists() {
        let _ = std::fs::remove_dir_all(dir);
    }
    // Still listed when `remove` failed and the folder went above.
    let _ = crate::sites::worktree::forget(git_exe, root, dir);
    if delete_branch {
        let _ = run_git(git_exe, root, &["branch", "-D", branch]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sh(dir: &Path, args: &[&str]) {
        let ok = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=T", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap().status.success();
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn sandbox_round_trip() {
        if !crate::test_tools::git() {
            return;
        }
        let git_exe = Path::new("git");
        let t = tempfile::tempdir().unwrap();
        let (root, data) = (t.path().join("site"), t.path().join("data"));
        std::fs::create_dir_all(&root).unwrap();
        sh(&root, &["init", "-q", "-b", "main"]);
        // A Windows git with core.autocrlf=true would check the merged file out with CRLF.
        sh(&root, &["config", "core.autocrlf", "false"]);
        std::fs::write(root.join(".gitignore"), "vendor/\n.env\n").unwrap();
        std::fs::write(root.join("index.php"), "<?php echo 1;\n").unwrap();
        sh(&root, &["add", "-A"]);
        sh(&root, &["commit", "-qm", "init"]);
        std::fs::create_dir_all(root.join("vendor/x")).unwrap();
        std::fs::write(root.join("vendor/x/a.php"), "a").unwrap();
        std::fs::write(root.join(".env"), "APP_KEY=x").unwrap();
        assert!(is_git_repo(git_exe, &root));
        let sb = create_sandbox(git_exe, &data, &root, "r1", "doctor").unwrap();
        assert_eq!((sb.branch.as_str(), sb.base_branch.as_str()), ("envkit/doctor-r1", "main"));
        assert!(sb.dir.join("vendor/x/a.php").is_file() && sb.dir.join(".env").is_file());
        assert!(!commit_sandbox(git_exe, &sb.dir, "nothing").unwrap());
        std::fs::write(sb.dir.join("index.php"), "<?php echo 2;\n").unwrap();
        std::fs::write(sb.dir.join("new.php"), "<?php\n").unwrap();
        assert!(commit_sandbox(git_exe, &sb.dir, "EnvKit Doctor: fix").unwrap());
        let d = sandbox_diff(git_exe, &sb.dir, &sb.base_sha).unwrap();
        assert_eq!((d.files, d.added, d.removed), (2, 2, 1));
        assert!(d.diff.contains("+<?php echo 2;"));
        // Uncommitted work on the same file blocks the merge.
        std::fs::write(root.join("index.php"), "<?php echo 9;\n").unwrap();
        assert_eq!(merge_sandbox(git_exe, &root, &sb.branch, "main").unwrap_err(), UNCOMMITTED_OVERLAP);
        sh(&root, &["checkout", "--", "index.php"]);
        merge_sandbox(git_exe, &root, &sb.branch, "main").unwrap();
        assert_eq!(std::fs::read_to_string(root.join("index.php")).unwrap(), "<?php echo 2;\n");
        remove_sandbox(git_exe, &root, &sb.dir, &sb.branch, true);
        assert!(!sb.dir.exists());
        let (_, branches) = run_git(git_exe, &root, &["branch"]);
        assert!(!branches.contains("envkit/"), "{branches}");
    }
}
