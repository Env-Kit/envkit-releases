//! Reading the hosts file on every OS (writing it is the helper's job), and the list of names a
//! sync hands the helper.

/// The names a hosts sync writes, split by what the privileged helper takes. The helper refuses
/// the WHOLE request when one name fails its rule (envkit_helper::validate_hostname_for:
/// lower-case, a local TLD or the configured one), so a single share host (`<sub>.envkit.net`) or
/// a real domain used to leave every other name out of the hosts file too (#209).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HostsPlan {
    /// Lower-cased, de-duplicated, each one accepted by the helper.
    pub names: Vec<String>,
    /// Names the helper would refuse (a real domain, a TLD it won't take): never written by this
    /// build, worth telling the user. Still WANTED: a line the block already has for one (the
    /// Electron app wrote any name) is kept, not pruned ([`helper_args`] `--keep`).
    pub skipped: Vec<String>,
    /// Share hosts (`<sub>.envkit.net`): Electron mapped them to loopback so a share URL opened on
    /// this machine stayed local; the helper only maps local TLDs, so they resolve publicly and
    /// still reach the site through the tunnel. Left out without a warning.
    pub share: Vec<String>,
    /// The configured TLD when the helper has to be told about it (`--tld`): not one of its
    /// reserved local ones, and one it takes (envkit_helper::validate_custom_tld).
    pub tld: Option<String>,
    /// macOS: names under the TLD that EnvKit's DNS responder answers (dns_resolver.rs), moved out
    /// of `names` once `/etc/resolver/<tld>` points at it. Never written; a line the block already
    /// has for one stays (`--keep`), so the hosts file still works if the responder stops.
    pub resolved: Vec<String>,
    /// The part of `names` that is a site's own public Primary domain or alias (`shop.com`,
    /// envkit-releases#256): the helper takes these only with `--domain`, one by one.
    pub domains: Vec<String>,
    /// Names under a domain EnvKit itself needs (envkit_helper::RESERVED_DOMAINS: github.com,
    /// nodejs.org, ...), whoever asked for them: never written and never kept, so a line an older
    /// build (1.0.12) wrote for one is pruned on the next sync.
    pub refused: Vec<String>,
}

/// What a site name is to the hosts file and the certificates, the one rule the window and
/// envkitd share (shared/host-names.ts `classifyHost`, kept equal by
/// `host_classification_matches_the_renderer`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostKind {
    /// Under a local TLD or the configured one: written as is, nothing on the internet hidden.
    Local,
    /// A real internet name (`shop.com`): written only once the user confirmed it for the site.
    Public,
    /// Under a domain EnvKit itself needs: never written, never in a certificate.
    Reserved,
    /// Not a name the hosts file can hold (an IP address, a bare word, bad characters).
    Invalid,
}

impl HostKind {
    pub fn as_str(self) -> &'static str {
        match self {
            HostKind::Local => "local",
            HostKind::Public => "public",
            HostKind::Reserved => "reserved",
            HostKind::Invalid => "invalid",
        }
    }
}

/// The configured TLD when the helper takes it as a custom one (`dev`, `lan`), not a reserved one.
fn custom_tld(tld: &str) -> Option<String> {
    let tld = tld.trim().trim_matches('.').to_ascii_lowercase();
    (!envkit_helper::ALLOWED_TLDS.iter().any(|a| *a == tld) && envkit_helper::validate_custom_tld(&tld).is_ok()).then_some(tld)
}

/// [`HostKind`] of `name` (trimmed, lower-cased, without a trailing dot; a leading `*.` is judged
/// by the name under it) with `tld` the configured site TLD.
pub fn classify_host(name: &str, tld: &str) -> HostKind {
    let n = name.trim().trim_end_matches('.').to_ascii_lowercase();
    let n = n.strip_prefix("*.").unwrap_or(&n);
    if n.is_empty() {
        HostKind::Invalid
    } else if envkit_helper::validate_hostname_for(n, custom_tld(tld).as_deref()).is_ok() {
        HostKind::Local
    } else if envkit_helper::reserved_domain(n).is_some() {
        HostKind::Reserved
    } else if envkit_helper::validate_site_domain(n).is_ok() {
        HostKind::Public
    } else {
        HostKind::Invalid
    }
}

