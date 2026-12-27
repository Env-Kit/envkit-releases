//! What an assistant (MCP) may not do with a public share: it can close one further, never open
//! it. share_local asks [`admit`] before `share_site` starts a share, `ops::dispatch_mcp` asks
//! [`guard`] before a tool that would put something else behind an address visitors have now. The
//! user's window passes neither.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

use crate::settings::config::{Config, Site};
use crate::engine::Engine;
use crate::api::ops::OpError;
use crate::sites::site_delete::RealPaths;
use crate::base::sync::Lock;

#[derive(Default)]
pub struct Admissions {
    /// Held while a share is checked and while a tool changes what a site shows, so that neither
    /// happens in the middle of the other.
    turn: tokio::sync::Mutex<()>,
    /// Sites whose share passed the check and is on its way.
    coming: std::sync::Mutex<Vec<String>>,
}

/// A share that may start; the site counts as shared until this is dropped.
pub struct Admitted<'a>(&'a Admissions, String);

impl Drop for Admitted<'_> {
    fn drop(&mut self) {
        let mut coming = self.0.coming.guard();
        if let Some(i) = coming.iter().position(|s| *s == self.1) {
            coming.swap_remove(i);
        }
    }
}

/// Whether an assistant may start this share (`req`: share_local's start request, already within
/// the site's own limits): not when another site shows the same project behind the user's password
/// or email list and this share has less. Removing that site and adding it again without its
/// protection stays possible: `remove_site` asks the user first.
pub async fn admit<'a>(engine: &'a Arc<Engine>, name: &str, req: &Value) -> Result<Admitted<'a>, OpError> {
    let _turn = engine.assistant_shares.turn.lock().await;
    let (cfg, site, request) = (engine.config.get(), name.to_string(), req.clone());
    let refusal = tokio::task::spawn_blocking(move || weaker_door(&cfg, &site, &request)).await.map_err(|e| OpError::new("FAILED", e.to_string()))?;
    if let Some(why) = refusal {
        return Err(OpError::new("NOT_ALLOWED", why));
    }
    engine.assistant_shares.coming.guard().push(name.to_string());
    Ok(Admitted(&engine.assistant_shares, name.to_string()))
}

fn weaker_door(cfg: &Config, name: &str, req: &Value) -> Option<String> {
    let site = cfg.sites.iter().find(|s| s.name == name)?;
    let stricter: Vec<&Site> = cfg.sites.iter().filter(|s| s.name != name && is_protected(s) && !as_strong(s, site, req)).collect();
    if stricter.is_empty() {
        return None;
    }
    let shown = Shown::of(cfg, site);
    let door = stricter.into_iter().find(|s| shown.shows(s))?;
    let how = if door.share_allowed_mail.is_empty() { "a user name and a password" } else { "a list of email addresses" };
    Some(format!("The site \"{}\" shows the same project, and the user protects its share with {how}. \"{name}\" would show it without that. Only the user can share it this way: in EnvKit, Site → Share online.", door.name))
}

fn is_protected(site: &Site) -> bool {
    site.share_auth.is_some() || !site.share_allowed_mail.is_empty()
}

/// This share asks for as much as the saved protection of `other`. A login saved for the site
/// itself counts (share_local keeps it on); one the assistant makes up for this share does not.
fn as_strong(other: &Site, site: &Site, req: &Value) -> bool {
    let quick = req["provider"] == "cloudflare";
    if !other.share_allowed_mail.is_empty() {
        let asked = req["allowedMail"].as_array().map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>());
        let mail = asked.unwrap_or_else(|| site.share_allowed_mail.clone());
        return quick && !mail.is_empty() && crate::sharing::share_local::narrower_mail(&other.share_allowed_mail, &mail).is_ok();
    }
    if quick {
        return !site.share_allowed_mail.is_empty();
    }
    site.share_auth.is_some() || other.share_auth.as_ref().is_some_and(|login| {
        let auth = &req["auth"];
        auth["enabled"] == true && auth["password"].is_string() && auth["password"] == login["password"] && login["user"] == auth["user"].as_str().unwrap_or(crate::sharing::share_auth::DEFAULT_USER).trim()
    })
}

