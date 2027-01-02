//! Which folders are never a site: EnvKit's data folder (databases, passwords, certificate keys),
//! a folder that contains it, a whole drive, the system's folders and the user's own home folder.
//! Everything in a site's folder can be read at its address, by everyone in the network with LAN
//! access on and by every visitor of a share.
//!
//! [`ConfigStore`](crate::settings::config::ConfigStore) asks for every new or changed folder, so no way in
//! goes around it. A site saved with such a folder is kept, but not served ([`marked`]).

use std::path::{Path, PathBuf};

use crate::settings::config::{Config, Site};
use crate::base::winpath::real;

/// EnvKit's own folders in the data folder. Any other folder there (`projects`, `proxy-sites`, one
/// of the user's) can hold sites. When the data folder is a whole drive, the lists of
/// [`crate::app::data_dir::drive_root`] say what is EnvKit's: a new name goes there too.
const OWN: &[&str] = &[
    "ai-ops", "analytics", "backups", "bin", "cache", "certs", "conf", "data", "debug", "env-backups", "files", "ftp", "generated", "launchers", "locales", "logs", "opcache", "opensearch", "pgadmin",
    "rabbitmq", "run", "secrets", "services", "shell", "snapshots", "ssh", "tmp", "tools", "webview",
];

/// EnvKit's too, but the user's sites can be in them.
const HOLD_SITES: &[&str] = &["proxy-sites", "tomcat"];

/// Refused with everything in them, except the disks in `/run/media` ([`in_tree`]).
#[cfg(not(windows))]
const SYSTEM_TREES: &[&str] = &["/etc", "/private/etc", "/proc", "/sys", "/dev", "/boot", "/run", "/bin", "/sbin", "/lib", "/lib64", "/usr/bin", "/usr/sbin", "/usr/lib", "/System", "/root"];
/// Refused themselves; a project in them is fine (`/var/www/shop`, `/opt/shop`).
#[cfg(not(windows))]
const SYSTEM: &[&str] = &["/usr", "/usr/local", "/var", "/home", "/Users", "/opt", "/srv", "/tmp", "/mnt", "/media", "/Volumes", "/Library", "/Applications", "/private", "/private/var", "/private/tmp"];

fn env_dirs(names: &[&str]) -> Vec<PathBuf> {
    names.iter().filter_map(|n| std::env::var_os(n).filter(|v| !v.is_empty())).map(PathBuf::from).collect()
}

/// (with everything in them, themselves only)
fn system_folders(home: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    #[cfg(windows)]
    let (mut trees, mut only) = (env_dirs(&["SystemRoot"]), env_dirs(&["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData", "PUBLIC", "APPDATA", "LOCALAPPDATA"]));
    #[cfg(not(windows))]
    let (mut trees, mut only): (Vec<PathBuf>, Vec<PathBuf>) = (SYSTEM_TREES.iter().map(PathBuf::from).collect(), SYSTEM.iter().map(PathBuf::from).chain(env_dirs(&["XDG_CONFIG_HOME"])).collect());
    trees.extend([".ssh", ".gnupg", ".aws"].map(|d| home.join(d)));
    only.extend(["AppData", "Library", ".config"].map(|d| home.join(d)));
    (trees, only)
}

