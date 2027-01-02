//! Error reporting to the analytics backend (Electron's main/error-reporter.ts): `error` events
//! for the daemon's own errors (tracing ERROR lines, panics, failed window ops: what Electron's
//! console.error tee, uncaughtException and the IPC handler logs give), the window shell's, and
//! the renderer's (diagnostics.report). Expected conditions never page: the same BENIGN_RE and
//! NODE_WARNING_RE as Electron, copied from there into benign_re.json (the
//! few alternatives with a lookaround go through fancy-regex). Then a dedup window (same source +
//! first line within 10 minutes) and a rate limit (8 per 5 minutes).
//!
//! Gate: `telemetry::error_reporting_enabled()` (ENVKIT_NO_TELEMETRY, ENVKIT_NO_ERROR_REPORTING;
//! a dev build only with ENVKIT_TELEMETRY_FORCE=1 and ENVKIT_ERROR_REPORT_FORCE=1).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::base::sync::Lock;
use crate::app::telemetry;

const MAX_MESSAGE: usize = 1800;
const MAX_STACK: usize = 1000;
const DEDUP_WINDOW: Duration = Duration::from_secs(10 * 60);
const RATE_WINDOW: Duration = Duration::from_secs(5 * 60);
const MAX_SENDS: usize = 8;

/// ErrorReport.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Where it came from: console.error, uncaughtException, renderer:<source>, …
    pub source: String,
    pub message: String,
    pub stack: Option<String>,
    pub component_stack: Option<String>,
    pub url: Option<String>,
}

// ── the filters ──────────────────────────────────────────────────────────────

struct Filters {
    plain: Option<regex::Regex>,
    fancy: Vec<fancy_regex::Regex>,
    node_warning: Option<regex::Regex>,
    /// Alternatives neither engine compiles (the test lists them; none is expected).
    #[cfg_attr(not(test), allow(dead_code))]
    broken: Vec<String>,
}

fn filters() -> &'static Filters {
    static F: OnceLock<Filters> = OnceLock::new();
    F.get_or_init(|| {
        let spec: Value = serde_json::from_str(include_str!("benign_re.json")).unwrap_or(Value::Null);
        let alts: Vec<String> = spec["benign"]["alternatives"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
        let (mut plain, mut fancy, mut broken) = (Vec::new(), Vec::new(), Vec::new());
        for a in alts {
            if regex::Regex::new(&a).is_ok() {
                plain.push(a);
            } else if let Ok(r) = fancy_regex::RegexBuilder::new(&format!("(?i){a}")).backtrack_limit(200_000).build() {
                fancy.push(r);
            } else {
                broken.push(a);
            }
        }
        let joined = plain.iter().map(|a| format!("(?:{a})")).collect::<Vec<_>>().join("|");
        let plain = regex::RegexBuilder::new(&joined).case_insensitive(true).size_limit(256 << 20).dfa_size_limit(64 << 20).build().ok();
        let nw = spec["nodeWarning"]["source"].as_str().unwrap_or_default();
        let node_warning = regex::RegexBuilder::new(nw).case_insensitive(true).build().ok();
        if !broken.is_empty() {
            tracing::warn!("error-reporter: {} benign pattern(s) don't compile here", broken.len());
        }
        Filters { plain, fancy, node_warning, broken }
    })
}

/// BENIGN_RE.test.
pub fn is_benign(text: &str) -> bool {
    // data_dir::unreadable_folder: a check that failed, whatever the system's reason in it says.
    if text.contains(crate::app::data_dir::UNREADABLE_FOLDER) {
        return false;
    }
    let f = filters();
    f.plain.as_ref().is_some_and(|r| r.is_match(text)) || f.fancy.iter().any(|r| r.is_match(text).unwrap_or(false)) || rust_benign(text) || agent_benign(text) || refusal_benign(text) || shown_answer_benign(text) || caller_input_benign(text) || dev_port_refusal(text) || same_web_port_refusal(text) || own_port_refusal(text) || user_input_benign(text) || apache_custom_file_refusal(text) || port_held_benign(text) || database_step_benign(text) || start_failure_benign(text)
}

/// What the user typed or picked is wrong, and the window says what: a refused nginx value, a
/// Custom config vhost or a site's rewrite rules nginx can't read, a Redis setting Redis refuses,
/// a damaged backup file, a snapshot of a database with a broken view, a php.ini in UTF-16, a share
/// while Vite runs or while the project can't be read, or for an email list with a mistake (its text
/// names the address, which is never sent). EnvKit's own files still report, and so does
/// nginx's "is not allowed here" anywhere (a config EnvKit may have broken).
fn user_input_benign(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    if text.contains("is not allowed here") {
        return false;
    }
    R.get_or_init(|| {
        let p = r"^(?:Error occurred in handler for '[^'\n]*': Error: )?";
        let alts = [
            // Engine::save_nginx_settings.
            format!(r"{p}Invalid nginx (?:value for|HTTPS? port) [^\n]+ — use a whole number "),
            format!(r"{p}Invalid Redis (?:value for|port)[^\n]* — use "),
            // lan::envkit_port: a LAN port or a proxy site's port.
            format!(r"{p}Port \d+ is already used by EnvKit \([a-z_]+\)\. Pick another port\."),
            r"nginx: \[emerg\] [^\n]+ in [^\n]*[\\/]conf[\\/]nginx[\\/]custom[\\/][^\\/\n]+\.conf:\d+".to_string(),
            // Engine::restart_check, any web server.
            r#"The Custom config vhost of site "[^"\n]+" \([^\n]+\) is the cause\. Fix that file, or turn off Custom config for that site, then restart again\."#.to_string(),
            r#"^Error occurred in handler for 'envkit:sites:setRewrite': Error: (?s:.*)nginx: \[emerg\] (?:unknown directive|invalid number of arguments|invalid parameter|invalid value|unexpected|unknown "[^"\n]+" variable|directive "[^"\n]+" (?:is not terminated|has no opening))"#.to_string(),
            r"\*\*\* FATAL CONFIG FILE ERROR \(Redis [^)\n]*\) \*\*\*(?s:.*)>>> '(?:maxmemory|maxmemory-policy|requirepass) ".to_string(),
            // site_backup::restore.
            format!(r"{p}The backup file [^\n]+ is damaged or incomplete, so it can't be restored\. "),
            format!(r"{p}Couldn't unpack [^\n]+ from the backup \([^\n]*Invalid checksum\)\. Nothing was changed\."),
            // Site → Backups: one at a time, and the folder picked for the automatic one.
            format!(r"{p}A backup or restore of [^\n]+ is running\. Try again when it is done\."),
            format!(r"{p}The backup folder [^\n]+ (?:isn't there|doesn't answer)\. "),
            format!(r"{p}[^\n]+ is (?:inside a site's folder \([^\n]+\)|a site's folder)\. Choose a folder outside of your sites\."),
            // share_vite::Refused, and share_local's site_refusal (a drive that is gone, a held file).
            format!(r"{p}(?:The share was stopped\. )?Vite is running, but its files are not public\. "),
            format!(r"{p}EnvKit couldn't change [^\n]+ Check that no other program holds the file, then share again\."),
            format!(r"{p}(?:The share was stopped\. )?EnvKit can't read [^\n]+, so it doesn't know which developer pages to hide"),
            // share_tunnel::mail_list and share_local's MAIL_QUICK_ONLY.
            format!(r"{p}(?:This is not an email address: |The list takes up to \d+ email addresses\.|The email list works with a Cloudflare quick tunnel\.)"),
            // db_snapshots: a view or table the user's database lost, or a server that isn't there.
            // A folder EnvKit can't write or an option it got wrong still reports.
            format!(r"{p}The snapshot failed, so nothing was dropped: (?s:.*)(?:\b(?:1146|1356|1449|1932|2002|2003|2006|2013)\b|Can't connect to |connection to server [^\n]+ failed: |No space left on device|\(os error 112\))"),
            format!(r#"{p}Snapshot \S+ of "[^"\n]+" can't be restored: the dump ends before the database does"#),
            format!(r"{p}(?:MySQL|MariaDB) \S+ is not set up in EnvKit\."),
            // php_ini.
            format!(r"{p}[^\n]+: it is saved as UTF-16, so EnvKit left it alone\."),
            // data_dir::check_existing: the picked folder. Electron's pattern has other wording.
            format!(r"{p}That folder (?:does not exist\. Pick the data folder |doesn't look like an EnvKit data directory \()"),
        ];
        regex::Regex::new(&alts.map(|a| format!("(?:{a})")).join("|")).ok()
    })
    .as_ref()
    .is_some_and(|r| r.is_match(text))
}

/// A line Apache can't read in a file of its custom folder: the user's own, as nginx's in
/// [`user_input_benign`]. A directive Apache doesn't know (a module EnvKit didn't load), one in
/// the wrong place and a certificate it can't use may be EnvKit's doing: those still report.
fn apache_custom_file_refusal(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r"Apache refused the new config: (?:[^\n]*\n)*?(?:[^\n]*: )?Syntax error on line \d+ of [^\n]*[\\/]conf[\\/]apache[\\/]custom[\\/][^\\/\n]+\.conf:\s*(\S[^\n]*)").ok())
        .as_ref()
        .and_then(|r| r.captures(text))
        .is_some_and(|c| !c[1].starts_with("Invalid command ") && !c[1].starts_with("SSL") && !c[1].contains("not allowed here") && !c[1].contains("cannot occur within"))
}

/// A web server switch or a port save that failed only because the user's own program (or Windows)
/// has the port: the reason itself is skipped, and behind these two sentences it was reported.
/// Any other reason next to it still reports, and so does a switch that couldn't go back.
fn port_held_benign(text: &str) -> bool {
    static R: OnceLock<Option<[regex::Regex; 2]>> = OnceLock::new();
    let Some([wrapper, held]) = R.get_or_init(|| {
        let p = r"^(?:Error occurred in handler for '[^'\n]*': Error: )?";
        Some([
            regex::Regex::new(&format!(r"{p}(?:[^\n:]+ didn't start, so the web server stays [^\n:]+: |The ports are saved, but not every service came back on them:\n\n)")).ok()?,
            regex::Regex::new(r"^(?:[^\n:]+ didn't start on port [\d, ]+: )?port \d+ is in use by (?:another program\. |Windows itself \(the System process, PID 4: |pid [^\n]+, which is not part of EnvKit\. )[^\n]*$").ok()?,
        ])
    }) else {
        return false;
    };
    wrapper.find(text).is_some_and(|m| text[m.end()..].split("\n\n").all(|reason| held.is_match(reason)))
}

/// The Database step of a new or prepared site (`Engine::ensure_running`), stopped by a start that
/// isn't reported on its own: the user's own server has the port.
fn database_step_benign(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    let Some(step) = R.get_or_init(|| regex::Regex::new(r"^(?:Error occurred in handler for '[^'\n]*': Error: )?Database failed: (port \d+ is in use by [^\n]+)$").ok()) else {
        return false;
    };
    step.captures(text).is_some_and(|c| is_benign(&c[1]))
}

/// A change that went through while its service then did not start ("The Redis settings are saved,
/// but Redis did not start: <why>", engine.rs saved_but_down), and Reload all's list of them: reported
/// unless every reason in it is one that isn't reported on its own.
fn start_failure_benign(text: &str) -> bool {
    static R: OnceLock<Option<[regex::Regex; 2]>> = OnceLock::new();
    let Some([head, line]) = R.get_or_init(|| {
        Some([
            regex::Regex::new(r"^(?:Error occurred in handler for '[^'\n]*': Error: )?(?:Everything was reloaded, but not every service came back:\n\n)?").ok()?,
            regex::Regex::new(r"^[^\n:]+ did not start: ").ok()?,
        ])
    }) else {
        return false;
    };
    let rest = head.find(text).map_or(text, |m| &text[m.end()..]);
    rest.split("\n\n").all(|l| line.find(l).is_some_and(|m| is_benign(&l[m.end()..])))
}

/// Settings → Ports refusing one port for a web server's HTTP and HTTPS
/// (`web_server::same_http_https_port`): the user's own input, and the answer says what to do.
fn same_web_port_refusal(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r"^Error occurred in handler for 'envkit:ports:set': Error: (?:Nginx|Apache|Caddy|FrankenPHP) HTTP port \d+ is also (?:Nginx|Apache|Caddy|FrankenPHP) HTTPS's port\. Pick another port for \w+ in Settings → Ports\.$").ok())
        .as_ref()
        .is_some_and(|r| r.is_match(text))
}

/// Settings → Ports, or MySQL's Settings tab, refusing a port another of EnvKit's services has
/// (`Engine::ports_set`, `Engine::save_mysql_settings`): the user's own input, and the answer says
/// what to do.
fn own_port_refusal(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r"^Error occurred in handler for 'envkit:(?:ports:set|mysql:saveSettings)': Error: [^\n:]+ port \d+ is also [^\n:]+'s port\. Pick another port for [^\n:]+\.$").ok()).as_ref().is_some_and(|r| r.is_match(text))
}

/// Site → Run refusing a dev server port below 1024 (`engine::dev_port_out_of_range`).
fn dev_port_refusal(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    R.get_or_init(|| regex::Regex::new(r"^(?:Error occurred in handler for '[^'\n]*': Error: )?Port \d+ is outside the range for a dev server\. ").ok()).as_ref().is_some_and(|r| r.is_match(text))
}

