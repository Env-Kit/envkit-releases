//! Which installed PHP a site runs on. One rule for everything EnvKit runs for a site: its pages
//! (nginx, Apache, Caddy), Artisan, Composer, Tinker, queue workers, the scheduler, Reverb,
//! Octane, its own processes, cron jobs, scripts, project tasks, terminals and `doctor_site`.
//!
//! - No version set: the default PHP.
//! - The version that is installed: that one.
//! - A short version (`8.3`): the default PHP when it is an 8.3, else the newest installed 8.3.x.
//!   It is stored as that full version with the next apply ([`short_pins`]), so what compares
//!   versions as text (pools, ports, the version list) agrees.
//! - Any other version is missing, a near one too (`8.3.2` is not `8.3.20`):
//!   - a command that works on the project or its data (Artisan, Tinker, Composer from the command
//!     line, Prepare, installing Reverb or Octane) is refused with [`missing_refusal`];
//!   - what keeps the site going (its pages and everything in the background) and what only gives
//!     a command a PATH (a terminal, a task, a script) goes on with the default PHP, and says so
//!     with [`missing_note`]: background programs once in their own log, the rest where the user
//!     reads the output.

/// What a site's stored PHP version means here.
#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    Default,
    Installed(String),
    Missing(String),
}

/// `installed`: every installed version, the default last (`Engine::php_versions_all`).
pub fn choose(installed: &[String], pin: Option<&str>) -> Choice {
    match pin.map(str::trim).filter(|p| !p.is_empty()) {
        None => Choice::Default,
        Some(p) => pin_match(installed, p).map_or_else(|| Choice::Missing(p.to_string()), |v| Choice::Installed(v.clone())),
    }
}

/// The installed version a pin (`8.3`, `8.3.12`) names; `installed` has the default last.
/// Linux's own PHPs are installed by minor version (`8.4`), and a full version names those.
pub fn pin_match<'a>(installed: &'a [String], pin: &str) -> Option<&'a String> {
    let pin = pin.trim();
    let of_branch = |v: &&String| v.starts_with(&format!("{pin}."));
    let numbers = |v: &str| v.split(['.', '-']).map(|n| n.parse::<u32>().unwrap_or(0)).collect::<Vec<_>>();
    installed
        .iter()
        .find(|v| *v == pin)
        .or_else(|| installed.last().filter(of_branch))
        .or_else(|| installed.iter().filter(of_branch).max_by_key(|v| numbers(v)))
        .or_else(|| installed.iter().find(|v| v.matches('.').count() == 1 && pin.starts_with(&format!("{v}."))))
}

/// The sites whose stored version names an installed one by another text: (site, full version).
pub fn short_pins(sites: &[crate::settings::config::Site], installed: &[String]) -> Vec<(String, String)> {
    let full = |s: &crate::settings::config::Site| match choose(installed, s.php.as_deref()) {
        Choice::Installed(v) if s.php.as_deref() != Some(v.as_str()) => Some((s.name.clone(), v)),
        _ => None,
    };
    sites.iter().filter_map(full).collect()
}

/// Why a command is not run: the site's version isn't there, and another one is not what was asked.
pub fn missing_refusal(site: &str, pin: &str) -> String {
    format!("PHP {pin} is not installed, and {site} is set to it. Install it from Services → PHP, or pick another PHP version for the site.")
}

/// What is said when the site goes on without its version.
pub fn missing_note(site: &str, pin: &str, runs_on: &str) -> String {
    format!("PHP {pin} is not installed, and {site} is set to it, so this runs on the default PHP {runs_on}. Install it from Services → PHP, or pick another PHP version for the site.")
}

/// What an uninstall says about the sites that were set to the version. `default`: the PHP that is
/// left, None when there is none.
pub fn uninstalled_note(sites: &[String], version: &str, default: Option<&str>) -> String {
    let (are, they, one) = if sites.len() == 1 { ("is", "it runs", "the site's page") } else { ("are", "they run", "each site's page") };
    let now = default.map_or_else(|| "and no other PHP is installed".to_string(), |d| format!("so {they} on the default PHP {d}"));
    format!("{} {are} set to PHP {version}, which is no longer installed, {now}. Pick another version on {one}, or install PHP {version} again.", sites.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_stored_version_means() {
        let full = |v: &str| Choice::Installed(v.into());
        let missing = |v: &str| Choice::Missing(v.into());
        // The default is the last one.
        let here = ["8.3.9", "8.3.12", "8.4.27-1", "8.4.3", "8.5.1"].map(String::from);
        for (pin, want) in [
            (None, Choice::Default),
            (Some(""), Choice::Default),
            (Some(" "), Choice::Default),
            (Some("8.3.9"), full("8.3.9")),
            (Some(" 8.3.9 "), full("8.3.9")),
            (Some("8.3"), full("8.3.12")),
            (Some("8.4"), full("8.4.27-1")),
            (Some("8.5"), full("8.5.1")),
            (Some("8"), full("8.5.1")),
            (Some("8.3.1"), missing("8.3.1")),
            (Some("8.2"), missing("8.2")),
            (Some("8.2.30"), missing("8.2.30")),
            (Some("7.4.33"), missing("7.4.33")),
        ] {
            assert_eq!(choose(&here, pin), want, "{pin:?}");
        }
        // The default PHP comes before a newer one of its branch.
        assert_eq!(choose(&["8.3.20", "8.3.12"].map(String::from), Some("8.3")), full("8.3.12"));
        // Linux's own PHPs.
        let distro = ["8.2", "8.4"].map(String::from);
        assert_eq!(choose(&distro, Some("8.2.30")), full("8.2"));
        assert_eq!(choose(&distro, Some("8.3.1")), missing("8.3.1"));
        assert_eq!(choose(&[], Some("8.3")), missing("8.3"));
    }
}
