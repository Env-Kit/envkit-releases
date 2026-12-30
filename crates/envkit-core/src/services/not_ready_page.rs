//! What the address of a site that has nothing to serve yet shows (envkit-releases#268). A linked
//! Laravel for Rust, Laravel for Go or HydePHP project is a program: until Prepare has built it and
//! its own server runs, there is nothing behind `<name>.test`. The web server used to fall back to
//! the project folder: a bare 404/403 at `/`, and `/.env` or `/Cargo.toml` as downloads (on the
//! whole network, with LAN access on). Now it answers every path with a 503 page that says where
//! Prepare is. EnvKit never runs Prepare by itself: it runs the project's own code. A Node project
//! auto-park found in the projects folder is held the same way until the user presses Start.
//!
//! The pages are served the way Site Sleep's are (`sleep_page::{nginx_body, apache_body}`, Caddy's
//! `sleep_directives`): `local.html` for this PC, `lan.html` without the steps for anyone else.

use std::path::PathBuf;

use crate::settings::config::{Config, Site};
use crate::base::paths::DataDir;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// Linked, never prepared.
    Prepare,
    /// Prepared before; its server was turned off.
    Off,
    /// A Node project auto-park found: none of its code has run, and none does before Start.
    Start,
    /// Its folder can't be a site (`site_root`); never served.
    Refused,
}

impl Reason {
    /// `sites.list`'s `notReady`.
    pub fn id(self) -> &'static str {
        match self {
            Reason::Prepare => "prepare",
            Reason::Off => "off",
            Reason::Start => "start",
            Reason::Refused => "refused",
        }
    }
}

/// Why `site` has nothing to serve, or None when it has: its server is on, its built site is
/// chosen, or the user set it up some other way (a document root, a proxy route, nginx lines).
pub fn reason(site: &Site) -> Option<Reason> {
    if site.refused.is_some() {
        return Some(Reason::Refused);
    }
    if site.upstream_port().is_some() || !site.doc_root.trim().is_empty() || !site.proxy_routes.is_empty() {
        return None;
    }
    if site.nginx_extra.as_deref().is_some_and(|e| !e.trim().is_empty()) {
        return None;
    }
    let framework = site.framework();
    // These three have a first step of their own, Prepare, which builds and starts them.
    if !matches!(framework.as_str(), "laravel-rust" | "laravel-go" | "hyde") {
        return (never_started(site) && crate::sites::framework::NODE_FRAMEWORKS.contains(&framework.as_str())).then_some(Reason::Start);
    }
    // Neither of the three follows the global Dev/Production default.
    if crate::sites::prod_serve::mode(site, None) == "prod" {
        return None;
    }
    Some(if site.saved_dev.is_some() || site.classic_dev.is_some() || site.command.is_some() { Reason::Off } else { Reason::Prepare })
}

/// Auto-park added it and nobody has started it since: EnvKit runs none of its code, no dev or
/// production server and no build. Every parked folder is marked, whatever it holds at that
/// moment (a `git clone` writes package.json last); a site with a port of its own was started,
/// also by an app that doesn't know the mark.
pub fn never_started(site: &Site) -> bool {
    site.not_started && site.command.is_none() && site.proxy_port.is_none()
}

/// The folder whose `local.html` / `lan.html` answer for `site` instead of the site itself:
/// asleep, or not ready. None = serve the site.
pub fn held_dir(data: &DataDir, site: &Site) -> Option<PathBuf> {
    if site.asleep && site.refused.is_none() {
        return Some(crate::services::sleep_page::dir(data, &site.name));
    }
    reason(site).map(|_| dir(data, &site.name))
}

pub fn is_held(site: &Site) -> bool {
    site.asleep || reason(site).is_some()
}

/// `site` as a Custom config file is seeded from: neither page would ever go away in a file
/// EnvKit writes once. An empty public folder stands in for the project folder.
pub fn for_seed(site: &Site) -> Site {
    let mut s = Site { asleep: false, ..site.clone() };
    if reason(&s).is_some() {
        s.doc_root = "public".into();
    }
    s
}

/// `<data>/generated/not-ready/<site>/`.
pub fn dir(data: &DataDir, site: &str) -> PathBuf {
    data.root().join("generated").join("not-ready").join(site)
}

fn kind(framework: &str) -> &'static str {
    match framework {
        "laravel-rust" => "Laravel for Rust",
        "laravel-go" => "Laravel for Go",
        _ => "HydePHP",
    }
}