/// Answers the window shows that only the user (or their machine) can act on.
fn shown_answer_benign(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    R.get_or_init(|| {
        let p = r"^(?:Error occurred in handler for '[^'\n]*': Error: )?";
        let alts = [
            // Laravel for Rust or Go on a Linux without git or curl: the answer has the command.
            format!(r"{p}Git failed: (?:git|curl|git and curl) {}", regex::escape(crate::services::build_tools::LINUX_CLI_TOOLS)),
            // nvm-windows' administrator prompt declined.
            format!(r"{p}{}", regex::escape(crate::services::nvm::NVM_UAC_DECLINED)),
            // A dump that can't load into this database as it is: its foreign keys out of order,
            // or a --clean dump whose tables others still use.
            regex::escape(crate::databases::db_snapshots::MYSQL_FK_HINT.trim()),
            regex::escape(crate::databases::db_snapshots::PG_DEPENDENTS_HINT.trim()),
            regex::escape(crate::databases::db_snapshots::MYSQL_FK_NAME_HINT.trim()),
            // The user's file adds rows or keys to a table that was already there.
            regex::escape(crate::databases::db_snapshots::MYSQL_EXISTING_TABLE_HINT.trim()),
            // macOS privacy protection on a site's folder.
            format!(r"\(os error 1\){}$", regex::escape(crate::sites::site_env::MAC_PRIVACY_NOTE)),
            // Laravel for Rust without the system's C compiler: the answer has the command.
            format!(r"{p}(?:Build tools failed: )?{}", regex::escape(crate::services::build_tools::LINUX_HINT)),
            format!(r"{p}(?:Build tools failed: )?{}", regex::escape(crate::services::build_tools::XCODE_HINT)),
            // A download that failed on the connection at every source,
            // and Switch back's download cut the same way. (nvm-windows' setup says it with a capital.)
            format!(r"[Cc]ould not download [^\n]*{}", regex::escape(crate::services::installer::NETWORK_HINT)),
            format!(r"{p}The download stopped: [^\n]*(?:cannot decrypt peer's message|timed out)"),
            // Start/Stop of a service that isn't installed, or that this build doesn't run
            // (MCP start_service "meilisearch").
            format!(r"{p}[^\n]+ is not installed\. Install it first \(Services → [^\n]+\)\.$"),
            format!(r"{p}[^\n]+ isn't available in this version of EnvKit\.$"),
            // Site-type refusals the window shows.
            format!(r"{p}(?:Laravel dev|Reverb) is only available for Laravel sites$"),
            format!(r"{p}Custom processes are not available for proxy sites$"),
            format!(r"{p}Laravel runs in worker mode through Laravel Octane\. Install it first: composer require laravel/octane$"),
            // frankenphp_worker::enable_refusal: Worker mode on a site Octane (or a custom vhost)
            // already runs; the window says which switch to turn off.
            format!(r"{p}Turn off (?:Octane|Custom config) first — (?:it already runs this site|the vhost is user-owned)$"),
            // Close on a program whose manager (launchd, Herd) starts it again: only the user can
            // quit that one. A program that doesn't close at all still reports.
            r"^Error occurred in handler for 'envkit:ports:close': Error: It closed, but started again and took port \d+ back\. Quit its app, then try again\.$".to_string(),
            // No Node.js installed yet: the answer is the next step.
            format!(r"{p}No Node\.js runtime found\. Install one in Services → Node\.js first\.$"),
            // A typed custom version with no release upstream (Bun 1.4.9).
            format!(r"{p}[^\n]+: [\w.-]+/[\w.-]+ has no release [^\s]+ on GitHub$"),
            // A start refused because EnvKit is quitting.
            format!(r"{p}[\w.-]+ was not started: EnvKit is quitting\.$"),
            // db::pg_role_message: another PostgreSQL on the port, or a data folder another tool made.
            // EnvKit's own cluster always has the role; the Databases page says what to do. An
            // export, import, snapshot or ER diagram puts its own words in front.
            format!(r#"{p}(?:Failed to (?:export|snapshot|read the structure of|import [^\n]+ into) "[^"\n]+": )?PostgreSQL has no role named postgres, the one EnvKit connects as\. (?:Its data folder \(|Another PostgreSQL is answering on port \d+\. |Either another PostgreSQL is answering on port \d+, )"#),
            // laravel_rust::console_error: the mailer the user's .env picks.
            format!(r"{p}(?:[^\n:]+ failed: )?cargo exited with code -?\d+: (?s:.*)\n\nThe app's \.env picks a mailer the app doesn't have, so none of its commands start\. [^\n]+$"),
            // The AI agent's own account (also OpenCode's free tier used up, or its provider's credits).
            r"could not answer: (?:Claude Code is not logged in\. |Insufficient Balance\b|Free usage limit reached\b|You're out of credits\b)".to_string(),
            // Antivirus quarantining pgAdmin's Python, and a full disk.
            r"its files may be getting quarantined\. Add an antivirus exclusion".to_string(),
            r"There is not enough space on the disk\. \(os error 112\)|No space left on device \(os error 28\)".to_string(),
            // An MCP argument out of range and a package.json line typed as a script
            // name: the caller's input.
            format!(r"{p}\w+ must be a port 1-65535 or null$"),
            // MCP save_settings with a patch whose `general` is not an object:
            // the agent's argument shape, and the agent gets the message back.
            format!(r"{p}general must be an object$"),
            // The agent's own MCP calls: set_dev_server with an
            // `enabled` that is not a JSON boolean, and set_site_proxy_port on a site whose dev
            // server EnvKit runs (that port is set_dev_server's). The agent gets the message back.
            // Only the MCP tool channels: the window sends booleans and shows the proxy port only
            // on reverse-proxy sites, so the same words from its own ops still report.
            r"^Error occurred in handler for 'envkit:set_dev_server': Error: enabled must be true or false$".to_string(),
            r"^Error occurred in handler for 'envkit:set_site_proxy_port': Error: Only reverse-proxy sites have a target port\.$".to_string(),
            // A dev server's settings on a site that has none to set up yet: the message says what to do.
            r"forwards to port \d+, where a server EnvKit doesn't run answers\. Turn its dev server on".to_string(),
            r"has no dev server yet\. Prepare the site first ".to_string(),
            // A port or runtime that doesn't fit the command line the dev server keeps.
            r"The script's --port \d+ isn't the dev server's port \d+\. Set Port to ".to_string(),
            r"Port \d+ is used by another program, and the dev server's script asks for it".to_string(),
            r"Arguments after the script name run with the Node runtime only\. Put them ".to_string(),
            r"This dev server runs its own command line, `[^\n]*`\. Choose the package\.json script ".to_string(),
            // MCP open_app with a page that isn't one of the window's pages
            // ("settings/https"). The agent gets the list back. Only the MCP channel.
            r#"^Error occurred in handler for 'envkit:open_app': Error: unknown page "[^"\n]*" — use one of: [a-z, ]+$"#.to_string(),
            format!(r#"{p}(?:script|build_script|start_script) "[^\n]*" is not a package\.json script name$"#),
            // A full disk under a database export, snapshot or import:
            // mariadb-dump's ENOSPC, and the server's own "table is full" when
            // its data file can't grow. The window shows the message; only freeing space helps.
            r"\bGot errno 28 on write\b".to_string(),
            r"\bERROR 1114 \(HY000\)(?: at line \d+)?: The table '[^'\n]+' is full\b".to_string(),
            // Laravel for Rust → Run on a project that doesn't compile: a rustc
            // diagnostic pointing into the project's own sources. A missing linker/toolchain, a
            // locked binary or a broken dependency has no such `--> src/…` line and still pages.
            r"cargo exited with code 101: (?s:.)*?\berror(?:\[E\d{4}\])?: [^\n]*\n\s*--> (?:src|tests|benches|examples)[\\/][^\n]*\.rs:\d+:\d+".to_string(),
            // The same when the report keeps only the tail of cargo's output: the
            // `error:` lines are cut off, but rustc's diagnostics still point into the project's src/
            // and end with `rustc --explain E....`. A failing dependency stops cargo before the
            // project's crate is checked (no `--> src/` line), and a linker failure has no E-code.
            r"cargo exited with code 101: (?s:.)*?--> (?:src|tests|benches|examples)[\\/][^\n]*\.rs:\d+:\d+(?s:.)*?\brustc --explain E\d{4}\b".to_string(),
        ];
        regex::Regex::new(&alts.map(|a| format!("(?:{a})")).join("|")).ok()
    })
    .as_ref()
    .is_some_and(|r| r.is_match(text))
}

/// Refusals of the caller's own input and failures of the user's own
/// project or server. Whole messages, on the channels they came from.
fn caller_input_benign(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    R.get_or_init(|| {
        let on = |channels: &str, message: &str| format!("^Error occurred in handler for 'envkit:(?:{channels})': Error: {message}$");
        let mut alts = vec![
            // Servers/Site → Git profiles: the form's own answers.
            on("gitProfiles:remove", r"This profile is (?:the global default: clear the default first\.|applied to [^\n]+: revert it there first \(Site → Git → Identity\)\.)"),
            on("gitProfiles:save", r"Enter the email for commits \(user\.email\)\."),
            // Checking out a remote branch whose name a local one tracking another remote has.
            on("sites:gitRun", r#"A local branch "[^"\n]+" already exists and tracks [^\n]+, so [^\n]+ can't be checked out under the same name\. Switch to "[^"\n]+" instead\."#),
            // A branch with paths longer than Git for Windows allows (worktree::explain_long_path):
            // the answer names the git setting, which is the user's to change.
            on("sites:createWorktree|create_worktree_site", r"Git could not check out this branch: with the worktree's folder in front, a path in it is longer than [^\n]+\nTo allow long paths in this repository, [^\n]+: git config core\.longpaths true"),
            // A folder an agent guessed. From the window's own sites:add it pages.
            on("add_site", r"folder [^\n]+ does not exist"),
            // site_root::Rule::refusal: a drive, EnvKit's data folder, a folder around it or the user's
            // own folder picked as a site. The answer says why and what to pick. The ones that go by a list of names
            // ("belongs to", "is a system folder") still page: a wrong entry there is EnvKit's.
            on("sites:add|add_site", r"[^\n]+ (?:is a whole drive|is EnvKit's data folder|contains EnvKit's data folder \([^\n]+\)|is your user folder or contains it)\. [^\n]+, so it can't be a site\. Choose the project's own folder\."),
            // An agent's own calls through MCP; the answer names what to use (the window goes
            // through logs:tail and sites:setFramework, which still page).
            on("tail_log|read_log_range", r#""[^\n]*" is not a log name\. (?:This site's logs: |Use a `name` from )[^\n]+"#),
            on("set_site_framework", r"Unknown framework: [^\n]+ \(one of [^\n]+"),
            // An agent's grant without a level EnvKit has; the answer names them. The window only
            // offers those, so from its own db:createUser it still pages.
            on("create_db_user|update_db_user", r#"Choose an access level for "[^\n]+"(?:\.|: "access" is "full" [^\n]+)"#),
            // Tinker through MCP on a site that isn't Laravel.
            on("tinker_eval", r"Not a Laravel project"),
            // Confirming a task without the commands the user agreed to: nothing ran, and the answer
            // says what to pass. Only an agent's call gets this one.
            on("run_project_task", r"Pass commands: the exact list you showed the user \(from the call without confirm\)\."),
            // A branch's own database on a site without a .env: refused before anything is made.
            on("sites:createWorktree|create_worktree_site", r"The site has no \.env, so EnvKit can't tell which database it uses\. Its own database for a branch needs a \.env that names it \(Laravel or Bedrock\); WordPress with wp-config\.php is not supported yet\."),
            // An agent asking for caught mail with no Mailpit installed: the answer names the tools that
            // install and start it. A Mailpit that doesn't answer still pages.
            on("list_mail|read_mail", r"Mailpit is not installed\. Install it with the install_service tool \(id .mailpit.\), then start it with start_service \(name .mailpit.\)\."),
            // Not runtimes, and the window never asks for them: a script on the daemon's socket.
            on("runtimeTool:info", r"Unknown runtime tool: (?:composer|mysql|git|php|node|nginx)"),
            // No HTTPS at all is not a mode, and the window sends only the two that exist: a script on
            // the daemon's socket. Any other value still pages.
            on("sites:setSsl", r#"Unknown SSL mode: "(?:off|none|disabled)" \(local or letsencrypt\)"#),
            // A typed hostname with a character none may have.
            on("sites:setDomain|set_site_domain", r"Invalid hostname: [^\n]+\. A hostname has only letters, digits and dashes between its dots[^\n]*\."),
            // npm can't replace a pnpm/yarn in use.
            on("node:pmInstall", r"(?s:.+)\nnpm couldn't replace the installed (?:pnpm|yarn), usually because a program still uses it\. [^\n]+"),
            // admin_ui::admin_ui_hosts: pgAdmin or mongo-express started, and the user said no to the
            // administrator prompt for its name. The answer has the address that works without it.
            // Any other failure to write the hosts file still pages.
            on("adminUi:(?:setPgAdmin|setMongoExpress)", r"[^\n]+ is running \(http://127\.0\.0\.1:\d+/\), but [^\n]+ couldn't be added to (?:the hosts file|/etc/hosts): the administrator prompt was cancelled\. The browser can't find [^\n]+ until (?:the hosts file|/etc/hosts) maps it to 127\.0\.0\.1\."),
            // The project's own code failing under artisan while EnvKit prepares it: a TypeError
            // thrown in its app/, a migration that ends its own transaction.
            r"^Error occurred in handler for 'envkit:sites:laravelPrepare': Error: php artisan [\w:-]+ failed: TypeError\b(?s:.)*?\n\s+at (?:app|database|routes|config)[\\/][^\n]+\.php:\d+".to_string(),
            r"^Error occurred in handler for 'envkit:sites:laravelPrepare': Error: php artisan migrate failed: (?s:.)*?\bPDOException\s+There is no active transaction\b".to_string(),
        ];
        alts.extend(crate::extensions::active().into_iter().flat_map(|x| x.user_failures).map(|(op, message)| on(op, message)));
        regex::Regex::new(&alts.iter().map(|a| format!("(?:{a})")).collect::<Vec<_>>().join("|")).ok()
    })
    .as_ref()
    .is_some_and(|r| r.is_match(text))
}

/// Refusals the window already shows and only the user (or the agent they picked) can act on:
/// - Settings → TLD set to a public TLD (`.com`, `.in`): `hosts_file` refuses it and says what to use.
/// - Databases → Open in for an engine that isn't installed; a PHP version folder without a PHP
///   in it (`PHP php-7.0.3 is not installed`); a version the catalog doesn't carry ("MariaDB
///   10.11.10 is not offered in this build (available: …)", minio on Linux).
/// - Explain with AI: the agent ran out of EnvKit's time, the agent's model reached its end of
///   life (OpenCode), or the agent itself crashed with exit 255 (Claude Code's bun runtime).
/// - Composer silent for minutes (network or proxy; the message says so).
/// - A snapshot or import aimed at a system database (`mysql`).
/// - Detective in a build without it, and a generated-files test after merge/discard.
/// - Start on PHP when no version is the default.
/// - Site → Backups → Delete on a backup zip already gone from disk (deleted in Explorer or by
///   another window while the list was open). The window shows it and
///   reloads the list, so the stale row goes away.
/// - Site → Backups create/restore on a site whose config names a database on a port EnvKit's
///   main MySQL/MariaDB or PostgreSQL doesn't serve (Docker, another install, an extra MySQL
///   version): `foreign_site_db_port` in engine.rs. The window shows the next step.
fn refusal_benign(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    R.get_or_init(|| {
        let p = r"^(?:Error occurred in handler for '[^'\n]*': Error: )?";
        let alts = [
            format!(r#"{p}"\.[^"\n]+" can't be the site TLD: EnvKit couldn't add its names to the hosts file"#),
            format!(r"{p}(?:MySQL|MySQL/MariaDB|PostgreSQL|MongoDB) is not installed\.$"),
            format!(r"{p}PHP \S+ is not installed$"),
            format!(r"{p}[^\n]+ is not offered in this build(?: \(|: it has no )"),
            r"could not answer: [^\n]*took too long and was stopped\.".to_string(),
            r"could not answer: The model '[^'\n]+' has reached its end of life".to_string(),
            r"could not answer: [^\n]*exited with code 255\b".to_string(),
            format!(r"{p}Composer printed nothing for [^\n]+ and was stopped"),
            format!(r#"{p}"[^"\n]+" is a system database — snapshots are not available for it\.$"#),
            format!(r"{p}Detective isn't available in this build of EnvKit yet\.$"),
            // frankenphp_worker::enable_refusal: Site → Worker mode on a project with no
            // public/index.php (or a Worker script field naming a missing file). The window shows
            // the path and the field to set it; classic threw it as a UserFacingError.
            format!(r"{p}Worker script not found: [^\n]+\.php$"),
            // frankenphp_worker::failure_message: the app's own exception (its text can hold the
            // app's data), or a script that isn't a worker. The site is served without the worker
            // and the window says why.
            format!(r"{p}The FrankenPHP worker for [^\n]+ failed to start: "),
            // engine.rs php_no_default: Start with no default PHP. The check that cleared the
            // default is reported once where it ran (services:install "PHP x can't start …");
            // each later Start only repeats it, with the answer the window shows.
            format!(r"{p}No PHP is the default right now: none of the installed versions \([^)\n]*\) could start on this PC when EnvKit last checked\. Pick one with Make default \(Services → PHP\); it is checked first\."),
            format!(r"{p}no system nginx found to copy: install your distribution's nginx package "),
            // Linux: polkit refused the administrator prompt (wrong password, or an account that
            // may not act as administrator).
            format!(r"{p}{}$", regex::escape(crate::os::pkexec::ADMIN_REFUSED)),
            format!(r"{p}The generated files (?:were merged or discarded|are gone \(merged or discarded\)), so there is nothing to test"),
            format!(r"{p}Backup not found: [^\n]+\.zip$"),
            format!(r"{p}[^\n]+'s database is on port \d+, (?:which is not a (?:MySQL/MariaDB|PostgreSQL) server EnvKit runs — |an extra MySQL/MariaDB version: )[^\n]+\.$"),
            // The same for one on another computer, or with a DB_PORT that is no port.
            format!(r"{p}[^\n]+: the site's (?:database server is [^\n]+, not EnvKit's|DB_PORT is [^\n]+, which EnvKit can't read as a port|database is reached through the socket [^\n]+, which isn't one of EnvKit's servers) — [^\n]+\.$"),
            // git::extract_blocked: the Git extract ran but git.exe is missing (antivirus). The
            // window names the folder to allow; 1.0.4 and older said only the first sentence.
            format!(r"{p}Git did not extract correctly — antivirus may have blocked it\.(?: Allow [^\n]+ through your antivirus and retry\.)?$"),
            // ftp::NO_USERS_MESSAGE: Start FTP before adding a user.
            format!(r"{p}Add an FTP user first: Services → FTP → Settings → Users\.$"),
            // laravel_setup::NO_NEW_PHP_MESSAGE: New Laravel project on a Linux whose only PHP
            // is older than 8.2. The old wording, from 1.0.7 and
            // older, stays reported: on Windows it meant EnvKit didn't install the PHP it promised.
            format!(r"{p}No installed PHP is 8\.2 or newer, and EnvKit can't install PHP on this system\. Install your distribution's PHP 8\.2 or newer \(with PHP-FPM\), then try again\.$"),
            // engine_laravel::external_login_error: New Laravel project with "Use my own MySQL" and
            // no server listening there. It is checked before anything is made, and the dialog says
            // to start that server or fix the port.
            // EnvKit's own MySQL failing here still reports.
            format!(r#"{p}Database failed: Nothing answered at [^\n]+:\d+ \([^\n]+\)\. Start your MySQL, or check the host and port under "Use my own MySQL", and try again\.$"#),
            // worktree::parent_database: a branch with its own database on a site whose .env sets
            // DB_URL/DATABASE_URL (the user's config wins over DB_DATABASE). The window says to
            // share the parent's database instead.
            format!(r"{p}The site's \.env sets (?:DB_URL|DATABASE_URL), which overrides DB_DATABASE — EnvKit can't point a branch at its own database\. Share the parent's instead\.$"),
            // pid_file::repair_kill_targets: Diagnose & repair found the user's own program on the
            // port and won't stop it; the window names the fix.
            format!(r"{p}[^\n]+ \(PID \d+\)(?: on port \d+)? is not one of EnvKit's programs, so EnvKit won't stop it\. "),
            // config::reserved_host: Site → Domain (or an alias, a proxy site, phpMyAdmin's
            // hostname) set to this computer's own name, an IP address or a tool's address. The
            // window shows why and what to pick instead.
            format!(r"{p}[^\n]+ (?:always means this computer|is [^\n]+'s address)\. Pick another hostname\.$"),
            format!(r"{p}[^\n]+ is an IP address, and a site needs a hostname \(like shop\.test\)\. To open this site by this computer's address from another device, give it a LAN port \(Site → Configuration → LAN port\)\.$"),
            // engine_pg_upgrade::pg_move and the MySQL/MariaDB move hold their service while the data
            // is copied: Reload all, Start or Stop meanwhile is refused and the window says to try
            // again later.
            format!(r"{p}EnvKit is moving your (?:PostgreSQL )?databases to [^\n]+ — try again when it has finished\.$"),
            // laravel_go::not_an_app / laravel_rust::not_an_app: the site's framework was picked by
            // hand and its files say otherwise. The site's page names the setting to change; 1.0.15
            // and older stopped after the bracket.
            format!(r#"{p}"[^"\n]+" is not a Laravel for (?:Go|Rust) app \((?:go\.mod does not require go\.laravel\.com|Cargo\.toml does not depend on laravel-rust)\)\."#),
            // data_dir::refuse_mixed: files of the user's next to EnvKit's in a data folder that is a
            // whole drive. The window names them.
            format!(r"{p}Nothing was moved\. EnvKit's passwords, keys or databases (?:share a folder with files EnvKit doesn't know|can be in a folder it can't read): "),
            format!(r"{p}Couldn't move the data directory: still running:[^\n]+\. Stop it \(close any terminal or database client using EnvKit's tools\), then try again\. Nothing was moved; your data is still in the current folder\.(?: The(?:se)? services [^\n]+)?$"),
        ];
        regex::Regex::new(&alts.map(|a| format!("(?:{a})")).join("|")).ok()
    })
    .as_ref()
    .is_some_and(|r| r.is_match(text))
}

/// "Explain with AI" (Services, Logs) answers the window shows that EnvKit can't fix:
/// no agent installed or picked yet ([`crate::ai::ai_explain::NO_AI_AGENT_MESSAGE`],
/// an instruction to the user), and an agent that couldn't reach its own service (Codex's
/// "Reconnecting... 5/5 (unexpected status 404 Not Found …)" from chatgpt.com), and Codex with no
/// login ([`crate::ai::ai_explain::CODEX_NOT_SIGNED_IN`]). An agent that
/// runs out of EnvKit's time is in [`refusal_benign`].
fn agent_benign(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    R.get_or_init(|| regex::RegexBuilder::new(r#"(?:^|: )No AI agent is connected\. |could not answer: Reconnecting\.\.\. \d+/\d+ \(unexpected status \d{3}|could not answer: Codex is not signed in\. |'s install is broken: [^\n]+ points at a file that no longer exists\. "#).case_insensitive(true).build().ok())
        .as_ref()
        .is_some_and(|r| r.is_match(text))
}

/// The Rust wording of conditions Electron's list names in Node's words (benign_re.json is
/// generated from it): a refused connect is `ECONNREFUSED` there and the OS message here
/// ("Connection refused (os error 61)", Windows "actively refused it. (os error 10061)").
/// A stopped Mailpit reported from the Mail page. Also the Databases
/// page's taken-name answers (Electron's UserFacingError, never reported there): "A database
/// named … already exists.", Users' "A user named …" and Sites'
/// "a site named … already exists" (Add existing on a folder whose name a site has).
/// Conditions the user already sees and EnvKit can't fix: a refused
/// connect on Windows in any language (only "(os error 10061)" is the same everywhere), a
/// connection reset during a download (ECONNRESET: 54 macOS, 104 Linux, 10054 Windows), the
/// user's own app failing under `php artisan` (Site → Artisan, MCP run_artisan), an AI agent's
/// own sign-in failing, "<service> is not running; start it first" and a dev-server port the
/// user picked that is taken or below 1024.
/// A service port held by a program whose pid EnvKit can't see (`supervisor::port_held_reason`,
/// for example the distribution's MySQL on 3306): EnvKit won't end it and the reason says to stop it or pick another port. A holder named by pid still pages.
/// The same for a port held by Windows' System process, PID 4 (`supervisor::windows_system_reason`):
/// HTTP.sys for a Windows service; the reason names the next step.
/// A second Run of a package.json script that is still running (Sites list dev control or Site →
/// Scripts showing a stale state for a moment): the guard in `site_scripts` refuses it and the
/// toast says so.
/// nvm-windows refusing a typed Node version it has no release for (Node → Install with "27"
/// while Node 27 had only alpha builds). The user sees
/// nvm's message and only they can pick another version.
/// Databases → pgAdmin / mongo-express turned on while its database is off in Settings →
/// Services: the window says to turn the database on.
/// A site's own process (Site → Run, `process-<site>-<id>`) that exits while starting: the
/// command is the user's, and the toast shows its output ("stripe" not installed).
/// Classic filters the same failure as
/// `process:…: exited with code`.
/// nvm-windows unable to delete a Node version's folder because something still uses a file in
/// it: EnvKit adds what still runs
/// from it (`nvm::uninstall_failed_message`) and only the user can close it. A Node version nvm
/// removed only in part, or an uninstall that failed another way, is still reported.
/// A database import whose dump creates tables the database already has (MySQL ERROR 1050):
/// the user's file and data, and the error now says what
/// to do (`db_snapshots::import_hint`). Same for a dump that uses a table or view it creates
/// later or never (MySQL ERROR 1146).
/// A MySQL/MariaDB dump imported into PostgreSQL (psql `invalid command \"`):
/// the user picked the wrong engine, and the error now says so.
/// Services → FTP → Users refusing what the user typed (`ftp::check_password`, `valid_name`,
/// a taken name, `normalize_home`; for example a password under 6 characters).
/// The toast says what to type; nothing for EnvKit to fix.
/// A new project whose database name is already taken by a database with tables
/// (`db::db_has_tables_message`): the user drops it or picks
/// another name.
/// Tools → Terminal → Link existing Cmder refusing the folder the user picked
/// (`cmder::validate_existing`: a folder with no Cmder.exe).
/// The dialog shows the reason and only the user can pick another folder.
/// Refusals of the caller's own input, mostly from an AI agent through MCP:
/// `proxy_routes::validate` naming the
/// row it refuses (nothing is saved), and starting a site process that is turned off (the same
/// as Octane / Scheduler / Queue worker "is not enabled for this site", already filtered).
/// A file (a project's .zip) dropped where the wizard takes a project folder
/// (`project_needs::inspect`): the wizard says to extract it.
/// A dropped database whose folder keeps files MySQL/MariaDB did not remove
/// (`db::drop_folder_left_message`): the message names the
/// files and the folder, and only the user can say whether they are needed.
fn rust_benign(text: &str) -> bool {
    static R: OnceLock<Option<regex::Regex>> = OnceLock::new();
    R.get_or_init(|| regex::RegexBuilder::new(r#"connection refused \(os error \d+\)|^Error occurred in handler for 'envkit:projects:inspect': Error: "[^\n]+" is a file, not a folder\.|\(os error 10061\)|^(?:Error occurred in handler for [^\n]*?)?(?:download failed|The download stopped)[^\n]*\(os error (?:54|104|10054)\)|^Error occurred in handler for 'envkit:(?:sites:artisan|run_artisan)'|could not answer: Failed to authenticate|is not running; start it first|^(?:Error occurred in handler for '[^'\n]*': Error: )?port \d+ can't be used for a dev server|^(?:Error occurred in handler for '[^'\n]*': Error: )?port \d+ is in use by another program\. (?:Stop it|It is [\w.-]+, a system service: stop it with `[^`\n]+`), or pick another port in Settings → Ports\.$|^(?:Error occurred in handler for '[^'\n]*': Error: )?(?:Serving the site failed: )?port \d+ is in use by Windows itself \(the System process, PID 4: HTTP\.sys, used by IIS and other Windows services\), not by a program EnvKit can stop\. Stop the Windows service that uses the port \(`netsh http show servicestate` lists them\), or pick another port in Settings → Ports\.$|^(?:Error occurred in handler for '[^'\n]*': Error: )?A (?:database|user|user or role|site) named "[^"\n]+" already exists|PostgreSQL asked for a password; EnvKit connects as postgres without one\.|The file creates a (?:table|schema or table) this database already has and doesn't drop it first \(no DROP (?:TABLE|…) IF EXISTS\)|The file uses a table or view it hasn't created yet: |This looks like a MySQL or MariaDB export, not a PostgreSQL one \(it escapes quotes inside its strings with a backslash, which psql reads as a command\)|^(?:Error occurred in handler for '[^'\n]*': Error: )?"[^"\n]+" is already running\.|^(?:Error occurred in handler for '[^'\n]*': Error: )?"[^"\n]+" is not a valid version number \(or partial version number\)\.|is turned off in Settings → Services; turn it on to use its web UI\.|Error removing node v\d+\.\d+\.\d+\r?\nManually remove [^\n]+\nIf a terminal, editor or dev server is still running Node \d+\.\d+\.\d+, close it, then try again\.|Error removing node v\d+\.\d+\.\d+\r?\nManually remove [^\n]+\nNode \d+\.\d+\.\d+ is still running: |comes from the system's packages, not a download$|^(?:Error occurred in handler for 'envkit:ftp:[^'\n]*': Error: )?(?:Use a password of at (?:least|most) \d+ characters\.|A user name is 1–32 letters, digits, dots, dashes or underscores, starting with a letter or digit\.|There is already an FTP user named [^\n]+\.|A user's folder is a folder inside the FTP folder \(like `my-site`\), not a full path or one with `\.\.`\.|The folder `[^`\n]+` doesn't exist in the FTP folder\.|`[^`\n]+` is not a folder inside the FTP folder\.)$|^(?:Error occurred in handler for '[^'\n]*': Error: )?(?:process|queue)-[^\n]*? exited while starting \(|^(?:Error occurred in handler for '[^'
]*': Error: )?PECL downloads are Windows-only\. |already exists on (?:PostgreSQL|MariaDB) with \d+ tables? from another app\. Drop it under Databases, or pick another project name, then try again\.$|its folder still has files the database server did not remove \([^\n]+\)\. Move or delete what is left in [^\n]+, then drop the database again\.$|^Error occurred in handler for 'envkit:cmder:link': Error: [^\n]+ does not exist\.$|^(?:Error occurred in handler for '[^'\n]*': Error: )?(?:Pick the folder Cmder is in \(the one with Cmder\.exe\)\.|[^\n]+ (?:is not a full path — pick the folder Cmder is in\.|is inside EnvKit's data folder\. Pick a Cmder folder of your own, or use Install Cmder for EnvKit's copy\.|has no Cmder\.exe — pick the folder Cmder is in\.|has no vendor\\init\.bat, so it is not a full Cmder folder\.))$|^(?:Error occurred in handler for '[^'\n]*': Error: )?Process is not enabled for this site$|^(?:Error occurred in handler for '[^'\n]*': Error: )?(?:Proxy route \d+(?: \([^\n]*\))?|Proxy routes): (?:Enter a path for every route\.|A route path must start with "/"\.|A route cannot be "/" alone — that is the whole site\.|A route path can use letters, digits and - \. _ ~ / @ : \+ only \(no spaces, quotes or braces\)\.|A route path cannot contain "//", "\." or "\.\." segments\.|Each route path can only be used once\.|Enter a port between 1 and 65535\.|A site can have at most \d+ proxy routes\.)$"#).case_insensitive(true).build().ok())
        .as_ref()
        .is_some_and(|r| r.is_match(text))
}

/// NODE_WARNING_RE.test.
pub fn is_node_warning(text: &str) -> bool {
    filters().node_warning.as_ref().is_some_and(|r| r.is_match(text))
}

// ── the report's fields ──────────────────────────────────────────────────────

fn first_line(s: &str) -> &str {
    s.split('\n').next().unwrap_or_default().trim()
}

/// truncate: the first `max` characters plus `…`.
fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() > max {
        format!("{}…", s.chars().take(max).collect::<String>())
    } else {
        s.to_string()
    }
}

fn find<'a>(re: &str, hay: &'a str) -> Option<regex::Captures<'a>> {
    regex::Regex::new(re).ok()?.captures(hay)
}

/// errorCode: an errno, a Chromium net error, a child exit code or a Win32 socket error.
pub fn error_code(message: &str, stack: Option<&str>) -> Option<String> {
    let hay = format!("{message}\n{}", stack.unwrap_or_default());
    let cap = |re: &str| find(re, &hay).and_then(|c| c.get(1).map(|m| m.as_str().to_string()));
    cap(r"\b(UND_ERR_[A-Z_]+)\b")
        .or_else(|| cap(r"\b(E[A-Z]{3,8})\b"))
        .or_else(|| cap(r"\b(ERR_[A-Z_]+|net::ERR_[A-Z_]+)\b"))
        .or_else(|| find(r"(?i)exited with code (-?\d+)", &hay).map(|c| format!("exit {}", &c[1])))
        .or_else(|| find(r"(?i)failed with (?:exit )?code (-?\d+)", &hay).map(|c| format!("exit {}", &c[1])))
        .or_else(|| find(r"\((\d{4,5}):\s", &hay).map(|c| format!("win {}", &c[1])))
}

/// guessService.
pub fn guess_service(message: &str) -> Option<String> {
    find(r"(?i)\b(nginx|apache|caddy|frankenphp|mysql|mariadb|postgres|redis|memcached|mongodb|mailpit|meilisearch|minio|mercure|valkey|typesense|rustfs|opensearch|rabbitmq|tomcat|silo|php-fpm|php|nodejs|bun|deno)\b", message).map(|c| c[1].to_lowercase())
}

/// runtimeLabel: the OS build and this build's version (Electron names its Electron/Node/Chrome).
fn runtime_label() -> String {
    static L: OnceLock<String> = OnceLock::new();
    L.get_or_init(|| {
        let sys = telemetry::collect_sys();
        format!("OS {} · EnvKit {} · Rust {}/{}", sys["osVersion"].as_str().unwrap_or("?"), crate::base::broker_protocol::app_version(), std::env::consts::OS, std::env::consts::ARCH)
    })
    .clone()
}

/// compactReportMessage (main/report-message.ts): informational log lines out first, then the
/// head and the tail around a "… N chars omitted …" marker.
pub fn compact_report_message(s: &str, max: usize) -> String {
    let len = |x: &str| x.chars().count();
    if len(s) <= max {
        return s.to_string();
    }
    let info = regex::Regex::new(r"^\S.*?(\[Note\]|\[Info\]|\sLOG:\s|\sDEBUG\d?:\s)").ok();
    let mut kept: Vec<String> = Vec::new();
    let (mut dropped, mut label, mut marker_at, mut last, mut more_after) = (0usize, String::new(), None::<usize>, String::new(), false);
    for line in s.split('\n') {
        if let Some(m) = info.as_ref().and_then(|r| r.captures(line)) {
            if marker_at.is_none() {
                marker_at = Some(kept.len());
                kept.push(String::new());
            }
            dropped += 1;
            if label.is_empty() {
                label = m[1].trim().to_string();
            }
            last = line[m.get(0).map_or(0, |x| x.end())..].trim().to_string();
            more_after = false;
            continue;
        }
        if marker_at.is_some() && !line.trim().is_empty() {
            more_after = true;
        }
        kept.push(line.to_string());
    }
    if let Some(i) = marker_at {
        let last_note = if !last.is_empty() && !more_after { format!("; last: {last}") } else { String::new() };
        kept[i] = format!("[{dropped} {label} lines omitted{last_note}]");
    }
    let out = kept.join("\n");
    if len(&out) <= max {
        return out;
    }
    let chars: Vec<char> = out.chars().collect();
    let marker = |n: usize| format!("\n… {n} chars omitted …\n");
    let budget = max.saturating_sub(len(&marker(chars.len())));
    let head = ((budget as f64) * 0.45).ceil() as usize;
    let tail = budget.saturating_sub(head);
    let omitted = chars.len().saturating_sub(head + tail);
    format!("{}{}{}", chars[..head.min(chars.len())].iter().collect::<String>(), marker(omitted), chars[chars.len().saturating_sub(tail)..].iter().collect::<String>())
}

// ── the gate, dedup, rate limit ──────────────────────────────────────────────

#[derive(Default)]
struct Reporter {
    /// When, and whether it was sent (false: over the rate limit).
    last_seen: HashMap<String, (Instant, bool)>,
    recent: Vec<Instant>,
}

fn reporter() -> &'static Mutex<Reporter> {
    static R: OnceLock<Mutex<Reporter>> = OnceLock::new();
    R.get_or_init(Mutex::default)
}

/// The data dir the daemon's own reports post with (set once at launch).
fn data_dir() -> &'static OnceLock<PathBuf> {
    static D: OnceLock<PathBuf> = OnceLock::new();
    &D
}

/// Called by envkitd once its data dir is known: tracing ERROR lines and panics report from then on.
pub fn install(data: &Path) {
    let _ = data_dir().set(data.to_path_buf());
}

/// Private data out of a report's text before it leaves the machine: credentials in a URL
/// (`https://user:pass@host` → `https://***@host`), query strings (signed links, tokens; a
/// stack frame's `:line:col` after one is kept), the names in the user's databases
/// (`crate::app::db_names`) and the user's home folder, which carries the account name (→ `~`; any
/// other `Users/<name>` or `/home/<name>` too).
pub fn scrub(text: &str) -> String {
    scrub_with(text, &crate::base::paths::home_dir())
}

fn scrub_with(text: &str, home: &Path) -> String {
    struct Res {
        userinfo: regex::Regex,
        query: regex::Regex,
        profile: regex::Regex,
    }
    static RES: OnceLock<Option<Res>> = OnceLock::new();
    let Some(res) = RES.get_or_init(|| {
        Some(Res {
            userinfo: regex::Regex::new(r"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/@?#]+@").ok()?,
            query: regex::Regex::new(r#"(?i)\b([a-z][a-z0-9+.-]*://[^\s?#"'<>)\]]+)\?[^\s"'<>)\]]*?((?::\d+){0,2})([\s"'<>)\]]|$)"#).ok()?,
            profile: regex::Regex::new(r#"(?i)(?:\b[a-z]:[\\/]+Users|/Users|/home)[\\/]+[^\\/\s"'<>:|,;)]+"#).ok()?,
        })
    }) else {
        return text.to_string();
    };
    let mut out = crate::app::db_names::hide(&res.userinfo.replace_all(text, "${1}***@"));
    out = res.query.replace_all(&out, "${1}?…${2}${3}").into_owned();
    // The home folder as it is written anywhere: either separator, doubled (JSON, Rust debug
    // output), any letter case on Windows.
    let home = home.to_string_lossy();
    let parts: Vec<String> = home.split(['/', '\\']).filter(|p| !p.is_empty()).map(regex::escape).collect();
    if parts.len() >= 2 {
        let lead = if home.starts_with('/') { r"/" } else { "" };
        let case = if cfg!(windows) { "(?i)" } else { "" };
        if let Ok(re) = regex::Regex::new(&format!("{case}{lead}{}", parts.join(r"[\\/]+"))) {
            out = re.replace_all(&out, "~").into_owned();
        }
    }
    res.profile.replace_all(&out, "~").into_owned()
}

fn signature(report: &Report) -> String {
    format!("{}::{}", report.source, first_line(&report.message))
}

/// Whether the dedup window kept `report` out because the same one was just sent.
fn already_sent(report: &Report) -> bool {
    let sent = reporter().guard().last_seen.get(&signature(report)).is_some_and(|(t, sent)| *sent && t.elapsed() < DEDUP_WINDOW);
    sent && !is_benign(&report.message)
}

/// The props of an `error` event, or None when the filters, the dedup window or the rate limit
/// keep it out (reportErrorToWebhook + analytics.reportError). Its texts are scrubbed.
pub fn build(report: &Report) -> Option<Value> {
    if is_node_warning(&report.message) {
        return None;
    }
    if is_benign(&report.message) || report.stack.as_deref().is_some_and(is_benign) {
        return None;
    }
    {
        let mut rep = reporter().guard();
        let sig = signature(report);
        let now = Instant::now();
        if rep.last_seen.get(&sig).is_some_and(|(t, _)| now.duration_since(*t) < DEDUP_WINDOW) {
            return None;
        }
        rep.recent.retain(|t| now.duration_since(*t) < RATE_WINDOW);
        let within_limit = rep.recent.len() < MAX_SENDS;
        rep.last_seen.insert(sig, (now, within_limit));
        if rep.last_seen.len() > 500 {
            rep.last_seen.retain(|_, (t, _)| now.duration_since(*t) <= DEDUP_WINDOW);
        }
        if !within_limit {
            return None;
        }
        rep.recent.push(now);
    }
    let message = if report.message.is_empty() { "(no message)".to_string() } else { scrub(&report.message) };
    let message = message.as_str();
    let stack = report.stack.clone().filter(|s| !s.is_empty()).or_else(|| report.component_stack.clone().filter(|s| !s.is_empty())).map(|s| scrub(&s));
    let fatal = regex::Regex::new(r"(?i)uncaught|unhandled").is_ok_and(|r| r.is_match(&report.source));
    let mut props = json!({ "message": compact_report_message(message, MAX_MESSAGE), "source": report.source, "fatal": fatal });
    if let Some(s) = &stack {
        props["stack"] = json!(truncate(s, MAX_STACK));
    }
    if let Some(s) = guess_service(&report.message) {
        props["service"] = json!(s);
    }
    if let Some(c) = error_code(&report.message, report.stack.as_deref()) {
        props["code"] = json!(c);
    }
    props["runtime"] = json!(runtime_label());
    if let Some(u) = report.url.as_deref().filter(|u| !u.is_empty()) {
        props["url"] = json!(truncate(&scrub(u), 200));
    }
    Some(props)
}

/// Report one error from `data`'s install. Fire and forget: the post runs on its own thread,
/// whose end is signalled on the returned channel.
pub fn report_to(data: &Path, report: Report) -> Option<std::sync::mpsc::Receiver<()>> {
    if !telemetry::error_reporting_enabled() {
        return None;
    }
    let props = build(&report)?;
    let data = data.to_path_buf();
    let (done, wait) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("error-report".into()).spawn(move || {
        telemetry::post_event(&data, "error", props);
        let _ = done.send(());
    });
    Some(wait)
}

/// Report one of the daemon's own errors (no-op before `install`).
pub fn report(report: Report) -> Option<std::sync::mpsc::Receiver<()>> {
    report_to(data_dir().get()?, report)
}

/// A failed op from a client, as Electron logs a rejected IPC handler:
/// `Error occurred in handler for 'envkit:<ns>:<method>': Error: <message>`. Only engine failures
/// (code FAILED) count: bad params and unknown ops are the caller's. Returns whether it was
/// reported, now or as the same error minutes ago: only then does the window say so.
pub fn op_failed(op: &str, code: &str, message: &str) -> bool {
    op_failed_with(op, code, message, telemetry::error_reporting_enabled(), |r| report(r).is_some())
}

fn op_failed_with(op: &str, code: &str, message: &str, enabled: bool, send: impl FnOnce(Report) -> bool) -> bool {
    if code != "FAILED" || !enabled {
        return false;
    }
    let channel = format!("envkit:{}", op.replace('.', ":"));
    let r = Report { source: "console.error".into(), message: format!("Error occurred in handler for '{channel}': Error: {message}"), ..Default::default() };
    send(r.clone()) || already_sent(&r)
}

/// A panic: Electron's uncaughtException (fatal).
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = match (info.payload().downcast_ref::<&str>(), info.payload().downcast_ref::<String>()) {
            (Some(s), _) => (*s).to_string(),
            (_, Some(s)) => s.clone(),
            _ => "panic".to_string(),
        };
        // Release builds are stripped, so the panic's location and its thread are what a report
        // can carry to tell where it came from (a RefCell panic's location is the borrowing caller).
        let thread = std::thread::current().name().unwrap_or("unnamed").to_string();
        let at = info.location().map_or_else(|| "    at <unknown location>".to_string(), |l| format!("    at {}:{}:{}", l.file(), l.line(), l.column()));
        let stack = Some(format!("{at}\n    on thread {thread}"));
        // A panic on the main thread ends the process right after this hook: give the report
        // Electron's exit budget (1.5 s) to leave.
        if let Some(wait) = report(Report { source: "uncaughtException".into(), message: format!("panic: {message}"), stack, ..Default::default() }) {
            let _ = wait.recv_timeout(telemetry::EXIT_FLUSH);
        }
        previous(info);
    }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn benign_patterns_match_electron() {
        let spec: Value = serde_json::from_str(include_str!("benign_re.json")).unwrap();
        assert!(filters().broken.is_empty(), "alternatives that compile nowhere: {:?}", filters().broken);
        assert!(filters().plain.is_some());
        assert!(!filters().fancy.is_empty(), "the lookaround alternatives go through fancy-regex");
        for s in spec["samples"].as_array().unwrap() {
            let m = s["message"].as_str().unwrap();
            assert_eq!(is_benign(m), s["benign"].as_bool().unwrap(), "BENIGN_RE on {m:?}");
            assert_eq!(is_node_warning(m), s["nodeWarning"].as_bool().unwrap(), "NODE_WARNING_RE on {m:?}");
        }
        assert!(is_node_warning("(node:123) [DEP0005] DeprecationWarning: Buffer()"));
        assert!(is_benign("Error occurred in handler for 'envkit:mail:list': Error: Mailpit isn't answering: http://127.0.0.1:8025/api/v1/messages?start=0&limit=200: Connection Failed: Connect error: Connection refused (os error 61)"));
        assert!(is_benign("tcp connect error: No connection could be made because the target machine actively refused it. (os error 10061)"));
        assert!(!is_benign("Failed to import a.sql into \"a\": ERROR 1054 (42S22) at line 1: Unknown column"));
    }

    /// The port is the user's own program's: not reported, on its own or behind these sentences.
    #[test]
    fn a_failed_start_behind_a_saved_change_reports_as_its_reason_does() {
        let held = "port 6379 is in use by another program. Stop it, or pick another port in Settings → Ports.";
        let crash = "Redis stopped right after it started (exit code 1).";
        assert!(is_benign(held) && !is_benign(crash));
        for ipc in ["", "Error occurred in handler for 'envkit:redis:settings:save': Error: "] {
            let saved = |why: &str| format!("{ipc}The Redis settings are saved, but Redis did not start: {why}");
            assert!(is_benign(&saved(held)));
            assert!(!is_benign(&saved(crash)));
            let variables = |a: &str, b: &str| format!("{ipc}{}", crate::engine::variables_saved_but_down(&[("The process \"Mail\"".into(), a.into()), ("Octane".into(), b.into())]));
            assert!(is_benign(&variables(held, held)) && !is_benign(&variables(held, crash)));
            let reload = |a: &str, b: &str| format!("{ipc}Everything was reloaded, but not every service came back:\n\nRedis did not start: {a}\n\nMercure did not start: {b}");
            assert!(is_benign(&reload(held, held)));
            assert!(!is_benign(&reload(held, crash)) && !is_benign(&reload(crash, held)));
        }
    }

    /// The user's own mistakes, as people make them: the window said
    /// "Our team has been notified" after each.
    #[test]
    fn a_value_or_file_the_user_mistyped_is_benign() {
        let ipc = |op: &str, e: &str| format!("Error occurred in handler for 'envkit:{op}': Error: {e}");
        let end = "\nnginx: configuration file C:/d/conf/nginx/nginx.conf test failed";
        for m in [
            ipc("nginx:saveSettings", "Invalid nginx value for client_max_body_size — use a whole number with an nginx unit (timeouts: 300s, 5m, 1h; sizes: 512k, 64m, 1g)."),
            ipc("nginx:saveSettings", "Invalid nginx HTTP port 0 — use a whole number from 1 to 65535."),
            ipc("nginx:saveSettings", &format!("nginx: [emerg] unknown directive \"broken_directive_here\" in C:/d/conf/nginx/custom/bad.conf:1{end}")),
            ipc("services:restart", &format!("nginx was not restarted, and the running server was left as it is: nginx: [emerg] unknown directive \"x\" in /home/me/envkit/conf/nginx/custom/bad.conf:1{end}")),
            ipc("sites:setRewrite", &format!("nginx: [emerg] invalid number of arguments in \"add_header\" directive in C:\\d/conf/nginx/nginx.conf:56{end}")),
            ipc("sites:setRewrite", &format!("nginx: [emerg] unknown directive \"ad_header\" in C:\\d/conf/nginx/nginx.conf:56{end}")),
            ipc("redis:saveSettings", "The Redis settings are saved, but Redis did not start: redis exited while starting (exit code: 1): *** FATAL CONFIG FILE ERROR (Redis 8.8.0) *** | Reading the configuration file, at line 11 | >>> 'maxmemory lots' | argument must be a memory value"),
            ipc("backup:restore", "Couldn't unpack files/a.bin from the backup (C:\\s\\shop.restore-tmp-5\\a.bin: Invalid checksum). Nothing was changed."),
        ] {
            assert!(is_benign(&m), "{m}");
        }
        for m in [
            // EnvKit's own files.
            ipc("nginx:saveSettings", &format!("nginx: [emerg] unknown directive \"x\" in C:/d/conf/nginx/nginx.conf:56{end}")),
            ipc("sites:setRewrite", &format!("nginx: [emerg] \"set\" directive is not allowed here in C:/d/conf/nginx/nginx.conf:56{end}")),
            ipc("redis:saveSettings", "The Redis settings are saved, but Redis did not start: redis exited while starting (exit code: 1): *** FATAL CONFIG FILE ERROR (Redis 8.8.0) *** | Reading the configuration file, at line 5 | >>> 'dir \"C:/x\"' | No such file or directory"),
            ipc("backup:restore", "Couldn't unpack files/a.bin from the backup (C:\\s\\a.bin: The device is not ready. (os error 21)). Nothing was changed."),
        ] {
            assert!(!is_benign(&m), "{m}");
        }
    }

    /// The folder picked for "Use existing" is not a data folder. The texts come from the check
    /// itself, so a new wording there can't bring the report back.
    #[test]
    fn a_picked_folder_without_envkit_data_is_benign() {
        let tmp = tempfile::tempdir().unwrap();
        let ipc = |e: &str| format!("Error occurred in handler for 'envkit:settings:useExistingDataDir': Error: {e}");
        for picked in [tmp.path().to_path_buf(), tmp.path().join("gone")] {
            let e = crate::app::data_dir::check_existing(Path::new("current"), &picked).unwrap_err();
            assert!(e.starts_with("That folder "), "{e}");
            assert!(is_benign(&e) && is_benign(&ipc(&e)), "{e}");
        }
        assert!(is_benign(&ipc("That folder doesn't look like an EnvKit data directory (no config.toml, services, or certs). Pick the folder a previous install used, or use \"Move data directory\" to start fresh there.")));
        // A folder that couldn't be looked at: what it holds is unknown.
        // "(os error 5)" alone is benign; in this answer it is not.
        for e in [std::io::Error::other("The request failed due to a fatal device hardware error."), std::io::Error::other("Access is denied. (os error 5)")] {
            let e = crate::app::data_dir::unreadable_folder(Path::new("/home/me/envkit"), &e);
            assert!(!is_benign(&e) && !is_benign(&ipc(&e)), "{e}");
        }
        // The folder EnvKit runs on lost its config: not something the user picked.
        assert!(!is_benign(&ipc("/home/me/envkit doesn't look like an EnvKit data folder (no config.toml). Nothing was changed.")));
    }

    /// A Custom config file with a line Apache can't read was reported as EnvKit's error; the same
    /// mistake in an nginx file was not.
    #[test]
    fn a_line_apache_cannot_read_in_the_users_own_file_is_benign() {
        let refused = |file: &str, why: &str| format!("Error occurred in handler for 'envkit:reloadAll': Error: Apache refused the new config: AH00526: Syntax error on line 11 of {file}:\n{why}");
        let options = "Either all Options must start with + or -, or no Option may.";
        for file in ["~/AppData/Local/envkit/conf/apache/custom/shop.conf", r"C:\d\conf\apache\custom\shop.conf", "/home/me/envkit/conf/apache/custom/shop.conf"] {
            assert!(is_benign(&refused(file, options)), "{file}");
            for why in [
                "Invalid command 'FcgidWrapper', perhaps misspelled or defined by a module not included in the server configuration",
                "SSLCertificateFile: file 'C:/d/certs/sites/shop.crt' does not exist or is empty",
                "<Directory not allowed here",
                "Listen cannot occur within <VirtualHost> section",
            ] {
                assert!(!is_benign(&refused(file, why)), "{why}");
            }
        }
        // Apache's warnings come before the refusal.
        let warned = |file: &str| refused(file, options).replace("config: ", "config: AH00112: Warning: DocumentRoot [C:/sites/old] does not exist\n");
        assert!(is_benign(&warned("C:/d/conf/apache/custom/shop.conf")));
        assert!(!is_benign(&warned("C:/d/conf/apache/envkit-apache.conf")));
        // EnvKit's own files.
        assert!(!is_benign(&refused("C:/d/conf/apache/envkit-apache.conf", options)));
        assert!(!is_benign(&refused("C:/d/services/apache/2.4.68/Apache24/conf/httpd.conf", options)));
    }

    #[test]
    fn a_refusal_the_window_shows_is_not_an_error_of_envkit() {
        let op = |op: &str, why: &str| format!("Error occurred in handler for 'envkit:{op}': Error: {why}");
        for text in [
            op("db:drop", "The snapshot failed, so nothing was dropped: mariadb-dump.exe: Got error: 1356: \"View 'shop.v' references invalid table(s) or column(s) or function(s) or definer/invoker of view lack rights to use them\" when using LOCK TABLES"),
            op("db:drop", "The snapshot failed, so nothing was dropped: ERROR 2002 (HY000): Can't connect to server on '127.0.0.1' (10061)"),
            op("snapshots:restore", "Snapshot 20261224-101500 of \"shop\" can't be restored: the dump ends before the database does (its last line is missing). Nothing was changed. What it has can still be imported from C:\\x\\20261224-101500.sql"),
            op("db:list", "MySQL 9.9 is not set up in EnvKit."),
            op("db:list", "MariaDB 11.4.2 is not set up in EnvKit."),
            op("php:setSettings", "C:\\ProgramData\\envkit\\conf\\php\\php.ini: it is saved as UTF-16, so EnvKit left it alone. Save it as UTF-8 in your editor"),
        ] {
            assert!(is_benign(&text), "{text}");
        }
        // The same words for another reason are still reported.
        for text in [
            op("db:drop", "The snapshot failed, so nothing was dropped: C:\\x\\snapshots\\mysql\\shop: The parameter is incorrect. (os error 87)"),
            op("db:drop", "The snapshot failed, so nothing was dropped: mariadb-dump.exe: unknown option '--x'"),
            op("db:list", "unknown database engine \"x\""),
        ] {
            assert!(!is_benign(&text), "{text}");
        }
    }

    #[test]
    fn reports_are_scrubbed() {
        let win = Path::new(r"C:\Users\Jane Doe");
        let unix = Path::new("/Users/me");
        // Credentials in a URL, with or without a password.
        assert_eq!(scrub_with("git clone failed: fatal: unable to access 'https://me:ghp_secret@github.com/x/y.git/'", unix), "git clone failed: fatal: unable to access 'https://***@github.com/x/y.git/'");
        assert_eq!(scrub_with("mysql://root:pw@127.0.0.1:3306/shop refused", unix), "mysql://***@127.0.0.1:3306/… refused");
        assert_eq!(scrub_with("see http://127.0.0.1:8025/api/v1/messages for user@example.com", unix), "see http://127.0.0.1:8025/api/v1/messages for user@example.com", "no userinfo, nothing changes");
        // Query strings go; a stack frame keeps its line and column.
        assert_eq!(scrub_with("download failed: https://objects.example.com/a.zip?X-Amz-Signature=abc&X-Amz-Credential=k: 403", unix), "download failed: https://objects.example.com/a.zip?… 403");
        assert_eq!(scrub_with("GET \"https://api.envkit.net/v1/share?token=t0p\" 500", unix), "GET \"https://api.envkit.net/v1/share?…\" 500");
        assert_eq!(scrub_with("    at run (tauri://localhost/assets/index.js?v=3:10:5)", unix), "    at run (tauri://localhost/assets/index.js?…:10:5)");
        // The home folder, however it is written.
        assert_eq!(scrub_with("/Users/me/Sites/blog/.env: Permission denied (os error 13)", unix), "~/Sites/blog/.env: Permission denied (os error 13)");
        assert_eq!(scrub_with(r#"open "C:\\Users\\Jane Doe\\Sites\\a.txt" failed"#, win), r#"open "~\\Sites\\a.txt" failed"#);
        assert_eq!(scrub_with("C:/Users/Jane Doe/Sites/a.txt: denied", win), "~/Sites/a.txt: denied");
        if cfg!(windows) {
            assert_eq!(scrub_with(r"c:\users\jane doe\x.log", win), r"~\x.log");
        }
        // Another account's folder loses its name too.
        assert_eq!(scrub_with(r"C:\Users\other\AppData\Local\x and /home/dev/app/y", unix), r"~\AppData\Local\x and ~/app/y");
        assert_eq!(scrub_with("nginx: [emerg] bind() to 0.0.0.0:80 failed", unix), "nginx: [emerg] bind() to 0.0.0.0:80 failed");
        // A home too short to be a folder of its own never eats the text.
        assert_eq!(scrub_with("/etc/hosts: denied", Path::new("/")), "/etc/hosts: denied");

        // What is sent is the scrubbed text: message, stack and url.
        let home = crate::base::paths::home_dir();
        let p = build(&Report {
            source: "console.error".into(),
            message: format!("scrub probe: clone of https://u:p@example.com/r.git into {} failed", home.join("Sites").join("r").display()),
            stack: Some(format!("    at {}:1:2", home.join("src").join("main.rs").display())),
            url: Some("tauri://localhost/index.html?secret=1".into()),
            ..Default::default()
        })
        .unwrap();
        let home_s = home.to_string_lossy().to_string();
        for k in ["message", "stack", "url"] {
            let v = p[k].as_str().unwrap();
            assert!(!v.contains(&home_s) && !v.contains("u:p@") && !v.contains("secret=1"), "{k}: {v}");
        }
        assert!(p["message"].as_str().unwrap().contains("https://***@example.com/r.git into ~"), "{p}");
    }

    #[test]
    fn a_full_disk_under_a_database_export_or_import_is_benign() {
        // A real message, names changed.
        assert!(is_benign(r#"Error occurred in handler for 'envkit:db:snapshot': Error: Failed to snapshot "shop_wp": mariadb-dump.exe: Got errno 28 on write"#));
        assert!(is_benign(r#"Error occurred in handler for 'envkit:db:export': Error: Failed to export "shop_wp": mariadb-dump.exe: Got errno 28 on write"#));
        assert!(is_benign(r#"Error occurred in handler for 'envkit:db:import': Error: Failed to import u100000000_shop261114 (1).sql into "shop_wp": ERROR 1114 (HY000) at line 908293: The table 'wpabc_shop_customer_history' is full"#));
        // Other dump/import failures still page.
        assert!(!is_benign(r#"Error occurred in handler for 'envkit:db:export': Error: Failed to export "a": mariadb-dump.exe: Got errno 13 on write"#));
        assert!(!is_benign(r#"Error occurred in handler for 'envkit:db:import': Error: Failed to import a.sql into "a": ERROR 1064 (42000) at line 3: You have an error in your SQL syntax"#));
    }

    #[test]
    fn a_compile_error_in_the_users_laravel_rust_code_is_benign() {
        // A real message, verbatim head: a syntax error in the project's own src/.
        let mine = "Error occurred in handler for 'envkit:sites:laravelRustRun': Error: cargo exited with code 101: |\nerror: expected one of `!`, `)`, `,`, `.`, `::`, `?`, `{`, or an operator, found `:`\n--> src\\http\\handlers\\about.rs:5:24\n|\n5 |     view(\"skills\", data: { skills })\n|                        ^ expected one of 8 possible tokens\nerror: could not compile `myapp1` (lib) due to 3 previous errors\nwarning: build failed, waiting for other jobs to finish...";
        assert!(is_benign(mine));
        assert!(is_benign("cargo exited with code 101: error[E0425]: cannot find value `x` in this scope\n  --> src/main.rs:3:5\n"));
        // No linker on the machine, a binary still running (os error 32; "(os error 5)" is benign
        // everywhere already), an error inside a dependency: still reported.
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:laravelRustRun': Error: cargo exited with code 101: error: linker `link.exe` not found\n  |\n  = note: program not found\nerror: could not compile `proc-macro2` (build script) due to 1 previous error"));
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:laravelRustRun': Error: cargo exited with code 101: error: failed to remove file `C:\\app\\target\\debug\\demo.exe`\n\nCaused by:\n  The process cannot access the file because it is being used by another process. (os error 32)"));
        assert!(!is_benign("cargo exited with code 101: error[E0599]: no method named `foo` found\n   --> ~\\.cargo\\registry\\src\\index.crates.io-1949cf8c6b5b557f\\laravel-rust-0.1.4\\src\\lib.rs:9:5\n"));
        assert!(!is_benign("cargo exited with code 1: error: expected item\n --> src/main.rs:1:1"));
        // A real message: only the tail of the output survived.
        let tail = "Error occurred in handler for 'envkit:sites:laravelRustRun': Error: cargo exited with code 101: |                   |\n|                   this argument influences the type of `Ok`\nnote: tuple variant defined here\n--> /rustc/58cf8f9c35b355199727627d07ae34a4e2846d67/library\\core\\src\\result.rs:562:4\nwarning: unused import: `laravel::prelude`\n--> src\\models\\tenant_settings.rs:2:5\n|\n2 | use laravel::prelude::*;\n|     ^^^^^^^^^^^^^^^^\nSome errors have detailed explanations: E0308, E0425, E0599.\nFor more information about an error, try `rustc --explain E0308`.\nerror: could not compile `flow_bridge` (lib) due to 10 previous errors; 3 warnings emitted";
        assert!(is_benign(tail));
        // A linker failure after the project's own warnings has no rustc E-code: still reported.
        assert!(!is_benign("cargo exited with code 101: warning: unused import: `x`\n--> src\\main.rs:2:5\nerror: linking with `link.exe` failed: exit code: 1181\nerror: could not compile `app` (bin \"app\") due to 1 previous error"));
    }

    #[test]
    fn ftp_user_form_refusals_are_benign() {
        // A real message: Services → FTP → Add user with a
        // short password. The toast says what to type.
        assert!(is_benign("Error occurred in handler for 'envkit:ftp:addUser': Error: Use a password of at least 6 characters."));
        assert!(is_benign("Error occurred in handler for 'envkit:ftp:setPassword': Error: Use a password of at most 72 characters."));
        assert!(is_benign("Error occurred in handler for 'envkit:ftp:addUser': Error: There is already an FTP user named alice."));
        assert!(is_benign("Error occurred in handler for 'envkit:ftp:addUser': Error: A user's folder is a folder inside the FTP folder (like `my-site`), not a full path or one with `..`."));
        // A real message: the folder typed in Add user isn't there.
        assert!(is_benign("Error occurred in handler for 'envkit:ftp:addUser': Error: The folder `My-ftp-test` doesn't exist in the FTP folder."));
        assert!(is_benign("Error occurred in handler for 'envkit:ftp:addUser': Error: `site` is not a folder inside the FTP folder."));
        // The users file failing to read is EnvKit's problem: still reported.
        assert!(!is_benign("Error occurred in handler for 'envkit:ftp:addUser': Error: The FTP users file /x/users.json can't be read (denied). FTP users can't be changed until it can."));
    }

    #[test]
    fn a_new_project_database_with_tables_is_benign() {
        // A real message: migrate stopped on a database that already
        // had the tables. Creating now refuses before the build with db_has_tables_message; the
        // raw migrate failure stays reported.
        let raw = "Error occurred in handler for 'envkit:sites:createLaravelGo': Error: migrate failed: go exited with code 1: Migrating `0001_01_01_000000_create_users_table`...
migration `0001_01_01_000000_create_users_table` failed: ERROR: relation \"users\" already exists (SQLSTATE 42P07) (SQL: create table \"users\" (\"id\" bigserial not null primary key, \"name\" varchar(255) not null, \"email\" varchar(255) not null, \"email_verified_at\" timestamp(6) without time zone null, \"password\" varchar(255) not null, \"remember_token\" varchar(100) null, \"created_at\" timestamp(6) without time zone null, \"updated_at\" timestamp(6) without time zone null))
exit status 1";
        assert!(!is_benign(raw));
        let refused = format!("Error occurred in handler for 'envkit:sites:createLaravelGo': Error: Database failed: {}", crate::databases::db::db_has_tables_message("postgres", "shop", 9));
        assert!(is_benign(&refused), "{refused}");
    }

    #[test]
    fn a_dropped_database_with_foreign_files_left_is_benign() {
        // The raw error still pages, it is what remains when EnvKit finds no file to name.
        assert!(!is_benign("Error occurred in handler for 'envkit:db:drop': Error: ERROR 1010 (HY000) at line 1: Error dropping database (can't rmdir '.\\shop_db', errno: 41 \"Directory not empty\")"));
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("orders.ibd"), "x").unwrap();
        let said = crate::databases::db::drop_folder_left_message("shop_db", tmp.path()).unwrap();
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:db:drop': Error: {said}")), "{said}");
    }

    #[test]
    fn a_folder_that_can_never_be_a_site_is_benign() {
        let e = |op: &str, why: &str| is_benign(&format!("Error occurred in handler for 'envkit:{op}': Error: {why}"));
        let drive = "D:\\ is a whole drive. Everything on it could be read at the site's address, so it can't be a site. Choose the project's own folder.";
        assert!(e("sites:add", drive) && e("add_site", drive));
        // The rule's own words, so that a new wording there fails here.
        let tmp = tempfile::tempdir().unwrap();
        let data = tmp.path().join("envkit");
        std::fs::create_dir_all(data.join("certs")).unwrap();
        let rule = crate::settings::site_root::Rule::new(&data);
        let root = tmp.path().ancestors().last().unwrap();
        for dir in [root, data.as_path(), tmp.path(), crate::base::paths::home_dir().as_path()] {
            let why = rule.refusal(dir).unwrap();
            assert!(e("sites:add", &why), "{why}");
        }
        // Refused by a list of names, which can be wrong: still reported. So is the same refusal
        // from an operation where nobody picked a folder.
        let why = rule.refusal(&data.join("certs")).unwrap();
        assert!(!e("sites:add", &why), "{why}");
        assert!(!e("sites:add", "C:\\Windows is a system folder, so it can't be a site. Choose the project's own folder."));
        assert!(!e("settings:save", drive));
    }

    #[test]
    fn a_taken_site_name_is_benign() {
        // A real message: Sites → Add existing on a folder whose name a
        // site already has. The user sees the message, and only they can pick another name.
        assert!(is_benign("Error occurred in handler for 'envkit:sites:add': Error: a site named \"blueprint\" already exists"));
        assert!(is_benign("Error occurred in handler for 'envkit:sites:worktreeCreate': Error: A site named \"shop-feature\" already exists."));
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:add': Error: invalid site name \"a b\": use letters, digits, dots, hyphens and underscores"));
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:add': Error: folder /x/blueprint does not exist"));
    }

    #[test]
    fn a_reserved_site_hostname_is_benign() {
        // A real message: Site → Domain set to the LAN address.
        assert!(is_benign("Error occurred in handler for 'envkit:sites:setDomain': Error: 192.168.1.10 always means this computer. Pick another hostname."));
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:sites:setDomain': Error: {}", crate::settings::config::ip_address_refusal("192.168.1.10"))));
        assert!(is_benign("Error occurred in handler for 'envkit:sites:setDomain': Error: phpmyadmin.test is phpMyAdmin's address. Pick another hostname."));
        // A hosts file or apply failure under the same handler is EnvKit's problem: still reported.
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:setDomain': Error: couldn't write the hosts file: Access is denied."));
    }

    #[test]
    fn a_node_version_nvm_does_not_know_is_benign() {
        // A real message: Node → Install with "27" while
        // Node 27 had only alpha builds. nvm-windows refuses it and the user sees why.
        assert!(is_benign("Error occurred in handler for 'envkit:node:nvmInstall': Error: \"27\" is not a valid version number (or partial version number).\n\nIf you are trying to install a version that was just announced within the last few minutes, it may not be available for download yet (try again in 15 minutes)."));
        assert!(is_benign("\"99.1\" is not a valid version number (or partial version number)."));
        assert!(!is_benign("Error occurred in handler for 'envkit:node:nvmInstall': Error: Invalid Node version: abc"));
        assert!(!is_benign("Error occurred in handler for 'envkit:node:nvmInstall': Error: nvm install exited with code 1."));
    }

    #[test]
    fn a_postgres_without_the_postgres_role_is_benign_once_explained() {
        for op in ["list", "listUsers"] {
            let text = format!("Error occurred in handler for 'envkit:db:{op}': Error: PostgreSQL has no role named postgres, the one EnvKit connects as. Its data folder (~\\AppData\\Local\\envkit\\services\\postgres\\16.15/data) was set up with another superuser. Connect with the superuser it does have (often the name of the account that set it up) and run: CREATE ROLE postgres SUPERUSER LOGIN;");
            assert!(is_benign(&text), "{text}");
        }
        let why = "PostgreSQL has no role named postgres, the one EnvKit connects as. Another PostgreSQL is answering on port 5432. Stop that server, or give EnvKit's PostgreSQL another port in Settings → Ports.";
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:db:export': Error: Failed to export \"shop\": {why}")));
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:db:import': Error: Failed to import shop (1).sql into \"shop\": {why}")));
        for op in ["schema", "schemaOpen"] {
            assert!(is_benign(&format!("Error occurred in handler for 'envkit:db:{op}': Error: Failed to read the structure of \"shop\": {why}")), "{op}");
        }
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:db:snapshot': Error: Failed to snapshot \"shop\": {why}")));
        assert!(!is_benign("Error occurred in handler for 'envkit:db:schema': Error: Failed to read the structure of \"shop\": pg_dump: error: FATAL:  role \"postgres\" does not exist"));
        assert!(!is_benign("Error occurred in handler for 'envkit:db:export': Error: Failed to export \"shop\": pg_dump: error: FATAL:  role \"postgres\" does not exist"));
        // Not explained, or another role: still reported.
        assert!(!is_benign("Error occurred in handler for 'envkit:db:list': Error: psql: error: FATAL:  role \"postgres\" does not exist"));
        assert!(!is_benign("Error occurred in handler for 'envkit:db:list': Error: PostgreSQL has no role named app"));
    }

    #[test]
    fn laravel_new_on_a_linux_without_git_or_curl_is_benign_with_its_next_step() {
        // What was reported: neither says what to do.
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:createLaravelRust': Error: Git failed: Git install is only supported on Windows and macOS."));
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:createLaravelRust': Error: laravel new failed: laravel new exited with code 1: couldn't run `curl`: No such file or directory (os error 2)"));
        for (git, curl) in [(false, true), (true, false), (false, false)] {
            let said = crate::services::build_tools::linux_cli_tools_missing(git, curl).unwrap();
            for op in ["createLaravelRust", "createLaravelGo"] {
                assert!(is_benign(&format!("Error occurred in handler for 'envkit:sites:{op}': Error: Git failed: {said}")), "{said}");
            }
        }
    }

    #[test]
    fn a_port_held_by_another_program_is_benign_with_its_next_step() {
        // The old wording had no next step and was reported.
        let old = "Error occurred in handler for 'envkit:mysql:restart': Error: port 3306 is in use by another program";
        assert!(!is_benign(old));
        let now = format!("Error occurred in handler for 'envkit:mysql:restart': Error: {}", crate::services::supervisor::port_held_reason(3306));
        assert!(is_benign(&now));
        assert!(is_benign(&crate::services::supervisor::port_held_reason(80)));
        // A holder EnvKit names (possibly its own leftover) still pages.
        assert!(!is_benign("Error occurred in handler for 'envkit:mysql:restart': Error: port 3306 is in use by pid 4242 (/usr/sbin/mysqld)"));
        assert_eq!(crate::app::telemetry::start_failed_props("mysql", &crate::services::supervisor::port_held_reason(3306))["code"], "port_in_use");
    }

    /// createLaravel, createLaravelRust, createLaravelGo and their Prepare put the step before it.
    #[test]
    fn the_database_step_reports_a_held_port_as_the_start_does() {
        let step = |why: &str| format!("Error occurred in handler for 'envkit:sites:createLaravelRust': Error: Database failed: {why}");
        assert!(is_benign(&step("port 5432 is in use by another program. Stop it, or pick another port in Settings → Ports.")));
        assert!(is_benign(&step(&crate::services::supervisor::port_held_reason(3306))));
        // A holder EnvKit names (possibly its own leftover), and any other failed start.
        assert!(!is_benign(&step("port 5432 is in use by pid 4242 (/usr/lib/postgresql/16/bin/postgres)")));
        assert!(!is_benign(&step("PostgreSQL did not start")));
    }

    #[test]
    fn a_site_backup_database_on_a_foreign_port_is_benign() {
        // engine.rs foreign_site_db_port, verbatim (backup.create / backup.restore).
        for text in [
            "Error occurred in handler for 'envkit:backup:create': Error: shop's database is on port 5433, which is not a PostgreSQL server EnvKit runs — back it up with that server's own tools.",
            "shop's database is on port 3399, which is not a MySQL/MariaDB server EnvKit runs — back it up with that server's own tools.",
            "Error occurred in handler for 'envkit:backup:restore': Error: shop's database is on port 5432, which is not a PostgreSQL server EnvKit runs — restore the files only, or import the dump with that server's own tools.",
            "shop's database is on port 3307, an extra MySQL/MariaDB version: site backups of an extra version are not in this build yet — use Databases → Snapshots after making it the active version.",
            "Error occurred in handler for 'envkit:backup:restore': Error: my-app's database is on port 3307, an extra MySQL/MariaDB version: site restores into an extra version are not in this build yet — make it the active version first.",
            "Error occurred in handler for 'envkit:backup:create': Error: shop: the site's database server is db.example.com, not EnvKit's — back it up with that server's own tools.",
            "shop: the site's DB_PORT is ${FORWARD_DB_PORT}, which EnvKit can't read as a port — restore the files only, or import the dump with that server's own tools.",
            "shop: the site's database is reached through the socket /tmp/mysql.sock, which isn't one of EnvKit's servers — back it up with that server's own tools.",
        ] {
            assert!(is_benign(text), "{text}");
        }
        assert!(!is_benign("shop's database is on port 5433, which is not a MongoDB server EnvKit runs — back it up with that server's own tools."));
        assert!(!is_benign("shop's database is on port 5433, which is not a PostgreSQL server EnvKit runs — back it up with that server's own tools.\nthen something broke"));
        assert!(!is_benign("Failed to dump database \"shop\": ERROR 2003 (HY000): Can't connect to MySQL server on '127.0.0.1'"));
    }

    #[test]
    fn an_automatic_backups_refusals_are_benign() {
        // engine/backup_schedule.rs and sites/backup_schedule.rs, verbatim.
        for text in [
            "A backup or restore of shop is running. Try again when it is done.",
            "Error occurred in handler for 'envkit:backup:setSchedule': Error: The backup folder /mnt/nas/shop isn't there. Connect the drive or choose another folder.",
            r"The backup folder \\nas\backups doesn't answer. Check that the drive or network storage is on, or choose another folder.",
            r"C:\www\shop\backups is inside a site's folder (C:\www\shop). Choose a folder outside of your sites.",
        ] {
            assert!(is_benign(text), "{text}");
        }
        assert!(!is_benign("Error occurred in handler for 'envkit:backup:setSchedule': Error: backup-schedules.json: expected value at line 1 column 1"));
    }

    #[test]
    fn a_system_packaged_service_refusal_is_benign() {
        // Refusals the user reads in the app, for a server or PHP the distribution's packages provide.
        assert!(is_benign("Error occurred in handler for 'envkit:services:uninstall': Error: PHP-FPM comes from the system's packages, not a download"));
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:install_php_extension': Error: {}", crate::services::pecl::PECL_LINUX)));
        assert!(is_benign(crate::services::pecl::PECL_WINDOWS_ONLY) && is_benign(crate::services::frankenphp_pecl::WINDOWS_ONLY));
        assert!(!is_benign("Error occurred in handler for 'envkit:services:uninstall': Error: PHP-FPM comes from the system's packages, not a download
then something broke"));
        assert!(!is_benign("PECL download failed: HTTP 404"));
    }

    #[test]
    fn linux_low_ports_without_a_system_nginx_is_benign() {
        // A real message: Start with ports 80/443 and no nginx
        // package installed. The message now says what to install, and that answer is benign.
        let reported = "Error occurred in handler for 'envkit:ports:enableLow': Error: no system nginx found to copy";
        let now = format!("Error occurred in handler for 'envkit:ports:enableLow': Error: {}", crate::engine::NO_SYSTEM_NGINX);
        assert!(now.starts_with(reported) && now.contains("nginx package"));
        assert!(is_benign(&now));
        assert!(!is_benign(reported));
        assert!(!is_benign("Error occurred in handler for 'envkit:ports:enableLow': Error: elevation failed: pkexec exited with code 127"));
    }

    #[test]
    fn an_admin_ui_whose_database_is_off_is_benign() {
        // A real message.
        assert!(is_benign("Error occurred in handler for 'envkit:adminUi:setPgAdmin': Error: pgAdmin failed to start:\nPostgreSQL is turned off in Settings → Services; turn it on to use its web UI."));
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:adminUi:setMongoExpress': Error: {}", crate::services::admin_ui::admin_ui_db_off_message("MongoDB"))));
        assert!(!is_benign("Error occurred in handler for 'envkit:adminUi:setPgAdmin': Error: pgAdmin failed to start:\npgadmin: exited with code 1"));
    }

    #[test]
    fn a_declined_prompt_for_an_admin_uis_name_is_not_reported() {
        let windows = "Error occurred in handler for 'envkit:adminUi:setPgAdmin': Error: pgAdmin is running (http://127.0.0.1:8200/), but pgadmin.test couldn't be added to the hosts file: the administrator prompt was cancelled. The browser can't find pgadmin.test until the hosts file maps it to 127.0.0.1.";
        assert!(is_benign(windows));
        assert!(is_benign("Error occurred in handler for 'envkit:adminUi:setMongoExpress': Error: mongo-express is running (http://127.0.0.1:8201/), but mongo.test couldn't be added to /etc/hosts: the administrator prompt was cancelled. The browser can't find mongo.test until /etc/hosts maps it to 127.0.0.1."));
        // The hosts file failing by itself, and a web server that failed in the same call, are EnvKit's.
        assert!(!is_benign(&windows.replace("the administrator prompt was cancelled", "could not start the elevated helper (error 1920)")));
        assert!(!is_benign(&windows.replace("Error: pgAdmin is", "Error: nginx failed to start: exited with code 1\n\npgAdmin is")));
    }

    #[test]
    fn a_closed_program_its_manager_starts_again_is_benign_and_one_that_stays_is_not() {
        assert!(is_benign("Error occurred in handler for 'envkit:ports:close': Error: It closed, but started again and took port 6379 back. Quit its app, then try again."));
        assert!(!is_benign("Error occurred in handler for 'envkit:ports:close': Error: Port 6379 is still in use. Close the program yourself, then try again."));
    }

    #[test]
    fn a_node_folder_still_in_use_is_benign() {
        // A real message, verbatim, and the message with what runs.
        let out = "Uninstalling node v26.13.0...Error removing node v26.13.0\nManually remove ~\\CONFIG~1\\herd\\bin\\nvm\\v26.13.0.";
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:node:nvmUninstall': Error: {}", crate::services::nvm::uninstall_failed_message("26.13.0", out, &[]))));
        assert!(is_benign(&crate::services::nvm::uninstall_failed_message("26.13.0", out, &[(7, r"C:\nvm\v26.13.0\node.exe".into())])));
        // nvm's own line alone (no EnvKit hint) and other uninstall failures are still reported.
        assert!(!is_benign(&format!("Error occurred in handler for 'envkit:node:nvmUninstall': Error: {out}")));
        assert!(!is_benign("Error occurred in handler for 'envkit:node:nvmUninstall': Error: nvm could not remove Node 26.13.0.\nIf a terminal, editor or dev server is still running Node 26.13.0, close it, then try again."));
    }

    #[test]
    fn git_extract_blocked_by_antivirus_is_benign() {
        // A real message.
        assert!(is_benign("Error occurred in handler for 'envkit:git:install': Error: Git did not extract correctly — antivirus may have blocked it."));
        assert!(is_benign(r"Error occurred in handler for 'envkit:git:install': Error: Git did not extract correctly — antivirus may have blocked it. Allow C:\Users\a\AppData\Local\envkit\tools\git through your antivirus and retry."));
        // Other Git install failures, and anything appended to this one, stay reported.
        assert!(!is_benign("Error occurred in handler for 'envkit:git:install': Error: The Git installer failed (exit code 2)."));
        assert!(!is_benign("Error occurred in handler for 'envkit:git:install': Error: Git did not extract correctly — antivirus may have blocked it. Run the installer again later."));
    }

    #[test]
    fn extract_blocked_names_the_folder() {
        let m = crate::sites::git::extract_blocked(std::path::Path::new(r"C:\d\tools\git"));
        assert!(m.contains(r"Allow C:\d\tools\git through your antivirus"), "{m}");
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:git:install': Error: {m}")), "{m}");
    }

    #[test]
    fn deleting_a_backup_already_gone_is_benign() {
        // A real message: the zip was gone before Delete was clicked.
        assert!(is_benign(r"Error occurred in handler for 'envkit:backup:remove': Error: Backup not found: ~\AppData\Local\envkit\backups\adminPanel\adminPanel-20261202-142725.zip"));
        assert!(is_benign("Backup not found: /Users/a/.envkit/backups/shop/shop-20261202-142725.zip"));
        // Anything after the path (an I/O error) and other delete failures stay reported.
        assert!(!is_benign(r"Error occurred in handler for 'envkit:backup:remove': Error: Backup not found: C:\b\shop.zip: The device is not ready. (os error 21)"));
        assert!(!is_benign("Error occurred in handler for 'envkit:backup:remove': Error: Refusing to delete a non-zip backup path."));
    }

    #[test]
    fn a_site_process_that_fails_to_start_is_benign() {
        // A real message: the user's own process
        // runs the Stripe CLI, which isn't installed. Classic filters `process:…: exited with code`.
        assert!(is_benign("Error occurred in handler for 'envkit:sites:startProcess': Error: process-my-shop-v2-0a1b2c3d exited while starting (exit code: 1): Der Befehl \"stripe\" ist entweder falsch geschrieben oder | konnte nicht gefunden werden."));
        assert!(is_benign("process-shop-1 exited while starting (exit code: 1)"));
        assert!(!is_benign("nginx exited while starting (exit code: 1)"));
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:startProcess': Error: mysql exited while starting (exit code: 1)"));
    }

    #[test]
    fn refusals_of_the_callers_input_are_benign_and_their_neighbours_are_not() {
        let e = |ch: &str, m: &str| is_benign(&format!("Error occurred in handler for 'envkit:{ch}': Error: {m}"));
        // Whole messages, as the app words them.
        for (ch, m) in [
            ("gitProfiles:remove", "This profile is the global default: clear the default first."),
            ("gitProfiles:remove", "This profile is applied to library: revert it there first (Site → Git → Identity)."),
            ("gitProfiles:save", "Enter the email for commits (user.email)."),
            ("sites:gitRun", "A local branch \"main\" already exists and tracks origin/main, so sandbox/main can't be checked out under the same name. Switch to \"main\" instead."),
            ("add_site", "folder C:\\Users\\u\\Documents\\myblog does not exist"),
            ("runtimeTool:info", "Unknown runtime tool: composer"),
            ("sites:setSsl", "Unknown SSL mode: \"off\" (local or letsencrypt)"),
            ("sites:laravelPrepare", "php artisan key:generate failed: TypeError \n\n  Cannot assign null to property App\\Services\\X::$apiToken of type string\n\n  at app\\Services\\X.php:36\n     32▕ "),
            ("sites:laravelPrepare", "php artisan migrate failed: INFO  Running migrations.  \n\n  2017_08_24_000000_modify_users_table ... 424.44ms FAIL\n\n   PDOException \n\n  There is no active transaction\n\n  at vendor/laravel/x.php:54"),
        ] {
            assert!(e(ch, m), "{ch}: {m}");
        }
        let log = crate::sites::logs::tail(Path::new("."), &[], "queue:shop:mail", 5).unwrap_err();
        assert!(e("tail_log", &log) && !e("logs:tail", &log), "{log}");
        let host = crate::settings::site_meta::hostname("shop_mobile.test", false).unwrap_err();
        assert!(e("sites:setDomain", &host), "{host}");
        assert!(e("set_site_framework", "Unknown framework: rust (one of laravel, generic). Static files …"));
        for (ch, m) in [
            ("sites:setFramework", "Unknown framework: rust (one of laravel, generic)."),
            ("runtimeTool:info", "Unknown runtime tool: java"),
            ("sites:setSsl", "Unknown SSL mode: \"lets-encrypt\" (local or letsencrypt)"),
            ("sites:setSsl", "Unknown SSL mode: true (local or letsencrypt)"),
            ("sites:add", "folder C:\\x does not exist"),
            ("sites:laravelPrepare", "php artisan key:generate failed: TypeError \n\n  Unsupported operand types\n\n  at vendor/laravel/x.php:54"),
            ("node:pmInstall", "npm error code E404"),
        ] {
            assert!(!e(ch, m), "{ch}: {m}");
        }
    }

    #[test]
    fn mcp_mail_without_mailpit_installed_is_benign() {
        let reported = r#"Error occurred in handler for 'envkit:list_mail': Error: Mailpit is not installed. Install it with the install_service tool (id "mailpit"), then start it with start_service (name "mailpit")."#;
        assert!(is_benign(reported));
        assert!(is_benign(&reported.replace("list_mail", "read_mail")));
        assert!(reported.ends_with(crate::sites::mail_tools::NOT_INSTALLED), "the filter follows the tools' own answer");
        // From another channel, with more behind it, or an installed Mailpit that doesn't answer: still reported.
        assert!(!is_benign(&reported.replace("envkit:list_mail", "envkit:mail:list")));
        assert!(!is_benign(&format!("{reported} The install failed.")));
        assert!(!is_benign(&format!("Error occurred in handler for 'envkit:list_mail': Error: {}", crate::sites::mail_tools::not_running(8025))));
    }

    #[test]
    fn mcp_tinker_on_a_site_that_is_not_laravel_is_benign() {
        assert!(is_benign("Error occurred in handler for 'envkit:tinker_eval': Error: Not a Laravel project"));
        // The window offers Tinker on Laravel sites only, so its own call still pages.
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:tinkerEval': Error: Not a Laravel project"));
    }

    #[test]
    fn mcp_answers_that_ask_for_the_commands_or_a_env_are_benign() {
        let e = |ch: &str, m: &str| is_benign(&format!("Error occurred in handler for 'envkit:{ch}': Error: {m}"));
        let commands = "Pass commands: the exact list you showed the user (from the call without confirm).";
        assert!(e("run_project_task", commands));
        // The window always sends the list, and a task that ran and failed is another matter.
        assert!(!e("sites:runProjectTask", commands));
        assert!(!e("run_project_task", &format!("{commands} The task failed.")));
        let no_env = crate::sites::worktree::parent_database(None).unwrap_err();
        assert_eq!(no_env, "The site has no .env, so EnvKit can't tell which database it uses. Its own database for a branch needs a .env that names it (Laravel or Bedrock); WordPress with wp-config.php is not supported yet.");
        assert!(e("create_worktree_site", &no_env) && e("sites:createWorktree", &no_env));
        assert!(!e("sites:remove", &no_env));
        for ch in ["create_worktree_site", "sites:createWorktree"] {
            assert!(!e(ch, &format!("{no_env} The task failed.")), "{ch}");
        }
        // A .env that is there and can't be read is not a site without one.
        let dir = tempfile::tempdir().unwrap();
        let missing = crate::sites::worktree::read_env(dir.path());
        std::fs::write(dir.path().join(".env"), b"DB_DATABASE=\xff\xfe").unwrap();
        let unreadable = crate::sites::worktree::read_env(dir.path());
        assert_eq!(missing, Ok(None));
        let unreadable = unreadable.unwrap_err();
        assert!(unreadable.contains("permissions") && unreadable.contains("UTF-8"), "{unreadable}");
        assert!(!e("create_worktree_site", &unreadable) && !e("sites:createWorktree", &unreadable), "{unreadable}");
        assert!(!e("create_worktree_site", "fatal: not a git repository"));
    }

    #[test]
    fn a_site_set_to_laravel_go_or_rust_whose_files_are_not_is_benign() {
        let reported = r#"Error occurred in handler for 'envkit:sites:laravelGoPreparePlan': Error: "shop-api" is not a Laravel for Go app (go.mod does not require go.laravel.com)."#;
        assert!(is_benign(reported));
        let now = format!("Error occurred in handler for 'envkit:sites:laravelGoPreparePlan': Error: {}", crate::sites::laravel_go::not_an_app("shop-api"));
        assert!(now.starts_with(reported) && now.contains("Configuration → Framework"), "{now}");
        assert!(is_benign(&now), "{now}");
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:sites:laravelRustPreparePlan': Error: {}", crate::sites::laravel_rust::not_an_app("shop"))));
        // `laravel new` leaving no app behind is a create that failed, not a refusal.
        assert!(!is_benign(r"Error occurred in handler for 'envkit:sites:createLaravelGo': Error: laravel new failed: C:\www\shop is not a Laravel for Go app (no go.mod requiring go.laravel.com)."));
    }

    #[test]
    fn a_mailer_a_laravel_rust_app_does_not_have_is_benign_with_its_next_step() {
        let cargo = "cargo exited with code 1: the application's mailers are invalid: default mailer `smtp` isn't defined";
        let said = crate::sites::laravel_rust::console_error(cargo.into());
        for step in ["Writing .env failed: ", "migrate failed: ", ""] {
            let ipc = format!("Error occurred in handler for 'envkit:sites:laravelRustPrepare': Error: {step}");
            assert!(!is_benign(&format!("{ipc}{cargo}")), "without its next step");
            assert!(is_benign(&format!("{ipc}{said}")), "{step}");
        }
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:laravelRustPrepare': Error: migrate failed: cargo exited with code 101: thread 'main' panicked"));
    }

    #[test]
    fn a_dev_server_port_out_of_range_is_benign() {
        let m = crate::engine::dev_port_out_of_range(80);
        assert!(m.contains("Port 80 ") && m.contains("1024 to 65535"), "{m}");
        assert!(is_benign(&m));
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:sites:setDevServer': Error: {m}")));
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:setDevServer': Error: npm exited while starting"));
    }

    #[test]
    fn refused_proxy_routes_and_a_disabled_process_are_benign() {
        // A real message: an MCP caller's own input refused.
        assert!(is_benign("Error occurred in handler for 'envkit:set_site_proxy_routes': Error: Proxy route 1 (/): A route cannot be \"/\" alone — that is the whole site."));
        assert!(is_benign("Error occurred in handler for 'envkit:start_site_process': Error: Process is not enabled for this site"));
        assert!(is_benign("Proxy route 2: Enter a path for every route."));
        assert!(is_benign("Proxy route 3 (/api): Enter a port between 1 and 65535."));
        assert!(is_benign("Proxy routes: A site can have at most 20 proxy routes."));
        // Anything else from these handlers still pages.
        assert!(!is_benign("Error occurred in handler for 'envkit:set_site_proxy_routes': Error: nginx -t failed: unknown directive"));
        assert!(!is_benign("Error occurred in handler for 'envkit:start_site_process': Error: Process is not enabled for this site, and the config could not be read"));
    }

    #[test]
    fn an_agents_grant_without_an_access_level_is_benign() {
        let e = |op: &str, why: &str| is_benign(&format!("Error occurred in handler for 'envkit:{op}': Error: {why}"));
        let grants = serde_json::json!([{ "database": "shop" }]);
        let now = crate::databases::db_users::checked_grants("mariadb", &grants, &[], |_| true).unwrap_err();
        // The first one is what 1.0.17 and older say.
        for why in ["Choose an access level for \"shop\".", now.as_str()] {
            assert!(e("create_db_user", why) && e("update_db_user", why), "{why}");
            assert!(!e("db:createUser", why) && !e("db:updateUser", why), "{why}");
        }
        assert!(!e("create_db_user", "The database server closed the connection"));
    }

    #[test]
    fn a_queue_worker_that_fails_to_start_is_benign() {
        // A real message: the user's own Laravel app fails to boot
        // (routes/channels.php calls Broadcast::channel), so its queue worker exits. Same as a site process.
        assert!(is_benign("Error occurred in handler for 'envkit:sites:restartQueueWorker': Error: queue-shop-0a1b2c3d-0 exited while starting (exit status: 1):   10  routes/channels.php:6 |       Illuminate\\Support\\Facades\\Facade::__callStatic(\"channel\") |       \u{1b}[2m+8 vendor frames \u{1b}[22m |   19  artisan:16 |       Illuminate\\Foundation\\Application::handleCommand(Object(Symfony\\Component\\Console\\Input\\ArgvInput))"));
        assert!(is_benign("queue-shop-w1-0 exited while starting (exit status: 1)"));
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:restartQueueWorker': Error: redis exited while starting (exit status: 1)"));
    }

    #[test]
    fn a_second_run_of_a_running_script_is_benign() {
        // A real message: Run on a package.json
        // script that was already running. The guard refuses it and the toast says so.
        assert!(is_benign("Error occurred in handler for 'envkit:sites:startScriptRun': Error: \"dev\" is already running."));
        assert!(is_benign("\"build:watch\" is already running."));
        assert!(!is_benign("Error occurred in handler for 'envkit:services:switchSilo': Error: A switch between MinIO and SILO is already running."));
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:create': Error: A project creation with id 7 is already running."));
    }

    #[test]
    fn explain_answers_the_user_already_sees_are_benign() {
        // A real message.
        for m in [
            "Error occurred in handler for 'envkit:service:explain': Error: No AI agent is connected. Install Claude Code, Codex or OpenCode, then pick it on the AI page (AI → Connect).",
            "Error occurred in handler for 'envkit:service:explain': Error: Codex could not answer: Reconnecting... 5/5 (unexpected status 404 Not Found: {\"detail\":\"Not Found\"}, url: wss://chatgpt.com/backend-api/codex/responses, cf-ray: 8f0000000000abcd-FRA, request id: 00000000-0000-4000-8000-000000000001)",
        ] {
            assert!(is_benign(m), "{m}");
        }
        assert!(is_benign(crate::ai::ai_explain::NO_AI_AGENT_MESSAGE));
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:service:explain': Error: Codex could not answer: {}", crate::ai::ai_explain::CODEX_NOT_SIGNED_IN)));
        assert!(!is_benign("Error occurred in handler for 'envkit:service:explain': Error: Codex could not answer: it answered with nothing. Try again."));
        assert!(is_benign("Error occurred in handler for 'envkit:ai:explain': Error: OpenCode could not answer: OpenCode's install is broken: C:\\npm\\opencode.cmd points at a file that no longer exists. Reinstall OpenCode, or pick another agent in AI → Connect."));
    }

    #[test]
    fn user_facing_conditions_of_beta8_are_benign() {
        for m in [
            // A Chinese Windows' refused connect.
            "Error occurred in handler for 'envkit:mail:list': Error: Mailpit isn't answering: tcp connect error: 由于目标计算机积极拒绝，无法连接。 (os error 10061)",
            "download failed: error decoding response body: Connection reset by peer (os error 54)",
            "download failed: Connection reset by peer (os error 104)",
            "download failed: 远程主机强迫关闭了一个现有的连接。 (os error 10054)",
            "Error occurred in handler for 'envkit:switch:prepare': Error: The download stopped: Connection reset by peer (os error 54)",
            "Error occurred in handler for 'envkit:sites:artisan': Error: In Connection.php line 825: SQLSTATE[HY000] [2002]",
            "Error occurred in handler for 'envkit:run_artisan': Error: Class \"App\\Foo\" not found",
            "Error occurred in handler for 'envkit:ai:explain': Error: Claude Code could not answer: Failed to authenticate. API Error: 401",
            "Error occurred in handler for 'envkit:db:list': Error: postgres is not running; start it first",
            "Error occurred in handler for 'envkit:sites:setDevServer': Error: port 80 can't be used for a dev server (below 1024, or used by EnvKit or another site)",
        ] {
            assert!(is_benign(m), "{m}");
        }
        for m in [
            "nginx exited while starting (os error 10013)",
            "Error occurred in handler for 'envkit:sites:create': Error: artisan key:generate failed",
            "Claude Code could not answer: it answered with nothing. Try again.",
            "Error occurred in handler for 'envkit:services:start': Error: nginx is not running",
            "connection reset (os error 1054)",
            // A reset between the window and envkitd (the daemon died) still reports.
            "Error occurred in handler for 'envkit:status': Error: Connection reset by peer (os error 54)",
        ] {
            assert!(!is_benign(m), "{m}");
        }
    }

    #[test]
    fn codes_and_services() {
        assert_eq!(error_code("open ENOENT: no such file", None).as_deref(), Some("ENOENT"));
        // Longer than 9 letters: no errno match, as in Electron.
        assert_eq!(error_code("connect ECONNREFUSED 127.0.0.1:80", None), None);
        assert_eq!(error_code("mysql: exited with code 1", None).as_deref(), Some("exit 1"));
        assert_eq!(error_code("bind() failed (10013: An attempt was made)", None).as_deref(), Some("win 10013"));
        assert_eq!(error_code("plain", None), None);
        assert_eq!(guess_service("MariaDB failed to start").as_deref(), Some("mariadb"));
        assert_eq!(guess_service("nothing here"), None);
    }

    #[test]
    fn long_messages_keep_their_end() {
        let mut s = String::from("install-db failed\n[diag] x");
        for i in 0..200 {
            s.push_str(&format!("\n2026-11-11 0 [Note] InnoDB: step {i}"));
        }
        s.push_str("\n[ERROR] the real cause");
        let c = compact_report_message(&s, 1800);
        assert!(c.contains("[200 [Note] lines omitted]"), "{c}");
        assert!(c.ends_with("[ERROR] the real cause"));
        let long = "x".repeat(5000);
        let c = compact_report_message(&long, 1800);
        assert_eq!(c.chars().count(), 1800);
        assert!(c.contains("chars omitted"));
    }

    /// What the window's "Our team has been notified" goes by.
    #[test]
    fn a_failed_op_says_whether_it_was_reported() {
        let ask = |op: &str, code: &str, m: &str, on: bool| op_failed_with(op, code, m, on, |r| build(&r).is_some());
        assert!(!ask("test.reported", "FAILED", "off boom", false), "telemetry off");
        assert!(ask("test.reported", "FAILED", "real boom", true));
        assert!(ask("test.reported", "FAILED", "real boom", true), "the same one again: it was reported");
        assert!(!ask("test.reported", "FAILED", "real boom", false), "telemetry turned off since");
        assert!(!ask("test.reported", "BAD_PARAMS", "real boom", true));
        assert!(!ask("test.reported", "FAILED", "Invalid nginx value for client_max_body_size — use a whole number with an nginx unit (sizes: 64m).", true));
        // Kept back by the rate limit.
        let r = Report { source: "console.error".into(), message: "Error occurred in handler for 'envkit:test:reported': Error: one too many".into(), ..Default::default() };
        reporter().guard().last_seen.insert(signature(&r), (Instant::now(), false));
        assert!(!ask("test.reported", "FAILED", "one too many", true));
    }

    #[test]
    fn dedup_and_rate_limit() {
        let r = |m: &str| Report { source: "test:dedup".into(), message: m.into(), ..Default::default() };
        assert!(build(&r("boom one")).is_some());
        assert!(build(&r("boom one\nother detail")).is_none(), "same first line within the window");
        assert!(build(&r("connect ETIMEDOUT 1.2.3.4:443")).is_none(), "benign");
        let p = build(&Report { source: "uncaughtException".into(), message: "panic: mysql exited with code 3".into(), ..Default::default() }).unwrap();
        assert_eq!((p["fatal"].clone(), p["service"].clone(), p["code"].clone()), (json!(true), json!("mysql"), json!("exit 3")));
    }
    #[test]
    fn refusals_the_window_shows_are_benign() {
        // A real message.
        for m in [
            "Error occurred in handler for 'envkit:general:setTld': Error: \".com\" can't be the site TLD: EnvKit couldn't add its names to the hosts file, so no site would open. Use .test (or .localhost, .local, .internal, .home.arpa), or one label of your own that isn't a public TLD, like .dev or .lan.",
            "Error occurred in handler for 'envkit:databases:openClient': Error: MongoDB is not installed.",
            // Diagnose & repair without a server; the
            // window shows the start's own reason.
            "Error occurred in handler for 'envkit:mysql:freshRepairCheck': Error: MySQL/MariaDB is not installed.",
            "Error occurred in handler for 'envkit:php:startVersion': Error: PHP php-7.0.3 is not installed",
            "Error occurred in handler for 'envkit:services:install': Error: MariaDB 10.11.10 is not offered in this build (available: 5.7.44, 8.0.40, 8.4.3, 9.7.2, 10.11.20, 11.4.14, 12.3.4, 13.0.2, 11.8.10)",
            "Error occurred in handler for 'envkit:install_service': Error: minio latest is not offered in this build (this build has no minio download for linux x86_64 (on Linux it comes from the distribution's packages))",
            "Error occurred in handler for 'envkit:sites:explainLogs': Error: Claude Code could not answer: Claude Code took too long and was stopped.",
            "Error occurred in handler for 'envkit:service:explain': Error: OpenCode could not answer: The model 'deepseek-ai/deepseek-v4.1-flash' has reached its end of life on 2026-11-16T08:00:00Z and is no longer available.",
            "Error occurred in handler for 'envkit:service:explain': Error: Claude Code could not answer: Claude Code exited with code 255: it again. If this message persists, please open an issue: https://github.com/oven-sh/bun/issues",
            "Error occurred in handler for 'envkit:composerGlobal:run': Error: Composer printed nothing for 5 minutes and was stopped — check your internet connection or network proxy, then retry the Laravel installer.",
            "Error occurred in handler for 'envkit:db:import': Error: \"mysql\" is a system database — snapshots are not available for it.",
            "Error occurred in handler for 'envkit:add_site': Error: a site named \"myapi\" already exists",
            "Error occurred in handler for 'envkit:aiops:start': Error: Detective isn't available in this build of EnvKit yet.",
            "Error occurred in handler for 'envkit:aiops:applyAction': Error: The generated files were merged or discarded, so there is nothing to test.",
            // A real message.
            "Error occurred in handler for 'envkit:services:start': Error: No PHP is the default right now: none of the installed versions (8.4.28) could start on this PC when EnvKit last checked. Pick one with Make default (Services → PHP); it is checked first.",
            "Error occurred in handler for 'envkit:services:start': Error: No PHP is the default right now: none of the installed versions (8.3.37) could start on this PC when EnvKit last checked. Pick one with Make default (Services → PHP); it is checked first.\n\nLast check: PHP 8.3.37 can't start: exit code -1058471934. It stays installed, but it isn't the default.",
        ] {
            assert!(is_benign(m), "{m}");
        }
        // A real message, verbatim, and the engine's own wording.
        assert!(is_benign("Error occurred in handler for 'envkit:services:start': Error: Add an FTP user first: Services → FTP → Settings → Users."));
        assert!(is_benign(crate::services::ftp::NO_USERS_MESSAGE));
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:sites:createLaravel': Error: {}", crate::sites::laravel_setup::NO_NEW_PHP_MESSAGE)));
        // A real message: the old refusal stays reported.
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:createLaravel': Error: Installing PHP failed: no installed PHP is 8.2 or newer — install a newer PHP from Services → PHP."));
        // A real message, verbatim, and the engine's own wording.
        assert!(is_benign("Error occurred in handler for 'envkit:sites:createWorktree': Error: The site's .env sets DATABASE_URL, which overrides DB_DATABASE — EnvKit can't point a branch at its own database. Share the parent's instead."));
        for env in ["DB_URL=mysql://root@127.0.0.1/app", "DATABASE_URL=mysql://root@127.0.0.1/app"] {
            assert!(is_benign(&crate::sites::worktree::parent_database(Some(env)).unwrap_err()), "{env}");
        }
        // A real message, verbatim, and every refusal of the Link existing
        // Cmder check in the engine's own wording.
        assert!(is_benign("Error occurred in handler for 'envkit:cmder:link': Error: D:\\My Tools\\shells has no Cmder.exe — pick the folder Cmder is in."));
        let tmp = tempfile::tempdir().unwrap();
        let data_root = tmp.path().join("data");
        let no_exe = tmp.path().join("empty");
        let no_init = tmp.path().join("no-init");
        for d in [&data_root, &no_exe, &no_init] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(no_init.join("Cmder.exe"), b"").unwrap();
        for input in [
            String::new(),
            "cmder".to_string(),
            tmp.path().join("nope").to_string_lossy().into_owned(),
            no_exe.to_string_lossy().into_owned(),
            no_init.to_string_lossy().into_owned(),
            data_root.join("cmder").to_string_lossy().into_owned(),
        ] {
            let e = crate::services::cmder::validate_existing(&input, &data_root).unwrap_err();
            assert!(is_benign(&format!("Error occurred in handler for 'envkit:cmder:link': Error: {e}")), "{e}");
        }
        // "does not exist." alone is too common to skip outside the Cmder link.
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:add': Error: C:\\projects\\app does not exist."));
        // Stop install during a download, verbatim and as
        // the installer words it (benign_re.json, from Electron's BENIGN_RE).
        assert!(is_benign("Error occurred in handler for 'envkit:services:install': Error: mariadb install cancelled"));
        assert!(is_benign("nodejs install cancelled"));
        assert!(!is_benign("Error occurred in handler for 'envkit:services:install': Error: mariadb install cancelled (thread panicked)"));
        // The engine's own wording, so a reworded message fails here first.
        assert!(is_benign(&crate::services::installer::not_offered("MariaDB", "mariadb", Some("10.11.10"))));
        assert!(is_benign(&crate::services::composer_global::stuck_message("WP-CLI", std::time::Duration::from_secs(300))));
        // Near misses stay reported.
        for m in [
            "Error occurred in handler for 'envkit:general:setTld': Error: \".test\" could not be saved: config.toml is not valid TOML",
            "Error occurred in handler for 'envkit:php:startVersion': Error: PHP 8.4.1 failed to start: exited with code 1",
            "Error occurred in handler for 'envkit:xdebug:enable': Error: PHP is not installed",
            "Error occurred in handler for 'envkit:service:explain': Error: Claude Code could not answer: Claude Code exited with code 1: bad flag",
            "Error occurred in handler for 'envkit:db:drop': Error: mysql is a system database and is never dropped",
            "Error occurred in handler for 'envkit:start_service': Error: unknown service \"php-8.3.37\"",
            "Error occurred in handler for 'envkit:services:start': Error: Add an FTP user first: Services → FTP → Settings → Users. (users.json: invalid JSON)",
            "Error occurred in handler for 'envkit:sites:createWorktree': Error: The site's .env sets DATABASE_URL, which overrides DB_DATABASE — EnvKit can't point a branch at its own database. Share the parent's instead. (thread panicked)",
            // The check itself stays reported where it ran.
            "Error occurred in handler for 'envkit:services:install': Error: PHP 8.3.37 can't start: exit code -1058471934. It stays installed, but it isn't the default.",
            "Error occurred in handler for 'envkit:services:install': Error: PHP 8.4.28 can't start on this PC: a DLL it needs could not be loaded, most often the Microsoft Visual C++ 2015-2026 runtime. Install the latest x64 Visual C++ Redistributable from https://aka.ms/vc14/vc_redist.x64.exe, then make PHP 8.4.28 the default again. It stays installed, but it isn't the default.",
        ] {
            assert!(!is_benign(m), "{m}");
        }
    }

    #[test]
    fn a_service_held_while_its_databases_move_is_benign() {
        assert!(is_benign("Error occurred in handler for 'envkit:reloadAll': Error: EnvKit is moving your PostgreSQL databases to PostgreSQL 19.0 — try again when it has finished."));
        assert!(is_benign("Error occurred in handler for 'envkit:reloadAll': Error: EnvKit is moving your databases to MariaDB 11.8.10 — try again when it has finished."));
        // The move itself failing still pages.
        assert!(!is_benign("Error occurred in handler for 'envkit:services:pgUpgradeMajor': Error: PostgreSQL 19.0 did not install completely (no bin/postgres)"));
    }

    #[test]
    fn the_users_own_mysql_not_running_is_benign() {
        // Real messages, one of a Spanish Windows.
        let refused = r#"Error occurred in handler for 'envkit:sites:createLaravel': Error: Database failed: Nothing answered at 127.0.0.1:3306 (SQLSTATE[HY000] [2002] No connection could be made because the target machine actively refused it). Start your MySQL, or check the host and port under "Use my own MySQL", and try again."#;
        assert!(is_benign(refused));
        assert!(is_benign(r#"Error occurred in handler for 'envkit:sites:createLaravel': Error: Database failed: Nothing answered at 127.0.0.1:3307 (SQLSTATE[HY000] [2002] No se puede establecer una conexión ya que el equipo de destino denegó expresamente dicha conexión). Start your MySQL, or check the host and port under "Use my own MySQL", and try again."#));
        // A server that answered with another refusal, extra text after the hint, and EnvKit's own
        // server failing still report.
        assert!(!is_benign(r#"Error occurred in handler for 'envkit:sites:createLaravel': Error: Database failed: Your MySQL at 127.0.0.1:3306 refused user root: SQLSTATE[HY000] [1130] Host 'pc' is not allowed to connect to this MySQL server. Check the user and password under "Use my own MySQL" and try again."#));
        assert!(!is_benign(&format!("{refused} The project folder could not be removed")));
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:createLaravel': Error: Database failed: MySQL/MariaDB did not start"));
    }

    // A data-folder move refused because the
    // user's own pnpm/node/php still ran from EnvKit's services folder. The window names them
    // and says what to do; nothing was moved.
    #[test]
    fn a_move_refused_for_programs_still_running_is_benign() {
        assert!(is_benign(r"Error occurred in handler for 'envkit:settings:relocateDataDir': Error: Couldn't move the data directory: still running: D:\envkit\services\nodejs\24.10.0\node_modules\pnpm\pnpm.exe (pid 4120), D:\envkit\services\nodejs\24.10.0\node.exe (pid 4188), D:\envkit\services\php\8.4.14\php.exe (pid 5012). Stop it (close any terminal or database client using EnvKit's tools), then try again. Nothing was moved; your data is still in the current folder."));
        assert!(is_benign(r"Error occurred in handler for 'envkit:settings:relocateDataDir': Error: Couldn't move the data directory: still running: D:\envkit\services\nodejs\24.10.0\node_modules\pnpm\pnpm.exe (pid 4120), D:\envkit\services\nodejs\24.10.0\node.exe (pid 4188), D:\envkit\services\php\8.4.14\php.exe (pid 5012). Stop it (close any terminal or database client using EnvKit's tools), then try again. Nothing was moved; your data is still in the current folder. The services that ran are running again."));
        // The engine's own wording, so a reworded message fails here first.
        let blockers = vec![r"D:\envkit\services\php\8.4.14\php.exe (pid 5012)".to_string(); 7];
        assert!(is_benign(&format!("Error occurred in handler for 'envkit:settings:relocateDataDir': Error: {}", crate::app::data_dir::move_blocked_message(&blockers, None))));
        assert!(is_benign(&crate::app::data_dir::move_blocked_message(&blockers[..1], Some("mysql: stop timed out"))));
        // A stop that failed with nothing named, and a copy that failed, stay reported.
        assert!(!is_benign(&crate::app::data_dir::move_blocked_message(&[], Some("nginx: access denied"))));
        assert!(!is_benign("Error occurred in handler for 'envkit:settings:relocateDataDir': Error: Couldn't move the data directory (A required privilege is not held by the client. (os error 1314)). Nothing was moved — your data is still in the current folder."));
    }

    /// Worker mode refused because Octane or a custom vhost owns the site,
    /// and a near miss that stays reported.
    #[test]
    fn worker_mode_turn_off_first_refusals_are_benign() {
        for m in [
            "Error occurred in handler for 'envkit:sites:setFrankenphpWorker': Error: Turn off Octane first — it already runs this site",
            "Error occurred in handler for 'envkit:sites:setFrankenphpWorker': Error: The FrankenPHP worker for app failed to start: public/index.php ended without calling frankenphp_handle_request(), so FrankenPHP can't use it as a worker. A worker script needs that loop",
            "Error occurred in handler for 'envkit:sites:setFrankenphpWorker': Error: The FrankenPHP worker for app failed to start: Uncaught RuntimeException: The key shop-4411 of customer 7 is not valid in C:\\sites\\app\\db.php:12. The site runs without its worker until you fix this. Then restart FrankenPHP, or turn worker mode off and on.",
            "Error occurred in handler for 'envkit:sites:setFrankenphpWorker': Error: Turn off Custom config first — the vhost is user-owned",
        ] {
            assert!(is_benign(m), "{m}");
        }
        assert!(!is_benign(
            "Error occurred in handler for 'envkit:sites:setFrankenphpWorker': Error: Turn off Octane first — it already runs this site: Permission denied (os error 13)"
        ));
    }

    /// Filtered answers as programs really word them, and near misses that stay reported.
    #[test]
    fn laravel_for_rust_without_a_c_compiler_is_benign_with_its_next_step() {
        // A real message: it doesn't say what to do.
        assert!(!is_benign("Error occurred in handler for 'envkit:sites:createLaravelRust': Error: laravel new failed: laravel new exited with code 1: error: linker `cc` not found\n|\n= note: No such file or directory (os error 2)\nerror: linker `cc` not found\n|\n= note: No such file or directory (os error 2)\nerror: linker `cc` not found\n|\n= note: No such file or directory (os error 2)\nerror: could not compile `quote` (build script) due to 1 previous error\nerror: could not compile `proc-macro2` (build script) due to 1 previous error\nerror: could not compile `libc` (build script) due to 1 previous error"));
        for hint in [crate::services::build_tools::LINUX_HINT, crate::services::build_tools::XCODE_HINT] {
            assert!(is_benign(&format!("Error occurred in handler for 'envkit:sites:createLaravelRust': Error: Build tools failed: {hint}")), "{hint}");
            assert!(is_benign(&format!("Error occurred in handler for 'envkit:buildTools:install': Error: {hint}")), "{hint}");
        }
    }

    #[test]
    fn answers_only_the_user_can_act_on_are_benign() {
        for m in [
            "Error occurred in handler for 'envkit:sites:laravelDev': Error: Laravel dev is only available for Laravel sites",
            "Error occurred in handler for 'envkit:sites:installReverb': Error: Reverb is only available for Laravel sites",
            "Error occurred in handler for 'envkit:sites:setProcesses': Error: Custom processes are not available for proxy sites",
            "Error occurred in handler for 'envkit:sites:setFrankenphpWorker': Error: Laravel runs in worker mode through Laravel Octane. Install it first: composer require laravel/octane",
            // A real message.
            "Error occurred in handler for 'envkit:sites:setFrankenphpWorker': Error: Worker script not found: ~/My Sites/App/core.example.com/public/index.php",
            "Error occurred in handler for 'envkit:node:pmInstall': Error: No Node.js runtime found. Install one in Services → Node.js first.",
            "Error occurred in handler for 'envkit:services:install': Error: Bun 1.4.9: oven-sh/bun has no release bun-v1.4.9 on GitHub",
            "Error occurred in handler for 'envkit:reloadAll': Error: nginx was not started: EnvKit is quitting.",
            "Error occurred in handler for 'envkit:service:explain': Error: OpenCode could not answer: Insufficient Balance (request_id: 00000000-0000-4000-8000-000000000002)",
            // A real message.
            "Error occurred in handler for 'envkit:service:explain': Error: OpenCode could not answer: Free usage limit reached. Connect a provider or subscribe to OpenCode Go to keep going, or switch models.",
            // A real message.
            "Error occurred in handler for 'envkit:service:explain': Error: OpenCode could not answer: You're out of credits — this request needs $0.17. Add credits to keep going: https://example.com/console/billing?… (request id: 00000000000000000000)",
            "Error occurred in handler for 'envkit:service:explain': Error: Claude Code could not answer: Claude Code is not logged in. Open a terminal, run `claude`, and use /login — then try again.",
            "Error occurred in handler for 'envkit:adminUi:setPgAdmin': Error: pgAdmin's embedded Python failed to start after a fresh install — its files may be getting quarantined. Add an antivirus exclusion for the EnvKit data directory, then enable pgAdmin again.",
            r"Error occurred in handler for 'envkit:services:install': Error: extract C:\envkit\services\postgres\.tmp-18.4-32444\unpacked\pgsql/pgAdmin 4/runtime/pgAdmin4.exe: There is not enough space on the disk. (os error 112)",
            "Error occurred in handler for 'envkit:set_dev_server': Error: port must be a port 1-65535 or null",
            // A real message.
            "Error occurred in handler for 'envkit:save_settings': Error: general must be an object",
            // A real message (MCP), verbatim.
            "Error occurred in handler for 'envkit:set_dev_server': Error: enabled must be true or false",
            "Error occurred in handler for 'envkit:set_site_proxy_port': Error: Only reverse-proxy sites have a target port.",
            r#"Error occurred in handler for 'envkit:sites:setDevServerPatch': Error: script ""dev:envkit": "vite --host :: --port 5171 --strictPort"" is not a package.json script name"#,
            // A real message (MCP open_app), verbatim.
            "Error occurred in handler for 'envkit:open_app': Error: unknown page \"settings/https\" — use one of: dashboard, sites, services, databases, logs, mailpit, tools, cron, monitor, dumps, ai, settings",
        ] {
            assert!(is_benign(m), "{m}");
        }
        for m in [
            "Error occurred in handler for 'envkit:services:install': Error: could not download bun 1.4.9: https://x: HTTP 404",
            "Error occurred in handler for 'envkit:reloadAll': Error: nginx was not started: its config test failed",
            "Error occurred in handler for 'envkit:service:explain': Error: OpenCode could not answer: it answered with nothing. Try again.",
            "Error occurred in handler for 'envkit:node:pmInstall': Error: npm was not found next to C:\\x\\node.exe.",
            // The window's own ops with the same words still report (a UI bug there).
            "Error occurred in handler for 'envkit:sites:setDevServerPatch': Error: enabled must be true or false",
            "Error occurred in handler for 'envkit:sites:setProxyPort': Error: Only reverse-proxy sites have a target port.",
            "Error occurred in handler for 'envkit:app:open': Error: unknown page \"settings/https\" — use one of: dashboard, settings",
            // Something after the path (an I/O error) stays reported.
            "Error occurred in handler for 'envkit:sites:setFrankenphpWorker': Error: Worker script not found: ~/shop/public/index.php: Permission denied (os error 13)",
        ] {
            assert!(!is_benign(m), "{m}");
        }
    }
}
