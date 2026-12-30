//! Moving the data folder (Electron's relocateDataDir / useExistingDataDir in the orchestrator,
//! relocate-copy.ts, relocate-skip.ts, and the pointer file of shared/paths.ts).
//!
//! The pointer is a file outside the data folder holding the custom path. Since 0.34 this build IS
//! EnvKit: the pointer is Electron's own `<base>/envkit.datadir` and the
//! default data folder Electron's `<base>/envkit`, with `<base>` resolved as src/shared/paths.ts
//! baseDir does. `ENVKIT_DATADIR_POINTER` names another file (tests point it into their throwaway
//! folder). `ENVKIT_DATA_DIR` still wins over the pointer, as Electron's env override does; a
//! process started with it is never the user's real instance, so without an explicit
//! `ENVKIT_DATADIR_POINTER` its pointer is a scratch file next to that folder, never the real one
//! (a test instance would otherwise rewrite the real app's pointer).

use std::path::{Component, Path, PathBuf};

use crate::base::identity::IDENTITY;

/// The default base folder (the data folder's parent when nothing overrides it): Electron's
/// baseDir() (src/shared/paths.ts): `%LOCALAPPDATA%` whenever it is set (every OS), else
/// `~/AppData/Local` on Windows, `~/Library/Application Support` on macOS, `$XDG_DATA_HOME` or
/// `~/.local/share` on Linux.
pub fn default_base() -> PathBuf {
    if let Some(l) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        return PathBuf::from(l);
    }
    let home = crate::base::paths::home_dir();
    if cfg!(windows) {
        home.join("AppData").join("Local")
    } else if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home.join(".local").join("share"))
    }
}

/// The data folder's name under the base, and the pointer's file name (Electron's). A debug build,
/// or one made without the release settings (identity.rs), is never the user's real EnvKit: started
/// without `ENVKIT_DATA_DIR` it gets its own folder and pointer, so it can't start services on the
/// real data.
pub const DATA_DIR_NAME: &str = IDENTITY.data_dir;
pub const POINTER_NAME: &str = IDENTITY.pointer;

pub fn pointer_path() -> PathBuf {
    if let Some(p) = std::env::var_os("ENVKIT_DATADIR_POINTER").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    // A scratch instance (ENVKIT_DATA_DIR) never owns the real pointer.
    if let Some(d) = std::env::var_os("ENVKIT_DATA_DIR").filter(|v| !v.is_empty()) {
        let mut scratch = PathBuf::from(d).into_os_string();
        scratch.push(".datadir");
        return PathBuf::from(scratch);
    }
    default_base().join(POINTER_NAME)
}

/// `datadir.txt` next to the installed app (the Electron NSIS installer's "Data directory" page;
/// the 0.34 installer keeps the file when it replaces an Electron install). Windows only, as the
/// installer that writes it. `ENVKIT_INSTALL_DIR` replaces the folder (tests).
pub fn installer_choice() -> Option<PathBuf> {
    if (!cfg!(windows) || !crate::base::identity::OFFICIAL) && std::env::var_os("ENVKIT_INSTALL_DIR").is_none() {
        return None;
    }
    let dir = install_dir()?;
    std::fs::read_to_string(dir.join("datadir.txt")).ok().and_then(|s| sanitize(&s))
}

/// The data folder when `ENVKIT_DATA_DIR` is not set, in Electron's getDataDir order: the
/// pointer, the installer's `datadir.txt`, `<base>/envkit`.
pub fn default_dir() -> PathBuf {
    read_pointer().or_else(installer_choice).unwrap_or_else(|| default_base().join(DATA_DIR_NAME))
}

/// sanitizeOverride: an absolute path with no control characters (a crash can leave the
/// pointer full of NUL bytes), else None.
pub fn sanitize(raw: &str) -> Option<PathBuf> {
    let cleaned = raw.trim();
    if cleaned.is_empty() || cleaned.chars().any(|c| (c as u32) < 0x20) {
        return None;
    }
    let p = PathBuf::from(cleaned);
    p.is_absolute().then_some(p)
}

/// The pointer's folder, when there is a valid one. A corrupt pointer is moved aside
/// (`.corrupt-<ms>`) so the next launch is clean.
pub fn read_pointer() -> Option<PathBuf> {
    let ptr = pointer_path();
    let raw = std::fs::read_to_string(&ptr).ok()?;
    if raw.is_empty() {
        return None;
    }
    let valid = sanitize(&raw);
    if valid.is_none() {
        let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let mut aside = ptr.clone().into_os_string();
        aside.push(format!(".corrupt-{ms}"));
        let _ = std::fs::rename(&ptr, aside);
    }
    valid
}

/// setDataDirOverride: tmp → fsync → rename; None removes the pointer.
pub fn write_pointer(dir: Option<&Path>) -> Result<(), String> {
    let ptr = pointer_path();
    let Some(dir) = dir else {
        return match std::fs::remove_file(&ptr) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        };
    };
    let valid = sanitize(&dir.to_string_lossy()).ok_or_else(|| format!("Invalid data directory path: {:?}", dir.to_string_lossy()))?;
    if let Some(parent) = ptr.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut tmp = ptr.clone().into_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        use std::io::Write;
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(valid.to_string_lossy().as_bytes()).and_then(|_| f.sync_all()).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, &ptr).map_err(|e| format!("{}: {e}", ptr.display()))
}

