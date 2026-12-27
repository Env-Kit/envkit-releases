//! Finding the registered site a command is about (src/engine/site-lookup.ts and
//! `resolveDoctorSite` in src/cli/doctor-command.ts).

use std::path::{Path, PathBuf};

use serde_json::Value;

use super::cmds::resolve_path;

#[derive(Debug, Clone, PartialEq)]
pub struct SiteRef {
    pub name: String,
    pub root: PathBuf,
}

pub fn site_refs(list: &Value) -> Vec<SiteRef> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| Some(SiteRef { name: s["name"].as_str()?.to_string(), root: PathBuf::from(s["root"].as_str()?) }))
        .collect()
}

/// The site whose root is `cwd` or an ancestor of it; the longest root wins. Case-insensitive on Windows.
pub fn find_site_for_path<'a>(sites: &'a [SiteRef], cwd: &Path) -> Option<&'a SiteRef> {
    let key = |p: &Path| if cfg!(windows) { p.to_string_lossy().to_lowercase() } else { p.to_string_lossy().into_owned() };
    let target = key(&resolve_path(Path::new("/"), &cwd.to_string_lossy()));
    let sep = std::path::MAIN_SEPARATOR;
    let mut best: Option<&SiteRef> = None;
    for s in sites {
        let root = resolve_path(Path::new("/"), &s.root.to_string_lossy());
        let root_key = key(&root);
        let inside = target == root_key || target.starts_with(&format!("{}{sep}", root_key.trim_end_matches(sep)));
        if inside && best.is_none_or(|b| root.as_os_str().len() > b.root.as_os_str().len()) {
            best = Some(s);
        }
    }
    best
}

/// A site name, or `.` / a path inside a registered site's folder, to its name. A plain word that
/// isn't a site name is passed through (the doctor reports it as not found); a path inside no
/// site is an error message.
pub fn resolve_doctor_site(arg: Option<&str>, sites: &[SiteRef], cwd: &Path) -> Result<Option<String>, String> {
    let Some(arg) = arg.filter(|a| !a.is_empty()) else { return Ok(None) };
    if sites.iter().any(|s| s.name == arg) {
        return Ok(Some(arg.to_string()));
    }
    let looks_like_path = arg == "." || arg == ".." || arg.contains(['/', '\\']) || resolve_path(cwd, arg).exists();
    if !looks_like_path {
        return Ok(Some(arg.to_string()));
    }
    let target = resolve_path(cwd, arg);
    // Compare real paths too: a shell's cwd is often the resolved one (/private/tmp on macOS,
    // a symlinked projects folder) while the registry keeps the link.
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let site = find_site_for_path(sites, &target).cloned().or_else(|| {
        let real_sites: Vec<SiteRef> = sites.iter().map(|s| SiteRef { name: s.name.clone(), root: real(&s.root) }).collect();
        find_site_for_path(&real_sites, &real(&target)).cloned()
    });
    site.map(|s| Some(s.name)).ok_or_else(|| format!("{} is not inside a registered site folder.", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refs(v: &[(&str, &str)]) -> Vec<SiteRef> {
        v.iter().map(|(n, r)| SiteRef { name: n.to_string(), root: PathBuf::from(r) }).collect()
    }

    #[test]
    fn the_longest_root_wins() {
        let sites = refs(&[("outer", "/srv/outer"), ("inner", "/srv/outer/packages/inner"), ("other", "/srv/other")]);
        let at = |p: &str| find_site_for_path(&sites, Path::new(p)).map(|s| s.name.as_str());
        assert_eq!(at("/srv/outer"), Some("outer"));
        assert_eq!(at("/srv/outer/app/Http"), Some("outer"));
        assert_eq!(at("/srv/outer/packages/inner/src"), Some("inner"));
        assert_eq!(at("/srv/outer2"), None, "a sibling that shares a prefix is not inside");
        assert_eq!(at("/srv"), None);
    }

    #[test]
    fn doctor_site_arguments() {
        let sites = refs(&[("blog", "/srv/blog")]);
        let cwd = Path::new("/srv/blog/app");
        let r = |a: Option<&str>| resolve_doctor_site(a, &sites, cwd);
        assert_eq!(r(None), Ok(None));
        assert_eq!(r(Some("")), Ok(None));
        assert_eq!(r(Some("blog")), Ok(Some("blog".into())));
        assert_eq!(r(Some(".")), Ok(Some("blog".into())));
        assert_eq!(r(Some("..")), Ok(Some("blog".into())));
        assert_eq!(r(Some("nothing")), Ok(Some("nothing".into())), "an unknown word goes to the doctor to report");
        assert_eq!(r(Some("/srv/blog/deep/er")), Ok(Some("blog".into())));
        // A drive-less absolute path resolves against the current drive on Windows; cli_e2e covers real paths there.
        if cfg!(unix) {
            assert_eq!(r(Some("/tmp/elsewhere")), Err("/tmp/elsewhere is not inside a registered site folder.".into()));
            assert_eq!(resolve_doctor_site(Some("."), &sites, Path::new("/home")), Err("/home is not inside a registered site folder.".into()));
        }
    }
}
