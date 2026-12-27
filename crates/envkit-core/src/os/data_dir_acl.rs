//! Windows: is the data folder private to its user?
//!
//! A data folder outside the user's profile (`C:\ProgramData\envkit`, the classic installer's
//! default; a custom `D:\envkit`) inherits its parent's access list, and under `C:\ProgramData`
//! that lets every local account read it and add files to it: `certs\ca.key` (a root this machine
//! trusts), the MCP token in `mcp.json`, the MySQL root password in `config.toml`, `share.json`,
//! and a planted program under `services\`. Such a folder gets a protected
//! access list: its user, SYSTEM and Administrators, nothing inherited (envkit-platform acl.rs).
//!
//! - The installer applies it (envkit-helper `repair-data-dir --defaults`, elevated).
//! - The daemon checks at every start ([`secure`]). A folder this user owns it fixes itself, no
//!   administrator needed. One it can't change (made by the classic EnvKit as administrator, or
//!   with someone else's files in it) is said in the log and in `envkit doctor`, and the window
//!   offers the repair through the elevated helper.
//! - A folder inside the profile is left alone: the profile already shuts other accounts out.
//! - A data folder that is a whole drive (`D:\`, which the classic app accepted) is reported, but
//!   its rights are never changed, here or by the helper: that would rewrite every file on the
//!   drive. The way out is moving EnvKit's files into a folder of their own (data_dir.rs
//!   move_out_of_drive_root, from Settings → Data directory).

use std::path::Path;

/// `root` is outside `profile` (the user's home folder). Windows paths: case-insensitive.
pub fn outside_profile(root: &Path, profile: Option<&Path>) -> bool {
    let norm = |p: &Path| p.to_string_lossy().replace('/', "\\").trim_end_matches('\\').to_lowercase();
    match profile.map(norm).filter(|p| !p.is_empty()) {
        Some(p) => {
            let r = norm(root);
            !(r == p || (r.len() > p.len() && r.starts_with(&p) && r.as_bytes()[p.len()] == b'\\'))
        }
        None => true,
    }
}

/// A well-known group by name, anything else by its SID.
fn who(sid: &str) -> String {
    match sid {
        "S-1-1-0" => "Everyone".into(),
        "S-1-5-11" => "Authenticated Users".into(),
        "S-1-5-32-545" => "Users".into(),
        "S-1-3-0" => "whoever creates a file".into(),
        other => other.to_string(),
    }
}

/// What the log, the doctor and the window say about a data folder other accounts can open.
pub fn open_message(root: &Path, item: &Path, others: &[String]) -> String {
    let names: Vec<String> = others.iter().map(|s| who(s)).collect();
    let item = item.strip_prefix(root).ok().filter(|p| !p.as_os_str().is_empty()).map(|p| p.display().to_string()).unwrap_or_else(|| "the folder itself".into());
    format!(
        "Other accounts on this PC can open EnvKit's data folder {} ({item}: {}). It holds the local certificate authority's key, access tokens and database passwords.",
        root.display(),
        if names.is_empty() { "it takes its access rights from the folder above".to_string() } else { names.join(", ") }
    )
}

/// Why the data folder is not private, or None: it is, it is inside the user's profile, or it
/// can't be told (a volume without access lists; never guessed as "open").
#[cfg(windows)]
pub fn problem(root: &Path) -> Option<String> {
    use envkit_platform::acl;
    if !outside_profile(root, std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).as_deref()) {
        return None;
    }
    let me = acl::current_user_sid().ok()?;
    let top = acl::read_security(root).ok()?;
    let others = acl::others_with_access(&top, &me);
    if !top.protected || !others.is_empty() {
        let said = open_message(root, root, &others);
        return Some(if crate::app::data_dir::is_drive_root(root) { format!("{said} {}", whole_drive_note(root)) } else { said });
    }
    if crate::app::data_dir::is_drive_root(root) {
        // Nothing below is checked: the items are EnvKit's, but their rights are not changed on a
        // whole drive either way.
        return None;
    }
    // The places a secret or a program lives: each must be closed too (an item with an entry of
    // its own, or one written before the folder was closed).
    let places = ["certs", "certs/ca.key", "config.toml", "mcp.json", "share.json", "analytics.json", "own-domain-token.json", "services", "conf", "run", "logs"];
    for rel in places {
        let p = root.join(rel);
        if let Ok(sec) = acl::read_security(&p) {
            let others = acl::others_with_access(&sec, &me);
            if !others.is_empty() {
                return Some(open_message(root, &p, &others));
            }
        }
    }
    None
}

