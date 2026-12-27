//! Checks an address before a site gets it: its form, and that nothing else answers there.
//! A name that passed is printed into the web servers' configs as it is, so everything that sets
//! one (`sites.add`, `sites.setDomain`, a proxy site, the settings import) asks here.

use crate::settings::config::Config;
use crate::base::paths::DataDir;

/// `raw` as it may be stored, or why not. `site`: the site that gets it (it may have it already).
/// `wildcard`: an alias may start with `*.`, a primary domain may not.
pub fn check(cfg: &Config, data: &DataDir, site: Option<&str>, raw: &str, wildcard: bool) -> Result<String, String> {
    let host = crate::settings::site_meta::hostname(raw, wildcard)?;
    free(cfg, data, site, &host)?;
    Ok(host)
}

/// Whether nothing but `site` answers to `host`: not this computer's own names or a tool's
/// address, no Custom config, no other site. Alone for a name EnvKit made itself (`<name>.<tld>`).
pub fn free(cfg: &Config, data: &DataDir, site: Option<&str>, host: &str) -> Result<(), String> {
    if let Some(why) = cfg.reserved_host(host).or_else(|| crate::services::caddy::custom_claim(cfg, data, host, site)) {
        return Err(why);
    }
    if let Some((other, shared)) = live_share(cfg, host) {
        return Err(format!("{shared} is the address of a running share (site \"{}\"), so it can't be a local address too. Stop the share first.", other.name));
    }
    match cfg.host_owner(host, site) {
        Some(other) => Err(format!("Hostname {host} is already used by site \"{}\"", other.name)),
        None => Ok(()),
    }
}

/// The running share whose address `host` is, and that address. The local block of a site has no
/// password and hides nothing, and nginx takes the first of two blocks with one name, so no site
/// gets it, not even the shared one. A wildcard may cover it: the share's own block answers first.
fn live_share<'a>(cfg: &'a Config, host: &str) -> Option<(&'a crate::settings::config::Site, String)> {
    let host = host.trim().to_lowercase();
    cfg.sites.iter().find_map(|s| crate::services::render::public_share_hosts(s).into_iter().find(|h| *h == host).map(|h| (s, h)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::config::Site;

    #[test]
    fn an_address_is_a_plain_name_nobody_else_has() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let shop = Site { name: "shop".into(), root: tmp.path().join("shop"), aliases: vec!["www.shop.test".into()], ..Default::default() };
        let cfg = Config { sites: vec![shop], ..Default::default() };
        let ok = |site: Option<&str>, raw: &str, wildcard: bool| check(&cfg, &data, site, raw, wildcard);
        assert_eq!(ok(Some("blog"), " Blog.TEST ", false).unwrap(), "blog.test");
        assert_eq!(ok(Some("blog"), "*.blog.test", true).unwrap(), "*.blog.test");
        assert!(ok(Some("blog"), "*.blog.test", false).is_err(), "a primary domain is one name");
        for bad in ["", "a b.test", "a;b.test", "a{b.test", "a\nb.test", "a\"b.test", "$host", "a.test/x", "a.test:80", "y; } server { listen 127.0.0.1:18081; root c:/; } server { server_name z", "*.*.test", "-a.test", "a..test"] {
            assert!(ok(Some("blog"), bad, true).is_err(), "{bad:?}");
        }
        // Another site's name or alias, in any case; its own is fine.
        for host in ["shop.test", "WWW.shop.test"] {
            assert_eq!(ok(Some("blog"), host, false).unwrap_err(), format!("Hostname {} is already used by site \"shop\"", host.to_lowercase()));
            assert!(ok(Some("shop"), host, false).is_ok() && ok(None, host, false).is_err(), "{host}");
        }
        assert!(ok(Some("blog"), "localhost", false).unwrap_err().contains("always means this computer"));
        assert!(free(&cfg, &data, Some("blog"), "localhost").is_err() && free(&cfg, &data, Some("blog"), "blog.test").is_ok());
    }

    /// A live share's address on a site's local block would answer visitors there, without the
    /// share's password: no site gets it.
    #[tokio::test]
    async fn no_site_gets_the_address_of_a_live_share() {
        let tmp = tempfile::tempdir().unwrap();
        let data = DataDir::new(tmp.path().join("data"));
        let shop = Site { name: "shop".into(), root: tmp.path().join("shop"), share_own_host: Some("Demo.example.com".into()), ..Default::default() };
        let mut cfg = Config { sites: vec![shop, Site { name: "blog".into(), root: tmp.path().join("blog"), ..Default::default() }], ..Default::default() };
        for (site, host) in [(Some("shop"), "demo.example.com"), (Some("blog"), "demo.example.com"), (None, "demo.example.com")] {
            let e = check(&cfg, &data, site, host, true).unwrap_err();
            assert!(e.contains("demo.example.com is the address of a running share"), "{site:?} {host}: {e}");
        }
        assert!(check(&cfg, &data, Some("shop"), "www.demo.example.com", true).is_ok() && check(&cfg, &data, Some("shop"), "*.example.com", true).is_ok());
        cfg.sites[0].share_own_host = None;
        assert!(check(&cfg, &data, Some("shop"), "demo.example.com", true).is_ok(), "no share, no claim");
    }

    /// Every way to add a site asks the same question, about the name the site is stored under.
    #[tokio::test]
    async fn adding_a_site_answers_for_the_stored_name() {
        let tmp = tempfile::tempdir().unwrap();
        let engine = crate::test_engine::engine(tmp.path());
        let folder = |n: &str| {
            let d = tmp.path().join("projects").join(n);
            std::fs::create_dir_all(&d).unwrap();
            d.to_string_lossy().into_owned()
        };
        assert_eq!(engine.add_site("my shop", &folder("one"), "").await.unwrap()["name"], "myshop");
        engine.set_site_domain("myshop", None, &["blog.test".into()], crate::engine::PublicHosts::KeepOrOff).await.unwrap();
        let taken = "Hostname blog.test is already used by site \"myshop\"";
        assert_eq!(engine.add_site("blog", &folder("two"), "").await.unwrap_err(), taken);
        assert_eq!(engine.create_proxy_site("api", 3000, Some("Blog.test")).await.unwrap_err(), taken);
        assert!(engine.create_proxy_site("api", 3000, Some("a.test; }")).await.is_err());
        assert!(engine.create_proxy_site("api", 3000, Some("localhost")).await.is_err());
        engine.create_proxy_site("api", 3000, None).await.unwrap();
        for bad in ["blog.test", "localhost", "a.test; }"] {
            assert!(engine.set_site_domain("api", Some(bad), &[], crate::engine::PublicHosts::KeepOrOff).await.is_err(), "{bad}");
        }
        assert_eq!(engine.config.get().sites.iter().map(|s| s.name.clone()).collect::<Vec<_>>(), ["myshop", "api"]);
    }
}
