//! Git worktrees as sites (Electron's shared/worktree.ts, the worktree half of git-ops.ts and
//! worktree-database.ts): a branch checked out in `<site>/.worktrees/<slug>`, served at
//! `<slug>.<site host>`, with the parent's database, a copy of it, or a new empty one.

use std::path::{Path, PathBuf};

use regex::Regex;

pub const DIR: &str = ".worktrees";
pub const DB_MODES: &[&str] = &["shared", "clone", "empty"];

/// worktreeSlug: `feature/Login_v2` → `feature-login-v2`, capped at 40 so the host stays valid.
pub fn slug(branch: &str) -> Result<String, String> {
    let lower = branch.to_lowercase();
    let mut s = String::new();
    let mut dash = false;
    for c in lower.chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            s.push(c);
            dash = false;
        } else if !dash {
            s.push('-');
            dash = true;
        }
    }
    let s: String = s.trim_matches('-').chars().take(40).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() {
        return Err(format!("Can't make a site name from branch \"{branch}\""));
    }
    Ok(s)
}

pub struct Plan {
    pub slug: String,
    pub dir: PathBuf,
    pub site_name: String,
    pub hostname: String,
}

/// worktreePlan: the folder, the site name and the hostname (a subdomain of the parent).
pub fn plan(parent_name: &str, parent_root: &Path, parent_host: &str, branch: &str) -> Result<Plan, String> {
    let slug = slug(branch)?;
    Ok(Plan { dir: parent_root.join(DIR).join(&slug), site_name: format!("{parent_name}-{slug}"), hostname: format!("{slug}.{parent_host}"), slug })
}

/// The parent repo of a site living in `<parent>/.worktrees/<slug>`.
pub fn parent_root(site_root: &Path) -> Option<PathBuf> {
    let dir = site_root.parent()?;
    (dir.file_name()? == DIR).then(|| dir.parent().map(Path::to_path_buf)).flatten()
}

/// A folder that holds one folder per disk, which stays when a disk is taken out.
fn holds_disks(p: &Path) -> bool {
    let Some(p) = p.to_str() else { return false };
    let parts: Vec<&str> = p.split('/').collect();
    matches!(parts[..], ["", "Volumes" | "mnt" | "media"] | ["", "run", "media"] | ["", "media", _] | ["", "run", "media", _])
}

/// The path is gone, not just out of reach: something above it still exists and is a folder. On
/// an unplugged drive nothing above it exists, a link to one leads nowhere, and on macOS and Linux
/// the disk's own folder is missing in `/Volumes`, `/media/<user>` or `/mnt`.
fn is_gone(path: &Path) -> bool {
    let missing = |p: &Path| std::fs::symlink_metadata(p).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    let away = |p: &Path| p.parent().is_some_and(holds_disks);
    missing(path) && !path.ancestors().take_while(|p| missing(p)).any(away) && path.ancestors().find(|p| !missing(p)).is_some_and(Path::is_dir)
}

/// The path with its links resolved as far as it exists, as git keeps it. On Windows in one letter
/// case and with one kind of slash: only for comparing.
fn real_key(path: &Path) -> String {
    let real = path.ancestors().find_map(|a| Some(std::fs::canonicalize(a).ok()?.join(path.strip_prefix(a).ok()?)));
    let key = real.as_deref().unwrap_or(path).to_string_lossy().into_owned();
    let key = if cfg!(windows) { key.replace('/', "\\").to_lowercase() } else { key };
    key.trim_end_matches(['/', '\\']).to_string()
}

/// The folder an entry in git's `worktrees` folder is for. Its `gitdir` names the `.git` file in
/// there, relative to the entry with git's `worktree.useRelativePaths`.
fn entry_folder(entry: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(entry.join("gitdir")).ok()?;
    let dot_git = entry.join(text.trim_end_matches(['\r', '\n']));
    (dot_git.file_name()? == ".git").then(|| dot_git.parent().map(Path::to_path_buf)).flatten()
}

/// Takes the one entry of `dir` out of the repository's list of worktrees, and only when the
/// worktree is gone: `dir` doesn't exist, or it was emptied (no `.git` in it) and is still open in
/// a program. Deletes nothing but that entry in git's own folder, so a worktree that is made again
/// at this moment keeps its files; `git worktree remove` deletes the folder when it finds one.
/// Never `git worktree prune`: that takes out every worktree whose folder is missing right now, so
/// a branch on an unplugged drive or a network share lost its registration for good. A locked
/// entry stays. Blocking.
pub fn forget(git: &Path, root: &Path, dir: &Path) -> Result<(), String> {
    let gone = || is_gone(&dir.join(".git"));
    if !gone() {
        return Ok(());
    }
    let (ok, out) = crate::sites::git::run(git, root, &["rev-parse", "--git-common-dir"]);
    if !ok {
        return Err(out);
    }
    let list = root.join(out.trim_end_matches(['\r', '\n'])).join("worktrees");
    let Ok(entries) = std::fs::read_dir(&list) else { return Ok(()) };
    let (name, key) = (dir.file_name().map(|n| n.to_ascii_lowercase()), real_key(dir));
    // The last name first: the other folders may be on a network drive that takes long to answer.
    let ours = |e: &Path| entry_folder(e).is_some_and(|f| f.file_name().map(|n| n.to_ascii_lowercase()) == name && real_key(&f) == key);
    let Some(entry) = entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).find(|e| ours(e)) else { return Ok(()) };
    let locked = || entry.join("locked").exists();
    if locked() {
        return Err(format!("{} is locked in git.", dir.display()));
    }
    // git doesn't see an entry without its `gitdir`. Looked at once more after that step: a git of
    // the user's own may have put another worktree in this entry since it was read.
    let (gitdir, aside) = (entry.join("gitdir"), entry.join("gitdir.envkit"));
    let failed = |e: std::io::Error| format!("{}: {e}", entry.display());
    std::fs::rename(&gitdir, &aside).map_err(failed)?;
    if locked() || !gone() {
        return std::fs::rename(&aside, &gitdir).map_err(failed);
    }
    // What a program holds of it is no worktree any more, and git clears it away itself.
    let _ = std::fs::remove_dir_all(&entry);
    let _ = std::fs::remove_dir(&list);
    Ok(())
}