/// path.resolve without touching the disk: `.`/`..` folded, relative paths against the cwd.
pub fn resolve(p: &str) -> PathBuf {
    let raw = PathBuf::from(p.trim());
    let abs = if raw.is_absolute() { raw } else { std::env::current_dir().unwrap_or_default().join(raw) };
    let mut out = PathBuf::new();
    for c in abs.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The root of a drive or a share (`D:\`, `\\server\share\`, `/`). A data folder there shares the
/// drive with everything else on it, so nothing EnvKit does to "the data folder as a whole" may
/// run on it: a move copies the folder and then deletes it (the whole drive), and the access-list
/// repair would rewrite every file's rights on the drive (data_dir_acl.rs). The classic app and
/// its installer accepted such a folder; a move and the 0.34 helper refuse one as a target.
pub fn is_drive_root(p: &Path) -> bool {
    p.parent().filter(|q| !q.as_os_str().is_empty()).is_none()
}

/// `child` is `parent` or in it. Windows doesn't tell `D:\EnvKit` from `d:\envkit`.
fn within(child: &Path, parent: &Path) -> bool {
    let lower = |p: &Path| PathBuf::from(p.to_string_lossy().to_lowercase());
    if cfg!(windows) { lower(child).starts_with(lower(parent)) } else { child.starts_with(parent) }
}

/// The folder EnvKit runs from (`ENVKIT_INSTALL_DIR` in tests), whose contents an update or
/// uninstall erases.
fn install_dir() -> Option<PathBuf> {
    std::env::var_os("ENVKIT_INSTALL_DIR").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)))
}

/// assertDataDirOutsideInstall.
fn assert_outside_install(target: &Path) -> Result<(), String> {
    let Some(install) = install_dir() else { return Ok(()) };
    if within(target, &install) || within(&install, target) {
        let root: PathBuf = target.components().take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir)).collect();
        let suggestion = if root.as_os_str().is_empty() { PathBuf::from(r"C:\") } else { root }.join("EnvKit");
        return Err(format!(
            "The data directory can't be EnvKit's install folder or inside it ({}) — anything there is erased when EnvKit updates or is uninstalled. Pick a separate folder, e.g. {}.",
            install.display(),
            suggestion.display()
        ));
    }
    Ok(())
}

/// A data folder's own top-level entries: what a move out of a drive root takes (and re-roots)
/// and nothing else. Everything else at the top of the drive is the user's (project folders
/// included: they stay where they are, and so do the saved paths to them). A new name at the top
/// of the data folder goes here, or in [`MAYBE_OWN`] when the user could have a folder with it.
const OWN_ENTRIES: &[&str] = &[
    "config.toml",
    "sites.json",
    "sites-ignored.json",
    "site-deletes.json",
    "license.json",
    "mcp.json",
    "share.json",
    "share-resume.json",
    "own-domain-token.json",
    "own-domain-credentials.bin",
    "own-domain-shares.json",
    "analytics.json",
    "analytics-cli.queue",
    "install-source.txt",
    "machine-id",
    "machine-state.json",
    "support.json",
    "supporter-install-id",
    "wake.json",
    "cron.json",
    "blueprints.json",
    "git-profiles.json",
    "mailpit.json",
    "mysql-carry.json",
    "dns-resolver.json",
    "env-paths.json",
    "shell.cmd",
    "broadcast-env.ps1",
    "switch-state.json",
    "switch-state.reverted.json",
    "ui-state.json",
    "ui-state.imported.json",
    "update-channel.txt",
    "certs",
    "conf",
    "services",
    "tools",
    "generated",
    "snapshots",
    "launchers",
    "proxy-sites",
    "pgadmin",
    "opcache",
    "locales",
    "env-backups",
];

/// [`OWN_ENTRIES`] and the extension's folder.
fn own_entries() -> impl Iterator<Item = &'static str> {
    OWN_ENTRIES.iter().copied().chain(crate::extensions::active().map(|x| x.data_folder))
}

/// EnvKit's own too, but they stay, as in every move ([`skipped`]): the running daemon holds files
/// there. (So do `envkitd.out`, its output, and what the classic app's helper left: `helper.log`,
/// `helper.pid`, `helper.token`, `launch-helper.*`, `helper-runtime`. Nothing reads them again.)
pub(crate) const STAYS: &[&str] = &["run", "logs", "cache"];

/// A folder of EnvKit's with a name a user's own folder could have. It goes when everything in it
/// is a name EnvKit writes there and one of them is in `tells`; `*` ends a name's beginning.
struct MaybeOwn {
    name: &'static str,
    /// Names that say it is EnvKit's.
    tells: &'static [&'static str],
    /// The others it can have; a user's folder could have these as well.
    also: &'static [&'static str],
    kind: Kind,
}

#[derive(PartialEq)]
enum Kind {
    Plain,
    /// EnvKit's things in it are no site, also when it stays because of what else is in it.
    Private,
    /// As [`Kind::Private`], and it holds passwords, keys or databases: a move that would leave
    /// it behind is refused.
    Vital,
}

/// The files of the service with that name: EnvKit's only when EnvKit has that service (a Tomcat
/// of the user's own looks the same).
const OF_A_SERVICE: &[&str] = &["opensearch", "rabbitmq", "tomcat"];

const fn maybe(kind: Kind, name: &'static str, tells: &'static [&'static str], also: &'static [&'static str]) -> MaybeOwn {
    MaybeOwn { name, tells, also, kind }
}

const MAYBE_OWN: &[MaybeOwn] = &[
    maybe(Kind::Vital, "secrets", &["vault.json"], &[]),
    maybe(Kind::Vital, "ssh", &["sessions.json", "snippets.json", "ai.json", "ai-activity.jsonl"], &["known_hosts", "keys", "id_ed25519", "id_ed25519.pub"]),
    maybe(Kind::Vital, "files", &["connections.json", "known_certs.json", "prefs.json", "queue.json"], &[]),
    maybe(Kind::Vital, "ftp", &["users.json"], &["empty"]),
    maybe(Kind::Plain, "ai-ops", &["settings.json", "runs", "worktrees"], &[]),
    maybe(Kind::Plain, "bin", &["envkit", "envkit.cmd"], &["php", "php.bat", "php5*", "php7*", "php8*"]),
    maybe(Kind::Vital, "data", &["redis", "mariadb", "mysql", "postgres", "postgresql", "mongodb"], &[]),
    maybe(Kind::Plain, "debug", &["state", "debug.json", "dumps-sites.json", "envkit-dumps.php"], &[]),
    maybe(Kind::Private, "tmp", &["php-sessions", "clone-*", "wp-search-replace-*"], &["php"]),
    maybe(Kind::Vital, "opensearch", &["config", "data"], &["logs", "plugins"]),
    maybe(Kind::Vital, "rabbitmq", &["rabbitmq.conf", "enabled_plugins"], &["db", "log", "advanced.config", "schema", "plugins", ".erlang.cookie", "erl_crash.dump", ".config", "AppData"]),
    maybe(Kind::Plain, "tomcat", &["conf", "webapps"], &["temp", "work", "logs"]),
];

/// A name EnvKit gives a file of `name`'s next to it: a damaged one set aside or copied, a
/// half-written one.
fn beside(name: &str, file: &str) -> bool {
    let rest = |f: &str| f.get(..name.len()).filter(|n| n.eq_ignore_ascii_case(name)).and_then(|n| f.get(n.len()..)).map(str::to_string);
    rest(file).is_some_and(|r| [".corrupt-", ".discarded-", ".broken-"].iter().any(|k| r.starts_with(k)) || r.ends_with(".draining") || r == ".unreadable" || (r == ".bak" && name == "git-profiles.json")) || file.strip_prefix('.').and_then(rest).is_some_and(|r| r.starts_with(".tmp-"))
}

fn is_name(pattern: &str, file: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(start) => file.get(..start.len()).is_some_and(|f| f.eq_ignore_ascii_case(start)),
        None => file.eq_ignore_ascii_case(pattern) || beside(pattern, file),
    }
}

/// The names in `dir` (a file manager's own files left out); None when it isn't a folder that can
/// be read.
fn names_in(dir: &Path) -> Option<Vec<String>> {
    let names = std::fs::read_dir(dir).ok()?.map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned())).collect::<Result<Vec<_>, _>>().ok()?;
    Some(names.into_iter().filter(|n| ![".DS_Store", "desktop.ini", "Thumbs.db"].iter().any(|j| j.eq_ignore_ascii_case(n))).collect())
}

/// What a data folder that is a whole drive has at its top.
#[derive(Debug, Default)]
pub struct DriveRoot {
    /// EnvKit's: a move takes them, and none is a site.
    pub own: Vec<String>,
    /// Folders with a name EnvKit uses that a move leaves although a name in them is one EnvKit
    /// uses too: there is something else in them, or nothing that says whose they are. A `D:\tmp`
    /// without any such name is the user's, and nobody is sent to look through it.
    pub unsure: Vec<String>,
    /// What in those is EnvKit's and nobody's to see, as (folder, name).
    pub secret: Vec<(String, String)>,
    /// Those of them with EnvKit's passwords, keys or databases, and what else is in each (nothing:
    /// the folder can't be read).
    pub mixed: Vec<(String, Vec<String>)>,
}

/// Reads the top of `root`: [`own_entries`] (and the damaged copies next to them), the folder of
/// another build of EnvKit ([`ssh_keys::keeps_servers`](crate::base::ssh_keys::keeps_servers)), the
/// [`MAYBE_OWN`] folders holding only EnvKit's names, and `backups` when every folder in it is a
/// site's backup folder or EnvKit's own `cmd-autorun` (a `D:\backups` of the user's own, or a
/// `D:\data` with anything else in it, stays where it is).
pub fn drive_root(root: &Path) -> DriveRoot {
    let mut out = DriveRoot { own: own_entries().filter(|e| std::fs::symlink_metadata(root.join(e)).is_ok()).map(str::to_string).collect(), ..Default::default() };
    let listed = |n: &str| own_entries().chain(STAYS.iter().copied()).chain(MAYBE_OWN.iter().map(|m| m.name)).any(|e| e.eq_ignore_ascii_case(n));
    let more = |n: &String| OWN_ENTRIES.iter().any(|e| e.contains('.') && beside(e, n)) || (!listed(n) && crate::base::ssh_keys::keeps_servers(&root.join(n)));
    out.own.extend(names_in(root).unwrap_or_default().into_iter().filter(more));
    for m in MAYBE_OWN {
        let dir = root.join(m.name);
        let names = names_in(&dir);
        if !dir.is_dir() || names.as_ref().is_some_and(Vec::is_empty) {
            continue;
        }
        let readable = names.is_some();
        let names = names.unwrap_or_default();
        let is = |list: &[&str], n: &String| list.iter().any(|p| is_name(p, n));
        let tells = (names.iter().any(|n| is(m.tells, n)) || crate::base::ssh_keys::holds_own_key(&dir) || crate::base::ssh_keys::holds_own_public_key(&dir)) && (!OF_A_SERVICE.contains(&m.name) || root.join("services").join(m.name).is_dir());
        let (ours, foreign): (Vec<String>, Vec<String>) = names.into_iter().partition(|n| is(m.tells, n) || is(m.also, n));
        if tells && foreign.is_empty() {
            out.own.push(m.name.into());
            continue;
        }
        if !ours.is_empty() || !readable {
            out.unsure.push(m.name.into());
        }
        if m.kind == Kind::Vital && (tells || !readable) {
            out.mixed.push((m.name.into(), foreign));
        }
        if tells && m.kind != Kind::Plain {
            out.secret.extend(ours.into_iter().map(|n| (m.name.to_string(), n)));
        }
    }
    let backups = root.join("backups");
    let names = names_in(&backups);
    if names.is_none() && backups.is_dir() {
        out.unsure.push("backups".into());
    }
    if let Some(names) = names.filter(|n| !n.is_empty()) {
        let sites: Vec<String> = std::fs::read_to_string(root.join("sites.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok())
            .map(|v| {
                let list = v.get("sites").cloned().unwrap_or(v);
                list.as_array().map(|a| a.iter().filter_map(|s| s.get("name").and_then(|n| n.as_str()).map(|n| n.to_lowercase())).collect()).unwrap_or_default()
            })
            .unwrap_or_default();
        let ours = |n: &String| backups.join(n).is_dir() && (n.eq_ignore_ascii_case("cmd-autorun") || sites.contains(&n.to_lowercase()));
        if names.iter().all(ours) {
            out.own.push("backups".into());
        } else if names.iter().any(ours) {
            out.unsure.push("backups".into());
            out.secret.extend(names.into_iter().filter(ours).map(|n| ("backups".to_string(), n)));
        }
    }
    out
}

/// Leaving one of these behind would start EnvKit with an empty vault, a new key or no databases.
fn refuse_mixed(root: &Path, top: &DriveRoot) -> Result<(), String> {
    let (mut mixed, mut unreadable) = (vec![], vec![]);
    for (dir, foreign) in &top.mixed {
        let dir = root.join(dir).display().to_string();
        match foreign.len() {
            0 => unreadable.push(dir),
            n @ 1..=3 => mixed.push(format!("{dir} ({})", foreign[..n].join(", "))),
            n => mixed.push(format!("{dir} ({} and {} more)", foreign[..3].join(", "), n - 3)),
        }
    }
    if !mixed.is_empty() {
        return Err(format!("Nothing was moved. EnvKit's passwords, keys or databases share a folder with files EnvKit doesn't know: {}. Move those files to another folder first, then try again.", mixed.join(", ")));
    }
    if !unreadable.is_empty() {
        return Err(format!("Nothing was moved. EnvKit's passwords, keys or databases can be in a folder it can't read: {}. Give your user access to it, or rename it if it isn't EnvKit's, then try again.", unreadable.join(", ")));
    }
    Ok(())
}

/// What the user is told about the folders a move out of a drive root leaves ([`DriveRoot::unsure`]).
pub fn stayed_note(current: &Path, target: &Path, unsure: &[String]) -> Option<String> {
    let dirs = unsure.iter().map(|n| current.join(n).display().to_string()).collect::<Vec<_>>().join(", ");
    (!unsure.is_empty()).then(|| format!("These folders stayed where they are, because not everything in them is EnvKit's: {dirs}. If EnvKit misses something from them, copy it into {}.", target.display()))
}

/// The entries of `root` a move out of a drive root takes ([`drive_root`]).
pub fn drive_root_entries(root: &Path) -> Vec<String> {
    drive_root(root).own
}

/// Whether a folder with this name in the data folder has its place in the lists above.
#[cfg(test)]
pub(crate) fn decided(name: &str) -> bool {
    OWN_ENTRIES.contains(&name) || STAYS.contains(&name) || name == "backups" || MAYBE_OWN.iter().any(|m| m.name == name)
}

/// The folders in the lists above.
#[cfg(test)]
pub(crate) fn own_folders() -> Vec<&'static str> {
    OWN_ENTRIES.iter().copied().filter(|n| !n.contains('.') && !["machine-id", "supporter-install-id"].contains(n)).chain(STAYS.iter().copied()).chain(["backups"]).chain(MAYBE_OWN.iter().map(|m| m.name)).collect()
}

/// A move out of a data folder that is a whole drive (the classic app accepted `D:\`): only
/// EnvKit's own entries go, each renamed into the target, so the target must be on the same
/// drive (a rename, never a copy and a delete), and not inside one of those entries.
fn check_drive_root_move(current: &Path, target: &Path) -> Result<(), String> {
    let drive = |p: &Path| p.components().take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir)).collect::<PathBuf>().to_string_lossy().to_lowercase();
    let suggestion = current.join("EnvKit");
    if is_drive_root(target) || drive(target) != drive(current) {
        return Err(format!(
            "EnvKit's data is at the top of drive {}, next to your other files there. EnvKit moves it only into a folder on the same drive, such as {}: pick that, and move it on from there afterwards if you like.",
            current.display(),
            suggestion.display()
        ));
    }
    if !current.join("config.toml").is_file() {
        return Err(format!("{} doesn't look like an EnvKit data folder (no config.toml). Nothing was changed.", current.display()));
    }
    let top = drive_root(current);
    if top.own.iter().map(String::as_str).chain(STAYS.iter().copied()).any(|e| within(target, &current.join(e))) {
        return Err(format!("Pick a new folder, such as {}, not one of EnvKit's own folders.", suggestion.display()));
    }
    if std::fs::read_dir(target).map(|mut d| d.next().is_some()).unwrap_or(false) {
        return Err("Choose an empty (or non-existent) target folder.".into());
    }
    refuse_mixed(current, &top)
}

/// Windows' code page of programs that don't use Unicode (`CP_ACP` stands for the current one).
#[cfg(windows)]
const CODE_PAGE: u32 = windows_sys::Win32::Globalization::CP_ACP;
#[cfg(not(windows))]
const CODE_PAGE: u32 = 0;

/// The first letter of `path` that `code_page` doesn't have. PHP, PostgreSQL and others open
/// their files by names in that code page, so a folder with such a letter doesn't exist for them.
/// (Its 8.3 name would do, but not every drive makes one, and they print the long one back.)
#[cfg(windows)]
fn outside_code_page(path: &Path, code_page: u32) -> Option<char> {
    use windows_sys::Win32::Globalization::{GetACP, WideCharToMultiByte, CP_ACP, CP_UTF8, WC_NO_BEST_FIT_CHARS};
    // SAFETY: no arguments, and it can't fail.
    let page = if code_page == CP_ACP { unsafe { GetACP() } } else { code_page };
    if page == CP_UTF8 {
        return None;
    }
    path.to_string_lossy().chars().filter(|c| !c.is_ascii()).find(|c| {
        let (mut wide, mut out, mut lost) = ([0u16; 2], [0u8; 8], 0);
        let units = i32::try_from(c.encode_utf16(&mut wide).len()).unwrap_or(0);
        // SAFETY: `wide` holds `units` units, `out` is as long as said, `lost` lives through the call.
        let n = unsafe { WideCharToMultiByte(page, WC_NO_BEST_FIT_CHARS, wide.as_ptr(), units, out.as_mut_ptr(), 8, std::ptr::null(), &mut lost) };
        n == 0 || lost != 0
    })
}

#[cfg(not(windows))]
fn outside_code_page(_path: &Path, _code_page: u32) -> Option<char> {
    None
}

fn check_letters(target: &Path, code_page: u32) -> Result<(), String> {
    match outside_code_page(target, code_page) {
        Some(c) => Err(format!(
            "EnvKit's data can't be in {}: PHP, PostgreSQL and other programs can't open a folder with the letter \"{c}\" on this computer, because Windows' language for programs that don't use Unicode doesn't have it. Pick a folder with English letters only, such as C:\\EnvKit.",
            target.display()
        )),
        None => Ok(()),
    }
}

/// What relocate checks before stopping anything: Ok(None) to go on, Ok(Some(message)) when
/// there is nothing to do, Err with Electron's message otherwise.
pub fn check_relocate(current: &Path, target: &Path) -> Result<Option<String>, String> {
    // Before the install folder, which is on some drive too: that is not what is wrong with `C:\`.
    if is_drive_root(target) && !is_drive_root(current) {
        return Err(format!("Pick a folder inside the drive (e.g. {}), not the drive root itself.", target.join("EnvKit").display()));
    }
    assert_outside_install(target)?;
    if within(target, current) && within(current, target) {
        return Ok(Some("Data directory is already there.".into()));
    }
    check_letters(target, CODE_PAGE)?;
    if is_drive_root(current) {
        return check_drive_root_move(current, target).map(|()| None);
    }
    let root: PathBuf = target.components().take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir)).collect();
    if !root.as_os_str().is_empty() && !root.exists() {
        return Err(format!("Drive {} isn't available. Connect it or choose another location.", root.display()));
    }
    if within(target, current) {
        // Not in Electron (a rename into itself fails there with EINVAL); said plainly here.
        return Err("Choose a folder outside the current data directory.".into());
    }
    if std::fs::read_dir(target).map(|mut d| d.next().is_some()).unwrap_or(false) {
        return Err("Choose an empty (or non-existent) target folder.".into());
    }
    Ok(None)
}

/// relocate-skip.ts: logs/ and cache/ stay behind, and the runtime markers at the top (here
/// the daemon's `run/` folder: its socket, lock and pid files belong to the running daemon).
fn skipped(current: &Path, src: &Path) -> bool {
    STAYS.iter().any(|d| within(src, &current.join(d)))
        || (src.parent() == Some(current) && src.file_name().and_then(|n| n.to_str()).is_some_and(|n| ["SingletonLock", "SingletonCookie", "SingletonSocket", "lockfile"].contains(&n)))
}

/// Makes the link `dest` → `target` (`dir`: the link's target is a folder). Injected so tests can
/// stand in for a Windows account without the symlink privilege.
type MakeLink<'a> = &'a dyn Fn(&Path, &Path, bool) -> std::io::Result<()>;

fn make_symlink(target: &Path, dest: &Path, dir: bool) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        let _ = dir;
        std::os::unix::fs::symlink(target, dest)
    }
    #[cfg(windows)]
    {
        if dir {
            std::os::windows::fs::symlink_dir(target, dest)
        } else {
            std::os::windows::fs::symlink_file(target, dest)
        }
    }
}

/// Windows' ERROR_PRIVILEGE_NOT_HELD: a symlink needs SeCreateSymbolicLinkPrivilege (an elevated
/// process or Developer Mode). A junction does not.
#[cfg(windows)]
const ERROR_PRIVILEGE_NOT_HELD: i32 = 1314;

/// A link's target re-rooted onto the new folder when it points into the data folder itself
/// (pnpm's junctions into its own store under `services/nodejs/…`): the old folder is removed
/// after the copy, and a link left pointing there would dangle. Other targets are kept as read.
fn moved_link_target(link: &Path, current: &Path, target_root: &Path) -> PathBuf {
    let raw = link.to_string_lossy();
    // read_link hands a junction's (and an absolute symlink's) target back as `\\?\C:\…`.
    let plain = if cfg!(windows) && !raw.starts_with(r"\\?\UNC\") { raw.strip_prefix(r"\\?\").unwrap_or(&raw) } else { &raw };
    match rebase_str(plain, &current.to_string_lossy(), &target_root.to_string_lossy(), cfg!(windows)) {
        Some(p) if Path::new(plain).is_absolute() => PathBuf::from(p),
        _ => link.to_path_buf(),
    }
}

/// A folder junction `link` → `target` (FSCTL_SET_REPARSE_POINT with a mount-point buffer, as
/// `mklink /J` makes it): unlike a symlink it needs no privilege. `target` must be an absolute
/// local path; `link` must not exist yet.
#[cfg(windows)]
pub(crate) fn create_junction(target: &Path, link: &Path) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(h: *mut core::ffi::c_void, code: u32, inbuf: *const core::ffi::c_void, insize: u32, outbuf: *mut core::ffi::c_void, outsize: u32, returned: *mut u32, overlapped: *mut core::ffi::c_void) -> i32;
    }
    const FSCTL_SET_REPARSE_POINT: u32 = 0x0009_00A4;
    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const GENERIC_WRITE: u32 = 0x4000_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    let raw = target.to_string_lossy();
    let t = raw.strip_prefix(r"\\?\").unwrap_or(&raw);
    let t = resolve(t).to_string_lossy().into_owned();
    if !Path::new(&t).is_absolute() || t.starts_with(r"\\") {
        return Err(Error::new(ErrorKind::InvalidInput, format!("a junction can't point at {t}")));
    }
    let sub: Vec<u16> = format!(r"\??\{t}").encode_utf16().collect();
    let print: Vec<u16> = t.encode_utf16().collect();
    let (sl, pl) = (sub.len() * 2, print.len() * 2);
    // 8 bytes of offsets/lengths, then both names, each NUL-terminated.
    let data_len = 8 + sl + 2 + pl + 2;
    if data_len + 8 > 16 * 1024 {
        return Err(Error::new(ErrorKind::InvalidInput, format!("path too long for a junction: {t}")));
    }
    let mut buf: Vec<u8> = Vec::with_capacity(8 + data_len);
    buf.extend(IO_REPARSE_TAG_MOUNT_POINT.to_le_bytes());
    for v in [data_len, 0, 0, sl, sl + 2, pl] {
        buf.extend((v as u16).to_le_bytes());
    }
    for u in sub.iter().chain(&[0]).chain(print.iter()).chain(&[0]) {
        buf.extend(u.to_le_bytes());
    }
    std::fs::create_dir(link)?;
    let set = (|| {
        let dir = std::fs::OpenOptions::new().access_mode(GENERIC_WRITE).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(link)?;
        let mut returned = 0u32;
        // SAFETY: the handle is open for the call; `buf` is a complete REPARSE_DATA_BUFFER of the given size.
        let ok = unsafe { DeviceIoControl(dir.as_raw_handle(), FSCTL_SET_REPARSE_POINT, buf.as_ptr().cast(), buf.len() as u32, std::ptr::null_mut(), 0, &mut returned, std::ptr::null_mut()) };
        if ok == 0 {
            return Err(Error::last_os_error());
        }
        Ok(())
    })();
    if set.is_err() {
        let _ = std::fs::remove_dir(link);
    }
    set
}

/// A link in the data folder, recreated at `dest`. Its target follows the data when it points
/// into the data folder ([`moved_link_target`]). Windows without the symlink privilege (os error
/// 1314): a folder link becomes a junction, a file link a copy of the file it
/// points to; a dangling link has nothing to keep and is left out (noted).
fn copy_link(current: &Path, target_root: &Path, src: &Path, dest: &Path, mk: MakeLink, notes: &mut Vec<String>) -> std::io::Result<()> {
    #[cfg(not(windows))]
    let _ = &notes;
    let link = moved_link_target(&std::fs::read_link(src)?, current, target_root);
    let dir = src.is_dir();
    match mk(&link, dest, dir) {
        #[cfg(windows)]
        Err(e) if e.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD) => {
            if dir {
                let abs = if link.is_absolute() { link } else { dest.parent().unwrap_or(target_root).join(link) };
                create_junction(&abs, dest)?;
                notes.push(format!("{}: recreated as a junction (no symlink privilege)", src.display()));
            } else if src.is_file() {
                std::fs::copy(src, dest)?;
                notes.push(format!("{}: the file it links to was copied (no symlink privilege)", src.display()));
            } else {
                notes.push(format!("{}: a link to nothing, left out (no symlink privilege)", src.display()));
            }
            Ok(())
        }
        r => r,
    }
}

#[cfg(test)]
fn copy_tree(current: &Path, from: &Path, to: &Path) -> std::io::Result<()> {
    copy_tree_with(current, to, from, to, &make_symlink, &mut Vec::new())
}

/// The copy of a move across volumes: `target_root` is where `current` goes, `from` → `to` the
/// folder at hand.
fn copy_tree_with(current: &Path, target_root: &Path, from: &Path, to: &Path, mk: MakeLink, notes: &mut Vec<String>) -> std::io::Result<()> {
    std::fs::create_dir_all(to).map_err(|e| at_file(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| at_file(from, e))? {
        let entry = entry?;
        let src = entry.path();
        if skipped(current, &src) {
            continue;
        }
        let dest = to.join(entry.file_name());
        let ft = entry.file_type()?;
        if ft.is_symlink() {
            copy_link(current, target_root, &src, &dest, mk, notes)?;
        } else if ft.is_dir() {
            copy_tree_with(current, target_root, &src, &dest, mk, notes)?;
        } else {
            std::fs::copy(&src, &dest).map_err(|e| at_file(&src, e))?;
        }
    }
    Ok(())
}

/// `e` with the file it is about.
fn at_file(file: &Path, e: std::io::Error) -> std::io::Error {
    let kind = if cfg!(windows) && matches!(e.raw_os_error(), Some(32 | 33)) { std::io::ErrorKind::PermissionDenied } else { e.kind() };
    std::io::Error::new(kind, format!("{}: {e}", file.display()))
}

/// What still runs after the stop that precedes a data-folder move: a unit that is not Stopped
/// (Failed counts as stopped: nothing runs), or any process whose image sits under
/// `<data>/services` (a server that survived its stop, one started outside the app, a CLI in a
/// terminal). Moving under one of them copies live database files and deletes the old folder
/// under a running server, so the move is refused with these names. `images` are
/// (pid, image path) pairs; `services` is the real path of `<data>/services`.
pub fn move_blockers(units: &[crate::services::supervisor::ServiceStatus], images: &[(u32, String)], services: &str, self_pid: u32, windows: bool) -> Vec<String> {
    use crate::services::supervisor::State;
    let live = |u: &&crate::services::supervisor::ServiceStatus| !matches!(u.state, State::Stopped | State::Failed);
    let mut out: Vec<String> = units.iter().filter(live).map(|u| format!("{} ({})", u.id, format!("{:?}", u.state).to_lowercase())).collect();
    let unit_pids: Vec<u32> = units.iter().filter(live).filter_map(|u| u.pid).collect();
    for (pid, path) in images {
        if *pid == self_pid || unit_pids.contains(pid) || rebase_str(path, services, "x", windows).is_none() {
            continue;
        }
        out.push(format!("{path} (pid {pid})"));
    }
    out
}

/// The message for a move refused by `move_blockers` (or by a stop that failed).
pub fn move_blocked_message(blockers: &[String], stop_error: Option<&str>) -> String {
    let mut m = String::from("Couldn't move the data directory: ");
    if blockers.is_empty() {
        m.push_str("some services could not be stopped");
    } else {
        let shown: Vec<&str> = blockers.iter().take(5).map(String::as_str).collect();
        m.push_str(&format!("still running: {}", shown.join(", ")));
        if blockers.len() > shown.len() {
            m.push_str(&format!(" and {} more", blockers.len() - shown.len()));
        }
    }
    if let Some(e) = stop_error.map(str::trim).filter(|e| !e.is_empty()) {
        m.push_str(&format!(" ({})", e.lines().next().unwrap_or_default()));
    }
    m.push_str(". Stop it (close any terminal or database client using EnvKit's tools), then try again. Nothing was moved; your data is still in the current folder.");
    m
}

/// relocateCopyErrorMessage.
fn copy_error(e: &std::io::Error) -> String {
    let tail = " Nothing was moved — your data is still in the current folder.";
    use std::io::ErrorKind as K;
    match e.kind() {
        K::PermissionDenied => format!("Couldn't move the data directory — access was denied ({e}). The file is locked by another program or your account can't read/write it: close anything using it (a DB client, a terminal, an antivirus scan), check the target folder's permissions, and try again.{tail}"),
        K::NotFound => format!("Couldn't move the data directory — a file vanished during the copy or a link points to something that doesn't exist ({e}). Something else may be changing the folder (OneDrive/Dropbox sync, antivirus cleanup). Pause that and try again.{tail}"),
        K::StorageFull => format!("Couldn't move the data directory — the target drive is full ({e}). Free some space or choose another drive.{tail}"),
        _ => format!("Couldn't move the data directory ({}).{tail}", e.to_string().lines().next().unwrap_or_default()),
    }
}

/// The move itself (after the services stopped): rename in place, else a copy that skips
/// logs/cache/run, checked entry by entry. Then the saved paths are re-rooted and the pointer
/// written, and only then is the old folder (after a copy) removed. `log` gets Electron's
/// breadcrumbs. Returns how many items of the old folder could not be removed (0 after a
/// rename).
pub fn move_data(current: &Path, target: &Path, log: &dyn Fn(&str)) -> Result<usize, String> {
    // What the pointer said before, put back exactly when a move is undone.
    let before = read_pointer();
    if is_drive_root(current) {
        return move_out_of_drive_root(current, target, log, &|a, b| std::fs::rename(a, b), &|t| write_pointer(t.or(before.as_deref())));
    }
    move_data_with(current, target, log, &|a, b| std::fs::rename(a, b), &|t| write_pointer(t.or(before.as_deref())))
}

/// The move of a data folder that is a whole drive (check_drive_root_move said yes): each of
/// EnvKit's own entries ([`drive_root_entries`]) renamed into `target` on the same drive, the
/// saved paths under them re-rooted, then the pointer. Nothing is copied and nothing deleted;
/// any failure renames back what went and puts the paths back, and what can't be put back is named
/// in the error. Returns 0 (nothing left over).
fn move_out_of_drive_root(
    current: &Path,
    target: &Path,
    log: &dyn Fn(&str),
    rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
    point: &dyn Fn(Option<&Path>) -> Result<(), String>,
) -> Result<usize, String> {
    let top = drive_root(current);
    let entries = &top.own;
    if !entries.iter().any(|e| e == "config.toml") {
        return Err(format!("{} doesn't look like an EnvKit data folder (no config.toml). Nothing was changed.", current.display()));
    }
    // Again: the services stopped since the check.
    refuse_mixed(current, &top)?;
    log(&format!("data folder is the drive {}: moving only EnvKit's own entries ({})", current.display(), entries.join(", ")));
    if let Some(note) = stayed_note(current, target, &top.unsure) {
        log(&note);
    }
    let made_target = !target.exists();
    std::fs::create_dir_all(target).map_err(|e| format!("Can't create {}: {e}", target.display()))?;
    // How the error ends: true about what the undo reached.
    let undo_renames = |moved: &[&String]| -> String {
        let mut stuck: Vec<&str> = vec![];
        for e in moved.iter().rev() {
            // A scanner that opens what was just moved lets go of it soon.
            if let Err(err) = with_retry(|| rename(&target.join(e), &current.join(e)).map_err(|e| e.to_string())) {
                log(&format!("could not put {} back: {err}", current.join(e).display()));
                stuck.push(e);
            }
        }
        if made_target {
            let _ = std::fs::remove_dir(target);
        }
        if stuck.is_empty() {
            return "Nothing was changed; try again.".into();
        }
        stuck.reverse();
        format!("EnvKit could not put everything back. Still in {}: {}. Quit EnvKit and move that back to {} by hand before you start it again.", target.display(), stuck.join(", "), current.display())
    };
    let mut moved: Vec<&String> = vec![];
    for e in entries {
        if let Err(err) = rename(&current.join(e), &target.join(e)) {
            log(&format!("rename {} failed: {err} — undoing the move", current.join(e).display()));
            let end = undo_renames(&moved);
            return Err(format!("Couldn't move {} ({err}); a program may have a file in it open. {end}", current.join(e).display()));
        }
        moved.push(e);
    }
    let windows = cfg!(windows);
    let pairs: Vec<(String, String)> = entries.iter().map(|e| (current.join(e).to_string_lossy().into_owned(), target.join(e).to_string_lossy().into_owned())).collect();
    let forward = |v: &str| pairs.iter().find_map(|(f, t)| rebase_str(v, f, t, windows));
    let back = |v: &str| pairs.iter().find_map(|(f, t)| rebase_str(v, t, f, windows));
    let fail = |why: String, rebased: bool| -> String {
        log(&format!("{why} — undoing the move"));
        if rebased {
            if let Err(e) = rebase_files(target, &back) {
                log(&format!("could not put the saved paths back: {}", e.msg));
            }
        }
        let end = undo_renames(&moved);
        format!("Couldn't move the data directory ({why}). {end}")
    };
    match rebase_files(target, &forward) {
        Ok(n) => log(&format!("re-rooted {n} saved path(s) to {}", target.display())),
        Err(e) => return Err(fail(format!("could not re-root saved paths: {}", e.msg), e.partial)),
    }
    if let Err(e) = point(Some(target)) {
        return Err(fail(format!("could not save the new location: {e}"), true));
    }
    move_worktree_links(target, &forward, log);
    log(&format!("override set; will use {} after restart", target.display()));
    Ok(0)
}

/// move_data with the rename and the pointer write injected (tests never touch the real
/// pointer, and force the cross-volume copy).
fn move_data_with(
    current: &Path,
    target: &Path,
    log: &dyn Fn(&str),
    rename: &dyn Fn(&Path, &Path) -> std::io::Result<()>,
    // Some(target) points EnvKit at the new folder; None puts the pointer back as it was.
    point: &dyn Fn(Option<&Path>) -> Result<(), String>,
) -> Result<usize, String> {
    if let Some(parent) = target.parent().filter(|p| !p.exists()) {
        std::fs::create_dir_all(parent).map_err(|e| {
            let why = if e.kind() == std::io::ErrorKind::PermissionDenied { "permission denied — pick a folder you can write to, or run EnvKit as administrator.".to_string() } else { e.to_string() };
            format!("Can't create {}: {why}", parent.display())
        })?;
    }
    // An empty target folder may already exist: rename only replaces an empty folder on unix.
    if target.is_dir() {
        let _ = std::fs::remove_dir(target);
    }
    let copied = match rename(current, target) {
        Ok(()) => {
            log("renamed in place (same volume)");
            false
        }
        Err(rename_err) => {
            log(&format!("rename failed ({rename_err}) — copying across volumes (skipping logs/, cache/, runtime locks)…"));
            let mut notes = Vec::new();
            let copy = copy_tree_with(current, target, current, target, &make_symlink, &mut notes);
            for n in &notes {
                log(n);
            }
            if let Err(e) = copy {
                log(&format!("COPY FAILED: {e}"));
                let _ = std::fs::remove_dir_all(target);
                return Err(copy_error(&e));
            }
            let missing: Vec<String> = std::fs::read_dir(current)
                .map_err(|e| e.to_string())?
                .flatten()
                .filter(|e| !skipped(current, &e.path()))
                .map(|e| e.file_name())
                .filter(|n| std::fs::symlink_metadata(target.join(n)).is_err())
                .map(|n| n.to_string_lossy().into_owned())
                .collect();
            if !missing.is_empty() {
                log(&format!("COPY INCOMPLETE — missing at target: {}", missing.join(", ")));
                let _ = std::fs::remove_dir_all(target);
                return Err(format!("Couldn't move the data directory — the copy came out incomplete (missing {}). Nothing was changed; try again.", missing.join(", ")));
            }
            log("copy complete");
            true
        }
    };
    // Undo the move when the paths can't be re-rooted or the pointer can't be written: this
    // build has no start-up repair, so a move that leaves saved paths at the old folder would
    // keep them there for good (#199). Messages name files in the old folder, where they are
    // again after the undo.
    let (cur_s, tgt_s) = (current.to_string_lossy().into_owned(), target.to_string_lossy().into_owned());
    let undo = |why: String, pointed: bool, partial: bool| -> String {
        let why = why.replace(&tgt_s, &cur_s);
        log(&format!("{why} — undoing the move"));
        if copied {
            let _ = std::fs::remove_dir_all(target);
            return format!("Couldn't move the data directory ({why}). Nothing was changed; try again.");
        }
        if pointed {
            if let Err(e) = point(None) {
                // Renaming back now would leave the pointer on a folder that is gone and the
                // next start on an empty one: keep the move, on the folder the pointer names.
                log(&format!("could not put the pointer back ({e}); keeping the move"));
                return format!(
                    "The data directory was moved to {} ({why}; the previous location could not be restored). EnvKit will use it after the restart; check the Sites page, some saved paths may still name {}.",
                    target.display(),
                    current.display()
                );
            }
        }
        if rename(target, current).is_err() {
            // The data stays in the target: point at it again so the next start finds it.
            if point(Some(target)).is_ok() {
                return format!("Couldn't finish moving the data directory ({why}), and it could not be moved back. EnvKit will use {} after the restart; check the Sites page, some saved paths may still name {}.", target.display(), current.display());
            }
            return format!("Couldn't finish moving the data directory ({why}), and it could not be moved back. Your data is in {}; pick it with \"Use existing data folder\".", target.display());
        }
        // put back any file already re-rooted to the new folder (none when the re-root failed
        // before writing: it reads every file first)
        if !partial {
            return format!("Couldn't move the data directory ({why}). Nothing was changed; try again.");
        }
        match rebase_moved_files(current, target, cfg!(windows)) {
            Ok(_) => format!("Couldn't move the data directory ({why}). Nothing was changed; try again."),
            Err(e) => format!(
                "Couldn't move the data directory ({why}). It was moved back, but some saved paths may still name {} ({}); check the Sites page.",
                target.display(),
                e.replace(&tgt_s, &cur_s)
            ),
        }
    };
    if copied {
        // Copy: re-root the copy, then point at it (the original is untouched until the delete).
        match rebase_moved_files_inner(target, current, cfg!(windows)) {
            Ok(0) => {}
            Ok(n) => log(&format!("re-rooted {n} saved path(s) to {}", target.display())),
            Err(e) => return Err(undo(format!("could not re-root saved paths: {}", e.msg), false, e.partial)),
        }
        // The pointer goes before the old folder's delete: an app killed during a long delete
        // must start on the complete copy, never on the half-deleted original.
        if let Err(e) = point(Some(target)) {
            return Err(undo(format!("could not save the new location: {e}"), false, false));
        }
    } else {
        // Rename: nothing is left at the old path, so point at the new one at once; a crash
        // in between starts EnvKit on an empty default folder, and this keeps that window to
        // one small file write. The re-root follows, undone with the rest when it fails.
        if let Err(e) = point(Some(target)) {
            return Err(undo(format!("could not save the new location: {e}"), false, false));
        }
        match rebase_moved_files_inner(target, current, cfg!(windows)) {
            Ok(0) => {}
            Ok(n) => log(&format!("re-rooted {n} saved path(s) to {}", target.display())),
            Err(e) => return Err(undo(format!("could not re-root saved paths: {}", e.msg), true, e.partial)),
        }
    }
    move_worktree_links(target, &|v| rebase_str(v, &cur_s, &tgt_s, cfg!(windows)), log);
    log(&format!("override set; will use {} after restart", target.display()));
    if !copied {
        return Ok(0);
    }
    log("removing old data dir…");
    // Entry by entry: one locked file must not keep every project after it (#199).
    let left = remove_tree_best_effort(current, &|p| skipped(current, p));
    if left.is_empty() {
        log("old data dir removed");
    } else {
        let some: Vec<String> = left.iter().take(5).map(|p| p.display().to_string()).collect();
        log(&format!("old data dir partly left in place: {} item(s) could not be removed, e.g. {}", left.len(), some.join(", ")));
    }
    Ok(left.len())
}

/// `p` re-rooted from `from` onto `to` when it is `from` or under it, else None. Compared as
/// Electron's relocate-paths.ts rebaseUnder does: on Windows case-insensitively and with `/`
/// read as `\`; a sibling that only shares the prefix (`C:\envkit2`) is not under it.
fn rebase_str(p: &str, from: &str, to: &str, windows: bool) -> Option<String> {
    let sep = if windows { '\\' } else { '/' };
    let fix = |s: &str| if windows { s.replace('/', "\\") } else { s.to_string() };
    let trim = |s: String| if s.len() > 1 && s.ends_with(sep) { s[..s.len() - 1].to_string() } else { s };
    let (pp, ff, tt) = (fix(p), trim(fix(from)), trim(fix(to)));
    if ff.is_empty() {
        return None;
    }
    let same = |a: &str, b: &str| if windows { a.to_lowercase() == b.to_lowercase() } else { a == b };
    if same(&trim(pp.clone()), &ff) {
        return Some(tt);
    }
    // Split at the old folder's length in the ORIGINAL string: lowercasing can change a
    // string's byte length (`İ`), and a split taken from the lowercased one cuts a letter off.
    let n = ff.len();
    if pp.len() > n && pp.is_char_boundary(n) && pp.as_bytes()[n] == sep as u8 && same(&pp[..n], &ff) {
        return Some(format!("{tt}{sep}{}", &pp[n + 1..]));
    }
    None
}

#[cfg(test)]
fn rebase_json(v: &mut serde_json::Value, from: &str, to: &str, windows: bool) -> usize {
    rebase_json_with(v, &|s| rebase_str(s, from, to, windows))
}

/// A saved path's new value, or None when it stays (rebase_str, or one per moved entry).
type PathMap<'a> = &'a dyn Fn(&str) -> Option<String>;

fn rebase_json_with(v: &mut serde_json::Value, map: PathMap) -> usize {
    match v {
        serde_json::Value::String(s) => match map(s) {
            Some(n) if n != *s => {
                *s = n;
                1
            }
            _ => 0,
        },
        serde_json::Value::Array(a) => a.iter_mut().map(|x| rebase_json_with(x, map)).sum(),
        serde_json::Value::Object(o) => o.values_mut().map(|x| rebase_json_with(x, map)).sum(),
        _ => 0,
    }
}

fn rebase_toml_value(v: &mut toml_edit::Value, map: PathMap) -> usize {
    match v {
        toml_edit::Value::String(s) => match map(s.value()) {
            Some(n) if n != *s.value() => {
                let decor = s.decor().clone();
                let mut f = toml_edit::Formatted::new(n);
                *f.decor_mut() = decor;
                *s = f;
                1
            }
            _ => 0,
        },
        toml_edit::Value::Array(a) => a.iter_mut().map(|x| rebase_toml_value(x, map)).sum(),
        toml_edit::Value::InlineTable(t) => t.iter_mut().map(|(_, x)| rebase_toml_value(x, map)).sum(),
        _ => 0,
    }
}

fn rebase_toml_item(item: &mut toml_edit::Item, map: PathMap) -> usize {
    match item {
        toml_edit::Item::Value(v) => rebase_toml_value(v, map),
        toml_edit::Item::Table(t) => t.iter_mut().map(|(_, x)| rebase_toml_item(x, map)).sum(),
        toml_edit::Item::ArrayOfTables(a) => a.iter_mut().map(|t| t.iter_mut().map(|(_, x)| rebase_toml_item(x, map)).sum::<usize>()).sum(),
        toml_edit::Item::None => 0,
    }
}

/// Runs `f` up to 3 times, 150 ms apart (an antivirus scan briefly holding a fresh file).
fn with_retry<T>(mut f: impl FnMut() -> Result<T, String>) -> Result<T, String> {
    let mut last = String::new();
    for attempt in 0..3 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// After a move, re-roots every saved path under `old` onto `data` in the moved files:
/// config.toml (projects_dir, service paths), sites.json (site roots, absolute doc roots),
/// sites-ignored.json (removed sites' folders auto-park must skip), services/manifest.json
/// (every version's `path`, `ranFrom` and the folders put aside under `roots`), cron.json (a
/// job's working folder), blueprints.json (a blueprint zip kept in the data folder),
/// site-deletes.json (folders still to delete), git-profiles.json and ssh/sessions.json (key
/// files), files/queue.json (transfers) and ai-ops/runs (a run's sandbox folder). Not
/// env-paths.json: it names the folders EnvKit put on PATH, which the next sync takes off it.
/// Without it a site in the old projects folder kept its old root: a dead folder after a
/// complete move, or a leftover copy after a partial one while auto-park registered the moved
/// folder again (envkit-releases #199). Paths outside the old folder stay. Idempotent: a path
/// already under `data` is not under `old`. Returns how many paths changed.
///
/// Every file is read (each retried on its own) before any is written, so a file that can't
/// be read fails the whole call with nothing changed and its name in the error. A missing,
/// empty or corrupt file has nothing to re-root (the loaders read it as nothing) and is
/// skipped. Writes are atomic per file.
pub fn rebase_moved_files(data: &Path, old: &Path, windows: bool) -> Result<usize, String> {
    rebase_moved_files_inner(data, old, windows).map_err(|e| e.msg)
}

fn rebase_moved_files_inner(data: &Path, old: &Path, windows: bool) -> Result<usize, RebaseError> {
    let (from, to) = (old.to_string_lossy().into_owned(), data.to_string_lossy().into_owned());
    rebase_files(data, &|v| rebase_str(v, &from, &to, windows))
}

/// [`rebase_moved_files_inner`] with any path map: the saved files in `data`, every path `map`
/// changes rewritten. All read before any is written.
fn rebase_files(data: &Path, map: PathMap) -> Result<usize, RebaseError> {
    let read = |file: &Path| -> Result<Option<String>, String> {
        with_retry(|| match std::fs::read_to_string(file) {
            Ok(t) => Ok(Some(t.trim_start_matches('\u{feff}').to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", file.display())),
        })
    };
    let mut writes: Vec<(PathBuf, Vec<u8>)> = vec![];
    let mut errors: Vec<String> = vec![];
    let mut total = 0;
    let named = ["sites.json", "sites-ignored.json", "services/manifest.json", "cron.json", "blueprints.json", "site-deletes.json", "git-profiles.json", "ssh/sessions.json", "files/queue.json"];
    let runs = data.join("ai-ops").join("runs");
    let runs = names_in(&runs).unwrap_or_default().into_iter().filter(|n| n.ends_with(".json")).map(|n| runs.join(n));
    for file in named.iter().map(|n| data.join(n)).chain(runs) {
        match read(&file) {
            Ok(None) => {}
            // Empty or corrupt: the loader reads it as nothing (sites.json as no sites), so it
            // holds no path to re-root and must not block the move.
            Ok(Some(text)) => {
                if let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) {
                    let n = rebase_json_with(&mut v, map);
                    if n > 0 {
                        writes.push((file, serde_json::to_vec_pretty(&v).map_err(|e| RebaseError { msg: e.to_string(), partial: false })?));
                        total += n;
                    }
                }
            }
            Err(e) => errors.push(e),
        }
    }
    let file = data.join("config.toml");
    match read(&file) {
        Ok(None) => {}
        // config.toml that doesn't parse is moved aside by the store on the next start
        Ok(Some(text)) => {
            if let Ok(mut doc) = text.parse::<toml_edit::DocumentMut>() {
                let n = rebase_toml_item(doc.as_item_mut(), map);
                if n > 0 {
                    writes.push((file, doc.to_string().into_bytes()));
                    total += n;
                }
            }
        }
        Err(e) => errors.push(e),
    }
    // A MySQL/MariaDB data folder the user put inside the data directory (my.ini `datadir`)
    // moved with it: its line follows, or the next start finds a datadir that is gone.
    for file in mysql_ini_files(data) {
        match crate::base::atomic::read_to_edit_or_new(&file) {
            Ok(None) => {}
            Ok(Some(text)) => {
                if let Some(after) = crate::databases::mysql_ini::rebase_datadir(&text, map) {
                    writes.push((file, crate::base::atomic::edited_bytes(&after).into_owned()));
                    total += 1;
                }
            }
            Err(e) => errors.push(format!("{}: {e}", file.display())),
        }
    }
    if !errors.is_empty() {
        return Err(RebaseError { msg: errors.join("; "), partial: false });
    }
    for (i, (file, text)) in writes.iter().enumerate() {
        with_retry(|| crate::base::atomic::write_keeping_rights(file, text).map_err(|e| format!("{}: {e}", file.display()))).map_err(|msg| RebaseError { msg, partial: i > 0 })?;
    }
    Ok(total)
}

/// Git names both ends of a worktree by their full path: AI Ops' sandboxes (`ai-ops/worktrees/*`)
/// moved to `data`, and so did perhaps the repositories they belong to. Best effort.
fn move_worktree_links(data: &Path, map: PathMap, log: &dyn Fn(&str)) {
    let moved = |p: &str| map(p).map(|n| if cfg!(windows) { n.replace('\\', "/") } else { n });
    let put = |file: &Path, text: String| {
        if let Err(e) = crate::base::atomic::write_keeping_rights(file, text.as_bytes()) {
            log(&format!("{}: {e}", file.display()));
        }
    };
    let dir = data.join("ai-ops").join("worktrees");
    for name in names_in(&dir).unwrap_or_default() {
        let link = dir.join(name).join(".git");
        let Some(entry) = std::fs::read_to_string(&link).ok().and_then(|t| t.strip_prefix("gitdir:").map(|p| p.trim().to_string())) else { continue };
        let entry = match moved(&entry).filter(|n| Path::new(n).is_dir()) {
            Some(n) => {
                put(&link, format!("gitdir: {n}\n"));
                n
            }
            None => entry,
        };
        let back = Path::new(&entry).join("gitdir");
        if let Some(n) = std::fs::read_to_string(&back).ok().and_then(|t| moved(t.trim())) {
            put(&back, format!("{n}\n"));
        }
    }
}

/// Every MySQL/MariaDB my.ini under the data folder: `services/mysql/<version>/my.ini`, or one
/// folder deeper when the archive unpacked into a folder of its own.
fn mysql_ini_files(data: &Path) -> Vec<PathBuf> {
    let dirs = |p: &Path| -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = std::fs::read_dir(p).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
        v.sort();
        v
    };
    let mut out = vec![];
    for version in dirs(&data.join("services").join("mysql")) {
        for root in std::iter::once(version.clone()).chain(dirs(&version)) {
            let ini = root.join("my.ini");
            if ini.is_file() {
                out.push(ini);
            }
        }
    }
    out
}

/// A failed re-root; `partial` when some files were already written.
struct RebaseError {
    msg: String,
    partial: bool,
}

/// Deletes `root` entry by entry and returns what could not be removed (entries `expected`
/// says the running app still holds, logs/ and cache/, are not reported). remove_dir_all stops
/// at the first failure and kept everything after it, whole project folders included (#199).
/// Stops after MAX_DELETE_FAILURES: an old folder EnvKit can't delete at all (made elevated)
/// with a big node_modules would otherwise hold the move for a long time.
pub const MAX_DELETE_FAILURES: usize = 200;

fn remove_tree_best_effort(root: &Path, expected: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    fn go(p: &Path, expected: &dyn Fn(&Path) -> bool, left: &mut Vec<PathBuf>) -> bool {
        if left.len() >= MAX_DELETE_FAILURES {
            return false;
        }
        fn note(p: &Path, expected: &dyn Fn(&Path) -> bool, left: &mut Vec<PathBuf>) {
            if !expected(p) {
                left.push(p.to_path_buf());
            }
        }
        let Ok(meta) = std::fs::symlink_metadata(p) else { return true };
        if !meta.is_dir() {
            // a symlink (also to a folder) is removed itself, never followed; a read-only file
            // (every .git object on Windows, where remove_file refuses one) loses the flag first
            let r = std::fs::remove_file(p).or_else(|_| std::fs::remove_dir(p)).or_else(|e| {
                let mut perms = meta.permissions();
                if !perms.readonly() || meta.file_type().is_symlink() {
                    return Err(e);
                }
                #[allow(clippy::permissions_set_readonly_false)]
                perms.set_readonly(false);
                std::fs::set_permissions(p, perms)?;
                std::fs::remove_file(p)
            });
            if r.is_err() {
                note(p, expected, left);
            }
            return r.is_ok();
        }
        let Ok(entries) = std::fs::read_dir(p) else {
            note(p, expected, left);
            return false;
        };
        let mut ok = true;
        let children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        for child in children {
            if !go(&child, expected, left) {
                ok = false;
            }
        }
        if !ok {
            return false;
        }
        if std::fs::remove_dir(p).is_err() {
            note(p, expected, left);
            return false;
        }
        true
    }
    let mut left = Vec::new();
    go(root, expected, &mut left);
    left
}

/// Whether one of the probed names is there. A probe that failed is not "missing": with no name
/// found, its error is the answer.
fn any_present(probes: impl IntoIterator<Item = std::io::Result<bool>>) -> std::io::Result<bool> {
    let mut failed = None;
    for p in probes {
        match p {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(e) => failed = failed.or(Some(e)),
        }
    }
    failed.map_or(Ok(false), Err)
}

/// What marks [`unreadable_folder`]'s answer for the error reporter.
pub(crate) const UNREADABLE_FOLDER: &str = "so it doesn't know whether EnvKit data is there.";

/// The picked folder couldn't be looked at, so what it holds is unknown.
pub(crate) fn unreadable_folder(target: &Path, e: &std::io::Error) -> String {
    format!("EnvKit can't read {} ({e}), {UNREADABLE_FOLDER} Check that your user may open that folder, then try again.", target.display())
}

/// useExistingDataDir's checks: the folder exists and looks like EnvKit data.
pub fn check_existing(current: &Path, target: &Path) -> Result<Option<String>, String> {
    assert_outside_install(target)?;
    match std::fs::metadata(target) {
        Ok(m) if m.is_dir() => {}
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(unreadable_folder(target, &e)),
        _ => return Err("That folder does not exist. Pick the data folder from your previous install.".into()),
    }
    if current == target {
        return Ok(Some("EnvKit is already using that data directory.".into()));
    }
    let markers = ["config.toml", "services", "certs", "sites.json", "generated"];
    let looks = any_present(markers.iter().map(|m| target.join(m).try_exists())).map_err(|e| unreadable_folder(target, &e))?;
    if !looks {
        return Err("That folder doesn't look like an EnvKit data directory (no config.toml, services, or certs). Pick the folder a previous install used, or use \"Move data directory\" to start fresh there.".into());
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_is_blocked_by_a_unit_that_did_not_stop_or_a_live_image_under_services() {
        use crate::services::supervisor::{ServiceStatus, State};
        let unit = |id: &str, state, pid| ServiceStatus { state, pid, ..ServiceStatus::stopped(id) };
        let units = [unit("nginx", State::Stopped, None), unit("php", State::Failed, None), unit("mysql", State::Stopping, Some(40))];
        let images = vec![
            (40, r"C:\envkit\services\mysql\11.4\bin\mariadbd.exe".to_string()), // the unit's own: named once
            (41, r"c:/ENVKIT/services/postgres/17/bin/postgres.exe".to_string()),
            (42, r"C:\envkit\services2\x.exe".to_string()), // a sibling folder
            (43, r"C:\envkit\tools\cmder\cmder.exe".to_string()), // not under services
            (7, r"C:\envkit\services\self.exe".to_string()), // this process
        ];
        let b = move_blockers(&units, &images, r"C:\envkit\services", 7, true);
        assert_eq!(b, vec!["mysql (stopping)".to_string(), "c:/ENVKIT/services/postgres/17/bin/postgres.exe (pid 41)".to_string()]);
        // unix: case-sensitive, and nothing running means nothing blocks
        assert!(move_blockers(&units[..2], &[(9, "/data/Services/redis/redis-server".into())], "/data/services", 1, false).is_empty());
        assert_eq!(move_blockers(&[], &[(9, "/data/services/redis/redis-server".into())], "/data/services", 1, false).len(), 1);
        let m = move_blocked_message(&b, Some("mysql: stop timed out\nmore"));
        assert!(m.contains("mysql (stopping)") && m.contains("pid 41") && m.contains("(mysql: stop timed out)") && m.contains("Nothing was moved"), "{m}");
        assert!(move_blocked_message(&[], Some("x")).contains("could not be stopped"));
    }

    #[test]
    fn sanitize_rejects_nul_and_relative() {
        assert_eq!(sanitize("\0\0\0"), None);
        assert_eq!(sanitize("relative/dir"), None);
        // Absolute means this OS's absolute (a drive or UNC path on Windows; a driveless "\\x" is
        // relative to the current drive there and refused).
        #[cfg(windows)]
        {
            assert_eq!(sanitize("  C:\\abs\\dir\n"), Some(PathBuf::from("C:\\abs\\dir")));
            assert_eq!(sanitize("\\abs\\dir"), None);
            assert_eq!(resolve("C:\\a\\b\\..\\c\\.\\d"), PathBuf::from("C:\\a\\c\\d"));
        }
        #[cfg(not(windows))]
        {
            assert_eq!(sanitize("  /abs/dir\n"), Some(PathBuf::from("/abs/dir")));
            assert_eq!(resolve("/a/b/../c/./d"), PathBuf::from("/a/c/d"));
        }
    }

    #[test]
    fn checks_match_electron() {
        let d = tempfile::tempdir().unwrap();
        let cur = d.path().join("data");
        std::fs::create_dir_all(&cur).unwrap();
        assert_eq!(check_relocate(&cur, &cur).unwrap().as_deref(), Some("Data directory is already there."));
        let full = d.path().join("full");
        std::fs::create_dir_all(&full).unwrap();
        std::fs::write(full.join("x"), "1").unwrap();
        assert_eq!(check_relocate(&cur, &full).unwrap_err(), "Choose an empty (or non-existent) target folder.");
        assert_eq!(check_relocate(&cur, &d.path().join("new")).unwrap(), None);
        assert_eq!(check_existing(&cur, &d.path().join("nope")).unwrap_err(), "That folder does not exist. Pick the data folder from your previous install.");
        assert!(check_existing(&cur, &full).unwrap_err().starts_with("That folder doesn't look like an EnvKit data directory"));
        std::fs::write(full.join("config.toml"), "").unwrap();
        assert_eq!(check_existing(&cur, &full).unwrap(), None);
    }

    /// "Not there" is only said when every probe answered.
    #[test]
    fn a_failed_probe_is_not_a_missing_marker() {
        let denied = || Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied));
        assert!(!any_present([Ok(false), Ok(false)]).unwrap());
        assert!(any_present([denied(), Ok(true)]).unwrap());
        assert_eq!(any_present([Ok(false), denied(), Ok(false)]).unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
    }

    /// Another user's data folder: it can be named, but not looked into.
    #[cfg(unix)]
    #[test]
    fn a_closed_folder_is_not_called_a_folder_without_data() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let closed = d.path().join("closed");
        std::fs::create_dir_all(closed.join("services")).unwrap();
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o000)).unwrap();
        let root = std::fs::read_dir(&closed).is_ok(); // root opens it anyway
        let r = check_existing(&d.path().join("data"), &closed);
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(0o755)).unwrap();
        if !root {
            let e = r.unwrap_err();
            assert!(e.starts_with("EnvKit can't read "), "{e}");
        }
    }

    /// A data folder at the top of a drive (the classic app accepted one): a move would copy the
    /// whole drive and then delete it, so it is refused before anything stops or copies.
    #[test]
    fn a_data_folder_that_is_a_whole_drive_is_never_moved() {
        let d = tempfile::tempdir().unwrap();
        let root: PathBuf = d.path().components().take_while(|c| matches!(c, Component::Prefix(_) | Component::RootDir)).collect();
        assert!(is_drive_root(&root), "{}", root.display());
        assert!(!is_drive_root(d.path()));
        // The drive EnvKit is installed on: the drive is the reason, not the install folder on it.
        let own = std::env::current_exe().unwrap().ancestors().last().unwrap().to_path_buf();
        let why = check_relocate(d.path(), &own).unwrap_err();
        assert!(why.contains("not the drive root itself"), "{why}");
        // Never a copy (another drive), and only from a folder that is EnvKit's (the real drive
        // root here has no config.toml).
        let e = check_relocate(&root, &d.path().join("new")).unwrap_err();
        assert!(e.contains("doesn't look like an EnvKit data folder"), "{e}");
        #[cfg(windows)]
        {
            let other = if root.to_string_lossy().to_lowercase().starts_with("z:") { "Y:\\EnvKit" } else { "Z:\\EnvKit" };
            let e = check_relocate(&root, Path::new(other)).unwrap_err();
            assert!(e.contains("only into a folder on the same drive"), "{e}");
        }
        #[cfg(windows)]
        {
            assert!(is_drive_root(Path::new(r"D:\")));
            assert!(is_drive_root(Path::new(r"\\server\share\")));
            assert!(!is_drive_root(Path::new(r"D:\EnvKit")));
        }
    }

    /// A drive-root data folder (a stand-in folder here): only EnvKit's own entries move, by
    /// rename, their saved paths follow, and the user's files and project folders stay put,
    /// with the paths to them unchanged.
    #[test]
    fn a_drive_root_move_takes_only_envkits_entries() {
        let d = tempfile::tempdir().unwrap();
        let cur = d.path().join("drive");
        let to = cur.join("EnvKit");
        let s = |p: &Path| p.to_string_lossy().replace('\\', "\\\\");
        std::fs::create_dir_all(cur.join("services/php/8.4")).unwrap();
        std::fs::create_dir_all(cur.join("certs")).unwrap();
        std::fs::create_dir_all(cur.join("projects/shop")).unwrap();
        std::fs::create_dir_all(cur.join("backups/shop")).unwrap();
        std::fs::create_dir_all(cur.join("run")).unwrap();
        std::fs::create_dir_all(cur.join("Photos")).unwrap();
        std::fs::write(cur.join("Photos/a.jpg"), "x").unwrap();
        std::fs::write(cur.join("notes.txt"), "mine").unwrap();
        std::fs::write(cur.join("certs/ca.key"), "k").unwrap();
        let php = cur.join("services").join("php").join("8.4");
        std::fs::write(cur.join("config.toml"), format!("[general]\nprojects_dir = \"{}\"\n[services.php]\npath = \"{}\"\n", s(&cur.join("projects")), s(&php))).unwrap();
        std::fs::write(cur.join("sites.json"), format!("[{{\"name\":\"shop\",\"root\":\"{}\"}}]", s(&cur.join("projects").join("shop")))).unwrap();

        // A backups folder with something that isn't a site's stays.
        std::fs::create_dir_all(cur.join("backups/family")).unwrap();
        assert!(!drive_root_entries(&cur).contains(&"backups".to_string()));
        std::fs::remove_dir(cur.join("backups/family")).unwrap();
        // So does a `data` folder with anything but EnvKit's service folders in it.
        std::fs::create_dir_all(cur.join("data/redis")).unwrap();
        std::fs::create_dir_all(cur.join("data/thesis")).unwrap();
        std::fs::create_dir_all(cur.join("tmp/php-sessions")).unwrap();
        assert!(!drive_root_entries(&cur).contains(&"data".to_string()));
        std::fs::remove_dir(cur.join("data/thesis")).unwrap();
        let entries = drive_root_entries(&cur);
        for e in ["config.toml", "sites.json", "certs", "services", "backups", "data", "tmp"] {
            assert!(entries.contains(&e.to_string()), "{e} in {entries:?}");
        }
        assert!(!entries.iter().any(|e| ["projects", "Photos", "notes.txt", "run"].contains(&e.as_str())), "{entries:?}");

        // What the Servers, Secrets and AI pages, FTP and the deployments keep.
        let put = |f: &str, text: &str| {
            let f = cur.join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, text).unwrap();
        };
        let key = cur.join("ssh").join("keys").join("id_pi");
        put("ssh/keys/id_pi", "pem");
        put("ssh/sessions.json", &serde_json::json!({ "sessions": [{ "id": "a", "keyPath": key }, { "id": "b", "keyPath": cur.join("projects").join("id_b") }] }).to_string());
        for f in [
            "secrets/vault.json", "secrets/.DS_Store", "env-backups/shop/.env.bkp.1", "ftp/users.json", "ai-ops/runs/a.json", "bin/envkit.cmd", "bin/php84.bat",
            "ftp/users.json.unreadable", "git-profiles.json", "git-profiles.json.bak", "share-resume.json", "machine-state.json", "machine-id", "supporter-install-id", "own-domain-credentials.bin", "sites.json.corrupt-1766500000000", "services/tomcat/11/x", "tomcat/conf/server.xml", "tomcat/webapps/a/x",
        ] {
            put(f, "{}");
        }
        // The user's own, with names EnvKit uses too: the first has EnvKit's file in it as well.
        for f in ["files/connections.json", "files/holiday.jpg", "debug/notes.txt", "debug/debug.json", "opensearch/config/x", "opensearch/data/x", "browser/x", "sites.json.old", "sites.json.bak"] {
            put(f, "mine");
        }
        // The folder of the extension, or of a build that has one.
        let servers = cur.join(crate::extensions::active().map_or("other-build", |x| x.data_folder));
        std::fs::create_dir_all(&servers).unwrap();
        let (key, _) = crate::base::ssh_keys::generate_key().unwrap();
        std::fs::write(servers.join("id_ed25519"), &key).unwrap();
        std::fs::write(servers.join("deployments.json"), "{}").unwrap();
        put("infra/deployments.json", "mine");
        // Leaving `files` would lose the connections in it: nothing moves until the photo is out.
        let nothing = |_: &Path, _: &Path| panic!("moved something");
        for e in [check_drive_root_move(&cur, &to).unwrap_err(), move_out_of_drive_root(&cur, &to, &|_| {}, &nothing, &|_| panic!("pointed there")).unwrap_err()] {
            assert_eq!(e, format!("Nothing was moved. EnvKit's passwords, keys or databases share a folder with files EnvKit doesn't know: {} (holiday.jpg). Move those files to another folder first, then try again.", cur.join("files").display()));
        }
        assert!(!to.exists());
        std::fs::rename(cur.join("files/holiday.jpg"), cur.join("Photos/holiday.jpg")).unwrap();
        check_drive_root_move(&cur, &to).unwrap();
        let said = std::cell::RefCell::new(String::new());

        let pointed = std::cell::RefCell::new(None);
        let n = move_out_of_drive_root(&cur, &to, &|m| said.borrow_mut().push_str(&format!("{m}\n")), &|a, b| std::fs::rename(a, b), &|t| {
            *pointed.borrow_mut() = t.map(Path::to_path_buf);
            Ok(())
        })
        .unwrap();
        assert_eq!(n, 0);
        assert_eq!(pointed.borrow().as_deref(), Some(to.as_path()));
        assert!(to.join("certs/ca.key").is_file() && to.join("services/php/8.4").is_dir() && to.join("backups/shop").is_dir() && to.join("data/redis").is_dir());
        assert!(cur.join("Photos/a.jpg").is_file() && cur.join("notes.txt").is_file() && cur.join("projects/shop").is_dir() && cur.join("run").is_dir());
        assert!(!cur.join("config.toml").exists() && !cur.join("services").exists());
        let cfg: toml_edit::DocumentMut = std::fs::read_to_string(to.join("config.toml")).unwrap().parse().unwrap();
        assert_eq!(cfg["services"]["php"]["path"].as_str(), Some(to.join("services").join("php").join("8.4").to_string_lossy().as_ref()));
        assert_eq!(cfg["general"]["projects_dir"].as_str(), Some(cur.join("projects").to_string_lossy().as_ref()), "projects stay");
        let sites: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(to.join("sites.json")).unwrap()).unwrap();
        assert_eq!(sites[0]["root"].as_str(), Some(cur.join("projects").join("shop").to_string_lossy().as_ref()));

        for f in [
            "ssh/keys/id_pi", "secrets/vault.json", "env-backups/shop/.env.bkp.1", "ftp/users.json", "ai-ops/runs/a.json", "bin/envkit.cmd", "git-profiles.json", "share-resume.json",
            "machine-state.json", "machine-id", "supporter-install-id", "own-domain-credentials.bin", "sites.json.corrupt-1766500000000", "tomcat/conf/server.xml", "files/connections.json", "ftp/users.json.unreadable", "git-profiles.json.bak",
        ] {
            assert!(to.join(f).is_file() && !cur.join(f).exists(), "{f}");
        }
        assert_eq!(std::fs::read_to_string(crate::base::ssh_keys::key_path(&to)).unwrap(), key);
        assert!(!servers.exists() && to.join(servers.file_name().unwrap()).join("deployments.json").is_file());
        let sessions: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(to.join("ssh/sessions.json")).unwrap()).unwrap();
        assert_eq!(sessions["sessions"][0]["keyPath"], serde_json::json!(to.join("ssh").join("keys").join("id_pi")));
        assert_eq!(sessions["sessions"][1]["keyPath"], serde_json::json!(cur.join("projects").join("id_b")));
        for f in ["debug/notes.txt", "opensearch/data/x", "browser/x", "sites.json.old", "sites.json.bak", "infra/deployments.json"] {
            assert!(cur.join(f).is_file(), "{f}");
        }
        let said = said.borrow();
        let left = said.lines().find(|l| l.starts_with("These folders stayed where they are")).unwrap();
        for name in ["debug", "opensearch"] {
            assert!(left.contains(&cur.join(name).display().to_string()), "{left}");
        }
        assert!(!left.contains("Photos") && !left.contains("browser") && !left.contains(&cur.join("ssh").display().to_string()), "{left}");
    }

    #[test]
    fn a_move_that_cannot_be_undone_says_what_is_where() {
        let d = tempfile::tempdir().unwrap();
        let (cur, to) = (d.path().join("drive"), d.path().join("drive").join("EnvKit"));
        for f in ["config.toml", "certs/ca.key", "services/x"] {
            std::fs::create_dir_all(cur.join(f).parent().unwrap()).unwrap();
            std::fs::write(cur.join(f), "").unwrap();
        }
        let last = drive_root(&cur).own.last().unwrap().clone();
        let run = |held: &str| {
            let rename = |a: &Path, b: &Path| if a == cur.join(&last) || a == to.join(held) { Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied)) } else { std::fs::rename(a, b) };
            move_out_of_drive_root(&cur, &to, &|_| {}, &rename, &|_| panic!("pointed there")).unwrap_err()
        };
        let e = run("nothing");
        assert!(e.ends_with("Nothing was changed; try again.") && !to.exists(), "{e}");
        let e = run("config.toml");
        assert!(to.join("config.toml").is_file() && !cur.join("config.toml").exists() && cur.join("certs/ca.key").is_file());
        assert!(!e.contains("Nothing was changed") && e.contains(&format!("Still in {}: config.toml. Quit EnvKit and move that back to {} by hand", to.display(), cur.display())), "{e}");
    }

    #[test]
    fn an_empty_folder_or_one_without_a_telling_name_is_not_envkits() {
        let d = tempfile::tempdir().unwrap();
        for f in ["secrets", "ssh/keys", "tomcat/conf", "tomcat/webapps", "bin", "tmp/php", "debug/mine", "backups/2024"] {
            std::fs::create_dir_all(d.path().join(f)).unwrap();
        }
        for f in ["ssh/known_hosts", "bin/php.bat"] {
            std::fs::write(d.path().join(f), "x").unwrap();
        }
        let top = drive_root(d.path());
        assert!(top.own.is_empty() && top.secret.is_empty(), "{top:?}");
        assert_eq!(top.unsure, ["ssh", "bin", "tmp", "tomcat"], "`debug` and `backups` have nothing of EnvKit's name in them");
    }

    #[test]
    fn a_damaged_ssh_key_goes_with_a_move_when_its_public_half_is_envkits() {
        let d = tempfile::tempdir().unwrap();
        let ssh = d.path().join("ssh");
        std::fs::create_dir_all(&ssh).unwrap();
        for f in ["id_ed25519", "known_hosts"] {
            std::fs::write(ssh.join(f), "damaged").unwrap();
        }
        std::fs::write(ssh.join("id_ed25519.pub"), crate::base::ssh_keys::generate_key_with("me@example.com").unwrap().1).unwrap();
        assert_eq!(drive_root(d.path()).unsure, ["ssh"], "the user's own");
        std::fs::write(ssh.join("id_ed25519.pub"), format!("{}\n", crate::base::ssh_keys::generate_key().unwrap().1)).unwrap();
        assert_eq!(drive_root(d.path()).own, ["ssh"]);
    }

    #[test]
    fn a_move_is_refused_for_every_folder_with_envkits_secrets_keys_or_databases_and_something_else() {
        let d = tempfile::tempdir().unwrap();
        for f in ["secrets/vault.json", "secrets/a", "secrets/b", "secrets/c", "secrets/d", "secrets/e", "ssh/sessions.json", "ssh/notes", "ftp/users.json", "ftp/notes", "data/mysql/ibdata1", "data/thesis/x", "tmp/php-sessions/s", "tmp/x", "bin/envkit.cmd", "bin/x"] {
            let f = d.path().join(f);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, "x").unwrap();
        }
        let mut top = drive_root(d.path());
        assert_eq!(top.mixed.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["secrets", "ssh", "ftp", "data"]);
        for (_, foreign) in &mut top.mixed {
            foreign.sort();
        }
        let e = refuse_mixed(d.path(), &top).unwrap_err();
        assert!(e.contains(&format!("{} (a, b, c and 2 more), ", d.path().join("secrets").display())) && e.contains(&format!("{} (thesis).", d.path().join("data").display())), "{e}");
        assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:settings:relocateDataDir': Error: {e}")), "it names the user's files");
        // One that can't be read is not taken for the user's either.
        let e = refuse_mixed(d.path(), &DriveRoot { mixed: vec![("secrets".into(), vec![])], ..Default::default() }).unwrap_err();
        assert!(e.contains("a folder it can't read"), "{e}");
        assert!(crate::app::error_report::is_benign(&e));
    }

    #[test]
    fn a_folder_in_another_case_is_the_same_one_on_windows() {
        let d = tempfile::tempdir().unwrap();
        let (cur, other) = (d.path().join("EnvKit"), d.path().join("envkit"));
        assert_eq!(within(&other.join("x"), &cur), cfg!(windows));
        assert!(within(&cur.join("x"), &cur) && !within(&d.path().join("EnvKit2"), &cur) && !within(&cur, &cur.join("x")));
        if cfg!(windows) {
            assert!(check_relocate(&cur, &other.join("new")).unwrap_err().contains("outside the current data directory"));
            assert!(check_relocate(&cur, &other).unwrap().is_some());
        }
    }

    /// An AI Ops sandbox is a git worktree in the data folder; its repository can be anywhere.
    #[test]
    fn a_sandbox_is_still_a_worktree_of_its_repository_after_a_move() {
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        let root = PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"));
        let git = |dir: &Path, args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=T", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).into_owned()
        };
        let (old, new) = (root.join("old"), root.join("new"));
        let repos = [root.join("code").join("shop"), old.join("projects").join("blog")];
        std::fs::create_dir_all(old.join("ai-ops").join("runs")).unwrap();
        for (i, repo) in repos.iter().enumerate() {
            std::fs::create_dir_all(repo).unwrap();
            git(repo, &["init", "-q"]);
            git(repo, &["commit", "-q", "--allow-empty", "-m", "a"]);
            let dir = old.join("ai-ops").join("worktrees").join(format!("run{i}"));
            git(repo, &["worktree", "add", "-q", "-b", "fix", &dir.to_string_lossy()]);
            std::fs::write(old.join("ai-ops").join("runs").join(format!("run{i}.json")), serde_json::json!({ "worktree": dir }).to_string()).unwrap();
        }
        move_data_with(&old, &new, &|_| {}, &|a, b| std::fs::rename(a, b), &|_| Ok(())).unwrap();
        for (i, repo) in [repos[0].clone(), new.join("projects").join("blog")].iter().enumerate() {
            let dir = new.join("ai-ops").join("worktrees").join(format!("run{i}"));
            let run: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(new.join("ai-ops").join("runs").join(format!("run{i}.json"))).unwrap()).unwrap();
            assert_eq!(run["worktree"], serde_json::json!(dir));
            let list = git(repo, &["worktree", "list", "--porcelain"]);
            assert!(list.replace('\\', "/").contains(&format!("worktree {}\n", dir.to_string_lossy().replace('\\', "/"))), "{list}");
            git(&dir, &["status"]);
            git(repo, &["worktree", "remove", "--force", &dir.to_string_lossy()]);
            git(repo, &["branch", "-D", "fix"]);
        }
    }

    /// A rename that fails half way (a file held open): everything that went is put back.
    #[test]
    fn a_failed_drive_root_move_puts_everything_back() {
        let d = tempfile::tempdir().unwrap();
        let cur = d.path().join("drive");
        let to = cur.join("EnvKit");
        std::fs::create_dir_all(cur.join("certs")).unwrap();
        std::fs::create_dir_all(cur.join("services")).unwrap();
        std::fs::write(cur.join("config.toml"), "").unwrap();
        let e = move_out_of_drive_root(
            &cur,
            &to,
            &|_| {},
            &|a, b| if a.ends_with("services") { Err(std::io::Error::other("in use")) } else { std::fs::rename(a, b) },
            &|_| panic!("no pointer write after a failed rename"),
        )
        .unwrap_err();
        assert!(e.contains("Nothing was changed"), "{e}");
        assert!(cur.join("config.toml").is_file() && cur.join("certs").is_dir() && cur.join("services").is_dir());
        assert!(!to.exists());
    }

    #[test]
    fn copy_skips_logs_cache_and_run() {
        let d = tempfile::tempdir().unwrap();
        let cur = d.path().join("cur");
        for f in ["config.toml", "logs/a.log", "cache/x", "run/envkitd.sock", "services/php/8.4/php"] {
            let p = cur.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "1").unwrap();
        }
        let to = d.path().join("to");
        copy_tree(&cur, &cur, &to).unwrap();
        assert!(to.join("config.toml").is_file() && to.join("services/php/8.4/php").is_file());
        assert!(!to.join("logs").exists() && !to.join("cache").exists() && !to.join("run").exists());
    }

    /// A folder link as pnpm and `mklink /J` make it on Windows (no privilege needed), a symlink on unix.
    fn dir_link(target: &Path, link: &Path) {
        #[cfg(windows)]
        {
            let w = |p: &Path| p.to_string_lossy().replace('/', "\\");
            let out = std::process::Command::new("cmd").args(["/d", "/c", "mklink", "/J"]).arg(w(link)).arg(w(target)).output().unwrap();
            assert!(out.status.success(), "mklink /J: {}", String::from_utf8_lossy(&out.stdout));
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
    }

    /// A data folder with pnpm's layout (a link into its own store, by absolute path) and a link
    /// to a folder outside the data folder.
    fn data_with_links(d: &Path) -> (PathBuf, PathBuf, PathBuf) {
        let cur = d.join("cur");
        let nm = cur.join("services/nodejs/24.10.0/node_modules");
        let store = nm.join(".pnpm/left-pad@1.3.0/node_modules/left-pad");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("index.js"), "module.exports = 1").unwrap();
        dir_link(&store, &nm.join("left-pad"));
        let outside = d.join("elsewhere");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), "x").unwrap();
        std::fs::create_dir_all(cur.join("projects")).unwrap();
        dir_link(&outside, &cur.join("projects/linked"));
        (cur, d.join("to"), outside)
    }

    fn assert_links_moved(to: &Path, outside: &Path) {
        let moved = to.join("services/nodejs/24.10.0/node_modules/left-pad");
        assert!(std::fs::symlink_metadata(&moved).unwrap().file_type().is_symlink(), "still a link");
        let t = std::fs::read_link(&moved).unwrap();
        let t = PathBuf::from(t.to_string_lossy().trim_start_matches(r"\\?\"));
        assert!(t.starts_with(to), "a link into the data folder follows it: {}", t.display());
        assert_eq!(std::fs::read_to_string(moved.join("index.js")).unwrap(), "module.exports = 1");
        let ext = std::fs::read_link(to.join("projects/linked")).unwrap();
        assert_eq!(PathBuf::from(ext.to_string_lossy().trim_start_matches(r"\\?\")), outside, "a link elsewhere is kept");
    }

    // A move across drives failed with "A required
    // privilege is not held by the client. (os error 1314)": the copy recreated pnpm's junctions
    // as symlinks, which need an elevated process or Developer Mode. And a link into the data
    // folder kept pointing at the old folder, which the move then removes.
    #[test]
    fn copy_recreates_links_without_the_symlink_privilege_and_moves_their_targets() {
        let d = tempfile::tempdir().unwrap();
        let (cur, to, outside) = data_with_links(d.path());
        copy_tree(&cur, &cur, &to).unwrap();
        assert_links_moved(&to, &outside);
        // A process without the privilege, whatever this one holds.
        #[cfg(windows)]
        {
            let to2 = d.path().join("to2");
            let refuse = |_: &Path, _: &Path, _: bool| Err(std::io::Error::from_raw_os_error(ERROR_PRIVILEGE_NOT_HELD));
            let mut notes = Vec::new();
            copy_tree_with(&cur, &to2, &cur, &to2, &refuse, &mut notes).unwrap();
            assert_links_moved(&to2, &outside);
            assert_eq!(notes.len(), 2, "{notes:?}");
            // A file link becomes a copy of its file; one pointing at nothing is left out.
            let f = d.path().join("files");
            std::fs::create_dir_all(&f).unwrap();
            std::fs::write(f.join("real.txt"), "data").unwrap();
            if std::os::windows::fs::symlink_file(f.join("real.txt"), f.join("link.txt")).is_ok() && std::os::windows::fs::symlink_file(f.join("gone.txt"), f.join("dangling.txt")).is_ok() {
                let f2 = d.path().join("files2");
                copy_tree_with(&f, &f2, &f, &f2, &refuse, &mut notes).unwrap();
                assert_eq!(std::fs::read_to_string(f2.join("link.txt")).unwrap(), "data");
                assert!(!std::fs::symlink_metadata(f2.join("link.txt")).unwrap().file_type().is_symlink());
                assert!(std::fs::symlink_metadata(f2.join("dangling.txt")).is_err());
            }
        }
    }

    // envkit-releases #199: after a move, a site in the old projects folder kept its old root
    // (and a removed site's tombstone its old folder), so auto-park registered the moved copy
    // as a second site.
    #[test]
    fn rebase_str_matches_electron() {
        let (o, n) = ("C:\\ProgramData\\envkit", "D:\\EnvKit");
        assert_eq!(rebase_str("C:\\ProgramData\\envkit\\projects\\shop-v2", o, n, true).as_deref(), Some("D:\\EnvKit\\projects\\shop-v2"));
        assert_eq!(rebase_str("c:/programdata/EnvKit/projects/Blog", o, n, true).as_deref(), Some("D:\\EnvKit\\projects\\Blog"));
        assert_eq!(rebase_str("C:\\ProgramData\\envkit\\", o, n, true).as_deref(), Some("D:\\EnvKit"));
        assert_eq!(rebase_str("C:\\ProgramData\\envkit2\\projects\\x", o, n, true), None);
        assert_eq!(rebase_str("E:\\Sites\\ext", o, n, true), None);
        assert_eq!(rebase_str("/old/data/projects/a", "/old/data", "/new", false).as_deref(), Some("/new/projects/a"));
        // posix is case-sensitive
        assert_eq!(rebase_str("/Old/data/projects/a", "/old/data", "/new", false), None);
        assert_eq!(rebase_str("/old/database", "/old/data", "/new", false), None);
        // lowercasing changes the byte length of `İ`: the split must still be in the right place
        assert_eq!(
            rebase_str("C:\\Users\\İbo\\envkit\\projects\\a", "C:\\Users\\İbo\\envkit", "D:\\E", true).as_deref(),
            Some("D:\\E\\projects\\a")
        );
    }

    #[test]
    fn rebase_json_windows_sites_and_tombstones() {
        let mut v = serde_json::json!({
            "sites": [
                { "name": "shop", "root": "C:\\ProgramData\\envkit\\projects\\shop-v2", "doc_root": "C:\\ProgramData\\envkit\\projects\\shop-v2\\public", "port": 8000 },
                { "name": "ext", "root": "E:\\Sites\\ext" }
            ],
            "ignored": ["C:/ProgramData/envkit/projects/shop"]
        });
        assert_eq!(rebase_json(&mut v, "C:\\ProgramData\\envkit", "D:\\EnvKit", true), 3);
        assert_eq!(v["sites"][0]["root"], "D:\\EnvKit\\projects\\shop-v2");
        assert_eq!(v["sites"][0]["doc_root"], "D:\\EnvKit\\projects\\shop-v2\\public");
        assert_eq!(v["sites"][0]["port"], 8000);
        assert_eq!(v["sites"][1]["root"], "E:\\Sites\\ext");
        assert_eq!(v["ignored"][0], "D:\\EnvKit\\projects\\shop");
        assert_eq!(rebase_json(&mut v, "C:\\ProgramData\\envkit", "D:\\EnvKit", true), 0);
    }

    // Unix-shaped paths (forward slashes, unescaped in TOML basic strings); Windows paths are
    // covered by rebase_json_windows_sites_and_tombstones and rebase_str_matches_electron.
    #[cfg(unix)]
    #[test]
    fn rebase_moved_files_rewrites_each_path_once() {
        let d = tempfile::tempdir().unwrap();
        let old = d.path().join("old");
        let new = d.path().join("new");
        let outside = d.path().join("elsewhere").join("ext");
        std::fs::create_dir_all(new.join("services")).unwrap();
        let o = old.to_string_lossy().into_owned();
        let sites = serde_json::json!([
            { "name": "shop", "root": format!("{o}/projects/shop-v2") },
            { "name": "made-here", "root": format!("{o}/projects/made-here") },
            { "name": "ext", "root": outside.to_string_lossy() }
        ]);
        std::fs::write(new.join("sites.json"), serde_json::to_string_pretty(&sites).unwrap()).unwrap();
        std::fs::write(new.join("sites-ignored.json"), serde_json::to_string_pretty(&serde_json::json!([format!("{o}/projects/shop")])).unwrap()).unwrap();
        std::fs::write(new.join("services/manifest.json"), serde_json::to_string_pretty(&serde_json::json!({ "php": { "version": "8.4.0", "path": format!("{o}/services/php/8.4.0") } })).unwrap()).unwrap();
        let toml = format!("# mine\n[general]\nprojects_dir = \"{o}/projects\" # keep\ntld = \"test\"\n\n[services.php]\nbinary = '{o}/services/php/8.4.0/php-cgi'\nport = 9000\n");
        std::fs::write(new.join("config.toml"), &toml).unwrap();

        assert_eq!(rebase_moved_files(&new, &old, false).unwrap(), 6);
        let n = new.to_string_lossy().into_owned();
        let saved: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(new.join("sites.json")).unwrap()).unwrap();
        assert_eq!(saved.as_array().unwrap().len(), 3);
        assert_eq!(saved[0]["root"], format!("{n}/projects/shop-v2"));
        assert_eq!(saved[1]["root"], format!("{n}/projects/made-here"));
        assert_eq!(saved[2]["root"], outside.to_string_lossy().as_ref());
        let ignored: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(new.join("sites-ignored.json")).unwrap()).unwrap();
        assert_eq!(ignored[0], format!("{n}/projects/shop"));
        let cfg = std::fs::read_to_string(new.join("config.toml")).unwrap();
        assert!(cfg.contains(&format!("projects_dir = \"{n}/projects\" # keep")), "{cfg}");
        // a rewritten value is written as a basic string (escaped as TOML needs on Windows)
        assert!(cfg.contains(&format!("binary = \"{n}/services/php/8.4.0/php-cgi\"")), "{cfg}");
        assert!(cfg.starts_with("# mine\n") && cfg.contains("port = 9000"));
        // a second run (and the next one) changes nothing
        assert_eq!(rebase_moved_files(&new, &old, false).unwrap(), 0);
    }

    #[test]
    fn a_move_carries_every_manifest_root_and_the_cron_and_blueprint_folders() {
        // envkit-releases #199: after a move the manifest still named the old
        // folder. Every saved folder of a version goes: `path`, `ranFrom`, the ones put aside
        // under `roots`; a job's working folder and a blueprint zip in the data folder too.
        let d = tempfile::tempdir().unwrap();
        let (old, new) = (d.path().join("old"), d.path().join("new"));
        let outside = d.path().join("ext").join("mysql-8.4");
        std::fs::create_dir_all(new.join("services")).unwrap();
        let (o, n) = (old.to_string_lossy().into_owned(), new.to_string_lossy().into_owned());
        let manifest = serde_json::json!({
            "php": { "version": "8.4.0", "path": format!("{o}/services/php/8.4.0"), "ranFrom": format!("{o}/services/php/8.4.0"),
                     "roots": { "8.3.1": { "path": format!("{o}/services/php/8.3.1"), "ranFrom": format!("{o}/services/php/8.3.1") } } },
            "mysql": { "version": "8.4.4", "path": outside.to_string_lossy(), "installedAt": "2026-11-01T00:00:00.000Z" }
        });
        std::fs::write(new.join("services/manifest.json"), serde_json::to_string_pretty(&manifest).unwrap()).unwrap();
        let cron = serde_json::json!([{ "id": "a", "schedule": "* * * * *", "command": "php artisan x", "cwd": format!("{o}/projects/shop") }]);
        std::fs::write(new.join("cron.json"), serde_json::to_string_pretty(&cron).unwrap()).unwrap();
        let blueprints = serde_json::json!({ "blueprints": [{ "name": "wp", "zipPath": format!("{o}/blueprints/wp.zip") }] });
        std::fs::write(new.join("blueprints.json"), serde_json::to_string_pretty(&blueprints).unwrap()).unwrap();

        assert_eq!(rebase_moved_files(&new, &old, false).unwrap(), 6);
        let m: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(new.join("services/manifest.json")).unwrap()).unwrap();
        assert_eq!(m["php"]["path"], format!("{n}/services/php/8.4.0"));
        assert_eq!(m["php"]["ranFrom"], format!("{n}/services/php/8.4.0"));
        assert_eq!(m["php"]["roots"]["8.3.1"]["path"], format!("{n}/services/php/8.3.1"));
        assert_eq!(m["php"]["roots"]["8.3.1"]["ranFrom"], format!("{n}/services/php/8.3.1"));
        assert_eq!(m["mysql"]["path"], outside.to_string_lossy().as_ref(), "a folder outside the data dir stays (#207)");
        let c: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(new.join("cron.json")).unwrap()).unwrap();
        assert_eq!(c[0]["cwd"], format!("{n}/projects/shop"));
        assert_eq!(c[0]["command"], "php artisan x");
        let b: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(new.join("blueprints.json")).unwrap()).unwrap();
        assert_eq!(b["blueprints"][0]["zipPath"], format!("{n}/blueprints/wp.zip"));
    }

    #[test]
    fn unreadable_as_utf8_my_ini_follows_the_move_too() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
        let ini = new.join("services/mysql/11.4.2/my.ini");
        std::fs::create_dir_all(ini.parent().unwrap()).unwrap();
        let text = |root: &Path| [b"# r\xe9glages\n[mysqld]\ndatadir=".as_slice(), root.join("my-databases").to_string_lossy().replace('\\', "/").as_bytes(), b"\n"].concat();
        std::fs::write(&ini, text(&old)).unwrap();
        assert_eq!(rebase_moved_files(&new, &old, cfg!(windows)).unwrap(), 1);
        assert_eq!(std::fs::read(&ini).unwrap(), text(&new));
    }

    #[test]
    fn a_mysql_datadir_inside_the_old_data_dir_follows_the_move() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
        let ver = new.join("services/mysql/11.4.2");
        std::fs::create_dir_all(ver.join("mariadb-11.4.2-winx64")).unwrap();
        let slashed = |p: PathBuf| p.to_string_lossy().replace('\\', "/");
        let inside = format!("[mysqld]\ndatadir={}\nport=3306\n", slashed(old.join("my-databases")));
        let outside = "[mysqld]\ndatadir=/mnt/usb/mysql\n";
        std::fs::write(ver.join("my.ini"), &inside).unwrap();
        std::fs::write(ver.join("mariadb-11.4.2-winx64/my.ini"), outside).unwrap();
        assert_eq!(rebase_moved_files(&new, &old, cfg!(windows)).unwrap(), 1);
        let after = std::fs::read_to_string(ver.join("my.ini")).unwrap();
        assert_eq!(after, format!("[mysqld]\ndatadir={}\nport=3306\n", slashed(new.join("my-databases"))));
        // a folder outside the data directory did not move: its line stays
        assert_eq!(std::fs::read_to_string(ver.join("mariadb-11.4.2-winx64/my.ini")).unwrap(), outside);
        // and nothing more to do on a second pass
        assert_eq!(rebase_moved_files(&new, &old, cfg!(windows)).unwrap(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn removal_keeps_going_past_a_locked_entry() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("old");
        for f in ["logs/app.log", "projects/a/index.php", "projects/b/locked/x.txt", "projects/b/ok.txt", "projects/c/x.php", "sites.json"] {
            let p = root.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "1").unwrap();
        }
        // a folder whose entries can't be removed (stands in for a file another program holds)
        let locked = root.join("projects/b/locked");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
        // read-only files (every .git object) go too
        let ro = root.join("projects/a/index.php");
        let mut perms = std::fs::metadata(&ro).unwrap().permissions();
        perms.set_mode(0o444);
        std::fs::set_permissions(&ro, perms).unwrap();
        let logs = root.join("logs");
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o555)).unwrap();
        let left = remove_tree_best_effort(&root, &|p| skipped(&root, p));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::set_permissions(&logs, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(left, vec![locked.join("x.txt")]);
        for gone in ["projects/a", "projects/c", "projects/b/ok.txt", "sites.json"] {
            assert!(!root.join(gone).exists(), "{gone} should be gone");
        }
        assert!(locked.join("x.txt").exists() && root.join("logs/app.log").exists());
    }


    /// A data folder with one project and a sites.json naming it (paths under `cur`).
    fn data_with_site(cur: &Path) {
        std::fs::create_dir_all(cur.join("projects/shop-v2")).unwrap();
        std::fs::write(cur.join("projects/shop-v2/index.php"), "1").unwrap();
        let root = cur.join("projects/shop-v2").to_string_lossy().into_owned();
        std::fs::write(cur.join("sites.json"), serde_json::to_string_pretty(&serde_json::json!([{ "name": "shop", "root": root }])).unwrap()).unwrap();
        std::fs::write(cur.join("config.toml"), format!("[general]\nprojects_dir = \"{}\"\n", cur.join("projects").display())).unwrap();
    }

    fn cross_volume(_: &Path, _: &Path) -> std::io::Result<()> {
        Err(std::io::Error::other("EXDEV (test)"))
    }

    #[test]
    fn rebase_refuses_an_unparsable_file_and_writes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let (old, new) = (d.path().join("old"), d.path().join("new"));
        std::fs::create_dir_all(&new).unwrap();
        // a folder where the file should be: reading it fails, like a file another program holds
        std::fs::create_dir_all(new.join("sites.json")).unwrap();
        let toml = format!("[general]\nprojects_dir = \"{}/projects\"\n", old.display());
        std::fs::write(new.join("config.toml"), &toml).unwrap();
        let err = rebase_moved_files(&new, &old, false).unwrap_err();
        assert!(err.contains("sites.json"), "{err}");
        assert_eq!(std::fs::read_to_string(new.join("config.toml")).unwrap(), toml, "nothing written");
    }

    // review of #199: the pointer must be saved (and the paths re-rooted) before the old folder
    // is deleted, so an app killed during a long delete starts on the complete copy.
    // Unix-shaped paths (forward slashes, unescaped in TOML basic strings); Windows paths are
    // covered by rebase_json_windows_sites_and_tombstones and rebase_str_matches_electron.
    #[cfg(unix)]
    #[test]
    fn copy_points_at_the_new_folder_before_deleting_the_old_one() {
        let d = tempfile::tempdir().unwrap();
        let (cur, target) = (d.path().join("cur"), d.path().join("to"));
        data_with_site(&cur);
        let pointed = std::cell::Cell::new(false);
        let point = |t: Option<&Path>| {
            assert_eq!(t, Some(target.as_path()));
            assert!(cur.join("projects/shop-v2/index.php").is_file(), "old folder still whole when the pointer is written");
            let sites = std::fs::read_to_string(target.join("sites.json")).unwrap();
            assert!(sites.contains(&target.join("projects/shop-v2").to_string_lossy().into_owned()), "re-rooted first: {sites}");
            pointed.set(true);
            Ok(())
        };
        assert_eq!(move_data_with(&cur, &target, &|_| {}, &cross_volume, &point).unwrap(), 0);
        assert!(pointed.get());
        assert!(!cur.exists());
        let cfg = std::fs::read_to_string(target.join("config.toml")).unwrap();
        assert!(cfg.contains(&target.join("projects").to_string_lossy().into_owned()), "{cfg}");
    }

    #[test]
    fn copy_is_rolled_back_when_the_pointer_cannot_be_saved() {
        let d = tempfile::tempdir().unwrap();
        let (cur, target) = (d.path().join("cur"), d.path().join("to"));
        data_with_site(&cur);
        let err = move_data_with(&cur, &target, &|_| {}, &cross_volume, &|_| Err("disk full".into())).unwrap_err();
        assert!(err.contains("Nothing was changed"), "{err}");
        assert!(!target.exists() && cur.join("projects/shop-v2/index.php").is_file());
    }

    #[test]
    fn rename_is_undone_when_the_paths_cannot_be_re_rooted() {
        let d = tempfile::tempdir().unwrap();
        let (cur, target) = (d.path().join("cur"), d.path().join("to"));
        data_with_site(&cur);
        let before = std::fs::read_to_string(cur.join("config.toml")).unwrap();
        std::fs::create_dir_all(cur.join("sites-ignored.json")).unwrap();
        let rename = |a: &Path, b: &Path| std::fs::rename(a, b);
        let points = std::cell::RefCell::new(vec![]);
        let point = |t: Option<&Path>| {
            points.borrow_mut().push(t.map(Path::to_path_buf));
            Ok(())
        };
        let err = move_data_with(&cur, &target, &|_| {}, &rename, &point).unwrap_err();
        // pointer set right after the rename, then put back by the undo
        assert_eq!(*points.borrow(), vec![Some(target.clone()), None]);
        // named in the old folder, where it is again after the undo
        assert!(err.contains(&cur.join("sites-ignored.json").to_string_lossy().into_owned()) && err.contains("Nothing was changed"), "{err}");
        assert!(!target.exists() && cur.join("projects/shop-v2/index.php").is_file());
        assert_eq!(std::fs::read_to_string(cur.join("config.toml")).unwrap(), before);
    }


    #[test]
    fn rename_then_pointer_failure_puts_the_original_paths_back() {
        let d = tempfile::tempdir().unwrap();
        let (cur, target) = (d.path().join("cur"), d.path().join("to"));
        data_with_site(&cur);
        let (sites, cfg) = (std::fs::read_to_string(cur.join("sites.json")).unwrap(), std::fs::read_to_string(cur.join("config.toml")).unwrap());
        let rename = |a: &Path, b: &Path| std::fs::rename(a, b);
        let err = move_data_with(&cur, &target, &|_| {}, &rename, &|_| Err("disk full".into())).unwrap_err();
        assert!(err.contains("Nothing was changed; try again."), "{err}");
        assert!(!target.exists());
        let sites_after: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(cur.join("sites.json")).unwrap()).unwrap();
        assert_eq!(sites_after, serde_json::from_str::<serde_json::Value>(&sites).unwrap());
        assert_eq!(std::fs::read_to_string(cur.join("config.toml")).unwrap(), cfg);
    }


    // second review of #199: a corrupt or empty site file no longer blocks the move (the loader
    // reads it as no sites); the other files are still re-rooted.
    // Unix-shaped paths (forward slashes, unescaped in TOML basic strings); Windows paths are
    // covered by rebase_json_windows_sites_and_tombstones and rebase_str_matches_electron.
    #[cfg(unix)]
    #[test]
    fn corrupt_site_files_are_skipped_not_fatal() {
        let d = tempfile::tempdir().unwrap();
        let (old, new) = (d.path().join("old"), d.path().join("new"));
        std::fs::create_dir_all(&new).unwrap();
        std::fs::write(new.join("sites.json"), "").unwrap();
        std::fs::write(new.join("sites-ignored.json"), "[\"").unwrap();
        std::fs::write(new.join("config.toml"), format!("[general]\nprojects_dir = \"{}/projects\"\n", old.display())).unwrap();
        assert_eq!(rebase_moved_files(&new, &old, false).unwrap(), 1);
        assert_eq!(std::fs::read_to_string(new.join("sites.json")).unwrap(), "", "left as it was");
    }

    #[test]
    fn rename_whose_folder_cannot_go_back_keeps_the_pointer_on_the_data() {
        let d = tempfile::tempdir().unwrap();
        let (cur, target) = (d.path().join("cur"), d.path().join("to"));
        data_with_site(&cur);
        std::fs::create_dir_all(cur.join("sites-ignored.json")).unwrap();
        let forward = std::cell::Cell::new(true);
        let rename = |a: &Path, b: &Path| {
            if forward.replace(false) {
                std::fs::rename(a, b)
            } else {
                Err(std::io::Error::other("EBUSY (test)"))
            }
        };
        let points = std::cell::RefCell::new(vec![]);
        let point = |t: Option<&Path>| {
            points.borrow_mut().push(t.map(Path::to_path_buf));
            Ok(())
        };
        let err = move_data_with(&cur, &target, &|_| {}, &rename, &point).unwrap_err();
        assert!(err.contains("could not be moved back") && err.contains("EnvKit will use"), "{err}");
        assert_eq!(*points.borrow(), vec![Some(target.clone()), None, Some(target.clone())]);
        assert!(target.join("projects/shop-v2/index.php").is_file());
    }

    #[cfg(unix)]
    #[test]
    fn removal_gives_up_after_the_failure_cap() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("old");
        let nm = root.join("node_modules");
        std::fs::create_dir_all(&nm).unwrap();
        for i in 0..(MAX_DELETE_FAILURES + 50) {
            std::fs::write(nm.join(format!("f{i}")), "1").unwrap();
        }
        std::fs::set_permissions(&nm, std::fs::Permissions::from_mode(0o555)).unwrap();
        let left = remove_tree_best_effort(&root, &|_| false);
        std::fs::set_permissions(&nm, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(left.len(), MAX_DELETE_FAILURES);
    }


    // final review of #199: a pointer that can't be put back must not be left on a folder the
    // undo renames away.
    #[cfg(windows)]
    #[test]
    fn a_folder_with_letters_the_code_page_lacks_is_refused() {
        let (arabic, french) = (Path::new("D:\\Data نقل"), Path::new("D:\\Données"));
        assert_eq!((outside_code_page(arabic, 1252), outside_code_page(arabic, 1256), outside_code_page(arabic, 65001)), (Some('ن'), None, None));
        assert_eq!((outside_code_page(french, 1252), outside_code_page(french, 1251)), (None, Some('é')));
        assert_eq!(outside_code_page(Path::new("D:\\Dātā"), 1252), Some('ā'), "a letter that only looks alike is another folder");
        assert_eq!(outside_code_page(Path::new("D:\\My EnvKit"), 1252), None);
        let e = check_letters(arabic, 1252).unwrap_err();
        assert!(e.contains("Data نقل") && e.contains("the letter \"ن\"") && e.contains("such as C:\\EnvKit"), "{e}");
        // No code page but UTF-8 has them all.
        let d = tempfile::tempdir().unwrap();
        let all = d.path().join("نقل Ж 漢");
        assert_eq!(check_relocate(d.path().join("cur").as_path(), &all).is_err(), outside_code_page(&all, CODE_PAGE).is_some());
        // A folder EnvKit already lives in is still taken.
        std::fs::create_dir_all(&all).unwrap();
        std::fs::write(all.join("config.toml"), "").unwrap();
        assert_eq!(check_existing(d.path(), &all).unwrap(), None);
    }

    #[cfg(windows)]
    #[test]
    fn a_copy_that_fails_names_the_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = tempfile::tempdir().unwrap();
        let (cur, target) = (d.path().join("cur"), d.path().join("to"));
        data_with_site(&cur);
        let held = cur.join("projects").join("held.sqlite");
        std::fs::write(&held, "x").unwrap();
        let _open = std::fs::OpenOptions::new().read(true).share_mode(0).open(&held).unwrap();
        let other_volume = |_: &Path, _: &Path| Err(std::io::Error::from_raw_os_error(17));
        let err = move_data_with(&cur, &target, &|_| {}, &other_volume, &|_| Ok(())).unwrap_err();
        assert!(err.contains(&*held.to_string_lossy()) && err.contains("locked by another program") && err.contains("Nothing was moved"), "{err}");
        assert!(held.exists() && !target.exists());
    }

    #[test]
    fn rename_keeps_the_move_when_the_pointer_cannot_be_restored() {
        let d = tempfile::tempdir().unwrap();
        let (cur, target) = (d.path().join("cur"), d.path().join("to"));
        data_with_site(&cur);
        std::fs::create_dir_all(cur.join("sites-ignored.json")).unwrap();
        let rename = |a: &Path, b: &Path| std::fs::rename(a, b);
        let point = |t: Option<&Path>| if t.is_some() { Ok(()) } else { Err("EPERM (test)".to_string()) };
        let err = move_data_with(&cur, &target, &|_| {}, &rename, &point).unwrap_err();
        assert!(err.contains("could not be restored") && err.contains("EnvKit will use it after the restart"), "{err}");
        assert!(!cur.exists() && target.join("projects/shop-v2/index.php").is_file(), "the data stays where the pointer is");
    }

    // A sites.json saved with a UTF-8 BOM (PowerShell, some editors) loads fine (config.rs
    // strips it), so the re-root must read it too, or a cross-drive move deletes the folder
    // its roots still name.
    // Unix-shaped paths (forward slashes, unescaped in TOML basic strings); Windows paths are
    // covered by rebase_json_windows_sites_and_tombstones and rebase_str_matches_electron.
    #[cfg(unix)]
    #[test]
    fn rebase_reads_files_with_a_bom() {
        let d = tempfile::tempdir().unwrap();
        let (old, new) = (d.path().join("old"), d.path().join("new"));
        std::fs::create_dir_all(new.join("services")).unwrap();
        let o = old.to_string_lossy().into_owned();
        let bom = '\u{feff}';
        std::fs::write(new.join("sites.json"), format!("{bom}{}", serde_json::json!([{ "name": "a", "root": format!("{o}/projects/a") }]))).unwrap();
        std::fs::write(new.join("sites-ignored.json"), format!("{bom}{}", serde_json::json!([format!("{o}/projects/b")]))).unwrap();
        std::fs::write(new.join("services/manifest.json"), format!("{bom}{}", serde_json::json!({ "php": { "path": format!("{o}/services/php") } }))).unwrap();
        std::fs::write(new.join("config.toml"), format!("{bom}[general]\nprojects_dir = \"{o}/projects\"\n")).unwrap();
        assert_eq!(rebase_moved_files(&new, &old, false).unwrap(), 4);
        let n = new.to_string_lossy().into_owned();
        let sites: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(new.join("sites.json")).unwrap()).unwrap();
        assert_eq!(sites[0]["root"], format!("{n}/projects/a"));
        assert!(std::fs::read_to_string(new.join("config.toml")).unwrap().contains(&format!("{n}/projects")));
    }

}
