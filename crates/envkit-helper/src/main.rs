//! envkit-helper: the privileged verbs.
//! Linux: run as root through pkexec (policy: packaging/linux/net.envkit.helper.policy).
//!   envkit-helper hosts-set [--electron-block] [--tld <label>] [--keep <name>]... [--domain <name>]... <name.test>...
//!                                             write the managed /etc/hosts block
//!   envkit-helper hosts-clear [--electron-block] [--keep <name>]...   remove it
//!   envkit-helper ca-install < ca.crt         add the CA (PEM on stdin) to the system store
//!   envkit-helper ca-remove                   take it out again
//!   envkit-helper bind-install <name> <src>   root-owned copy of a server binary with cap_net_bind_service
//!   envkit-helper bind-remove <name>
//!   envkit-helper pgvector-install <major>    the distro's pgvector package for that PostgreSQL
//!                                             major (apt/dnf/pacman/zypper; pgvector.rs);
//!                                             `--add-repository` (asked in the app first): add the
//!                                             PostgreSQL project's apt repository before it
//! Windows: run elevated (envkitd starts it directly when it is elevated itself, else through the
//! UAC prompt). The hosts verbs as above; the CA verbs work on the machine Root store:
//!   envkit-helper ca-install <file.crt>       certutil -addstore Root (the PEM is checked first)
//!   envkit-helper ca-remove <thumbprint>      certutil -delstore Root, that certificate only
//!   envkit-helper stop-leftovers [--pids <pid,...>] [--elevated-only] [--dry-run] (--defaults | <data dir>...)
//!                                             end an earlier EnvKit's services under <data dir>\services
//!                                             (databases: their clean shutdown; never runs a
//!                                             program from that folder; leftovers.rs)
//!   envkit-helper machine-path-remove [--root <data dir>]... [--install-dir <dir>]... --entry <entry>...
//!                                             take exactly those entries out of the SYSTEM Path
//!                                             (HKLM ...\Session Manager\Environment), each one
//!                                             re-checked as EnvKit's own folder first (one that
//!                                             isn't refuses the lot); WM_SETTINGCHANGE after
//!   envkit-helper repair-data-dir (<data dir> <user SID> | --defaults)
//!                                             make the data folder private to the user (and SYSTEM,
//!                                             Administrators); no junctions, owner checked
//!   envkit-helper nrpt-set <tld>              NRPT rule `.<tld>` -> 127.0.0.1 (EnvKit's DNS
//!                                             responder on port 53), tagged "EnvKit"; drops
//!                                             EnvKit's rules for other TLDs; never next to
//!                                             another tool's rule for the namespace (nrpt.rs)
//!   envkit-helper nrpt-remove <tld>           EnvKit's rule for `.<tld>` only
//!   envkit-helper nrpt-clear                  every NRPT rule EnvKit added (uninstall, Off)
//! macOS: run as root through the admin prompt (osascript `do shell script … with administrator
//! privileges`, envkit-core system_macos.rs), from inside the app bundle only. The hosts verbs as
//! above (with Electron's `::1` companion lines, then a resolver flush); the CA verbs work on the
//! System keychain:
//!   envkit-helper ca-install <file.crt>       security add-trusted-cert -d -r trustRoot
//!   envkit-helper ca-remove <sha1>            security delete-certificate -Z, that certificate only
//!   envkit-helper dns-flush                   dscacheutil + killall -HUP mDNSResponder
//!   envkit-helper resolver-set <tld> <port>   /etc/resolver/<tld> -> 127.0.0.1:<port> (EnvKit's
//!                                             DNS responder); never over another tool's file
//!   envkit-helper resolver-remove <tld>       remove it again, only when EnvKit wrote it
//!   envkit-helper resolver-clear              every resolver file EnvKit wrote (uninstall)
//! `--electron-block`: this build runs on the Electron app's data (migration.rs), so the names go
//! into Electron's own `# BEGIN envkit` block. `--tld <label>`: the TLD the user configured, when
//! it is not a reserved local one (one label, never a public TLD like `com`; lib.rs
//! validate_custom_tld). `--keep <name>`: a name the app still wants but this helper won't write
//! (a real domain): a line the block already has for it stays; none is ever added.
//! `--domain <name>`: one real internet name (`shop.com`) a site's Primary domain or alias holds
//! and the user confirmed in the window (envkit-core passes only those); any DNS name with a
//! letters-only TLD, never an IP address and never one of the domains EnvKit itself needs or a
//! name under one (lib.rs RESERVED_DOMAINS: envkit.net, github.com, githubusercontent.com,
//! nodejs.org, php.net, ...). One refused name refuses the whole write. Always the fixed system
//! paths; nothing else is configurable from the caller.