/// git's refusal to check out a branch that a missing worktree still has, with what to do about
/// it (EnvKit doesn't know whether that folder was deleted or its drive is away). Only the folder
/// in that one sentence of git's counts; in another language git's own message is all there is.
pub fn explain_add_error(out: &str) -> String {
    let held = Regex::new(r"(?m)(?:already used by worktree|already checked out) at '(.+)'\s*$").ok().and_then(|re| Some(re.captures(out)?.get(1)?.as_str()));
    match held.map(Path::new).filter(|p| p.is_absolute() && !p.exists()) {
        Some(p) => format!("{}\nThe folder {1} is missing. If you deleted it, run: git worktree remove \"{1}\"", out.trim_end(), p.display()),
        None => out.to_string(),
    }
}

/// Git for Windows refuses a path over 260 characters until `core.longpaths` is on, and says so
/// between dozens of progress lines. The file it names and the setting that allows it; None for
/// any other failure (a hook's own "Filename too long" too). EnvKit doesn't set it: it is the user's repository, and a checkout made with
/// the setting only on EnvKit's own command line shows those files as deleted in the user's git.
/// (macOS and Linux word theirs "File name too long", and no setting helps there.)
pub fn explain_long_path(out: &str) -> Option<String> {
    let refused = Regex::new(r"^(?:error: unable to create file (.+)|fatal: cannot create directory at '(.+)'): Filename too long\s*$").ok()?;
    let file = out.split(['\r', '\n']).find_map(|l| refused.captures(l).and_then(|c| c.get(1).or(c.get(2))))?.as_str();
    Some(format!("Git could not check out this branch: with the worktree's folder in front, a path in it is longer than Git for Windows allows by default: {file}\nTo allow long paths in this repository, run this in the site's folder, then try again: git config core.longpaths true"))
}

fn line_re(key: &str) -> Option<Regex> {
    Regex::new(&format!(r"(?m)^([ \t]*{key}[ \t]*=)[^\r\n]*")).ok()
}

/// rewriteWorktreeEnv: APP_URL points at the worktree; SESSION_DOMAIN and ASSET_URL naming the
/// parent host are cleared. Line endings are kept.
pub fn rewrite_env(content: &str, url: &str) -> String {
    let mut next = content.to_string();
    if let Some(re) = line_re("APP_URL") {
        next = re.replacen(&next, 1, format!("${{1}}{url}").as_str()).into_owned();
    }
    for re in ["SESSION_DOMAIN", "ASSET_URL"].into_iter().filter_map(line_re) {
        next = re.replacen(&next, 1, "${1}").into_owned();
    }
    next
}

/// When a prefix is written that the .env doesn't have yet.
enum Add {
    Laravel,
    Horizon,
    /// Only a key that is there is changed.
    Never,
}

/// The .env keys that keep a branch's Redis and cache keys apart from its parent's: the key, what
/// follows [`env_prefix`], and when it is added.
const PREFIX_KEYS: &[(&str, &str, Add)] = &[
    ("REDIS_PREFIX", "_", Add::Laravel),
    ("CACHE_PREFIX", "_cache_", Add::Laravel),
    ("HORIZON_PREFIX", "_horizon:", Add::Horizon),
    ("WP_REDIS_PREFIX", "_", Add::Never),
    ("WP_CACHE_KEY_SALT", "_", Add::Never),
];
const PREFIX_NOTE: &str = "# EnvKit: keeps this branch's Redis keys apart";

/// `shop-feature-login` → `shop_feature_login_3f2a9c01`: the hash keeps names apart that differ
/// only in symbols or after 40 characters.
pub fn env_prefix(site_name: &str) -> String {
    let ident: String = lower_ident(site_name).chars().take(40).collect();
    let hash: String = sha1(site_name.as_bytes()).iter().take(4).map(|b| format!("{b:02x}")).collect();
    match ident.trim_end_matches('_') {
        "" => format!("site_{hash}"),
        i => format!("{i}_{hash}"),
    }
}