/// `steps`: the local page. The network's copy says only that the site isn't running.
fn html(host: &str, site: &Site, why: Reason, steps: bool, prod: bool) -> String {
    let e = crate::services::sleep_page::escape_html;
    let (host, name) = (e(host), e(&site.name));
    let framework = site.framework();
    let title = match why {
        Reason::Prepare if steps => format!("{host} needs Prepare"),
        Reason::Start => format!("{host} is not started"),
        Reason::Refused if steps => format!("{host} is not served"),
        _ => format!("{host} isn't running"),
    };
    let body = if !steps {
        "<p>Nothing is running at this address yet. It is set up in EnvKit on the computer that hosts it.</p>".to_string()
    } else if let Some(refused) = &site.refused {
        format!("<p class=\"starts\">{}</p>\n<p>In EnvKit, open <strong>Sites → {name}</strong> and choose another project folder, or remove the site. Your files are not touched.</p>", e(refused))
    } else if why == Reason::Start {
        let starts = if prod { "Start builds it and serves the production build." } else { "Start runs its dev script." };
        format!("<p class=\"starts\">EnvKit found this project in your projects folder and has not run its code.</p>\n<p>In EnvKit, open <strong>Sites → {name}</strong> and press <strong>Start</strong>. {starts}</p>\n<p class=\"hint\">Then reload this page.</p>")
    } else {
        let intro = match why {
            Reason::Prepare => format!("<p class=\"starts\">EnvKit linked this {} project, but nothing is running it yet.</p>", kind(&framework)),
            Reason::Off => format!("<p class=\"starts\">The server that runs this {} project is turned off.</p>", kind(&framework)),
            Reason::Start | Reason::Refused => String::new(),
        };
        let what = match (why, framework.as_str()) {
            (Reason::Off, _) => "Prepare starts it again.",
            (_, "hyde") => "Prepare installs its Composer packages when they are missing and starts the live preview.",
            _ => "Prepare installs what is missing, builds the app and starts it. The first build can take a few minutes.",
        };
        format!("{intro}\n<p>In EnvKit, open <strong>Sites → {name} → Overview</strong> and press <strong>Prepare</strong>.</p>\n<p>{what}</p>\n<p class=\"hint\">Then reload this page.</p>")
    };
    crate::services::sleep_page::shell(&title, &body)
}