use envkit_helper::*;

#[cfg(target_os = "linux")]
fn main() {
    use std::io::Read;
    use std::path::Path;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !nix::unistd::geteuid().is_root() {
        eprintln!("envkit-helper: must run as root (through pkexec)");
        std::process::exit(77);
    }
    let roots = Roots::system();
    let res: Result<String, HelperError> = match args.first().map(String::as_str) {
        Some("hosts-set") => HostsArgs::parse(&args[1..]).and_then(|a| hosts_set_req(&roots, &a.request(false)?)).map(|c| format!("hosts updated: {c}")),
        Some("hosts-clear") => HostsArgs::parse(&args[1..]).and_then(|a| hosts_set_req(&roots, &a.request(true)?)).map(|c| format!("hosts cleared: {c}")),
        Some("ca-install") => {
            let mut pem = String::new();
            std::io::stdin().take(16 * 1024 + 1).read_to_string(&mut pem).map_err(|e| HelperError::Command(e.to_string())).and_then(|_| {
                ca_install(&roots, &pem, true).map(|p| format!("installed {}", p.display()))
            })
        }
        Some("ca-remove") => ca_remove(&roots, true).map(|r| format!("removed: {r}")),
        Some("bind-install") if args.len() == 3 => {
            bind_install(&roots, Path::new(&args[2]), &args[1], true).map(|p| format!("installed {}", p.display()))
        }
        Some("bind-remove") if args.len() == 2 => bind_remove(&roots, &args[1]).map(|r| format!("removed: {r}")),
        Some("pgvector-install") if args.len() == 2 => pgvector::pgvector_install(&args[1], false),
        Some("pgvector-install") if args.len() == 3 && args[2] == "--add-repository" => pgvector::pgvector_install(&args[1], true),
        _ => Err(HelperError::Invalid("unknown verb; see the source header".into())),
    };
    finish(res);
}

#[cfg(target_os = "macos")]
fn main() {
    use std::path::Path;
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !nix::unistd::geteuid().is_root() {
        eprintln!("envkit-helper: must run as root (through the administrator prompt)");
        std::process::exit(77);
    }
    let roots = MacRoots::system();
    let res: Result<String, HelperError> = match args.first().map(String::as_str) {
        Some("hosts-set") => HostsArgs::parse(&args[1..]).and_then(|a| mac_hosts_set_req(&roots, &a.request(false)?, true)).map(|c| format!("hosts updated: {c}")),
        Some("hosts-clear") => HostsArgs::parse(&args[1..]).and_then(|a| mac_hosts_set_req(&roots, &a.request(true)?, true)).map(|c| format!("hosts cleared: {c}")),
        Some("ca-install") if args.len() == 2 => mac_ca_install(&roots, Path::new(&args[1])).map(|_| "installed in the System keychain".to_string()),
        Some("ca-remove") if args.len() == 2 => mac_ca_remove(&roots, &args[1]).map(|n| format!("removed: {}", n > 0)),
        Some("dns-flush") if args.len() == 1 => flush_dns().map(|s| format!("flushed: {}", s.join(", "))),
        Some(verb @ ("resolver-set" | "resolver-remove")) => parse_resolver_args(verb, &args[1..]).and_then(|(tld, port)| {
            let changed = match port {
                Some(p) => resolver_set(&roots.resolver_dir, &tld, p)?,
                None => resolver_remove(&roots.resolver_dir, &tld)?,
            };
            // mDNSResponder reads /etc/resolver on its own; the flush drops a cached negative answer.
            if changed {
                let _ = flush_dns();
            }
            Ok(format!("{verb} {tld}: {}", if changed { "changed" } else { "unchanged" }))
        }),
        Some("resolver-clear") if args.len() == 1 => resolver_clear(&roots.resolver_dir).map(|removed| {
            if !removed.is_empty() {
                let _ = flush_dns();
            }
            format!("removed: {}", if removed.is_empty() { "none".to_string() } else { removed.join(", ") })
        }),
        _ => Err(HelperError::Invalid("unknown verb; see the source header".into())),
    };
    finish(res);
}