fn json_port(v: &Value) -> Option<u16> {
    v["port"].as_u64().and_then(|p| u16::try_from(p).ok())
}

/// The ports on which something other than the site's own server answers for it: a proxy site's
/// and its routes'.
fn forwards(site: &Site) -> Vec<u16> {
    let proxied = site.proxy_port.filter(|_| site.command.is_none());
    proxied.into_iter().chain(site.proxy_routes.iter().map(|r| r.port)).collect()
}

/// The ports the site itself answers on now.
fn answers(site: &Site) -> Vec<u16> {
    [site.proxy_port, site.prod_port, site.lan_port, crate::sites::octane::port(site), crate::sites::reverb::port(site)].into_iter().flatten().collect()
}

/// The ones a server of the site that is off comes back on.
fn parked(site: &Site) -> Vec<u16> {
    let dev = [site.classic_dev.as_ref().and_then(|d| d.port), site.saved_dev.as_ref().and_then(|d| d.port)];
    dev.into_iter().chain([site.octane.as_ref().and_then(json_port), site.reverb.as_ref().and_then(json_port)]).flatten().collect()
}

fn folders(site: &Site) -> Vec<PathBuf> {
    if site.root.as_os_str().is_empty() {
        return vec![];
    }
    let built = site.output_dir.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(|d| site.root.join(d));
    [site.root.clone(), site.served_dir()].into_iter().chain(built).collect()
}

/// Everything a visitor of one site gets to: its folders, and those of the sites whose ports it
/// forwards to, one after the other.
struct Shown {
    names: Vec<String>,
    folders: Vec<PathBuf>,
    forwards: Vec<u16>,
    own: Vec<u16>,
    /// It forwards to a web server, which answers for every site.
    all: bool,
}

impl Shown {
    fn of(cfg: &Config, site: &Site) -> Self {
        let web: Vec<u16> = crate::settings::config::Ports::NAMES.iter().filter(|n| n.ends_with("http") || n.ends_with("https")).filter(|n| **n != "mailpit_http").filter_map(|n| cfg.ports.by_name(n)).collect();
        let mut out = Shown { names: vec![], folders: vec![], forwards: vec![], own: vec![], all: false };
        let mut next = vec![site];
        while let Some(s) = next.pop() {
            if out.names.contains(&s.name) {
                continue;
            }
            out.names.push(s.name.clone());
            out.folders.extend(folders(s));
            out.own.extend(answers(s));
            let to = forwards(s);
            next.extend(cfg.sites.iter().filter(|o| answers(o).iter().chain(&parked(o)).any(|p| to.contains(p))));
            out.forwards.extend(to);
        }
        out.all = out.forwards.iter().any(|p| web.contains(p));
        out
    }

    fn shows(&self, other: &Site) -> bool {
        let (now, off) = (answers(other), parked(other));
        // A server of the site's own can't be on a port the other one uses, only on one it left.
        if self.all || self.names.contains(&other.name) || now.iter().chain(&off).chain(&forwards(other)).any(|p| self.forwards.contains(p)) || now.iter().any(|p| self.own.contains(p)) {
            return true;
        }
        let mut real = RealPaths::default();
        folders(other).iter().any(|a| self.folders.iter().any(|b| real.related(a, b)))
    }
}

