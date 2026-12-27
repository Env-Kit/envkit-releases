//! Bakes the build identity (`ENVKIT_BUILD_ID`, read with `option_env!` in src/lib.rs). The window
//! compares it with a running daemon's (`version` op) to replace a daemon left over from another
//! build of the same version. The shell links this crate too, so both get the same id when they
//! are built from one tree. No build time in it: the shell and the daemon are two cargo
//! workspaces, built minutes apart, and a time would make every launch replace its own daemon.
//!
//! Order: the ENVKIT_BUILD_ID env var (packaging scripts set it, the same for every binary);
//! else a `build-id` file (`git archive --add-virtual-file`: a build whose source
//! has no .git); else the git commit; else none (the window then compares versions only).

use std::path::{Path, PathBuf};
use std::process::Command;

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(dir).args(args).output().ok()?;
    let s = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !s.is_empty()).then_some(s)
}

fn main() {
    println!("cargo:rerun-if-env-changed=ENVKIT_BUILD_ID");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let id_file = manifest.join("../../build-id");
    if id_file.exists() {
        println!("cargo:rerun-if-changed={}", id_file.display());
    }
    let from_env = std::env::var("ENVKIT_BUILD_ID").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let from_file = || std::fs::read_to_string(&id_file).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    let id = from_env.or_else(from_file).or_else(|| {
        let commit = git(&manifest, &["rev-parse", "--short=12", "HEAD"])?;
        // Re-run when HEAD moves: HEAD itself (a branch switch) and the branch's ref file (a
        // commit). A worktree's `.git` is a file; ask git where they are. Only existing paths:
        // a missing one would make cargo re-run this script (and rebuild the crate) every time.
        let branch = git(&manifest, &["symbolic-ref", "-q", "HEAD"]);
        for p in ["HEAD", "packed-refs"].into_iter().chain(branch.as_deref()) {
            let Some(path) = git(&manifest, &["rev-parse", "--git-path", p]) else { continue };
            let path = if Path::new(&path).is_absolute() { PathBuf::from(path) } else { manifest.join(path) };
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
        Some(commit)
    });
    if let Some(id) = id {
        println!("cargo:rustc-env=ENVKIT_BUILD_ID={id}");
    }
}