#[cfg(not(windows))]
pub fn problem(_root: &Path) -> Option<String> {
    None
}

/// [`problem`], after trying to close the folder as this user (it can when the folder is its
/// own). What is left needs the elevated helper: `Some(message)`.
#[cfg(windows)]
pub fn secure(root: &Path) -> Option<String> {
    use envkit_platform::acl;
    let first = problem(root)?;
    if !repairable(root) {
        return Some(first);
    }
    let Ok(me) = acl::current_user_sid() else { return Some(first) };
    match acl::protect_tree(root, &me, crate::os::windows_tools::is_elevated()) {
        Ok(out) if out.failed == 0 => {
            tracing::info!(folder = %root.display(), "data folder made private to this user, SYSTEM and Administrators ({})", out.summary());
            problem(root)
        }
        Ok(out) => Some(format!("{} EnvKit closed what it may change ({}).", problem(root).unwrap_or(first), out.summary())),
        Err(why) => {
            tracing::debug!(folder = %root.display(), "data folder access list not changed: {why}");
            Some(first)
        }
    }
}

#[cfg(not(windows))]
pub fn secure(_root: &Path) -> Option<String> {
    None
}

/// Whether the window may ask about the repair now: at most once a week, remembered in
/// `run/access-repair-asked` (a "Not now" is not asked again at every launch, and not forgotten).
pub fn ask_due(root: &Path, now: std::time::SystemTime) -> bool {
    const EVERY: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);
    let marker = root.join("run").join("access-repair-asked");
    let asked = std::fs::metadata(&marker).and_then(|m| m.modified()).ok();
    if asked.is_some_and(|t| now.duration_since(t).is_ok_and(|d| d < EVERY)) {
        return false;
    }
    let _ = std::fs::create_dir_all(root.join("run"));
    let _ = std::fs::File::create(&marker).and_then(|f| f.set_modified(now));
    true
}

/// What to do about it, for the log and the doctor.
pub const REPAIR_HINT: &str = "open EnvKit and allow the repair it offers (an administrator prompt), or reinstall EnvKit: both make the folder private to you, SYSTEM and Administrators";

/// Whether EnvKit may change the folder's access rights at all (here, through the helper, or at
/// install). Not on a whole drive: the repair rewrites every item below the folder, which there
/// is every file on the drive, other programs' and other accounts' included. The helper refuses
/// one too (envkit-helper `repair_refused`), so the window doesn't offer a repair that fails.
pub fn repairable(root: &Path) -> bool {
    !crate::app::data_dir::is_drive_root(root)
}

/// Why a whole drive is left as it is, after [`open_message`].
#[cfg(any(windows, test))]
fn whole_drive_note(root: &Path) -> String {
    format!(
        "That folder is the whole drive {}, so EnvKit does not change its access rights (it would change them for every file on the drive). Move EnvKit's files into a folder of their own, such as {}, in Settings → Data directory; EnvKit then makes that folder private.",
        root.display(),
        root.join("EnvKit").display()
    )
}