/// `C:\`, `/`, or the root of a WSL distribution. The root of a network share is somebody's
/// folder.
fn is_drive(dir: &Path) -> bool {
    if dir.parent().is_some() {
        return false;
    }
    let s = dir.to_string_lossy().to_lowercase();
    !s.starts_with(r"\\") || s.starts_with(r"\\wsl$\") || s.starts_with(r"\\wsl.localhost\")
}

/// The parts of a real path, compared without case where the system's folders are.
fn parts(p: &Path) -> Vec<String> {
    p.components().map(|c| c.as_os_str().to_string_lossy()).map(|s| if cfg!(any(windows, target_os = "macos")) { s.to_lowercase() } else { s.into_owned() }).collect()
}

/// Whether `p` is the system's folder `tree` or lies in it. Linux desktops mount the user's other disks
/// in `/run/media/<user>/<disk>` (some in `/run/media/<disk>`): what is in there is the user's, though
/// the rest of `/run` is the system's.
fn in_tree(p: &[String], tree: &[String]) -> bool {
    let on_disk = matches!(tree, [_, run] if run == "run") && matches!(p, [_, _, media, _, _, ..] if media == "media");
    p.starts_with(tree) && !on_disk
}

/// How many folders below `/run/media` a real path is; None outside it.
fn below_run_media(p: &[String]) -> Option<usize> {
    match p {
        [_, run, media, rest @ ..] if run == "run" && media == "media" => Some(rest.len()),
        _ => None,
    }
}

/// Whether another disk begins at `dir`; None when that can't be read. A missing folder is no disk.
#[cfg(unix)]
fn is_mount(dir: &Path) -> Option<bool> {
    use std::os::unix::fs::MetadataExt;
    let Some(up) = dir.parent() else { return Some(false) };
    match (std::fs::metadata(dir), std::fs::metadata(up)) {
        (Ok(a), Ok(b)) => Some(a.dev() != b.dev()),
        (Err(e), _) | (_, Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Some(false),
        _ => None,
    }
}

#[cfg(not(unix))]
fn is_mount(_: &Path) -> Option<bool> {
    Some(false)
}

/// A whole disk in `/run/media`, or a folder there that may be one: its folders can be deleted, the
/// disk can't.
pub fn is_disk(dir: &Path) -> bool {
    let dir = real(dir);
    matches!(below_run_media(&parts(&dir)), Some(1 | 2)) && is_mount(&dir) != Some(false)
}

/// `/run/media/<user>`, whose folders are disks and not projects. `/run/media/<disk>` is a disk.
pub fn holds_disks(dir: &Path) -> bool {
    let dir = real(dir);
    below_run_media(&parts(&dir)) == Some(1) && is_mount(&dir) != Some(true)
}

/// One of the system's folders, or in one of those that belong to it whole.
pub fn is_system(dir: &Path, home: &Path) -> bool {
    let p = parts(&real(dir));
    let (trees, only) = system_folders(home);
    only.iter().any(|d| parts(&real(d)) == p) || trees.iter().any(|d| in_tree(&p, &parts(&real(d))))
}

/// The rule for one data folder; the folders it compares with are resolved once.
pub struct Rule {
    data: PathBuf,
    data_parts: Vec<String>,
    /// EnvKit's folders in a data folder that is a whole drive, where the names may be the user's.
    on_drive: Option<OnDrive>,
    home: Vec<String>,
    trees: Vec<Vec<String>>,
    only: Vec<Vec<String>>,
}

struct OnDrive {
    own: Vec<String>,
    /// A folder of the user's with EnvKit's passwords or data in it, as (folder, name): the folder itself
    /// is no site, nor is what has that name; the user's other folders in it can be.
    secret: Vec<(String, String)>,
}

impl OnDrive {
    fn read(data: &Path) -> Self {
        let crate::app::data_dir::DriveRoot { own, secret, .. } = crate::app::data_dir::drive_root(data);
        OnDrive { own: own.into_iter().filter(|n| !HOLD_SITES.contains(&n.as_str())).chain(crate::app::data_dir::STAYS.iter().map(|n| n.to_string())).collect(), secret }
    }

    fn has(&self, first: &str, second: Option<&String>) -> bool {
        self.own.iter().any(|n| n.eq_ignore_ascii_case(first)) || self.secret.iter().any(|(dir, name)| dir.eq_ignore_ascii_case(first) && second.is_none_or(|s| name.eq_ignore_ascii_case(s)))
    }
}

impl Rule {
    pub fn new(data: &Path) -> Self {
        Self::with_home(data, &crate::base::paths::home_dir())
    }

    fn with_home(data: &Path, home: &Path) -> Self {
        let data = real(data);
        let (trees, only) = system_folders(home);
        let resolved = |list: Vec<PathBuf>| list.iter().map(|p| parts(&real(p))).collect();
        Rule {
            data_parts: parts(&data),
            on_drive: is_drive(&data).then(|| OnDrive::read(&data)),
            home: parts(&real(home)),
            trees: resolved(trees),
            only: resolved(only),
            data,
        }
    }

    /// Why `dir` can't be a site, or None when it can.
    pub fn refusal(&self, dir: &Path) -> Option<String> {
        let dir = real(dir);
        let p = parts(&dir);
        let why = |what: String| Some(format!("{} {what} Choose the project's own folder.", dir.display()));
        const HOLDS: &str = "It holds your databases, passwords and certificate keys, so it can't be a site.";
        if p == self.data_parts {
            return why(format!("is EnvKit's data folder. {HOLDS}"));
        }
        if is_drive(&dir) {
            return why("is a whole drive. Everything on it could be read at the site's address, so it can't be a site.".into());
        }
        if self.data_parts.starts_with(&p) {
            return why(format!("contains EnvKit's data folder ({}). {HOLDS}", self.data.display()));
        }
        if let Some([first, rest @ ..]) = p.strip_prefix(self.data_parts.as_slice()) {
            let own = match &self.on_drive {
                Some(drive) => drive.has(first, rest.first()),
                None => OWN.iter().copied().chain(crate::extensions::active().map(|x| x.data_folder)).any(|n| n.eq_ignore_ascii_case(first)),
            };
            // A folder another build of EnvKit keeps its key or its servers in is EnvKit's too,
            // whatever its name. One of the lists alone says little: a stray file in the user's
            // projects folder must not take every site in it away.
            let own = own
                || dir.components().nth(self.data_parts.len()).map(|c| self.data.join(c)).is_some_and(|d| {
                    let holds_sites = first == "projects" || HOLD_SITES.contains(&first.as_str());
                    if holds_sites { crate::base::ssh_keys::holds_own_key(&d) } else { crate::base::ssh_keys::keeps_servers(&d) }
                });
            if own {
                return why(format!("belongs to EnvKit's data folder ({}). {HOLDS}", self.data.display()));
            }
        }
        if self.home.starts_with(&p) {
            return why("is your user folder or contains it. Everything in it could be read at the site's address, so it can't be a site.".into());
        }
        if self.only.contains(&p) || self.trees.iter().any(|t| in_tree(&p, t)) {
            return why("is a system folder, so it can't be a site.".into());
        }
        None
    }

    /// The same for a site: its folder and the one it serves. A reverse proxy has neither.
    pub fn site(&self, site: &Site) -> Option<String> {
        if site.root.as_os_str().is_empty() || site.framework.as_deref() == Some("proxy") {
            return None;
        }
        self.refusal(&site.root).or_else(|| {
            let served = site.served_dir();
            (served != site.root).then(|| self.refusal(&served)).flatten()
        })
    }
}

/// `cfg` as it is served: a site whose folder is refused answers with a page that says why, also
/// in place of the user's own vhost file.
pub fn marked(cfg: &Config, data: &Path) -> Config {
    let rule = Rule::new(data);
    let mut cfg = cfg.clone();
    for site in &mut cfg.sites {
        site.refused = rule.site(site);
        if site.refused.is_some() {
            site.custom_config = false;
        }
    }
    cfg
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn folders(t: &Path) -> (PathBuf, PathBuf) {
        let (data, home) = (t.join("base").join("envkit"), t.join("people").join("me"));
        for d in [data.join("certs"), data.join("projects").join("shop"), data.join("mine"), home.join("code").join("shop"), home.join(".ssh")] {
            std::fs::create_dir_all(d).unwrap();
        }
        (data, home)
    }

    #[test]
    fn envkits_own_folders_and_what_contains_them_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let (data, home) = folders(t.path());
        let rule = Rule::with_home(&data, &home);
        for (dir, says) in [
            (data.clone(), "is EnvKit's data folder."),
            (data.join("projects").join(".."), "is EnvKit's data folder."),
            (data.join("certs"), "belongs to EnvKit's data folder"),
            (data.join("services").join("not-there-yet"), "belongs to EnvKit's data folder"),
            (data.parent().unwrap().to_path_buf(), "contains EnvKit's data folder"),
            (home.clone(), "is your user folder"),
            (home.parent().unwrap().to_path_buf(), "is your user folder"),
            (home.join(".ssh"), "is a system folder"),
        ] {
            let r = rule.refusal(&dir).unwrap_or_else(|| panic!("{} was taken", dir.display()));
            assert!(r.contains(says) && r.ends_with("Choose the project's own folder."), "{r}");
        }
        for dir in [data.join("projects"), data.join("projects").join("shop"), data.join("proxy-sites").join("api"), data.join("mine"), home.join("code"), home.join("code").join("shop"), t.path().join("base").join("envkit-shop")] {
            assert_eq!(rule.refusal(&dir), None, "{}", dir.display());
        }
    }

    #[test]
    fn a_folder_with_envkits_ssh_key_is_refused_whatever_its_name() {
        let t = tempfile::tempdir().unwrap();
        let (data, home) = folders(t.path());
        let rule = Rule::with_home(&data, &home);
        std::fs::create_dir_all(data.join("Other-Build").join("logs")).unwrap();
        std::fs::write(data.join("Other-Build").join("id_ed25519"), crate::base::ssh_keys::generate_key().unwrap().0).unwrap();
        std::fs::write(data.join("mine").join("id_ed25519"), crate::base::ssh_keys::generate_key_with("me@example.com").unwrap().0).unwrap();
        for dir in [data.join("Other-Build"), data.join("Other-Build").join("logs")] {
            assert!(rule.refusal(&dir).unwrap().contains("belongs to EnvKit's data folder"));
        }
        assert_eq!(rule.refusal(&data.join("mine")), None);

        // The key is gone or damaged: both lists next to it say so too.
        let other = data.join("Other-Build");
        let lists = ["deployments.json", "known_hosts"];
        for key in [Some("damaged"), None] {
            match key {
                Some(text) => std::fs::write(other.join("id_ed25519"), text).unwrap(),
                None => std::fs::remove_file(other.join("id_ed25519")).unwrap(),
            }
            assert_eq!(rule.refusal(&other), None);
            lists.iter().for_each(|f| std::fs::write(other.join(f), "x").unwrap());
            assert!(rule.refusal(&other.join("logs")).is_some_and(|r| r.contains("belongs to EnvKit's data folder")), "{key:?}");
            lists.iter().for_each(|f| std::fs::remove_file(other.join(f)).unwrap());
        }
        // A stray one in a folder of the user's doesn't take the sites in it away, whatever its name.
        std::fs::create_dir_all(data.join("www").join("shop")).unwrap();
        for list in lists {
            std::fs::write(data.join("www").join(list), "x").unwrap();
            assert_eq!(rule.refusal(&data.join("www").join("shop")), None, "{list}");
            std::fs::remove_file(data.join("www").join(list)).unwrap();
            std::fs::write(data.join("projects").join(list), "x").unwrap();
        }
        assert_eq!(rule.refusal(&data.join("projects").join("shop")), None, "also both of them there");
    }

    #[test]
    fn a_link_to_the_data_folder_is_the_data_folder() {
        let t = tempfile::tempdir().unwrap();
        let (data, home) = folders(t.path());
        let project = home.join("code").join("shop");
        let link = project.join("public");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&data, &link).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&data).output().unwrap().status.success());
        let rule = Rule::with_home(&data, &home);
        assert!(rule.refusal(&link).unwrap().contains("is EnvKit's data folder."));
        let site = |doc_root: &str, framework: Option<&str>| Site { name: "shop".into(), root: project.clone(), doc_root: doc_root.into(), framework: framework.map(Into::into), ..Default::default() };
        assert!(rule.site(&site("public", None)).unwrap().contains("is EnvKit's data folder."));
        assert!(rule.site(&site(&data.join("certs").to_string_lossy(), None)).unwrap().contains("belongs to"));
        assert_eq!(rule.site(&site("", None)), None);
        assert_eq!(rule.site(&Site { root: data.clone(), ..site("", Some("proxy")) }), None);
    }

    #[cfg(windows)]
    #[test]
    fn drives_and_windows_own_folders_are_refused_however_they_are_written() {
        let t = tempfile::tempdir().unwrap();
        let (data, home) = folders(t.path());
        let rule = Rule::with_home(&data, &home);
        let windows = std::env::var("SystemRoot").unwrap();
        for dir in [r"C:\".to_string(), r"\\?\C:\".into(), windows.to_uppercase(), format!(r"{windows}\System32"), std::env::var("ProgramFiles").unwrap(), format!(r"\\?\{}", data.display()), data.display().to_string().to_uppercase()] {
            assert!(rule.refusal(Path::new(&dir)).is_some(), "{dir} was taken");
        }
        assert_eq!(rule.refusal(Path::new(r"\\nas\sites\shop")), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_root_and_the_systems_folders_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let (data, home) = folders(t.path());
        let rule = Rule::with_home(&data, &home);
        for dir in ["/", "/etc", "/etc/ssl", "/usr", "/var", "/dev"] {
            assert!(rule.refusal(Path::new(dir)).is_some(), "{dir} was taken");
        }
        for dir in ["/var/www/shop", "/srv/shop", "/opt/shop"] {
            assert_eq!(rule.refusal(Path::new(dir)), None, "{dir}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_project_on_a_disk_in_run_media_is_taken() {
        let t = tempfile::tempdir().unwrap();
        let (data, home) = folders(t.path());
        let rule = Rule::with_home(&data, &home);
        for dir in ["/run/media/me/Backup/projects/herd/shop", "/run/media/me/Backup/projects/herd", "/run/media/me/Backup", "/run/media/disk/shop"] {
            assert_eq!(rule.refusal(Path::new(dir)), None, "{dir}");
            assert!(!is_system(Path::new(dir), &home), "{dir}");
        }
        for dir in ["/run", "/run/media", "/run/media/me", "/run/user/1000/shop", "/run/systemd/media/me/shop"] {
            assert!(rule.refusal(Path::new(dir)).is_some(), "{dir} was taken");
            assert!(is_system(Path::new(dir), &home), "{dir}");
        }
    }

    #[test]
    fn the_folder_of_a_users_disks_is_told_from_a_disk() {
        for (dir, below) in [("/run/media", Some(0)), ("/run/media/me", Some(1)), ("/run/media/me/Backup", Some(2)), ("/run/user/1000", None), ("/media/me/Backup", None)] {
            assert_eq!(below_run_media(&parts(Path::new(dir))), below, "{dir}");
        }
        let t = tempfile::tempdir().unwrap();
        assert!(is_mount(&t.path().join("none")) == Some(false) && !is_disk(t.path()) && !holds_disks(t.path()));
        #[cfg(unix)]
        {
            std::fs::create_dir(t.path().join("shop")).unwrap();
            assert_eq!(is_mount(&t.path().join("shop")), Some(false));
            assert_eq!(is_mount(Path::new("/dev")), Some(true));
            std::fs::write(t.path().join("file"), "").unwrap();
            assert_eq!(is_mount(&t.path().join("file").join("x")), None, "what can't be read is not known");
            assert!(holds_disks(Path::new("/run/media/envkit-none")));
            assert!(!holds_disks(Path::new("/run/media/envkit-none/Backup")));
        }
    }

    #[test]
    fn only_the_disks_in_run_media_are_not_the_systems() {
        let is = |dir: &str, tree: &str| in_tree(&parts(Path::new(dir)), &parts(Path::new(tree)));
        assert!(!is("/run/media/me/Backup/projects/herd/shop", "/run"));
        for dir in ["/run", "/run/media", "/run/media/me", "/run/user/1000/shop"] {
            assert!(is(dir, "/run"), "{dir}");
        }
        assert!(is("/run/media/me/Backup/.ssh/keys", "/run/media/me/Backup/.ssh"), "a home folder on such a disk keeps its own");
        assert!(is("/etc/media/me/disk", "/etc"));
    }

    #[test]
    fn every_folder_of_envkits_is_decided_for_a_data_folder_that_is_a_drive_too() {
        // Never in a user's data folder (`shell` and `webview` belong to developer and test runs,
        // `analytics` to nothing any more).
        const NOT_THERE: &[&str] = &["analytics", "shell", "webview"];
        for name in OWN {
            assert!(crate::app::data_dir::decided(name) != NOT_THERE.contains(name), "{name}: put it into OWN_ENTRIES, MAYBE_OWN or STAYS (data_dir.rs), or a move out of a drive loses it");
        }
        for name in crate::app::data_dir::own_folders() {
            assert!(OWN.contains(&name) != HOLD_SITES.contains(&name), "{name}: put it into OWN, or into HOLD_SITES when the user's sites can be in it");
        }
    }

    /// On a drive a move takes that folder, so it is no site; a project with such a file stays one.
    #[test]
    fn on_a_drive_another_builds_folder_is_known_by_its_key_or_by_both_lists() {
        let t = tempfile::tempdir().unwrap();
        let (data, home) = folders(t.path());
        let refused = |d: &str| Rule { on_drive: Some(OnDrive::read(&data)), ..Rule::with_home(&data, &home) }.refusal(&data.join(d)).is_some();
        std::fs::write(data.join("mine").join("deployments.json"), "x").unwrap();
        assert!(!refused("mine"));
        std::fs::write(data.join("mine").join("known_hosts"), "x").unwrap();
        assert!(refused("mine"));
        std::fs::create_dir_all(data.join("other")).unwrap();
        assert!(!refused("other"));
        std::fs::write(data.join("other").join("id_ed25519"), crate::base::ssh_keys::generate_key().unwrap().0).unwrap();
        assert!(refused("other"));
    }

    /// A folder stands in for the drive.
    #[test]
    fn on_a_drive_a_folder_with_a_name_of_envkits_is_refused_only_when_it_is_envkits() {
        let t = tempfile::tempdir().unwrap();
        let (data, home) = folders(t.path());
        let put = |f: &str| {
            let f = data.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        };
        let rule = || Rule { on_drive: Some(OnDrive::read(&data)), ..Rule::with_home(&data, &home) };
        for f in ["secrets/index.php", "files/index.html", "ssh/id_ed25519", "ssh/known_hosts", "tomcat/webapps/shop/index.jsp", "tmp/shop/index.php", "ai-ops/app.py"] {
            put(f);
        }
        std::fs::create_dir_all(data.join("ftp")).unwrap();
        for dir in ["secrets", "files", "ssh", "ftp", "tomcat/webapps/shop", "tmp/shop", "ai-ops", "mine", "projects/shop"] {
            assert_eq!(rule().refusal(&data.join(dir)), None, "{dir}");
        }
        for f in ["env-backups/shop/.env.bkp.1", "ftp/users.json", "secrets/vault.json", "ssh/sessions.json", "ssh/keys/id_pi", "files/connections.json", "files/shop/index.php"] {
            put(f);
        }
        for dir in ["env-backups", "env-backups/shop", "ftp", "ftp/public", "secrets", "ssh", "ssh/keys", "files", "certs", "run", "logs"] {
            assert!(rule().refusal(&data.join(dir)).is_some_and(|r| r.contains("belongs to EnvKit's data folder")), "{dir} was taken");
        }
        assert_eq!(rule().refusal(&data.join("files/shop")), None, "a folder of the user's next to EnvKit's files");
    }

    #[test]
    fn on_a_drive_envkits_databases_backups_and_sessions_are_no_site_next_to_the_users_folders() {
        let t = tempfile::tempdir().unwrap();
        let (data, home) = folders(t.path());
        std::fs::write(data.join("sites.json"), r#"[{"name":"shop"}]"#).unwrap();
        for dir in ["data/mysql", "data/thesis", "backups/shop", "backups/family", "tmp/php-sessions", "tmp/demo"] {
            std::fs::create_dir_all(data.join(dir)).unwrap();
        }
        let rule = Rule { on_drive: Some(OnDrive::read(&data)), ..Rule::with_home(&data, &home) };
        for dir in ["data", "data/mysql", "backups", "backups/shop", "tmp", "tmp/php-sessions"] {
            assert!(rule.refusal(&data.join(dir)).is_some_and(|r| r.contains("belongs to EnvKit's data folder")), "{dir} was taken");
        }
        for dir in ["data/thesis", "backups/family", "tmp/demo"] {
            assert_eq!(rule.refusal(&data.join(dir)), None, "{dir}");
        }
    }

    #[test]
    fn a_data_folder_that_is_a_drive_keeps_only_its_own_folders() {
        let rule = Rule { on_drive: Some(OnDrive { own: vec!["certs".into(), "logs".into()], secret: vec![] }), ..Rule::with_home(Path::new("/"), Path::new("/nobody")) };
        let root = if cfg!(windows) { std::path::absolute("/").unwrap() } else { "/".into() };
        assert!(rule.refusal(&root.join("certs")).unwrap().contains("belongs to"));
        assert_eq!(rule.refusal(&root.join("envkit-test-tools").join("shop")), None);
    }

    #[tokio::test]
    async fn the_engine_says_so_at_every_way_in_and_starts_nothing_there() {
        let t = tempfile::tempdir().unwrap();
        let data = t.path().join("data");
        std::fs::create_dir_all(data.join("services")).unwrap();
        let dev = serde_json::json!({ "enabled": true, "port": 5173, "script": "node server.js", "command": "node server.js" });
        std::fs::write(data.join("sites.json"), serde_json::json!([{ "name": "old", "root": data, "dev_server": dev }]).to_string()).unwrap();
        let engine = crate::test_engine::engine(t.path());
        let list = engine.status()["sites"].clone();
        assert_eq!((&list[0]["notReady"], list[0]["refusedWhy"].as_str().unwrap().contains("is EnvKit's data folder")), (&serde_json::json!("refused"), true), "{list}");
        assert!(engine.supervisor.status(&crate::engine::dev_unit("old")).is_none(), "its dev server is not started");

        let services = data.join("services").to_string_lossy().into_owned();
        let shop = t.path().join("shop");
        std::fs::create_dir_all(&shop).unwrap();
        engine.config.add_site(Site { name: "shop".into(), root: shop.clone(), ..Default::default() }).unwrap();
        for e in [
            engine.add_site("bad", &services, "").await.unwrap_err(),
            engine.set_site_root("shop", &services).await.unwrap_err(),
            engine.set_projects_dir(Some(&services)).unwrap_err(),
            engine.add_project_root(&data.join("services").to_string_lossy()).unwrap_err(),
        ] {
            assert!(e.contains("EnvKit's data folder") || e.contains("services directory"), "{e}");
        }
        assert_eq!(engine.config.get().sites.iter().find(|s| s.name == "shop").unwrap().root, shop);
    }
}