#[cfg(windows)]
fn is_elevated() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    // SAFETY: a token handle of this process, read into a correctly sized struct and closed.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let mut elev = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut len = 0u32;
        let ok = GetTokenInformation(token, TokenElevation, (&mut elev as *mut TOKEN_ELEVATION).cast(), std::mem::size_of::<TOKEN_ELEVATION>() as u32, &mut len);
        CloseHandle(token);
        ok != 0 && elev.TokenIsElevated != 0
    }
}

#[cfg(windows)]
fn main() {
    // No system error dialogs for this process or what it starts (certutil, icacls…): started
    // elevated through UAC, it inherits nothing from envkitd.
    envkit_platform::error_mode::quiet();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !is_elevated() {
        eprintln!("envkit-helper: must run elevated (as administrator)");
        std::process::exit(77);
    }
    let hosts = hosts_path();
    let res: Result<String, HelperError> = match args.first().map(String::as_str) {
        Some("hosts-set") => HostsArgs::parse(&args[1..]).and_then(|a| hosts_set_req(&hosts, &a.request(false)?)).map(|c| format!("hosts updated: {c}")),
        Some("hosts-clear") => HostsArgs::parse(&args[1..]).and_then(|a| hosts_set_req(&hosts, &a.request(true)?)).map(|c| format!("hosts cleared: {c}")),
        Some("ca-install") if args.len() == 2 => std::fs::read(&args[1])
            .map_err(|e| HelperError::Io(args[1].clone().into(), e))
            .and_then(|b| if b.len() > 16 * 1024 { Err(HelperError::Invalid("certificate file too large".into())) } else { Ok(String::from_utf8_lossy(&b).into_owned()) })
            .and_then(|pem| ca_install(&pem).map(|_| "installed in the machine Root store".to_string())),
        Some("ca-remove") if args.len() == 2 => ca_remove(&args[1]).map(|r| format!("removed: {r}")),
        Some("stop-leftovers") => stop_leftovers_verb(&args[1..]),
        Some("repair-data-dir") => repair_verb(&args[1..]),
        Some("machine-path-remove") => machine_path_verb(&args[1..]),
        Some(verb @ ("nrpt-set" | "nrpt-remove" | "nrpt-clear")) => nrpt_verb(verb, &args[1..]),
        _ => Err(HelperError::Invalid("unknown verb; see the source header".into())),
    };
    finish(res);
}

/// `nrpt-set <tld>` / `nrpt-remove <tld>` / `nrpt-clear` (nrpt.rs).
#[cfg(windows)]
fn nrpt_verb(verb: &str, args: &[String]) -> Result<String, HelperError> {
    let tld = parse_nrpt_args(verb, args)?;
    let rules = nrpt_list()?;
    let change = match (verb, tld.as_deref()) {
        ("nrpt-set", Some(t)) => plan_nrpt_set(&rules, t)?,
        (_, t) => plan_nrpt_remove(&rules, t)?,
    };
    nrpt_apply(&change)?;
    Ok(format!("{verb}: {}", if change.is_empty() { "unchanged".to_string() } else { format!("removed {}, added {}", change.remove.len(), change.add.as_deref().unwrap_or("none")) }))
}