/// `tld`: the configured site TLD (`general.tld`), so `shop.dev` is written when it is `dev`.
pub fn plan<I: IntoIterator<Item = String>>(wanted: I, tld: &str) -> HostsPlan {
    plan_with_domains(wanted, tld, &[])
}

/// [`plan`], also writing the names in `own` that aren't local ones: what the sites' own
/// Primary domain and aliases hold (Site → Configuration; [`crate::settings::config::Config::site_domains`]).
/// Only those: a public name from anywhere else (an admin UI's host, a share host) stays out.
pub fn plan_with_domains<I: IntoIterator<Item = String>>(wanted: I, tld: &str, own: &[String]) -> HostsPlan {
    let share_suffix = format!(".{}", crate::sharing::share::SHARE_DOMAIN);
    let custom = custom_tld(tld);
    let mut p = HostsPlan::default();
    for raw in wanted {
        let n = raw.trim().trim_end_matches('.').to_ascii_lowercase();
        if n.is_empty() || p.names.contains(&n) || p.skipped.contains(&n) || p.share.contains(&n) || p.refused.contains(&n) {
            continue;
        }
        if envkit_helper::validate_hostname_for(&n, custom.as_deref()).is_ok() {
            p.names.push(n);
        } else if n.ends_with(&share_suffix) {
            p.share.push(n);
        } else if envkit_helper::reserved_domain(&n).is_some() {
            p.refused.push(n);
        } else if own.iter().any(|o| o.eq_ignore_ascii_case(&n)) && envkit_helper::validate_site_domain(&n).is_ok() {
            p.domains.push(n.clone());
            p.names.push(n);
        } else {
            p.skipped.push(n);
        }
    }
    // Only when a name needs it: the helper's argument list stays as it was for `.test`.
    p.tld = custom.filter(|t| p.names.iter().any(|n| n.ends_with(&format!(".{t}")) && envkit_helper::validate_hostname(n).is_err()));
    p
}

/// The helper's arguments for this plan: `hosts-set [--electron-block] [--tld <tld>]
/// [--keep <skipped>]... <names>...`, or `hosts-clear ...` when there is no name to write.
pub fn helper_args(plan: &HostsPlan, electron: bool) -> Vec<String> {
    let mut args = vec![if plan.names.is_empty() { "hosts-clear" } else { "hosts-set" }.to_string()];
    if electron {
        args.push("--electron-block".into());
    }
    if let Some(t) = plan.tld.as_ref().filter(|_| !plan.names.is_empty()) {
        args.extend(["--tld".to_string(), t.clone()]);
    }
    for k in plan.kept() {
        args.extend(["--keep".to_string(), k.clone()]);
    }
    if !plan.names.is_empty() {
        for d in &plan.domains {
            args.extend(["--domain".to_string(), d.clone()]);
        }
    }
    args.extend(plan.names.iter().filter(|n| !plan.domains.contains(n)).cloned());
    args
}

/// Why names under `tld` could never go in the hosts file, if so: what `set_tld` refuses with.
pub fn tld_refusal(tld: &str) -> Option<String> {
    (!envkit_helper::tld_writable(tld)).then(|| {
        format!(
            "\".{tld}\" can't be the site TLD: EnvKit couldn't add its names to the hosts file, so no site would open. Use .test (or .localhost, .local, .internal, .home.arpa), or one label of your own that isn't a public TLD, like .dev or .lan."
        )
    })
}

/// What to tell the user after switching to a TLD that is not reserved for local use (`dev` and
/// `app` are real internet TLDs): the names are written, but they shadow real sites.
pub fn tld_notice(tld: &str) -> Option<String> {
    let reserved = envkit_helper::validate_hostname(&format!("a.{tld}")).is_ok();
    (!reserved && envkit_helper::tld_writable(tld)).then(|| {
        format!(
            "\".{tld}\" isn't reserved for local use. EnvKit maps only your own sites' names, but a real website with the same name as one of them won't open on this computer while it does. .test never has that problem."
        )
    })
}

