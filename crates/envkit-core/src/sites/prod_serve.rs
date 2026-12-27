//! Production serving for Node sites (Electron's prod-serve.ts and build-manager.ts): static
//! frameworks (Vite, Angular, a Next.js static export, a Node site with an output folder) are
//! served by nginx from their build folder; server frameworks (Next.js, Nuxt, Express) run a
//! production server that nginx proxies with a cache.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::settings::config::Site;

/// The site's mode: its own, else the global default. Only Node sites have a production mode.
pub fn mode(site: &Site, default: Option<&str>) -> &'static str {
    // A Laravel for Rust/Go app's production build is its own (Site → Laravel (Rust/Go) → Build release).
    let f = site.framework();
    if !crate::sites::framework::NODE_FRAMEWORKS.contains(&f.as_str()) || f == "laravel-rust" || f == "laravel-go" {
        return "dev";
    }
    // The global default is about Node sites' production servers: a Hyde site shows its live
    // preview until the built site is chosen for it (which builds it first).
    let default = default.filter(|_| f != "hyde");
    match site.serve_mode.as_deref().or(default) {
        Some("prod") => "prod",
        _ => "dev",
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// nginx serves this folder (the most likely one when nothing is built yet).
    Static(Option<PathBuf>),
    /// A production server runs and nginx proxies it.
    Server,
}

pub fn build_failed(site: &str, code: &str, log: &Path) -> String {
    format!("Build failed for \"{site}\" (exit {code}). The build log says why: {}", log.display())
}

fn has_index(dir: &Path) -> bool {
    dir.join("index.html").is_file()
}

/// The static build folder: the site's own `output_dir`, then the framework's convention,
/// then a scan of `dist/` (Angular's `dist/<project>/browser`). None only without a candidate.
pub fn output_dir(site: &Site) -> Option<PathBuf> {
    let root = &site.root;
    let mut candidates: Vec<PathBuf> = vec![];
    if let Some(o) = site.output_dir.as_deref().map(str::trim).filter(|o| !o.is_empty()) {
        let p = Path::new(o);
        candidates.push(if p.is_absolute() { p.to_path_buf() } else { root.join(p) });
    }
    match site.framework().as_str() {
        "vite" | "angular" => candidates.push(root.join("dist")),
        "nextjs" => candidates.push(root.join("out")),
        "hyde" => candidates.push(root.join(crate::sites::hyde::OUTPUT_DIR)),
        _ => candidates.extend([root.join("build"), root.join("dist")]),
    }
    let probe = |dir: &Path| -> Option<PathBuf> {
        if has_index(dir) {
            return Some(dir.to_path_buf());
        }
        let browser = dir.join("browser");
        has_index(&browser).then_some(browser)
    };
    if let Some(hit) = candidates.iter().find_map(|c| probe(c)) {
        return Some(hit);
    }
    if let Ok(entries) = std::fs::read_dir(root.join("dist")) {
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        if let Some(hit) = dirs.iter().find_map(|d| probe(d)) {
            return Some(hit);
        }
    }
    candidates.into_iter().next()
}

/// `output: 'export'` in a Next.js config: a static `out/`, no server.
fn next_static_export(root: &Path) -> bool {
    ["next.config.js", "next.config.mjs", "next.config.ts"].iter().any(|n| {
        std::fs::read_to_string(root.join(n)).is_ok_and(|t| {
            t.split("output").skip(1).any(|rest| {
                let rest = rest.trim_start();
                rest.strip_prefix(':').map(str::trim_start).is_some_and(|v| v.starts_with("'export'") || v.starts_with("\"export\""))
            })
        })
    })
}

/// How the site is served in production (resolveProdServe).
pub fn kind(site: &Site) -> Kind {
    let has_override = site.output_dir.as_deref().is_some_and(|o| !o.trim().is_empty());
    match site.framework().as_str() {
        "vite" | "angular" | "hyde" => Kind::Static(output_dir(site)),
        "nextjs" if next_static_export(&site.root) => Kind::Static(output_dir(site)),
        "nextjs" | "nuxtjs" => Kind::Server,
        _ if has_override => Kind::Static(output_dir(site)),
        _ => Kind::Server,
    }
}

pub fn build_script(site: &Site) -> String {
    site.build_script.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("build").to_string()
}

fn start_script(site: &Site) -> String {
    site.start_script.as_deref().map(str::trim).filter(|s| !s.is_empty()).unwrap_or("start").to_string()
}

pub fn has_script(root: &Path, script: &str) -> bool {
    crate::sites::site_scripts::read_package_scripts(root).scripts.iter().any(|(k, _)| k == script)
}

/// The production server's port: its own `prod_port`, else the dev server's.
pub fn server_port(site: &Site) -> Option<u16> {
    site.prod_port.or(site.proxy_port)
}

/// The production server's command line (buildProdServerSpawn): `next start` from the
/// project's own Next.js, Nuxt's built `.output/server/index.mjs`, else the start script.
pub fn server_command(site: &Site, port: u16, node_dir: Option<&Path>) -> Result<String, String> {
    let next = site.root.join("node_modules").join("next").join("dist").join("bin").join("next");
    let nuxt = site.root.join(".output").join("server").join("index.mjs");
    let q = |p: &Path| format!("\"{}\"", p.display());
    match site.framework().as_str() {
        "nextjs" if next.is_file() => return Ok(format!("node {} start -H 127.0.0.1 -p {port}", q(&next))),
        "nuxtjs" if nuxt.is_file() => return Ok(format!("node {}", q(&nuxt))),
        _ => {}
    }
    let script = start_script(site);
    if !has_script(&site.root, &script) {
        return Err(format!(
            "Dev server ({}): package.json has no \"{script}\" script, which production mode runs. Add one, set the script in Site → Configuration → Serving → Advanced, or switch the site to Development there.",
            site.name
        ));
    }
    let tool = crate::sites::site_scripts::resolve_script_tool(&site.root, node_dir);
    Ok(crate::sites::site_scripts::render_script_command(&tool, Some(&script), cfg!(windows)))
}