/// `stop-leftovers [--pids <pid,...>] [--elevated-only] [--dry-run] (--defaults | <data dir>...)`.
#[cfg(windows)]
fn stop_leftovers_verb(args: &[String]) -> Result<String, HelperError> {
    use envkit_helper::leftovers;
    let flag = |f: &str| args.iter().any(|a| a == f);
    let pids_at = args.iter().position(|a| a == "--pids");
    let pids: Option<Vec<u32>> = match pids_at {
        Some(i) => Some(
            args.get(i + 1)
                .ok_or_else(|| HelperError::Invalid("--pids needs a list".into()))?
                .split(',')
                .map(|p| p.trim().parse::<u32>().map_err(|_| HelperError::Invalid(format!("{p:?} is not a pid"))))
                .collect::<Result<_, _>>()?,
        ),
        None => None,
    };
    let named: Vec<&String> = args.iter().enumerate().filter(|(i, a)| !a.starts_with("--") && pids_at.is_none_or(|p| *i != p + 1)).map(|(_, a)| a).collect();
    let roots: Vec<std::path::PathBuf> = if flag("--defaults") {
        leftovers::machine_default_roots().into_iter().filter(|r| r.join("services").join("manifest.json").is_file()).collect()
    } else if named.is_empty() {
        return Err(HelperError::Invalid("stop-leftovers needs --defaults or a data folder".into()));
    } else {
        named.iter().map(|r| leftovers::validate_root(r, false)).collect::<Result<_, _>>()?
    };
    if roots.is_empty() {
        return Ok("no EnvKit data folder here".into());
    }
    leftovers::stop_leftovers(&roots, pids.as_deref(), flag("--elevated-only"), flag("--dry-run"))
}

/// `repair-data-dir <data dir> <user SID>` or `repair-data-dir --defaults` (the installer: the
/// default data folders outside the user profiles, for the user at the desktop).
#[cfg(windows)]
fn repair_verb(args: &[String]) -> Result<String, HelperError> {
    use envkit_helper::leftovers;
    match args {
        [d] if d == "--defaults" => {
            let sid = leftovers::desktop_user_sid().ok_or_else(|| HelperError::Command("no user to repair the data folder for".into()))?;
            let users = leftovers::users_dir();
            // Each folder on its own: one that is refused (a junction, someone else's folder)
            // does not keep the next from being repaired; the run still fails, so the installer
            // tries again at the next update.
            let (mut done, mut failed) = (vec![], vec![]);
            for root in leftovers::machine_default_roots() {
                if leftovers::validate_root(&root.to_string_lossy(), true).is_ok() && leftovers::outside_profiles(&root, &users) {
                    match leftovers::repair_data_dir(&root, &sid) {
                        Ok(said) => done.push(said),
                        Err(e) => failed.push(e.to_string()),
                    }
                }
            }
            if !failed.is_empty() {
                done.extend(failed);
                return Err(HelperError::Command(done.join("\n")));
            }
            Ok(if done.is_empty() { "no data folder outside the user profiles".into() } else { done.join("\n") })
        }
        [d, sid] => leftovers::repair_data_dir(&leftovers::validate_root(d, true)?, sid),
        _ => Err(HelperError::Invalid("repair-data-dir needs <data dir> <user SID>, or --defaults".into())),
    }
}

/// `machine-path-remove`: the classic EnvKit's folders in the system Path (machine_path.rs).
#[cfg(windows)]
fn machine_path_verb(args: &[String]) -> Result<String, HelperError> {
    use envkit_helper::machine_path as mp;
    let req = mp::RemoveArgs::parse(args)?;
    let system_root = std::env::var_os("SystemRoot").map(std::path::PathBuf::from);
    let owners = req.owners(system_root.as_deref());
    let lookup = |n: &str| std::env::var(n).ok();
    let removed = mp::remove_entries(&mp::RegTarget::machine_path(), &req.entries, &owners, &lookup)?;
    if !removed.is_empty() {
        mp::broadcast_environment();
    }
    Ok(format!("removed {} of {} entr{}", removed.len(), req.entries.len(), if req.entries.len() == 1 { "y" } else { "ies" }))
}

fn finish(res: Result<String, HelperError>) {
    match res {
        Ok(msg) => println!("{msg}"),
        Err(e) => {
            eprintln!("envkit-helper: {e}");
            std::process::exit(1);
        }
    }
}