/// Electron's hostsFileHasAllEntries (Settings → hosts status, read-only): `missing` = wanted
/// names with no `127.0.0.1` line (and on macOS no `::1` line either), `extra` = names inside
/// an EnvKit block (Electron's `# BEGIN envkit` or this build's `# BEGIN envkit-next`) nothing
/// wants any more. Lines outside the blocks are the user's and never count as extra.
pub fn hosts_check(text: &str, names: &[String], with_v6: bool) -> (Vec<String>, Vec<String>) {
    let mut wanted: Vec<String> = names.iter().map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()).collect();
    wanted.dedup();
    let maps = |ip: &str, name: &str| {
        text.lines().any(|l| {
            let mut it = l.split('#').next().unwrap_or("").split_whitespace();
            it.next() == Some(ip) && it.next().is_some_and(|h| h.eq_ignore_ascii_case(name))
        })
    };
    let missing: Vec<String> = wanted.iter().filter(|n| !maps("127.0.0.1", n) || (with_v6 && !maps("::1", n))).cloned().collect();
    let mut extra: Vec<String> = vec![];
    let mut inside = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("# BEGIN envkit") {
            inside = true;
            continue;
        }
        if t.starts_with("# END envkit") {
            inside = false;
            continue;
        }
        if !inside {
            continue;
        }
        let tokens: Vec<&str> = line.split('#').next().unwrap_or("").split_whitespace().collect();
        if tokens.len() < 2 || !tokens[0].chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.') {
            continue;
        }
        for n in &tokens[1..] {
            let n = n.to_lowercase();
            if !wanted.contains(&n) && !extra.contains(&n) {
                extra.push(n);
            }
        }
    }
    (missing, extra)
}

/// The names inside the block a sync rewrites: Electron's `# BEGIN envkit` block once this build
/// runs on the Electron app's data (`electron`), else this build's own `# BEGIN envkit-next` one.
/// The other block is never written, so names in it never call for a sync.
pub fn owned_block_names(text: &str, electron: bool) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    let mut inside = false;
    for line in text.lines() {
        let t = line.trim();
        if t.starts_with("# BEGIN envkit") {
            let next = t.starts_with("# BEGIN envkit-next");
            inside = next != electron;
            continue;
        }
        if t.starts_with("# END envkit") {
            inside = false;
            continue;
        }
        if !inside {
            continue;
        }
        let tokens: Vec<&str> = line.split('#').next().unwrap_or("").split_whitespace().collect();
        if tokens.len() < 2 || !tokens[0].chars().all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.') {
            continue;
        }
        for n in &tokens[1..] {
            let n = n.to_ascii_lowercase();
            if !out.contains(&n) {
                out.push(n);
            }
        }
    }
    out
}

/// Names in the owned block that nothing wants any more (a removed site, an older project, a
/// share host Electron wrote): a sync that runs anyway drops them. `names`: every name still
/// wanted, the plan's `skipped` ones included ([`HostsPlan::wanted`]) — the helper keeps those.
pub fn stale_names(text: &str, names: &[String], electron: bool) -> Vec<String> {
    owned_block_names(text, electron).into_iter().filter(|n| !names.iter().any(|w| w.eq_ignore_ascii_case(n))).collect()
}

impl HostsPlan {
    /// Every name a sync leaves in the block: the ones it writes, then the ones it only keeps.
    pub fn wanted(&self) -> Vec<String> {
        self.names.iter().chain(self.kept()).cloned().collect()
    }

    /// Names a sync leaves in the block as they are, never writing them: skipped and resolved.
    pub fn kept(&self) -> impl Iterator<Item = &String> {
        self.skipped.iter().chain(&self.resolved)
    }

    /// This plan once EnvKit's DNS responder answers every name under `tld`: those names leave
    /// `names` (no write, no prompt for them) and are only kept in the block.
    pub fn served_by_resolver(&self, tld: &str) -> HostsPlan {
        let suffix = format!(".{}", tld.trim().trim_matches('.').to_ascii_lowercase());
        let (mut resolved, names): (Vec<String>, Vec<String>) = self.names.iter().cloned().partition(|n| n.ends_with(&suffix));
        resolved.extend(self.resolved.iter().filter(|n| !resolved.contains(n)).cloned().collect::<Vec<_>>());
        let tld = self.tld.clone().filter(|t| names.iter().any(|n| n.ends_with(&format!(".{t}"))));
        HostsPlan { names, resolved, tld, ..self.clone() }
    }
}