/// Laravel names its Redis and cache keys after APP_NAME, which a branch has in common with its
/// parent, so each read the other's cache and took jobs off its queue. Lines are changed in place,
/// new ones go to the end; line endings are kept.
pub fn rewrite_env_prefixes(content: &str, framework: &str, horizon: bool, site_name: &str) -> String {
    let (p, laravel) = (env_prefix(site_name), framework == "laravel");
    let mut next = content.to_string();
    let mut missing = vec![];
    for (key, suffix, add) in PREFIX_KEYS {
        let Some(re) = line_re(key) else { continue };
        if re.is_match(&next) {
            next = re.replace_all(&next, format!("${{1}}{p}{suffix}").as_str()).into_owned();
        } else if match add {
            Add::Laravel => laravel,
            Add::Horizon => laravel && horizon,
            Add::Never => false,
        } {
            missing.push(format!("{key}={p}{suffix}"));
        }
    }
    if missing.is_empty() {
        return next;
    }
    let nl = if content.contains("\r\n") { "\r\n" } else { "\n" };
    if !next.is_empty() && !next.ends_with('\n') {
        next.push_str(nl);
    }
    if !next.contains(PREFIX_NOTE) {
        if !next.is_empty() {
            next.push_str(nl);
        }
        next.push_str(PREFIX_NOTE);
        next.push_str(nl);
    }
    for line in missing {
        next.push_str(&line);
        next.push_str(nl);
    }
    next
}

/// A branch keeps its cache, queue or sessions under the same Redis keys as its parent (a committed
/// .env, or a copy an older EnvKit made): the same server, database and prefix, as Laravel's own
/// config reads them. False when that isn't certain, so also without the parent's .env.
pub fn shares_redis(env_text: &str, parent_env: Option<&str>) -> bool {
    let Some(parent) = parent_env.map(crate::sites::doctor::env_values) else { return false };
    let env = crate::sites::doctor::env_values(env_text);
    let redis = |keys: &[&str]| [&env, &parent].iter().all(|e| keys.iter().any(|k| e.get(*k).is_some_and(|v| v.eq_ignore_ascii_case("redis"))));
    let same = |key: &str, default: &str| [&env, &parent].map(|e| e.get(key).map_or(default, String::as_str).to_lowercase()).windows(2).all(|v| v[0] == v[1]);
    // Not set, a prefix is made from APP_NAME; set and empty, there is none.
    let prefix = |key: &str| if env.contains_key(key) || parent.contains_key(key) { env.get(key) == parent.get(key) } else { same("APP_NAME", "laravel") };
    let main = same("REDIS_DB", "0");
    let queue = redis(&["QUEUE_CONNECTION"]) && main && same("REDIS_QUEUE", "default");
    let session = redis(&["SESSION_DRIVER"]) && main && prefix("CACHE_PREFIX");
    let cache = redis(&["CACHE_STORE", "CACHE_DRIVER"]) && same("REDIS_CACHE_DB", "1") && prefix("CACHE_PREFIX");
    (queue || session || cache) && prefix("REDIS_PREFIX") && same("REDIS_URL", "") && same("REDIS_HOST", "127.0.0.1") && same("REDIS_PORT", "6379")
}

/// `laravel/horizon` in the composer.json of `dir`.
fn has_horizon(dir: &Path) -> bool {
    let composer = std::fs::read_to_string(dir.join("composer.json")).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(t.trim_start_matches('\u{feff}')).ok()).unwrap_or_default();
    ["require", "require-dev"].iter().any(|k| composer[k].get("laravel/horizon").is_some())
}

/// seedWorktreeEnv: the parent's .env, adjusted, when the worktree has none. True when written.
/// A .env the branch brought itself is never changed.
pub fn seed_env(parent_root: &Path, dir: &Path, url: &str, framework: &str, site_name: &str) -> Result<bool, String> {
    let (src, dest) = (parent_root.join(".env"), dir.join(".env"));
    if !src.is_file() || dest.exists() {
        return Ok(false);
    }
    let text = std::fs::read_to_string(&src).map_err(|e| format!("{}: {e}", src.display()))?;
    std::fs::write(&dest, rewrite_env_prefixes(&rewrite_env(&text, url), framework, has_horizon(dir), site_name)).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(true)
}

/// rewriteEnvDatabase: every `<key>=` line names the new database (the last one wins).
pub fn rewrite_env_database(content: &str, key: &str, name: &str) -> Result<String, String> {
    let re = line_re(key).ok_or_else(|| format!("bad .env key {key}"))?;
    if !re.is_match(content) {
        return Err(format!("The copied .env has no {key} line to point at the new database."));
    }
    Ok(re.replace_all(content, format!("${{1}}{name}").as_str()).into_owned())
}

fn lower_ident(raw: &str) -> String {
    let mut s = String::new();
    for c in raw.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            s.push(c);
        } else if !s.ends_with('_') {
            s.push('_');
        }
    }
    s.trim_matches('_').to_string()
}

/// worktreeDatabaseName: `<parentDb>_<branch>` in lowercase `[a-z0-9_]`; over the engine's
/// limit (MySQL 64, PostgreSQL 63) the head is cut and an 8-char sha1 keeps names apart.
pub fn database_name(engine: &str, parent_db: &str, branch_slug: &str) -> Result<String, String> {
    let parent = Some(lower_ident(parent_db)).filter(|p| !p.is_empty()).unwrap_or_else(|| "db".into());
    let branch = lower_ident(branch_slug);
    if branch.is_empty() {
        return Err(format!("Can't make a database name from branch \"{branch_slug}\"."));
    }
    let full = format!("{parent}_{branch}");
    let max = if engine == "postgres" { 63 } else { 64 };
    if full.len() <= max {
        return Ok(full);
    }
    let hash: String = sha1(full.as_bytes()).iter().map(|b| format!("{b:02x}")).collect::<String>()[..8].to_string();
    let head = full[..max - hash.len() - 1].trim_end_matches('_');
    Ok(format!("{head}_{hash}"))
}