/// Refuses a tool that would show visitors something else at an address they have right now; what
/// it returns is held while the tool runs. Work on the project itself (code, artisan, builds,
/// restarts, PHP and Node versions, workers, the local domain) is not touched, nor is anything
/// that closes the site. The doc root, the rewrites and a custom config have no tool.
pub async fn guard<'a>(engine: &'a Arc<Engine>, tool: &str, args: &Value) -> Result<Option<tokio::sync::MutexGuard<'a, ()>>, OpError> {
    if !changes_content(tool, args) {
        return Ok(None);
    }
    let turn = engine.assistant_shares.turn.lock().await;
    let cfg = engine.config.get();
    let coming = engine.assistant_shares.coming.guard().clone();
    let is_shared = |s: &Site| engine.shares.is_sharing(&s.name) || engine.shares.is_starting(&s.name) || coming.contains(&s.name);
    let shared: Vec<&Site> = cfg.sites.iter().filter(|s| is_shared(s)).collect();
    match changed(&cfg, &shared, tool, args) {
        Some(site) => Err(OpError::new(
            "SITE_IS_SHARED",
            format!("\"{site}\" is shared right now, and its visitors would get something else at the same address. Stop the share first (stop_share), or ask the user to change it in EnvKit. Nothing was changed."),
        )),
        None => Ok(Some(turn)),
    }
}

/// Tools whose arguments can say what a site shows. Not a switch to production: visitors then get
/// the built files instead of the dev server.
fn changes_content(tool: &str, args: &Value) -> bool {
    match tool {
        "set_site_proxy_port" | "set_site_proxy_routes" | "set_site_framework" | "set_dev_server" | "set_octane" | "set_frankenphp_worker" => true,
        "set_serve_mode" | "set_all_serve_mode" => args["mode"] != "prod",
        "save_settings" => args["patch"]["general"].get("default_serve_mode").is_some_and(|m| m != "prod"),
        _ => false,
    }
}

/// A number, or one an assistant sent as text.
fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())
}