/// [`REPAIR_HINT`], or for a whole drive what can be done instead.
pub fn repair_hint(root: &Path) -> &'static str {
    if repairable(root) {
        REPAIR_HINT
    } else {
        "move EnvKit's files into a folder of their own (Settings → Data directory, e.g. D:\\EnvKit): EnvKit does not change the access rights of a whole drive"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_folder_outside_the_profile_is_checked() {
        let home = Path::new(r"C:\Users\me");
        assert!(!outside_profile(Path::new(r"C:\Users\me\AppData\Local\envkit"), Some(home)));
        assert!(!outside_profile(Path::new(r"c:/users/ME/AppData/Local/envkit/"), Some(home)));
        assert!(!outside_profile(home, Some(home)));
        assert!(outside_profile(Path::new(r"C:\ProgramData\envkit"), Some(home)));
        assert!(outside_profile(Path::new(r"D:\envkit"), Some(home)));
        // Another profile, and a folder that only starts with the same letters.
        assert!(outside_profile(Path::new(r"C:\Users\meg\envkit"), Some(home)));
        assert!(outside_profile(Path::new(r"C:\Users\other\envkit"), Some(home)));
        assert!(outside_profile(Path::new(r"C:\ProgramData\envkit"), None));
    }

    #[test]
    fn the_message_names_the_place_and_who_gets_in() {
        let root = Path::new("C:/ProgramData/envkit");
        let m = open_message(root, &root.join("certs").join("ca.key"), &["S-1-5-32-545".into(), "S-1-5-21-1-2-3-1002".into()]);
        assert!(m.contains("ca.key: Users, S-1-5-21-1-2-3-1002"), "{m}");
        assert!(open_message(root, root, &[]).contains("the folder itself: it takes its access rights from the folder above"));
    }

    #[test]
    fn a_whole_drive_is_reported_but_never_repaired() {
        let t = tempfile::tempdir().unwrap();
        let root: std::path::PathBuf = t.path().components().take_while(|c| matches!(c, std::path::Component::Prefix(_) | std::path::Component::RootDir)).collect();
        assert!(!repairable(&root));
        assert!(repairable(t.path()));
        assert_eq!(repair_hint(t.path()), REPAIR_HINT);
        assert!(repair_hint(&root).contains("whole drive"));
        let note = whole_drive_note(&root);
        assert!(note.contains("does not change its access rights") && note.contains("EnvKit"), "{note}");
    }

    #[test]
    fn the_repair_is_offered_once_a_week() {
        let t = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        let days = |n: u64| std::time::Duration::from_secs(n * 24 * 3600);
        assert!(ask_due(t.path(), now));
        assert!(!ask_due(t.path(), now));
        assert!(!ask_due(t.path(), now + days(6)));
        assert!(ask_due(t.path(), now + days(8)));
        assert!(!ask_due(t.path(), now + days(9)));
    }

    /// A real folder with ProgramData's rights: reported as open, closed by its own
    /// user without an administrator, then quiet; a file planted with rights of its own is found.
    #[cfg(windows)]
    #[test]
    fn an_open_data_folder_is_reported_and_closed_by_its_owner() {
        use envkit_platform::acl;
        // Outside the profile (set ENVKIT_ACL_SCRATCH to such a folder); a temp folder is inside
        // it and would not be checked at all.
        let Some(scratch) = std::env::var_os("ENVKIT_ACL_SCRATCH").filter(|v| !v.is_empty()) else {
            let t = tempfile::tempdir().unwrap();
            if !outside_profile(t.path(), std::env::var_os("USERPROFILE").map(std::path::PathBuf::from).as_deref()) {
                assert_eq!(problem(t.path()), None, "inside the profile: left alone");
                return;
            }
            return;
        };
        std::fs::create_dir_all(&scratch).unwrap();
        let t = tempfile::tempdir_in(scratch).unwrap();
        let root = t.path().join("envkit");
        std::fs::create_dir_all(root.join("certs")).unwrap();
        std::fs::create_dir_all(root.join("services").join("nginx")).unwrap();
        std::fs::write(root.join("certs").join("ca.key"), "key").unwrap();
        std::fs::write(root.join("config.toml"), "").unwrap();
        let grant = |p: &Path, g: &str| assert!(std::process::Command::new("icacls").arg(p).args(["/grant", g]).output().unwrap().status.success());
        grant(&root, "*S-1-5-32-545:(OI)(CI)RX");
        let said = problem(&root).expect("open");
        assert!(said.contains("Users") && said.contains("the folder itself"), "{said}");

        assert_eq!(secure(&root), None);
        assert_eq!(problem(&root), None);
        let me = acl::current_user_sid().unwrap();
        for p in [root.clone(), root.join("certs").join("ca.key"), root.join("services").join("nginx")] {
            assert!(acl::others_with_access(&acl::read_security(&p).unwrap(), &me).is_empty(), "{}", p.display());
        }
        // A secret that got an entry of its own afterwards.
        grant(&root.join("certs").join("ca.key"), "*S-1-1-0:R");
        let said = problem(&root).expect("open again");
        assert!(said.contains("ca.key: Everyone"), "{said}");
        assert_eq!(secure(&root), None);
    }
}