/// SHA-1 (FIPS 180-4), for the 8-character suffix Electron's createHash('sha1') gives.
fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x6745_2301, 0xEFCD_AB89, 0x98BA_DCFE, 0x1032_5476, 0xC3D2_E1F0];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_be_bytes());
    for chunk in msg.chunks(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | (!b & d), 0x5A82_7999),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDC),
                _ => (b ^ c ^ d, 0xCA62_C1D6),
            };
            let t = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = t;
        }
        for (x, y) in h.iter_mut().zip([a, b, c, d, e]) {
            *x = x.wrapping_add(y);
        }
    }
    let mut out = [0u8; 20];
    for (i, x) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&x.to_be_bytes());
    }
    out
}

/// The parent's database as its .env names it (parentDatabaseFromEnv).
#[derive(Debug, PartialEq)]
pub struct ParentDb {
    pub engine: &'static str,
    pub name: String,
    pub key: &'static str,
    pub port: Option<u16>,
    pub host: String,
}

/// The site's .env, None when there is none. One that is there and can't be read is its own error.
pub fn read_env(root: &Path) -> Result<Option<String>, String> {
    match std::fs::read_to_string(root.join(".env")) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("The site's .env could not be read, so EnvKit can't tell which database it uses: {e}. Check the file's permissions and that it is saved as UTF-8, then try again.")),
    }
}

pub fn parent_database(env_text: Option<&str>) -> Result<ParentDb, String> {
    let Some(text) = env_text else {
        return Err("The site has no .env, so EnvKit can't tell which database it uses. Its own database for a branch needs a .env that names it (Laravel or Bedrock); WordPress with wp-config.php is not supported yet.".into());
    };
    let v = crate::sites::doctor::env_values(text);
    let get = |k: &str| v.get(k).map(|s| s.trim().to_string()).unwrap_or_default();
    for key in ["DB_URL", "DATABASE_URL"] {
        if !get(key).is_empty() {
            return Err(format!("The site's .env sets {key}, which overrides DB_DATABASE — EnvKit can't point a branch at its own database. Share the parent's instead."));
        }
    }
    let port = |s: &str| s.trim().parse::<u16>().ok().filter(|p| *p > 0);
    let conn = get("DB_CONNECTION").to_lowercase();
    if conn.is_empty() && !get("DB_NAME").is_empty() {
        let host = get("DB_HOST");
        let (h, p) = match host.rsplit_once(':').filter(|(_, p)| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            Some((h, p)) => (h.to_string(), port(p)),
            None => (host.clone(), None),
        };
        return Ok(ParentDb { engine: "mysql", name: get("DB_NAME"), key: "DB_NAME", port: p, host: h.to_lowercase() });
    }
    let engine = match conn.as_str() {
        "mysql" | "mariadb" => "mysql",
        "pgsql" | "postgres" | "postgresql" => "postgres",
        "" => return Err("The site's .env names no MySQL/MariaDB or PostgreSQL database (DB_CONNECTION), so there is nothing to copy.".into()),
        other => return Err(format!("The site uses DB_CONNECTION={other}; a branch can get its own database on MySQL/MariaDB or PostgreSQL only.")),
    };
    let name = get("DB_DATABASE");
    if name.is_empty() {
        return Err("The site's .env has no DB_DATABASE, so there is nothing to copy.".into());
    }
    Ok(ParentDb { engine, name, key: "DB_DATABASE", port: port(&get("DB_PORT")), host: get("DB_HOST").to_lowercase() })
}