/// The shared site whose content the call changes. Arguments the tool will refuse change nothing.
fn changed<'a>(cfg: &Config, shared: &[&'a Site], tool: &str, args: &Value) -> Option<&'a str> {
    let default = cfg.default_serve_mode.as_deref();
    let built = |s: &Site| crate::sites::prod_serve::mode(s, default) == "prod";
    match tool {
        "set_all_serve_mode" => return shared.iter().find(|s| built(s)).map(|s| s.name.as_str()),
        "save_settings" => return shared.iter().find(|s| s.serve_mode.is_none() && built(s)).map(|s| s.name.as_str()),
        _ => {}
    }
    let name = args["name"].as_str().and_then(|n| cfg.resolve_site_name(n))?;
    let patch = &args["patch"];
    let text = |k: &str| patch.get(k).and_then(Value::as_str).map(str::trim);
    let script = text("script").filter(|s| !s.is_empty()).and_then(|s| crate::engine::split_dev_script(s).ok());
    // A port that a shared site forwards to, taken over by another site's server.
    let ports: Vec<u16> = match tool {
        "set_dev_server" | "set_octane" => [number(&patch["port"]), number(&patch["prod_port"])].into_iter().flatten().filter_map(|p| p.try_into().ok()).chain(script.as_ref().and_then(|(_, a)| crate::engine::dev_args_port(a).ok().flatten())).collect(),
        _ => vec![],
    };
    if let Some(s) = shared.iter().find(|s| s.name != name && forwards(s).iter().any(|p| ports.contains(p))) {
        return Some(&s.name);
    }
    let site = shared.iter().find(|s| s.name == name)?;
    let differs = match tool {
        "set_site_proxy_port" => number(&args["port"]) != site.proxy_port.map(u64::from),
        "set_site_proxy_routes" => crate::settings::proxy_routes::parse_arg(args.get("routes")).and_then(|r| crate::settings::proxy_routes::normalize(&r)).is_ok_and(|r| r != site.proxy_routes),
        "set_site_framework" => {
            let framework = args["framework"].as_str().map(str::trim).filter(|f| !f.is_empty());
            let framework = framework.map(|f| crate::sites::framework::named(f).unwrap_or(f).to_string());
            Site { framework, ..(*site).clone() }.framework() != site.framework()
        }
        "set_octane" => ports.iter().any(|p| site.octane.as_ref().and_then(json_port) != Some(*p)),
        "set_frankenphp_worker" => {
            let file = |w: Option<&Value>| w.and_then(|w| w["file"].as_str()).map(str::trim).unwrap_or_default().to_string();
            args.get("file").is_some() && file(Some(args)) != file(site.frankenphp_worker.as_ref())
        }
        "set_serve_mode" => built(site),
        "set_dev_server" => {
            let own = [site.proxy_port, site.classic_dev.as_ref().and_then(|d| d.port), site.saved_dev.as_ref().and_then(|d| d.port)];
            // A command line of its own (`nodemon app`) runs no script; arguments can name another folder.
            let runs = (site.command.is_none() || site.classic_dev.is_some()).then(|| crate::os::terminal::dev_script(site.classic_dev.as_ref().and_then(|d| d.script.as_deref()), &site.root));
            let wanted = script.as_ref().map(|(n, args)| args.is_empty().then(|| n.clone())).unwrap_or_else(|| Some(crate::os::terminal::dev_script(None, &site.root)));
            let or = |given: Option<&str>, unset: &str| given.filter(|g| !g.is_empty()).unwrap_or(unset).to_string();
            number(&patch["port"]).is_some_and(|p| !own.iter().flatten().any(|o| u64::from(*o) == p))
                || patch.get("prod_port").is_some_and(|p| number(p) != site.prod_port.map(u64::from))
                || text("output_dir").is_some_and(|d| d != site.output_dir.as_deref().unwrap_or_default().trim())
                || text("start_script").is_some_and(|s| or(Some(s), "start") != or(site.start_script.as_deref().map(str::trim), "start"))
                || (text("script").is_some() && (wanted.is_none() || wanted != runs))
                || (text("mode") == Some("dev") && built(site))
        }
        _ => false,
    };
    differs.then_some(site.name.as_str())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use serde_json::{json, Value};

    use crate::settings::config::{ClassicDev, Site};
    use crate::engine::Engine;
    use crate::api::ops::OpError;
    use crate::settings::proxy_routes::Route;

    /// The ops need the daemon's stack (envkitd's RUNTIME_STACK), not a test thread's 2 MB.
    fn deep<F: std::future::Future<Output = ()>>(f: impl FnOnce() -> F + Send + 'static) {
        let run = move || tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_stack_size(16 << 20).enable_all().build().unwrap().block_on(f());
        std::thread::Builder::new().stack_size(16 << 20).spawn(run).unwrap().join().unwrap();
    }

    fn login() -> Value {
        json!({ "user": "guest", "password": "hunter2hunter2", "apr1": "$apr1$x$y", "bcrypt": "$2y$x" })
    }

    fn site(tmp: &Path, name: &str, folder: &str) -> Site {
        let root = tmp.join("projects").join(folder);
        std::fs::create_dir_all(&root).unwrap();
        Site { name: name.into(), root, framework: Some("generic".into()), ..Default::default() }
    }

    fn proxy(name: &str, port: u16) -> Site {
        Site { name: name.into(), framework: Some("proxy".into()), proxy_port: Some(port), ..Default::default() }
    }

    fn engine(tmp: &Path, sites: Vec<Site>) -> Arc<Engine> {
        let engine = crate::test_engine::engine(tmp);
        engine
            .config
            .update(|c| {
                c.general.insert("mcp_enabled".into(), json!(true));
                c.sites.extend(sites);
                Ok(())
            })
            .unwrap();
        engine
    }

    fn get(engine: &Engine, name: &str) -> Site {
        engine.config.get().sites.into_iter().find(|s| s.name == name).unwrap()
    }

    /// A tool as an assistant calls it, argument check included.
    async fn ask(engine: &Arc<Engine>, tool: &str, args: Value) -> Result<Value, OpError> {
        let (_, args) = crate::api::mcp_setup::prepare_call(&json!({ "name": tool, "arguments": args })).unwrap_or_else(|e| panic!("{tool}: {e}"));
        crate::api::ops::dispatch_mcp(engine, tool, args).await
    }

    fn assert_protected_copy(engine: &Engine, name: &str) {
        let copy = get(engine, name);
        assert_eq!((copy.share_auth, copy.share_allowed_mail), (Some(login()), vec!["*@b.co".to_string()]), "{name} keeps the login and the email list");
        assert_eq!((copy.share_subdomain, copy.share_allow), (None, vec![]), "{name}: not the address, nor the tools that were opened");
        assert_eq!(engine.shares.sites(), ["shop"], "{name} is not shared");
    }

    fn protected_shop(tmp: &Path) -> Site {
        Site { share_auth: Some(login()), share_allowed_mail: vec!["*@b.co".into()], share_subdomain: Some("shop-demo".into()), share_allow: vec!["horizon".into()], ..site(tmp, "shop", "shop") }
    }

    #[test]
    fn a_duplicate_keeps_the_saved_share_protection() {
        deep(|| async {
            let t = tempfile::tempdir().unwrap();
            let engine = engine(t.path(), vec![protected_shop(t.path())]);
            std::fs::write(get(&engine, "shop").root.join("index.php"), "<?php").unwrap();
            engine.shares.test_live("shop", "envkit", "shop-demo.envkit.net");
            let before = get(&engine, "shop");
            ask(&engine, "clone_site", json!({ "name": "shop", "new_name": "shop-two" })).await.unwrap();
            assert_protected_copy(&engine, "shop-two");
            assert_eq!(get(&engine, "shop"), before);
        });
    }

    #[test]
    fn a_branch_site_keeps_the_saved_share_protection() {
        deep(|| async {
            let t = tempfile::tempdir().unwrap();
            let engine = engine(t.path(), vec![protected_shop(t.path())]);
            let root = get(&engine, "shop").root;
            let git = |args: &[&str]| std::process::Command::new("git").args(args).current_dir(&root).output().is_ok_and(|o| o.status.success());
            if !git(&["init", "-q", "-b", "main"]) {
                crate::test_tools::skip("no git on PATH");
                return;
            }
            assert!(git(&["-c", "user.name=T", "-c", "user.email=t@example.test", "-c", "commit.gpgsign=false", "commit", "-q", "--allow-empty", "-m", "first"]));
            engine.shares.test_live("shop", "envkit", "shop-demo.envkit.net");
            ask(&engine, "create_worktree_site", json!({ "name": "shop", "branch": "a" })).await.unwrap();
            let name = engine.config.get().sites.iter().find(|s| s.name != "shop").unwrap().name.clone();
            assert_protected_copy(&engine, &name);
        });
    }

    /// The user protected "shop". Every other site that shows the same project is the same door.
    #[test]
    fn a_protected_project_is_not_shared_through_another_site() {
        deep(|| async {
            let t = tempfile::tempdir().unwrap();
            let tmp = t.path();
            let dev = |enabled: bool| ClassicDev { enabled, port: Some(5181), ..Default::default() };
            let shop = Site { framework: Some("vite".into()), share_auth: Some(login()), classic_dev: Some(dev(true)), proxy_port: Some(5181), command: Some("dev".into()), prod_port: Some(5182), lan_port: Some(8099), proxy_routes: vec![Route { path: "/api".into(), port: 5183, strip_prefix: false }], ..site(tmp, "shop", "shop") };
            let same = Site { root: shop.root.clone(), ..site(tmp, "same", "shop") };
            let routed = Site { proxy_routes: vec![Route { path: "/x".into(), port: 5181, strip_prefix: true }], ..site(tmp, "routed", "routed") };
            let own_login = Site { root: shop.root.clone(), share_auth: Some(json!({ "user": "guest", "password": "another-password", "apr1": "$apr1$x$y", "bcrypt": "$2y$x" })), ..site(tmp, "own-login", "shop") };
            let same_login = Site { root: shop.root.clone(), share_auth: Some(login()), ..site(tmp, "same-login", "shop") };
            // Forwards to "middle", which is in the protected folder without a login of its own.
            let middle = Site { proxy_port: Some(5190), ..site(tmp, "middle", "shop/middle") };
            let taken = Site { share_subdomain: Some("taken".into()), ..site(tmp, "taken", "taken") };
            let engine = engine(
                tmp,
                vec![shop, same, site(tmp, "inside", "shop/public"), site(tmp, "around", ""), proxy("dev", 5181), proxy("prod", 5182), proxy("lan", 8099), proxy("part", 5183), routed, own_login, same_login, middle, proxy("chain", 5190), taken, site(tmp, "blog", "blog"), site(tmp, "shop2", "shop2"), proxy("elsewhere", 5999)],
            );
            let http = engine.config.get().ports.http;
            engine.config.update(|c| {
                c.sites.push(proxy("front", http));
                Ok(())
            }).unwrap();
            let share = |name: &'static str, extra: Value| {
                let engine = engine.clone();
                async move {
                    let mut p = json!({ "name": name, "subdomain": "taken" });
                    p.as_object_mut().unwrap().extend(extra.as_object().cloned().unwrap());
                    ask(&engine, "share_site", p).await.unwrap_err().message
                }
            };
            // Past the check a start ends at the name, which is taken.
            for ok in ["blog", "shop2", "elsewhere", "same-login", "own-login"] {
                let e = share(ok, json!({})).await;
                assert!(e.contains("already used by the site \"taken\""), "{ok}: {e}");
            }
            for name in ["same", "inside", "around", "dev", "prod", "lan", "part", "routed", "chain", "front"] {
                let e = share(name, json!({})).await;
                assert!(e.contains("\"shop\"") && e.contains("in EnvKit, Site → Share online"), "{name}: {e}");
                assert!(!e.contains("hunter2"), "{e}");
            }
            // A password of the assistant's own is one more person who knows it, not the user's.
            assert!(share("same", json!({ "password": "eve-knows-this" })).await.contains("\"shop\""));
            engine.config.update_site("own-login", |s| {
                s.share_auth = None;
                Ok(())
            }).unwrap();
            assert!(share("same", json!({ "username": "guest", "password": "hunter2hunter2" })).await.contains("already used by the site"), "the same login");
            // An email list protects it the same way, and a dev server that is off comes back.
            engine.config.update_site("shop", |s| {
                (s.classic_dev, s.proxy_port, s.command) = (Some(dev(false)), None, None);
                (s.share_auth, s.share_allowed_mail) = (None, vec!["*@b.co".into()]);
                Ok(())
            }).unwrap();
            for name in ["same", "same-login", "dev"] {
                assert!(share(name, json!({})).await.contains("\"shop\""), "{name}");
            }
            // The list itself, or a shorter one, on the only kind of share that asks for it.
            let (shop, same) = (get(&engine, "shop"), get(&engine, "same"));
            let strong = |req: Value| super::as_strong(&shop, &same, &req);
            assert!(strong(json!({ "provider": "cloudflare", "allowedMail": ["sara@b.co"] })) && strong(json!({ "provider": "cloudflare", "allowedMail": ["*@b.co"] })));
            for weaker in [json!({ "provider": "cloudflare" }), json!({ "provider": "cloudflare", "allowedMail": ["eve@evil.example"] }), json!({ "provider": "envkit", "allowedMail": ["sara@b.co"] })] {
                assert!(!strong(weaker.clone()), "{weaker}");
            }
            // Nothing protected: every site is shared as before.
            engine.config.update_site("shop", |s| {
                s.share_allowed_mail = vec![];
                Ok(())
            }).unwrap();
            engine.config.update_site("same-login", |s| {
                s.share_auth = None;
                Ok(())
            }).unwrap();
            for name in ["same", "around", "dev", "front"] {
                assert!(share(name, json!({})).await.contains("already used by the site"), "{name}");
            }
        });
    }

    /// While a site is shared an assistant doesn't put something else behind its address; the
    /// user can, and so can the assistant once the share has ended.
    #[test]
    fn a_shared_address_keeps_its_content() {
        deep(|| async {
            let t = tempfile::tempdir().unwrap();
            let tmp = t.path();
            let web = Site { framework: Some("vite".into()), serve_mode: Some("prod".into()), prod_port: Some(5182), output_dir: Some("dist".into()), start_script: Some("start".into()), classic_dev: Some(ClassicDev { enabled: false, port: Some(5181), script: Some("dev".into()), ..Default::default() }), ..site(tmp, "web", "web") };
            std::fs::write(web.root.join("package.json"), r#"{"scripts":{"dev":"vite","start":"vite preview","build":"vite build"}}"#).unwrap();
            let shop = Site { framework: Some("laravel".into()), octane: Some(json!({ "enabled": false, "port": 8000 })), frankenphp_worker: Some(json!({ "enabled": false, "file": "public/index.php" })), proxy_routes: vec![Route { path: "/api".into(), port: 5183, strip_prefix: false }], ..site(tmp, "shop", "shop") };
            let free = Site { name: "free".into(), root: site(tmp, "free", "free").root, ..web.clone() };
            std::fs::write(free.root.join("package.json"), r#"{"scripts":{"dev":"vite"}}"#).unwrap();
            let engine = engine(tmp, vec![web, shop, free, proxy("api", 5900)]);
            let live = |on: bool| {
                for s in ["web", "shop", "api"] {
                    if on {
                        engine.shares.test_live(s, "envkit", &format!("{s}-demo.envkit.net"));
                    } else {
                        engine.shares.test_set_status(s, "expired");
                    }
                }
            };
            let route = |port: u16| json!([{ "path": "/api", "port": port, "strip_prefix": false }]);
            let changes = [
                ("set_site_proxy_port", json!({ "name": "api", "port": "5901" })),
                ("set_site_proxy_routes", json!({ "name": "shop", "routes": route(5184) })),
                ("set_site_proxy_routes", json!({ "name": "shop", "routes": [] })),
                ("set_site_framework", json!({ "name": "shop", "framework": "generic" })),
                ("set_site_framework", json!({ "name": "shop" })),
                ("set_dev_server", json!({ "name": "web", "patch": { "port": 5185 } })),
                ("set_dev_server", json!({ "name": "web", "patch": { "prod_port": "5186" } })),
                ("set_dev_server", json!({ "name": "web", "patch": { "output_dir": "." } })),
                ("set_dev_server", json!({ "name": "web", "patch": { "script": "storybook" } })),
                ("set_dev_server", json!({ "name": "web", "patch": { "start_script": "other" } })),
                ("set_dev_server", json!({ "name": "web", "patch": { "mode": "dev" } })),
                ("set_octane", json!({ "name": "shop", "patch": { "port": 8001 } })),
                ("set_frankenphp_worker", json!({ "name": "shop", "enabled": false, "file": "other/index.php" })),
                ("set_serve_mode", json!({ "name": "web", "mode": "dev" })),
                ("set_all_serve_mode", json!({ "mode": "dev" })),
                // The port the shared "shop" sends /api to.
                ("set_dev_server", json!({ "name": "free", "patch": { "script": "dev -- --port 5183" } })),
            ];
            live(true);
            let before = engine.config.get().sites;
            for (tool, args) in &changes {
                let e = ask(&engine, tool, args.clone()).await.expect_err(tool);
                assert_eq!(e.code, "SITE_IS_SHARED", "{tool} {args}: {e}");
                assert!(e.message.contains("stop_share") && e.message.contains("in EnvKit") && e.message.contains("Nothing was changed"), "{e}");
                assert_eq!(engine.config.get().sites, before, "{tool} {args}");
            }
            // What says the same again, closes something or changes no content goes on.
            for (tool, args) in [
                ("set_site_proxy_port", json!({ "name": "api", "port": "5900" })),
                ("set_site_proxy_routes", json!({ "name": "shop", "routes": route(5183) })),
                ("set_site_framework", json!({ "name": "shop", "framework": "laravel" })),
                ("set_dev_server", json!({ "name": "web", "patch": { "output_dir": "dist", "script": "dev", "build_script": "build", "port": 5181 } })),
                ("set_site_group", json!({ "name": "shop", "group": "Work" })),
                ("set_site_domain", json!({ "name": "shop", "domain": "store.test" })),
                ("set_serve_mode", json!({ "name": "free", "mode": "dev" })),
                ("save_settings", json!({ "patch": { "general": { "default_serve_mode": "dev" } } })),
                ("sleep_site", json!({ "name": "shop" })),
            ] {
                if let Err(e) = ask(&engine, tool, args.clone()).await {
                    assert_ne!(e.code, "SITE_IS_SHARED", "{tool} {args}: {e}");
                }
            }
            // The default decides for a Node site without a mode of its own.
            crate::api::ops::dispatch(&engine, "settings.save", json!({ "patch": { "general": { "default_serve_mode": "prod" } } })).await.unwrap();
            engine.config.update_site("web", |s| {
                s.serve_mode = None;
                Ok(())
            }).unwrap();
            assert_eq!(engine.config.get().default_serve_mode.as_deref(), Some("prod"));
            live(true);
            for mode in [json!("dev"), Value::Null] {
                let e = ask(&engine, "save_settings", json!({ "patch": { "general": { "default_serve_mode": mode.clone() } } })).await.expect_err(&format!("{mode}"));
                assert_eq!(e.code, "SITE_IS_SHARED", "{mode}: {e}");
            }
            // The user's window, with the share running.
            crate::api::ops::dispatch(&engine, "sites.setProxyPort", json!({ "name": "api", "port": 5902 })).await.unwrap();
            assert_eq!(get(&engine, "api").proxy_port, Some(5902));
            // No share any more: the same tools work.
            live(false);
            for (tool, args) in &changes {
                if let Err(e) = ask(&engine, tool, args.clone()).await {
                    assert_ne!(e.code, "SITE_IS_SHARED", "{tool} {args}: {e}");
                }
            }
            assert_eq!(get(&engine, "api").proxy_port, Some(5901));
        });
    }

    /// Between the check and the tunnel the site already counts as shared.
    #[test]
    fn a_share_on_its_way_keeps_its_content_too() {
        deep(|| async {
            let t = tempfile::tempdir().unwrap();
            let engine = engine(t.path(), vec![proxy("api", 5900)]);
            let port = || ask(&engine, "set_site_proxy_port", json!({ "name": "api", "port": "5901" }));
            let admitted = super::admit(&engine, "api", &json!({ "provider": "envkit" })).await.unwrap();
            assert_eq!(port().await.unwrap_err().code, "SITE_IS_SHARED");
            drop(admitted);
            port().await.unwrap();
            assert_eq!(get(&engine, "api").proxy_port, Some(5901));
        });
    }

    /// Added again under its name, a site is a new one: a share of the old one, which was never
    /// stopped, does not come back after the next update.
    #[test]
    fn a_removed_site_takes_its_unfinished_share_with_it() {
        deep(|| async {
            let t = tempfile::tempdir().unwrap();
            let engine = engine(t.path(), vec![protected_shop(t.path())]);
            let state = json!({ "subdomain": "shop-demo" });
            crate::sharing::share_local::resume::remember(engine.data.root(), crate::sharing::share_local::resume::Entry::of("shop", "envkit", &state, &json!({}), None));
            assert_eq!(crate::sharing::share_local::resume::read(engine.data.root()).len(), 1);
            engine.remove_site("shop").await.unwrap();
            assert_eq!(crate::sharing::share_local::resume::read(engine.data.root()).len(), 0);
        });
    }
}