#[cfg(test)]
mod tests {
    use super::{helper_args, hosts_check, plan, stale_names, tld_refusal};

    fn strs(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_plan_keeps_every_name_the_helper_takes() {
        // What a real config produced (#209): a capitalised site name, share hosts, a custom
        // .dev domain and an underscore next to plain names. Before, the helper got all of them
        // and refused the lot.
        // `my_app.test` is written: the Electron app allowed `_` in a site name, so refusing it
        // would drop its line on the first sync after switching. `api.example.dev` is still not written
        // while the TLD is `test`, but it is kept (see the next tests).
        let wanted = ["shop.test", "shopToGo.test", "demoapp.envkit.net", "my_app.test", "api.example.dev", "pgadmin.test", "Shop.test", "phpmyadmin.test."];
        let p = plan(wanted.iter().map(|s| s.to_string()), "test");
        assert_eq!(p.names, ["shop.test", "shoptogo.test", "my_app.test", "pgadmin.test", "phpmyadmin.test"]);
        assert_eq!(p.share, ["demoapp.envkit.net"]);
        assert_eq!(p.skipped, ["api.example.dev"]);
        assert_eq!(p.tld, None);
        // And the helper's own renderer takes exactly that list.
        assert!(envkit_helper::render_hosts_for("127.0.0.1 localhost\n", &p.names, false, true).is_ok());
        assert!(envkit_helper::render_hosts_for("127.0.0.1 localhost\n", &strs(&wanted), false, true).is_err(), "the raw list is what failed");
        assert_eq!(helper_args(&p, true), strs(&["hosts-set", "--electron-block", "--keep", "api.example.dev", "shop.test", "shoptogo.test", "my_app.test", "pgadmin.test", "phpmyadmin.test"]));
    }

    #[test]
    fn a_sites_own_public_domain_is_written_with_domain() {
        // envkit-releases#256: Primary domain `example.com` + alias `www.example.com` were
        // skipped ("EnvKit can't add ... to the hosts file"). Now written, and only those: a
        // public name no site typed (an admin UI host) and the share host stay out.
        let own = strs(&["example.com", "www.example.com", "*.example.com"]);
        let wanted = strs(&["example.com", "WWW.example.com", "pma.example.org", "x.envkit.net", "shop.test"]);
        let p = super::plan_with_domains(wanted, "test", &own);
        assert_eq!(p.names, ["example.com", "www.example.com", "shop.test"]);
        assert_eq!(p.domains, ["example.com", "www.example.com"]);
        assert_eq!(p.skipped, ["pma.example.org"]);
        assert_eq!(p.share, ["x.envkit.net"]);
        let args = helper_args(&p, false);
        assert_eq!(args, strs(&["hosts-set", "--keep", "pma.example.org", "--domain", "example.com", "--domain", "www.example.com", "shop.test"]));
        // The helper takes exactly these arguments.
        let parsed = envkit_helper::HostsArgs::parse(&args[1..]).unwrap();
        let out = envkit_helper::render_hosts_req("", &parsed.request(false).unwrap(), false, "
").unwrap();
        assert!(out.contains("127.0.0.1	example.com
") && out.contains("127.0.0.1	www.example.com
"), "{out}");
        // Not a site's own any more (the field cleared): skipped, and a prune drops its line.
        let p = super::plan_with_domains(strs(&["shop.test"]), "test", &[]);
        assert_eq!(stale_names(&out, &p.wanted(), false), ["example.com", "www.example.com"]);
        // A name the helper would refuse anyway (an IP, the app's own domain) is never a domain.
        let p = super::plan_with_domains(strs(&["10.0.0.1", "api.envkit.net"]), "test", &strs(&["10.0.0.1", "api.envkit.net"]));
        assert!(p.domains.is_empty());
        assert_eq!(p.skipped, ["10.0.0.1"]);
    }

    #[test]
    fn a_domain_envkit_needs_is_never_written_and_its_old_line_goes() {
        // Review of envkit-releases#256: a cloned project's envkit.json set the domain github.com
        // and the alias objects.githubusercontent.com. Even confirmed for a site, they are refused
        // (not skipped: a skipped name keeps its line), so 1.0.12's line for one is pruned.
        let own = strs(&["github.com", "objects.githubusercontent.com", "shop.com"]);
        let p = super::plan_with_domains(strs(&["GitHub.com.", "objects.githubusercontent.com", "shop.com", "shop.test"]), "test", &own);
        assert_eq!(p.refused, ["github.com", "objects.githubusercontent.com"]);
        assert_eq!(p.domains, ["shop.com"]);
        assert!(p.skipped.is_empty());
        let args = helper_args(&p, false);
        assert!(!args.iter().any(|a| a.contains("github")), "{args:?}");
        // The helper takes the arguments (one refused --domain would refuse them all).
        let parsed = envkit_helper::HostsArgs::parse(&args[1..]).unwrap();
        envkit_helper::render_hosts_req("", &parsed.request(false).unwrap(), false, "
").unwrap();
        let old = format!("{}
127.0.0.1	github.com
127.0.0.1	shop.com
127.0.0.1	shop.test
{}
", envkit_helper::BLOCK_BEGIN, envkit_helper::BLOCK_END);
        assert_eq!(stale_names(&old, &p.wanted(), false), ["github.com"]);
    }

    #[test]
    fn host_classification_matches_the_renderer() {
        // shared/host-names.ts classifyHost runs the same cases (host-names.test.ts).
        let cases: serde_json::Value = serde_json::from_str(include_str!("../../../../shared/host-classification-cases.json")).unwrap();
        for c in cases["cases"].as_array().unwrap() {
            let (name, tld, kind) = (c[0].as_str().unwrap(), c[1].as_str().unwrap(), c[2].as_str().unwrap());
            assert_eq!(super::classify_host(name, tld).as_str(), kind, "{name} (tld {tld})");
        }
        // The renderer's copy of the list names every reserved domain.
        let list: Vec<&str> = cases["reserved"].as_array().unwrap().iter().filter_map(|v| v.as_str()).collect();
        assert_eq!(list, envkit_helper::RESERVED_DOMAINS);
    }

    #[test]
    fn the_configured_tld_is_written() {
        // `general.tld = "dev"` in the Electron app. Every site name was skipped.
        let p = plan(strs(&["shop.dev", "my_app.dev", "pgadmin.test", "api.example.com", "x.app"]), ".Dev");
        assert_eq!(p.names, ["shop.dev", "my_app.dev", "pgadmin.test"]);
        assert_eq!(p.skipped, ["api.example.com", "x.app"]);
        assert_eq!(p.tld.as_deref(), Some("dev"));
        let args = helper_args(&p, false);
        assert_eq!(args, strs(&["hosts-set", "--tld", "dev", "--keep", "api.example.com", "--keep", "x.app", "shop.dev", "my_app.dev", "pgadmin.test"]));
        // The helper's own parser and renderer take exactly these arguments.
        let parsed = envkit_helper::HostsArgs::parse(&args[1..]).unwrap();
        let out = envkit_helper::render_hosts_req("", &parsed.request(false).unwrap(), false, "\n").unwrap();
        assert!(out.contains("127.0.0.1\tshop.dev\n") && out.contains("127.0.0.1\tmy_app.dev\n"), "{out}");
        // A TLD the helper refuses is never passed: its names are skipped (and kept), not fatal.
        let p = plan(strs(&["shop.com", "pgadmin.test"]), "com");
        assert_eq!((p.names, p.skipped, p.tld), (strs(&["pgadmin.test"]), strs(&["shop.com"]), None));
        // No name under it (only tool hosts): no --tld.
        assert_eq!(plan(strs(&["pgadmin.test"]), "dev").tld, None);
        // Nothing to write, something to keep: hosts-clear with the keep list.
        let p = plan(strs(&["api.example.com"]), "test");
        assert_eq!(helper_args(&p, true), strs(&["hosts-clear", "--electron-block", "--keep", "api.example.com"]));
    }

    #[test]
    fn an_adopted_block_loses_no_wanted_name() {
        // End to end through the helper's renderer: the Electron app's block with an
        // underscore name, a custom-TLD name, a real domain and a removed site's name.
        let text = "127.0.0.1 localhost\n\n# BEGIN envkit\n127.0.0.1 my_app.dev\n127.0.0.1 shop.dev\n127.0.0.1 api.example.com\n127.0.0.1 removed.dev\n# END envkit\n";
        let p = plan(strs(&["my_app.dev", "shop.dev", "api.example.com"]), "dev");
        assert_eq!(stale_names(text, &p.wanted(), true), ["removed.dev"], "a skipped name is not stale");
        let parsed = envkit_helper::HostsArgs::parse(&helper_args(&p, true)[1..]).unwrap();
        let out = envkit_helper::render_hosts_req(text, &parsed.request(false).unwrap(), false, "\n").unwrap();
        assert_eq!(out, "127.0.0.1 localhost\n\n# BEGIN envkit\n127.0.0.1 my_app.dev\n127.0.0.1 shop.dev\n127.0.0.1 api.example.com\n# END envkit\n");
        assert!(stale_names(&out, &p.wanted(), true).is_empty());
        // The same block under a TLD the helper refuses: nothing is written, nothing is lost.
        let com = text.replace(".dev", ".com");
        let p = plan(strs(&["my_app.com", "shop.com", "api.example.com"]), "com");
        let parsed = envkit_helper::HostsArgs::parse(&helper_args(&p, true)[1..]).unwrap();
        let out = envkit_helper::render_hosts_req(&com, &parsed.request(true).unwrap(), false, "\n").unwrap();
        assert_eq!(out, com.replace("127.0.0.1 removed.com\n", ""));
    }

    #[test]
    fn a_tld_that_cant_be_written_is_refused_with_the_reason() {
        for ok in ["test", "localhost", "home.arpa", "dev", "app", "lan", "dev.local"] {
            assert_eq!(tld_refusal(ok), None, "{ok}");
        }
        for bad in ["com", "io", "example.com", "co.uk", "d_v"] {
            assert!(tld_refusal(bad).is_some_and(|m| m.contains(&format!("\".{bad}\""))), "{bad}");
            assert_eq!(super::tld_notice(bad), None, "refused, so nothing to add: {bad}");
        }
        // Written, but not reserved for local use: said once, when it is chosen.
        for real in ["dev", "app", "lan"] {
            assert!(super::tld_notice(real).is_some_and(|m| m.contains(&format!("\".{real}\""))), "{real}");
        }
        for reserved in ["test", "localhost", "home.arpa", "dev.local"] {
            assert_eq!(super::tld_notice(reserved), None, "{reserved}");
        }
    }

    #[test]
    fn stale_names_come_from_the_owned_block_only() {
        let text = "127.0.0.1 mine.test\n# BEGIN envkit\n127.0.0.1 a.test\n::1 a.test\n127.0.0.1 old.test\n# END envkit\n# BEGIN envkit-next (managed by EnvKit; edits inside are replaced)\n127.0.0.1\tnext.test\n# END envkit-next\n";
        let want = vec!["a.test".to_string()];
        assert_eq!(stale_names(text, &want, true), ["old.test"]);
        assert_eq!(stale_names(text, &want, false), ["next.test"]);
        assert!(stale_names(text, &["A.test".into(), "old.test".into()], true).is_empty());
    }

    #[test]
    fn missing_and_extra_like_hosts_ts() {
        let text = "127.0.0.1 localhost\n127.0.0.1 mine.test # the user's\n# BEGIN envkit\n127.0.0.1 a.test\n127.0.0.1 gone.test\n# END envkit\n# BEGIN envkit-next (managed)\n127.0.0.1 B.test old.test\n# END envkit-next\n";
        let names = vec!["a.test".to_string(), "b.test".to_string(), "c.test".to_string(), "mine.test".to_string()];
        let (missing, extra) = hosts_check(text, &names, false);
        assert_eq!(missing, ["c.test"]);
        assert_eq!(extra, ["gone.test", "old.test"]);
        let (missing, _) = hosts_check(text, &names[..1], true);
        assert_eq!(missing, ["a.test"], "macOS also wants the ::1 line");
        assert_eq!(hosts_check("", &[], false), (vec![], vec![]));
    }
}