/// The environment a production server and a build run with.
pub fn server_env(port: Option<u16>) -> Vec<(String, String)> {
    let mut env = vec![("NODE_ENV".to_string(), "production".to_string()), ("BROWSER".into(), "none".into()), ("FORCE_COLOR".into(), "0".into())];
    if let Some(p) = port {
        for k in ["PORT", "NITRO_PORT"] {
            env.push((k.into(), p.to_string()));
        }
        for k in ["HOST", "HOSTNAME", "NITRO_HOST"] {
            env.push((k.into(), "127.0.0.1".into()));
        }
    }
    env
}

/// Filesystem- and zone-safe key from a site name.
pub fn cache_key(name: &str) -> String {
    let k: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    if k.is_empty() { "site".into() } else { k }
}

pub fn cache_zone(name: &str) -> String {
    format!("envkit_{}", cache_key(name))
}

/// One site's build state, as the Site page shows it.
pub fn status(state: &str, message: Option<&str>) -> Value {
    let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut v = json!({ "state": state, "at": at });
    if let Some(m) = message {
        v["message"] = json!(m);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn site(root: &Path, framework: &str) -> Site {
        Site { name: "app".into(), root: root.to_path_buf(), framework: Some(framework.into()), command: Some("npm run dev".into()), proxy_port: Some(5173), ..Default::default() }
    }

    #[test]
    fn modes_kinds_and_folders() {
        let d = tempfile::tempdir().unwrap();
        let mut s = site(d.path(), "vite");
        assert_eq!((mode(&s, None), mode(&s, Some("prod"))), ("dev", "prod"));
        s.serve_mode = Some("dev".into());
        assert_eq!(mode(&s, Some("prod")), "dev", "the site's own choice wins");
        let php = Site { name: "p".into(), root: d.path().into(), framework: Some("laravel".into()), serve_mode: Some("prod".into()), ..Default::default() };
        assert_eq!(mode(&php, Some("prod")), "dev", "only Node sites have a production mode");

        assert_eq!(kind(&s), Kind::Static(Some(d.path().join("dist"))), "nothing built: the likely folder");
        std::fs::create_dir_all(d.path().join("dist/app/browser")).unwrap();
        std::fs::write(d.path().join("dist/app/browser/index.html"), "x").unwrap();
        assert_eq!(output_dir(&s), Some(d.path().join("dist/app/browser")), "Angular's nested output");
        s.output_dir = Some("public_build".into());
        std::fs::create_dir_all(d.path().join("public_build")).unwrap();
        std::fs::write(d.path().join("public_build/index.html"), "x").unwrap();
        assert_eq!(output_dir(&s), Some(d.path().join("public_build")));

        let mut n = site(d.path(), "nextjs");
        assert_eq!(kind(&n), Kind::Server);
        std::fs::write(d.path().join("next.config.mjs"), "export default { output: 'export' }").unwrap();
        assert!(matches!(kind(&n), Kind::Static(_)));
        n.framework = Some("node".into());
        n.output_dir = None;
        assert_eq!(kind(&n), Kind::Server, "a Node site without an output folder runs a server");
        n.output_dir = Some("build".into());
        assert!(matches!(kind(&n), Kind::Static(_)));
        assert_eq!((cache_key("my-site.v2"), cache_zone("")), ("my_site_v2".to_string(), "envkit_site".to_string()));
    }

    /// A static build that was never made has a folder all the same, and it is not the project's own:
    /// `Static(None)`, for which a web server would fall back to the document root, never happens.
    #[test]
    fn a_static_build_always_has_a_folder_of_its_own() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("next.config.mjs"), "export default { output: 'export' }").unwrap();
        for f in crate::sites::framework::NODE_FRAMEWORKS {
            for out in [None, Some("  ".to_string())] {
                let mut s = site(d.path(), f);
                s.output_dir = out;
                match kind(&s) {
                    Kind::Static(dir) => assert!(dir.is_some_and(|x| x != d.path() && x.starts_with(d.path())), "{f}"),
                    Kind::Server => {}
                }
            }
        }
    }

    #[test]
    fn server_commands() {
        let d = tempfile::tempdir().unwrap();
        let mut s = site(d.path(), "node");
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"dev":"node index.js"}}"#).unwrap();
        assert!(server_command(&s, 4000, None).unwrap_err().contains("package.json has no \"start\" script"));
        std::fs::write(d.path().join("package.json"), r#"{"scripts":{"start":"node index.js","serve":"x"}}"#).unwrap();
        assert!(server_command(&s, 4000, None).unwrap().ends_with("npm run start"));
        s.start_script = Some("serve".into());
        assert!(server_command(&s, 4000, None).unwrap().ends_with("npm run serve"));
        s.framework = Some("nextjs".into());
        let next = d.path().join("node_modules/next/dist/bin");
        std::fs::create_dir_all(&next).unwrap();
        std::fs::write(next.join("next"), "").unwrap();
        assert!(server_command(&s, 4000, None).unwrap().ends_with("start -H 127.0.0.1 -p 4000"));
        assert_eq!((server_port(&s), build_script(&s)), (Some(5173), "build".to_string()));
    }
}