pub fn is_local_host(host: &str) -> bool {
    matches!(host, "" | "127.0.0.1" | "localhost" | "::1" | "[::1]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_plans_and_env() {
        assert_eq!(slug("feature/Login_v2").unwrap(), "feature-login-v2");
        assert_eq!(slug("///").unwrap_err(), "Can't make a site name from branch \"///\"");
        assert_eq!(slug(&format!("{}-x", "a".repeat(39))).unwrap(), "a".repeat(39));
        let p = plan("shop", Path::new("/s/shop"), "shop.test", "feature/x").unwrap();
        assert_eq!((p.site_name.as_str(), p.hostname.as_str(), p.dir.as_path()), ("shop-feature-x", "feature-x.shop.test", Path::new("/s/shop/.worktrees/feature-x")));
        assert_eq!(parent_root(&p.dir), Some(PathBuf::from("/s/shop")));
        assert_eq!(parent_root(Path::new("/s/shop")), None);
        let env = "APP_URL=https://shop.test\r\nSESSION_DOMAIN=shop.test\r\nASSET_URL=x\r\nDB_DATABASE=shop\r\n";
        assert_eq!(rewrite_env(env, "https://b.shop.test"), "APP_URL=https://b.shop.test\r\nSESSION_DOMAIN=\r\nASSET_URL=\r\nDB_DATABASE=shop\r\n");
        assert_eq!(rewrite_env_database("DB_DATABASE=shop\n# x\nDB_DATABASE = old\n", "DB_DATABASE", "shop_b").unwrap(), "DB_DATABASE=shop_b\n# x\nDB_DATABASE =shop_b\n");
        assert!(rewrite_env_database("X=1", "DB_NAME", "n").is_err());
    }

    #[test]
    fn a_branch_env_gets_its_own_prefixes() {
        let p = env_prefix("shop-feature-login");
        assert!(p.starts_with("shop_feature_login_") && p.len() == "shop_feature_login_".len() + 8, "{p}");
        assert_ne!(env_prefix("a-b"), env_prefix("a.b"), "names that differ only in symbols stay apart");
        let out = rewrite_env_prefixes("APP_NAME=Shop\r\nCACHE_PREFIX=old\r\n", "laravel", false, "shop-feature-login");
        assert_eq!(out, format!("APP_NAME=Shop\r\nCACHE_PREFIX={p}_cache_\r\n\r\n# EnvKit: keeps this branch's Redis keys apart\r\nREDIS_PREFIX={p}_\r\n"));
        assert_eq!(rewrite_env_prefixes(&out, "laravel", false, "shop-feature-login"), out, "a second run changes nothing");
        assert!(rewrite_env_prefixes("A=1", "laravel", true, "x").contains(&format!("HORIZON_PREFIX={}_horizon:\n", env_prefix("x"))));
        assert!(rewrite_env_prefixes("A=1", "laravel", false, "x").starts_with("A=1\n\n# EnvKit"), "a last line without a line end stays its own line");
        assert_eq!(rewrite_env_prefixes("A=1\n", "wordpress", false, "x"), "A=1\n", "other projects: only a key that is there");
        assert_eq!(rewrite_env_prefixes("WP_REDIS_PREFIX='shop'\n", "wordpress", false, "x"), format!("WP_REDIS_PREFIX={}_\n", env_prefix("x")));
    }

    #[test]
    fn only_a_branch_on_its_parents_keys_shares_redis() {
        const CACHE: &str = "APP_NAME=Shop\nCACHE_STORE=redis\n";
        const QUEUE: &str = "APP_NAME=Shop\nQUEUE_CONNECTION=redis\n";
        const SESSION: &str = "APP_NAME=Shop\nSESSION_DRIVER=redis\n";
        for (branch, parent) in [
            (CACHE.to_string(), CACHE.to_string()),
            (QUEUE.into(), "APP_NAME='shop'\nQUEUE_CONNECTION=redis\n".into()),
            (format!("{QUEUE}REDIS_PREFIX=a_\n"), "APP_NAME=Other\nQUEUE_CONNECTION=redis\nREDIS_PREFIX=a_\n".into()),
            // The defaults of Laravel's config, written out in one of the two.
            (format!("{CACHE}REDIS_HOST=127.0.0.1\nREDIS_PORT=6379\nREDIS_CACHE_DB=1\n"), CACHE.into()),
            // A queue has no cache prefix.
            (format!("{QUEUE}CACHE_PREFIX=b\n"), QUEUE.into()),
        ] {
            assert!(shares_redis(&branch, Some(&parent)), "{branch:?} and {parent:?}");
        }
        for (branch, parent) in [
            (CACHE.to_string(), Some(format!("{CACHE}REDIS_PREFIX=shop_\n"))),
            (format!("{CACHE}REDIS_PREFIX=b_\n"), Some(format!("{CACHE}REDIS_PREFIX=shop_\n"))),
            // No prefix at all is not Laravel's default one.
            (format!("{QUEUE}REDIS_PREFIX=\n"), Some(QUEUE.into())),
            ("APP_NAME=ShopV2\nCACHE_STORE=redis\n".into(), Some(CACHE.into())),
            (format!("{CACHE}CACHE_PREFIX=b\n"), Some(CACHE.into())),
            (format!("{SESSION}CACHE_PREFIX=b\n"), Some(SESSION.into())),
            (format!("{QUEUE}REDIS_DB=3\n"), Some(QUEUE.into())),
            (format!("{CACHE}REDIS_CACHE_DB=3\n"), Some(CACHE.into())),
            (format!("{QUEUE}REDIS_HOST=redis.example\n"), Some(QUEUE.into())),
            ("APP_NAME=Shop\nCACHE_STORE=file\n".into(), Some(CACHE.into())),
            (CACHE.into(), Some(QUEUE.into())),
            (CACHE.into(), None),
        ] {
            assert!(!shares_redis(&branch, parent.as_deref()), "{branch:?} and {parent:?}");
        }
    }

    #[test]
    fn seeding_writes_the_prefixes_and_keeps_a_branchs_own_env() {
        let tmp = tempfile::tempdir().unwrap();
        let (parent, dir) = (tmp.path().join("shop"), tmp.path().join("b"));
        std::fs::create_dir_all(&parent).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(parent.join(".env"), "APP_URL=https://shop.test\n").unwrap();
        std::fs::write(dir.join("composer.json"), r#"{"require":{"laravel/horizon":"^5"}}"#).unwrap();
        assert!(seed_env(&parent, &dir, "https://b.shop.test", "laravel", "shop-b").unwrap());
        let env = std::fs::read_to_string(dir.join(".env")).unwrap();
        assert!(env.starts_with("APP_URL=https://b.shop.test\n") && ["REDIS_PREFIX=", "CACHE_PREFIX=", "HORIZON_PREFIX="].iter().all(|k| env.contains(&format!("\n{k}{}", env_prefix("shop-b")))), "{env}");
        assert_eq!(std::fs::read_to_string(parent.join(".env")).unwrap(), "APP_URL=https://shop.test\n");
        std::fs::write(dir.join(".env"), "CACHE_STORE=redis\n").unwrap();
        assert!(!seed_env(&parent, &dir, "https://b.shop.test", "laravel", "shop-b").unwrap());
        assert_eq!(std::fs::read_to_string(dir.join(".env")).unwrap(), "CACHE_STORE=redis\n");
    }

    /// A repository with one commit in `<tmp>/repo`, and the git that made it.
    fn repo(tmp: &Path) -> Option<(PathBuf, PathBuf)> {
        let git = PathBuf::from("git");
        if !crate::test_tools::git() {
            return None;
        }
        let root = tmp.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        sh(&git, &root, &["init", "-q", "-b", "main"]);
        sh(&git, &root, &["-c", "user.name=T", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "first"]);
        Some((git, root))
    }

    fn sh(git: &Path, dir: &Path, args: &[&str]) -> String {
        let (ok, out) = crate::sites::git::run(git, dir, args);
        assert!(ok, "git {args:?}: {out}");
        out
    }

    #[test]
    fn a_worktree_on_an_unplugged_drive_stays_registered() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((git, root)) = repo(tmp.path()) else { return };
        let (a, b) = (root.join(DIR).join("wt-a"), tmp.path().join("drive").join("wt-b"));
        for (dir, branch) in [(&a, "a"), (&b, "b")] {
            sh(&git, &root, &["worktree", "add", "-q", "-b", branch, &dir.to_string_lossy()]);
        }
        std::fs::rename(tmp.path().join("drive"), tmp.path().join("away")).unwrap();
        // The whole `.worktrees` folder deleted by hand, not only the one in it.
        std::fs::remove_dir_all(root.join(DIR)).unwrap();
        forget(&git, &root, &a).unwrap();
        std::fs::rename(tmp.path().join("away"), tmp.path().join("drive")).unwrap();
        sh(&git, &b, &["status"]);
        let list = sh(&git, &root, &["worktree", "list"]);
        assert!(list.contains("wt-b") && !list.contains("wt-a"), "{list}");
        // The branch can be served again at the same place.
        sh(&git, &root, &["worktree", "add", "-q", &a.to_string_lossy(), "a"]);
    }

    #[test]
    fn forget_leaves_an_existing_folder_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((git, root)) = repo(tmp.path()) else { return };
        let dir = root.join(DIR).join("wt-a");
        sh(&git, &root, &["worktree", "add", "-q", "-b", "a", &dir.to_string_lossy()]);
        forget(&git, &root, &dir).unwrap();
        assert!(dir.join(".git").is_file(), "a clean worktree is not deleted either");
        std::fs::write(dir.join("draft.txt"), "not committed").unwrap();
        forget(&git, &root, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("draft.txt")).unwrap(), "not committed");
        assert!(sh(&git, &root, &["worktree", "list"]).contains("wt-a"));
    }

    /// Its files deleted and the folder itself still open in a program: the branch is free at once.
    #[test]
    fn forget_frees_the_branch_of_a_folder_that_was_emptied() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((git, root)) = repo(tmp.path()) else { return };
        let dir = root.join(DIR).join("wt-a");
        sh(&git, &root, &["worktree", "add", "-q", "-b", "a", &dir.to_string_lossy()]);
        std::fs::remove_file(dir.join(".git")).unwrap();
        std::fs::write(dir.join("mine.txt"), "mine").unwrap();
        forget(&git, &root, &dir).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("mine.txt")).unwrap(), "mine");
        sh(&git, &root, &["branch", "-D", "a"]);
        assert!(!root.join(".git").join("worktrees").exists(), "nothing of it is left");
    }

    /// Somebody makes the worktree again while `forget` runs: `git worktree remove` deleted a
    /// clean checkout with the ignored files in it (.env, vendor).
    #[test]
    fn a_worktree_made_while_forget_runs_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((git, root)) = repo(tmp.path()) else { return };
        let dir = root.join(DIR).join("wt-a");
        std::fs::write(root.join(".git").join("info").join("exclude"), ".env\n").unwrap();
        sh(&git, &root, &["worktree", "add", "-q", "-b", "a", &dir.to_string_lossy()]);
        std::fs::remove_dir_all(&dir).unwrap();
        // A git that makes the worktree again before it does what it was asked.
        let slow = tmp.path().join(if cfg!(windows) { "git.cmd" } else { "git.sh" });
        let (r, d) = (root.display(), dir.display());
        let text = if cfg!(windows) {
            format!("@git -C \"{r}\" worktree add -q -f \"{d}\" a\r\n@echo A=1 > \"{d}\\.env\"\r\n@git %*\r\n")
        } else {
            format!("#!/bin/sh\ngit -C '{r}' worktree add -q -f '{d}' a\necho A=1 > '{d}/.env'\nexec git \"$@\"\n")
        };
        #[cfg(windows)]
        std::fs::write(&slow, text).unwrap();
        // Written by a child `sh`, not by this process: on Linux the script fails to start ("Text
        // file busy") when another test thread forked while this process still had it open.
        #[cfg(unix)]
        assert!(std::process::Command::new("/bin/sh").args(["-c", "printf '%s' \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh", &text]).arg(&slow).status().unwrap().success());
        forget(&slow, &root, &dir).unwrap();
        assert!(std::fs::read_to_string(dir.join(".env")).is_ok_and(|t| t.starts_with("A=1")), "the new checkout is still there");
        sh(&git, &dir, &["status"]);
        assert!(sh(&git, &root, &["worktree", "list"]).contains("wt-a"));
    }

    /// The site's folder is a link to the repository, and all of `.worktrees` was deleted.
    #[test]
    fn forget_finds_the_entry_through_a_link() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((git, root)) = repo(tmp.path()) else { return };
        let link = tmp.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&root, &link).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd").args(["/D", "/C", "mklink", "/J"]).arg(&link).arg(&root).output().unwrap().status.success());
        let dir = link.join(DIR).join("wt-a");
        sh(&git, &link, &["branch", "a"]);
        // git writes the folder down as a full path, or relative to its own entry.
        for relative in ["false", "true"] {
            sh(&git, &link, &["config", "worktree.useRelativePaths", relative]);
            sh(&git, &link, &["worktree", "add", "-q", &dir.to_string_lossy(), "a"]);
            std::fs::remove_dir_all(root.join(DIR)).unwrap();
            forget(&git, &link, &dir).unwrap();
            assert!(!sh(&git, &root, &["worktree", "list"]).contains("wt-a"), "{relative}");
        }
    }

    #[test]
    fn forget_leaves_a_locked_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((git, root)) = repo(tmp.path()) else { return };
        let dir = root.join(DIR).join("wt-a");
        sh(&git, &root, &["worktree", "add", "-q", "-b", "a", &dir.to_string_lossy()]);
        sh(&git, &root, &["worktree", "lock", &dir.to_string_lossy()]);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(forget(&git, &root, &dir).is_err());
        assert!(sh(&git, &root, &["worktree", "list"]).contains("wt-a"));
    }

    #[test]
    fn a_missing_disk_in_a_folder_of_disks_is_away() {
        for away in ["/Volumes/envkit-none/work/wt-b", "/mnt/envkit-none/wt-b", "/media/envkit-none/disk/wt-b", "/run/media/envkit-none/disk/wt-b"] {
            assert!(!is_gone(Path::new(away)), "{away}");
        }
    }

    #[test]
    fn a_folder_behind_a_missing_drive_is_not_gone() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(is_gone(&tmp.path().join("no").join("such")));
        assert!(!is_gone(tmp.path()));
        #[cfg(windows)]
        if let Some(free) = ('D'..='Z').rev().map(|l| PathBuf::from(format!("{l}:\\"))).find(|p| !p.exists()) {
            assert!(!is_gone(&free.join("work").join("wt-b")), "{}", free.display());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(tmp.path().join("volume"), tmp.path().join("link")).unwrap();
            assert!(!is_gone(&tmp.path().join("link").join("wt-b")));
        }
    }

    #[test]
    fn a_branch_held_by_a_missing_worktree_says_what_to_do() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((git, root)) = repo(tmp.path()) else { return };
        let old = tmp.path().join("old");
        sh(&git, &root, &["worktree", "add", "-q", "-b", "a", &old.to_string_lossy()]);
        let add = || crate::sites::git::run(&git, &root, &["worktree", "add", &root.join(DIR).join("a").to_string_lossy(), "a"]);
        let (ok, out) = add();
        assert!(!ok);
        assert_eq!(explain_add_error(&out), out, "the folder is there: git's own message is enough");
        std::fs::remove_dir_all(&old).unwrap();
        let (ok, out) = add();
        assert!(!ok);
        let told = explain_add_error(&out);
        let (start, advice) = told.rsplit_once("\nThe folder ").unwrap();
        assert_eq!(start, out.trim_end());
        let p = advice.split_once(" is missing. If you deleted it, run: git worktree remove \"").unwrap();
        assert_eq!(p.1, format!("{}\"", p.0), "{told}");
        // The command it names frees the branch and leaves the rest alone.
        sh(&git, &root, &["worktree", "remove", p.0]);
        assert!(add().0);
    }

    /// Only the folder git names, whole: an apostrophe in it made the piece before it look missing.
    #[test]
    fn a_failed_add_names_no_other_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let there = tmp.path().join("O'Brien").join("f");
        std::fs::create_dir_all(&there).unwrap();
        let prep = "Preparing worktree (checking out 'f')\n";
        let gone = tmp.path().join("O'Neil").join("f");
        for same in [
            format!("{prep}fatal: 'f' is already used by worktree at '{}'", there.display()),
            format!("{prep}fatal: could not create leading directories of '{}': Not a directory", tmp.path().join("h").join(".git").display()),
        ] {
            assert_eq!(explain_add_error(&same), same);
        }
        for words in ["already used by worktree", "already checked out"] {
            let out = explain_add_error(&format!("{prep}fatal: 'f' is {words} at '{}'\n", gone.display()));
            assert!(out.ends_with(&format!("\nThe folder {0} is missing. If you deleted it, run: git worktree remove \"{0}\"", gone.display())), "{out}");
        }
    }

    /// A real message, with the file renamed and most of the progress left out.
    #[test]
    fn a_path_too_long_for_git_names_the_file_and_the_setting() {
        let out = "Preparing worktree (checking out 'fix')\nUpdating files:  15% (2175/13924)\rUpdating files:  89% (12393/13924)\rerror: unable to create file app/tests/Отчёт за год.json: Filename too long\nUpdating files:  90% (12532/13924)\rUpdating files: 100% (13924/13924), done.\nfatal: Could not reset index file to revision 'HEAD'.";
        let told = explain_long_path(out).unwrap();
        assert!(told.contains(": app/tests/Отчёт за год.json\n") && told.ends_with(": git config core.longpaths true"), "{told}");
        assert!(!told.contains("Updating files"), "{told}");
        // git quotes a folder and not a file: an apostrophe at the end of a file is its own.
        for (line, name) in [("error: unable to create file docs/the users'", "docs/the users'"), ("fatal: cannot create directory at 'docs/the users'", "docs/the users")] {
            let told = explain_long_path(&format!("{line}: Filename too long")).unwrap();
            assert!(told.contains(&format!(": {name}\n")), "{told}");
        }
        for channel in ["sites:createWorktree", "create_worktree_site"] {
            assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:{channel}': Error: {told}")), "{channel}");
        }
        for other in ["fatal: 'f' is already used by worktree at 'C:/x'", "error: unable to create file a.txt: Permission denied", "error: unable to create file a.txt: File name too long", "Preparing worktree (new branch 'f')\nhook: Filename too long"] {
            assert_eq!(explain_long_path(other), None);
        }
    }

    /// The same with the real git, and the setting the message names lets the branch in.
    #[cfg(windows)]
    #[test]
    fn a_long_path_is_checked_out_once_the_setting_is_on() {
        let tmp = tempfile::tempdir().unwrap();
        let Some((git, root)) = repo(tmp.path()) else { return };
        sh(&git, &root, &["config", "core.longpaths", "false"]);
        std::fs::write(root.join("a.txt"), "a").unwrap();
        let blob = sh(&git, &root, &["hash-object", "-w", "a.txt"]);
        let long = format!("{}/a.txt", vec!["d".repeat(60); 4].join("/"));
        sh(&git, &root, &["update-index", "--add", "--cacheinfo", &format!("100644,{},{long}", blob.trim())]);
        sh(&git, &root, &["-c", "user.name=T", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", "commit", "-q", "-m", "long"]);
        let dir = root.join(DIR).join("a");
        let add = |new: bool| {
            let dir = dir.to_string_lossy().into_owned();
            let args: &[&str] = if new { &["worktree", "add", "-b", "a", &dir] } else { &["worktree", "add", &dir, "a"] };
            crate::sites::git::run(&git, &root, args)
        };
        let (ok, out) = add(true);
        assert!(!ok);
        assert!(explain_long_path(&out).is_some(), "{out}");
        assert!(!dir.exists(), "a second try finds the folder free");
        sh(&git, &root, &["config", "core.longpaths", "true"]);
        let (ok, out) = add(false);
        assert!(ok, "{out}");
        assert_eq!(sh(&git, &dir, &["status", "--porcelain"]), "");
    }

    #[test]
    fn no_prune_is_left() {
        fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    rust_files(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut files = vec![];
        rust_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
        let call = Regex::new(r#""worktree"[^;]{0,40}"prune""#).unwrap();
        for f in files {
            let text = std::fs::read_to_string(&f).unwrap();
            let code = text.split("#[cfg(test)]\nmod tests").next().unwrap_or_default();
            assert!(!call.is_match(code), "{}: `git worktree prune` forgets branches on drives that are away", f.display());
        }
    }

    #[test]
    fn sha1_vectors() {
        let hex = |d: &[u8]| sha1(d).iter().map(|b| format!("{b:02x}")).collect::<String>();
        assert_eq!(hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(hex(&b"a".repeat(1000)), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
    }

    #[test]
    fn database_names_and_parents() {
        assert_eq!(database_name("mysql", "Shop-Dev", "feature-x").unwrap(), "shop_dev_feature_x");
        // Electron's output for the same input (node's createHash('sha1')).
        assert_eq!(database_name("postgres", &"p".repeat(60), "branch").unwrap(), format!("{}_1ff89ace", "p".repeat(54)));
        assert_eq!(parent_database(Some("DB_CONNECTION=mysql\nDB_DATABASE=shop\nDB_PORT=3307\nDB_HOST=127.0.0.1\n")).unwrap(), ParentDb { engine: "mysql", name: "shop".into(), key: "DB_DATABASE", port: Some(3307), host: "127.0.0.1".into() });
        assert_eq!(parent_database(Some("DB_NAME=wp\nDB_HOST=localhost:3308\n")).unwrap(), ParentDb { engine: "mysql", name: "wp".into(), key: "DB_NAME", port: Some(3308), host: "localhost".into() });
        assert_eq!(parent_database(Some("DB_CONNECTION=pgsql\nDB_DATABASE=a\n")).unwrap().engine, "postgres");
        assert!(parent_database(Some("DB_CONNECTION=sqlite\n")).unwrap_err().contains("DB_CONNECTION=sqlite"));
        assert!(parent_database(Some("DB_CONNECTION=mysql\nDB_URL=mysql://x\nDB_DATABASE=a\n")).unwrap_err().contains("DB_URL"));
        assert!(parent_database(None).unwrap_err().starts_with("The site has no .env"));
    }
}