/// Writes the pages of every site that needs them and removes those of removed sites (a site that
/// is ready now keeps its folder: a graceful reload can still serve the old vhost for a moment).
pub fn sync(data: &DataDir, cfg: &Config) -> Result<(), String> {
    let root = data.root().join("generated").join("not-ready");
    for site in cfg.sites.iter().filter(|s| !s.disabled && !s.custom_config) {
        let Some(why) = reason(site) else { continue };
        let d = dir(data, &site.name);
        std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        for (f, steps) in [("local.html", true), ("lan.html", false)] {
            let page = html(&site.hostname(&cfg.tld), site, why, steps, crate::sites::prod_serve::mode(site, cfg.default_serve_mode.as_deref()) == "prod");
            crate::base::atomic::write_atomic(&d.join(f), page.as_bytes()).map_err(|e| format!("{}: {e}", d.join(f).display()))?;
        }
    }
    let Ok(entries) = std::fs::read_dir(&root) else { return Ok(()) };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if !cfg.sites.iter().any(|s| s.name == name) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn linked(tmp: &std::path::Path, manifest: &str, text: &str) -> Site {
        std::fs::write(tmp.join(manifest), text).unwrap();
        Site { name: "app".into(), root: tmp.to_path_buf(), ..Default::default() }
    }

    #[test]
    fn only_a_project_with_no_server_of_its_own_is_held() {
        let t = tempfile::tempdir().unwrap();
        let rust = linked(t.path(), "Cargo.toml", "[dependencies]\nlaravel-rust = \"0.1\"\n");
        assert_eq!(reason(&rust), Some(Reason::Prepare));
        let on = Site { command: Some("laravel dev".into()), proxy_port: Some(8001), ..rust.clone() };
        assert_eq!(reason(&on), None, "prepared and on");
        let off = Site { saved_dev: Some(crate::settings::config::SavedDev { port: Some(8001), command: "laravel dev".into() }), ..rust.clone() };
        assert_eq!(reason(&off), Some(Reason::Off));
        // The user's own setup is never covered by the page.
        assert_eq!(reason(&Site { doc_root: "dist".into(), ..rust.clone() }), None);
        assert_eq!(reason(&Site { nginx_extra: Some("location /x { return 204; }".into()), ..rust.clone() }), None);
        assert_eq!(reason(&Site { proxy_port: Some(3000), ..rust.clone() }), None);
        assert!(is_held(&Site { asleep: true, ..on.clone() }) && !is_held(&on));

        let go = tempfile::tempdir().unwrap();
        assert_eq!(reason(&linked(go.path(), "go.mod", "module a\n\nrequire go.laravel.com v0.2.0\n")), Some(Reason::Prepare));
        let plain = tempfile::tempdir().unwrap();
        assert_eq!(reason(&linked(plain.path(), "index.php", "<?php")), None);
        let vite = tempfile::tempdir().unwrap();
        assert_eq!(reason(&linked(vite.path(), "package.json", "{\"devDependencies\":{\"vite\":\"7\"}}")), None);

        let hyde = tempfile::tempdir().unwrap();
        std::fs::write(hyde.path().join("hyde"), "<?php").unwrap();
        let hyde = linked(hyde.path(), "composer.json", "{\"require\":{\"hyde/framework\":\"^2.0\"}}");
        assert_eq!(reason(&hyde), Some(Reason::Prepare));
        assert_eq!(reason(&Site { serve_mode: Some("prod".into()), ..hyde }), None, "its built site is served");
    }

    #[test]
    fn a_site_in_a_folder_that_cant_be_one_answers_with_the_page_that_says_why() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        std::fs::create_dir_all(data.certs()).unwrap();
        let certs = data.certs().join("sites");
        std::fs::create_dir_all(&certs).unwrap();
        let folder = certs.display().to_string().replace('\\', "/");
        for site in [
            Site { root: certs.clone(), ..Default::default() },
            Site { root: certs.clone(), custom_config: true, asleep: true, ..Default::default() },
            Site { root: certs.clone(), proxy_port: Some(5173), lan_ports: vec![8085], ..Default::default() },
            Site { root: t.path().join("shop"), doc_root: certs.to_string_lossy().into_owned(), ..Default::default() },
        ] {
            let site = Site { name: "app".into(), share_subdomain: Some("app-demo".into()), ..site };
            let cfg = crate::settings::site_root::marked(&Config { tld: "test".into(), sites: vec![site], ..Default::default() }, data.root());
            let nginx = crate::services::render::nginx_main(&cfg, &data).unwrap();
            let caddy = crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::Caddy);
            let franken = crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::FrankenPhp);
            for (server, conf) in [("nginx", nginx), ("caddy", caddy), ("frankenphp", franken)] {
                let conf = conf.replace('\\', "/");
                assert!(conf.contains("generated/not-ready/app") && !conf.contains("proxy_pass") && !conf.contains("reverse_proxy"), "{server}: {conf}");
                assert!(!conf.contains(&format!("{folder}\"")) && !conf.contains(&format!("{folder}\n")), "{server}: {conf}");
            }
            sync(&data, &cfg).unwrap();
            let page = |f: &str| std::fs::read_to_string(dir(&data, "app").join(f)).unwrap();
            assert!(page("local.html").contains("data folder") && !page("lan.html").contains("data folder"));
        }
    }

    #[test]
    fn a_custom_config_file_is_never_seeded_with_the_page_or_the_project_folder() {
        let t = tempfile::tempdir().unwrap();
        let s = for_seed(&linked(t.path(), "Cargo.toml", "[dependencies]\nlaravel-rust = \"0.1\"\n"));
        assert_eq!((reason(&s), s.served_dir()), (None, t.path().join("public")));
    }

    /// #268: `/.env` and `/Cargo.toml` were downloads until Prepare had run.
    #[test]
    fn no_web_server_serves_the_project_folder_and_a_share_gets_the_plain_503() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        let root = t.path().join("p");
        std::fs::create_dir_all(&root).unwrap();
        let mut site = linked(&root, "Cargo.toml", "[dependencies]\nlaravel-rust = \"0.1\"\n");
        site.share_subdomain = Some("app-demo".into());
        let cfg = Config { tld: "test".into(), sites: vec![site], ..Default::default() };
        let folder = root.display().to_string().replace('\\', "/");
        let nginx = crate::services::render::nginx_main(&cfg, &data).unwrap();
        let caddy = crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::Caddy);
        let franken = crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::FrankenPhp);
        for (server, conf) in [("nginx", &nginx), ("caddy", &caddy), ("frankenphp", &franken)] {
            let conf = conf.replace('\\', "/");
            assert!(conf.contains("generated/not-ready/app") && !conf.contains(&format!("{folder}\"")) && !conf.contains(&format!("{folder}\n")), "{server}: {conf}");
            // A tunnel comes from 127.0.0.1: its host must never reach the page for this PC.
            assert!(conf.contains("app-demo.envkit.net") && conf.contains(crate::services::render::SHARE_FALLBACK_HTML), "{server}: {conf}");
        }
        // On: back to its own server.
        let mut on = cfg.clone();
        on.sites[0].command = Some("laravel dev".into());
        on.sites[0].proxy_port = Some(8001);
        assert!(!crate::services::render::nginx_main(&on, &data).unwrap().contains("not-ready"));
    }

    #[test]
    fn the_pages_say_where_prepare_is_and_the_network_gets_no_steps() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        let root = t.path().join("p");
        std::fs::create_dir_all(&root).unwrap();
        let site = linked(&root, "Cargo.toml", "[dependencies]\nlaravel-rust = \"0.1\"\n");
        let mut cfg = Config { tld: "test".into(), sites: vec![site], ..Default::default() };
        sync(&data, &cfg).unwrap();
        let read = |f: &str| std::fs::read_to_string(dir(&data, "app").join(f)).unwrap();
        let (local, lan) = (read("local.html"), read("lan.html"));
        assert!(local.contains("app.test needs Prepare") && local.contains("Sites → app → Overview") && local.contains("Laravel for Rust"), "{local}");
        assert!(!lan.contains("Overview") && !lan.contains("Laravel") && lan.contains("isn't running"), "{lan}");
        assert!(!local.contains("<script"), "a plain page: nothing on it can start Prepare");
        cfg.sites.clear();
        sync(&data, &cfg).unwrap();
        assert!(!dir(&data, "app").exists());
    }

    /// Auto-park found it: its own code runs only after Start.
    #[test]
    fn a_parked_node_project_waits_for_start() {
        let t = tempfile::tempdir().unwrap();
        let data = DataDir::new(t.path().join("data"));
        let root = t.path().join("p");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("vite.config.js"), "").unwrap();
        let mut site = Site { name: "stranger".into(), not_started: true, ..linked(&root, "package.json", "{}") };
        assert_eq!((site.framework().as_str(), reason(&site)), ("vite", Some(Reason::Start)));
        assert_eq!(Reason::Start.id(), "start");
        // Everything the user set up wins, and a site from before (no key) is as it was.
        assert_eq!(reason(&Site { proxy_port: Some(5173), command: Some("npm run dev".into()), ..site.clone() }), None);
        assert_eq!(reason(&Site { doc_root: "dist".into(), ..site.clone() }), None);
        assert_eq!(reason(&Site { nginx_extra: Some("location /x { return 204; }".into()), ..site.clone() }), None);
        assert_eq!(reason(&Site { not_started: false, ..site.clone() }), None);
        // Nothing but a Node project waits: PHP and static folders are served.
        let plain = tempfile::tempdir().unwrap();
        assert_eq!(reason(&Site { not_started: true, ..linked(plain.path(), "index.php", "<?php") }), None);
        // These have their own first step, which builds them: Prepare, not Start.
        let rust = tempfile::tempdir().unwrap();
        assert_eq!(reason(&Site { not_started: true, ..linked(rust.path(), "Cargo.toml", "[dependencies]\nlaravel-rust = \"0.1\"\n") }), Some(Reason::Prepare));

        site.share_subdomain = Some("stranger-demo".into());
        let cfg = Config { tld: "test".into(), sites: vec![site], ..Default::default() };
        sync(&data, &cfg).unwrap();
        let read = |f: &str| std::fs::read_to_string(dir(&data, "stranger").join(f)).unwrap();
        let (local, lan) = (read("local.html"), read("lan.html"));
        assert!(local.contains("stranger.test is not started") && local.contains("In EnvKit, open <strong>Sites → stranger</strong> and press <strong>Start</strong>. Start runs its dev script."), "{local}");
        assert!(lan.contains("stranger.test is not started") && !lan.contains("press"), "{lan}");
        sync(&data, &Config { default_serve_mode: Some("prod".into()), ..cfg.clone() }).unwrap();
        assert!(read("local.html").contains("Start builds it and serves the production build."), "{}", read("local.html"));
        for (server, conf) in [
            ("nginx", crate::services::render::nginx_main(&cfg, &data).unwrap()),
            ("caddy", crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::Caddy)),
            ("frankenphp", crate::services::caddy::render_for(&cfg, &data, crate::services::caddy::Engine::FrankenPhp)),
        ] {
            assert!(conf.replace('\\', "/").contains("generated/not-ready/stranger"), "{server}: {conf}");
        }
    }
}
