//! The one operation registry. The daemon's JSON-RPC, the CLI, the Tauri bridge
//! and (later) MCP all call operations by these names; nothing is hand-synced.
//!
//! Every op names the entitlement it needs, and that is always `Free`:
//! nothing in this app is locked. The field stays in `ops.list` because existing clients read it.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::engine::Engine;

/// One value: every operation is free. Kept for older clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Entitlement {
    Free,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpDef {
    pub name: &'static str,
    pub summary: &'static str,
    pub mutates: bool,
    pub entitlement: Entitlement,
    /// Parameters as `name[:type][?]`: type is `string` (default), `integer`,
    /// `boolean`, `array` (of strings), `list` (of objects), `json` (an object) or `object` (string values), with `|null` when null clears the value; `?` marks it optional.
    /// The CLI, the bridge and the MCP tool schemas all read these.
    pub params: &'static [&'static str],
}

/// Ops that remove data or trust; MCP clients are told to confirm them.
pub const DESTRUCTIVE: &[&str] = &["sites.remove", "sites.delete", "db.drop", "db.deleteUser", "db.restoreSnapshot", "db.deleteSnapshot", "logs.clear", "logs.clearAll", "logs.delete", "cron.remove", "ca.untrust", "services.uninstall", "monitor.endProcess", "sites.artisan", "sites.tinkerEval"];

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ParamSpec {
    pub name: &'static str,
    pub ty: &'static str,
    pub nullable: bool,
    pub required: bool,
}

impl OpDef {
    pub fn param_specs(&self) -> Vec<ParamSpec> {
        self.params
            .iter()
            .map(|p| {
                let (body, required) = match p.strip_suffix('?') {
                    Some(b) => (b, false),
                    None => (*p, true),
                };
                let (name, ty) = body.split_once(':').unwrap_or((body, "string"));
                let (ty, nullable) = match ty.strip_suffix("|null") {
                    Some(t) => (t, true),
                    None => (ty, false),
                };
                ParamSpec { name, ty, nullable, required }
            })
            .collect()
    }

    /// JSON Schema of the op's parameters (an MCP tool's `inputSchema`).
    pub fn input_schema(&self) -> Value {
        let specs = self.param_specs();
        let props: serde_json::Map<String, Value> = specs
            .iter()
            .map(|p| {
                let ty = if p.nullable { json!([p.ty, "null"]) } else { json!(p.ty) };
                let mut schema = json!({ "type": ty });
                if p.ty == "array" {
                    schema["items"] = json!({ "type": "string" });
                }
                if p.ty == "object" {
                    // Any JSON value: a patch carries booleans and numbers, not only text.
                    schema["additionalProperties"] = json!(true);
                }
                if p.ty == "list" {
                    schema["items"] = json!({ "type": "object" });
                    schema["type"] = if p.nullable { json!(["array", "null"]) } else { json!("array") };
                }
                if p.ty == "json" {
                    schema["type"] = if p.nullable { json!(["object", "null"]) } else { json!("object") };
                }
                let schema = crate::api::mcp_tools::param_schema(self.name, p.name).unwrap_or(schema);
                (p.name.to_string(), schema)
            })
            .collect();
        let required: Vec<&str> = specs.iter().filter(|p| p.required).map(|p| p.name).collect();
        json!({ "type": "object", "properties": props, "required": required, "additionalProperties": false })
    }
}

pub const OPS: &[OpDef] = &[
    OpDef { name: "ops.list", summary: "List every operation", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "version", summary: "Engine version and platform", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "status", summary: "Services, sites, ports", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "services.list", summary: "Services and their state", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "services.start", summary: "Start a service", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "services.stop", summary: "Stop a service", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "services.diagnose", summary: "Why a service won't start (port conflict, missing files, stale pid, log errors); changes nothing", mutates: false, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "services.repair", summary: "Repair a failed service (data folder, stale pid, configuration; with killConflicting the port's holder) and start it", mutates: true, entitlement: Entitlement::Free, params: &["id", "killConflicting:boolean?"] },
    OpDef { name: "php.setDefault", summary: "Make an installed PHP version the default (macOS and Windows)", mutates: true, entitlement: Entitlement::Free, params: &["version"] },
    OpDef { name: "services.setActive", summary: "Make an installed version the active one (restarted if it was running)", mutates: true, entitlement: Entitlement::Free, params: &["id", "version"] },
    OpDef { name: "services.uninstall", summary: "Remove one installed version (the active one when no version is given); a database's data folder is moved aside, or deleted (only that version's own data folder) with deleteData true", mutates: true, entitlement: Entitlement::Free, params: &["id", "version:string|null?", "deleteData:boolean?"] },
    OpDef { name: "services.uninstallPlan", summary: "What uninstalling one version does with its data, for the confirm: {version, dataService, dataFolder, holdsData, keepUnder, outsideDataFolder, keepsInside, sites}; `sites`: the ones set to this PHP version", mutates: false, entitlement: Entitlement::Free, params: &["id", "version:string|null?"] },
    OpDef { name: "services.restart", summary: "Restart a service", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "services.startAll", summary: "Start every installed service that is on in Settings → Services (fails, naming them, when every installed one is off)", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "launch.autostart", summary: "The app's launch start, once per daemon: with general.autostart on, every installed service that is on, each announced to the boot screen", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "launch.recover", summary: "After the daemon died under the window: what ran then starts again, once: {ran, units, started}; ran false when the last daemon ended as asked", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "handover.snapshot", summary: "Before the window stops everything for a hand-over (an update's installer, the switch back, restart as user): the units that run now are written to <data>/run/restore-after-handover.json: {units}", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "handover.restore", summary: "After a hand-over that failed: exactly the units the snapshot names start again (whatever general.autostart says), the snapshot is removed; without one the launch start runs: {ran, snapshot, units, started}", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "services.stopAll", summary: "Stop every running service, also ones off in Settings → Services; goes on past a failure and reports every error", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.list", summary: "Sites", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.add", summary: "Link an existing folder as <name>.<tld>", mutates: true, entitlement: Entitlement::Free, params: &["name", "root", "docRoot?"] },
    OpDef { name: "sites.setServeMode", summary: "Serve a Node site from its production build (prod: built first; a failed build keeps it in dev) or its dev server (dev); returns the sites", mutates: true, entitlement: Entitlement::Free, params: &["name", "mode"] },
    OpDef { name: "sites.setAllServeMode", summary: "Every Node site to dev or prod, and that mode as the default; a site whose build fails stays as it is: {sites, buildFailed: [{site, error, log}]}", mutates: true, entitlement: Entitlement::Free, params: &["mode"] },
    OpDef { name: "sites.build", summary: "Run a site's production build (the build script, NODE_ENV=production; dependencies installed when missing); log in logs/sites/<site>/build.log", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.buildStatus", summary: "A site's last production build: idle, building, built or failed (with the message)", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.clearCache", summary: "Purge a production site's response cache, rebuild it and restart its server", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.proxyRoutes", summary: "A site's proxy routes (path prefix → 127.0.0.1:<port>) with their targets", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.setLiveReload", summary: "Browser auto-refresh for a PHP site: enabled = watch the files and reload open tabs on save; database = also reload after a write request; skipAdmin = leave the WordPress dashboard's tabs alone (keys left out are kept)", mutates: true, entitlement: Entitlement::Free, params: &["name", "enabled:boolean?", "database:boolean?", "skipAdmin:boolean?"] },
    OpDef { name: "sites.setLogPaths", summary: "Replace a site's custom log files / globs, relative to its root (an empty list removes them); returns its custom log sources", mutates: true, entitlement: Entitlement::Free, params: &["name", "paths:array"] },
    OpDef { name: "sites.resolveLog", summary: "The log id of a Laravel site's app log (the newest laravel*.log), null before Laravel writes one", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.setProxyRoutes", summary: "Replace a site's proxy routes ({path, port, strip_prefix?} rows; an empty list removes them); a bad row is refused by number and nothing changes", mutates: true, entitlement: Entitlement::Free, params: &["name", "routes"] },
    OpDef { name: "sites.setCustomConfig", summary: "Custom config on: the site is served from its own vhost file, seeded once and never rewritten; off: the file goes and EnvKit generates the vhost again", mutates: true, entitlement: Entitlement::Free, params: &["name", "enabled:boolean"] },
    OpDef { name: "sites.webConfig", summary: "The config file that serves a site (its own vhost with Custom config, else the active web server's generated file); open: false only returns the path", mutates: false, entitlement: Entitlement::Free, params: &["name", "open:boolean?"] },
    OpDef { name: "sites.setLanPort", summary: "Also serve a site over plain HTTP on these ports on every IPv4 interface (port: one, null stops; ports: the whole list), and with ip as the one site this computer's IP address opens on the web server's own HTTP port; what is left out stays as it is when ip is given. nginx and Apache only; refused while LAN access is off, for a port EnvKit or another site uses, a busy port, below 1024 on macOS, and when another site has the IP address", mutates: true, entitlement: Entitlement::Free, params: &["name", "port?", "ports:array?", "ip:boolean?"] },
    OpDef { name: "lan.info", summary: "Open from another device: LAN IPv4 addresses, hostnames (one site's or all), hosts-file lines, the local CA's path and SHA-256 fingerprint, web ports, LAN access", mutates: false, entitlement: Entitlement::Free, params: &["site?"] },
    OpDef { name: "lan.exportCa", summary: "Copy the local CA certificate to a file (to install on another device)", mutates: true, entitlement: Entitlement::Free, params: &["path"] },
    OpDef { name: "settings.general", summary: "The Settings page's [general] values", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "supporter.status", summary: "EnvKit Supporter: whether the stored Ko-fi supporter token verifies (offline, Ed25519)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "supporter.verify", summary: "EnvKit Supporter: ask EnvKit's server for this Ko-fi email's supporter token and store it when it verifies ({state: unlocked | not_found | offline | invalid}); the email is not stored", mutates: true, entitlement: Entitlement::Free, params: &["email"] },
    OpDef { name: "supporter.icon", summary: "EnvKit Supporter: the app icon id to show ({icon}; default unless unlocked)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "settings.save", summary: "Save Settings: patch.general (lan_access, force_https, default_serve_mode act; other keys are kept as given, null removes)", mutates: true, entitlement: Entitlement::Free, params: &["patch"] },
    OpDef { name: "sites.setRoot", summary: "Point a site at another project folder (name, hostname and settings stay; its processes restart there); refused for a missing folder, a file, a proxy site or another site's folder", mutates: true, entitlement: Entitlement::Free, params: &["name", "root"] },
    OpDef { name: "sites.clonePlan", summary: "What Duplicate would do, read-only: {name, kind (wordpress|bedrock|generic), root, newName (suggested <name>-copy when omitted), targetDir, targetRoot, oldUrl, newUrl, size, files, uploadsSize, database: {engine, source, target} | null, databaseNote (a database the copy keeps sharing), searchReplace, php, blockers (empty when it can be made)}", mutates: false, entitlement: Entitlement::Free, params: &["name", "newName?", "dbName?", "targetDir?"] },
    OpDef { name: "sites.clone", summary: "Duplicate a site: its folder copied next to it (or into targetDir, a project root) without .git, .worktrees and WordPress's cache (and uploads with skipUploads), its database copied into a new one (dbName, default from newName), wp-config.php / .env pointed at both, a WordPress database's URLs and paths replaced (serialized values kept valid, guid kept), then added with the same PHP version and document root. Refuses a multisite, the SQLite drop-in, a database EnvKit doesn't run, an existing folder, site or database. A failure leaves nothing behind. {site, name, url, root, database, databaseNote, searchReplace, leftOut, sites}", mutates: true, entitlement: Entitlement::Free, params: &["name", "newName", "dbName?", "targetDir?", "skipUploads:boolean?", "opId?"] },
    OpDef { name: "sites.deletePlan", summary: "What deleting a site completely would remove: its folder (and why it may not), the database(s) its .env / wp-config.php names", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.delete", summary: "Remove a site and, on request, drop the database(s) its config names and delete its folder (irreversible); {name, deletedRoot (null unless the folder and its files are gone), droppedDatabases, errors, problems ([{code, params, message}], the same as errors), deleting, sites}. With background the answer does not wait for the files of a big folder: deleting is true then, and an app.warning event tells when some could not be deleted", mutates: true, entitlement: Entitlement::Free, params: &["name", "deleteFiles:boolean?", "dropDatabases:boolean?", "background:boolean?"] },
    OpDef { name: "sites.remove", summary: "Unlink a site (its folder is kept)", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.create", summary: "Create <projects dir>/<name> with a starter page (starter html, the default, or php) and info.php, and link it", mutates: true, entitlement: Entitlement::Free, params: &["name", "starter?"] },
    OpDef { name: "sites.createLaravel", summary: "Create a Laravel project: composer create-project laravel/laravel (or starterKit vendor/package[:constraint]) in the projects folder, then link it served from public/ with APP_URL and the Vite cert keys in .env; a failure leaves no folder. With database (mysql, pgsql or sqlite) it is one click: PHP (php, default the newest Laravel supports), Composer, the database server and the web server installed and started when missing (Node too for a starter kit), .env set for EnvKit's servers and Mailpit, the database created (externalDb {host, port, user, password} with mysql: the user's own MySQL, nothing installed; the login is checked with PHP's PDO before anything is made and the database is created there), key:generate, migrate, npm install + build when Node is there; progress lines start with [step:<id>]; a failure rolls back the folder, site and database it made", mutates: true, entitlement: Entitlement::Free, params: &["name", "starterKit?", "targetDir?", "opId?", "database?", "php?", "externalDb?"] },
    OpDef { name: "sites.laravelCreatePlan", summary: "What the one-click New Laravel project dialog needs: installed PHP versions and the suggested one, whether Composer, MySQL/MariaDB, PostgreSQL, Mailpit and Node are installed/running", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.laravelPreparePlan", summary: "Prepare Laravel on an existing site, before it runs: composer install needed, .env present / .env.example, the .env changes EnvKit would make (APP_URL, DB_*, Mailpit), APP_KEY empty, the database .env names and whether it exists, storage:link, the PHP composer.json asks for", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.laravelPrepare", summary: "Prepare Laravel on an existing site: composer install when vendor/ is missing, .env from .env.example when missing (an existing .env changes only with setEnv), key:generate when APP_KEY is empty, the database .env names created on EnvKit's server, migrate only with migrate, storage:link; a failure puts the .env back and drops the database it made", mutates: true, entitlement: Entitlement::Free, params: &["name", "setEnv?", "migrate?", "opId?"] },
    OpDef { name: "buildTools.status", summary: "Tools → Build tools: the C toolchain Rust needs here (Windows: EnvKit's MinGW-w64 GCC; macOS: Apple's Command Line Tools; Linux: gcc/cc) and whether it is installed, with download/disk size and license on Windows", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "buildTools.install", summary: "Install the build tools: Windows downloads and extracts EnvKit's pinned MinGW-w64 (mirror first, checksum checked) into the data folder and puts it on the managed PATH; macOS opens Apple's Command Line Tools installer; Linux names the package to install. Progress lines with opId", mutates: true, entitlement: Entitlement::Free, params: &["opId?"] },
    OpDef { name: "sites.laravelRustCreatePlan", summary: "What the New Laravel (Rust) dialog needs: the Rust toolchain found (1.99+, MSVC on Windows) and whether Visual Studio's C++ build tools are there, the Laravel CLI, Node, Git, and whether PostgreSQL and MySQL/MariaDB are installed/running", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.createLaravelRust", summary: "Create a Laravel for Rust (beta) app: Rust 1.99+ (EnvKit's rustup MSVC toolchain on Windows, its Rust runtime elsewhere), Node, Git, the Laravel CLI (pinned, from EnvKit's mirror) and the database server (database: pgsql default, mysql, sqlite) made ready, `laravel new <name> --rust`, the laravel-rust database feature, .env (APP_URL, DB_CONNECTION, DATABASE_URL), the database, cargo build, migrate --force, then served at https://<name>.test by `laravel dev` as the site's dev process; progress lines start with [step:<id>]; a failure rolls back the folder, site and database it made", mutates: true, entitlement: Entitlement::Free, params: &["name", "database?", "targetDir?", "opId?"] },
    OpDef { name: "sites.laravelRustPreparePlan", summary: "Prepare a Laravel for Rust site, before it runs: the toolchain, npm install needed, .env present, the .env changes EnvKit would make (APP_URL, DB_CONNECTION, DATABASE_URL for the driver Cargo.toml builds), APP_KEY empty, the database and whether it exists, built yet, dev process set", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.laravelRustPrepare", summary: "Prepare a Laravel for Rust site: the toolchain, npm install when node_modules is missing, .env from .env.example when missing (an existing .env changes only with setEnv), the database on EnvKit's server, cargo build, key:generate when APP_KEY is empty, migrate only with migrate, then `laravel dev` as the dev process; a failure puts the .env back and drops the database it made", mutates: true, entitlement: Entitlement::Free, params: &["name", "setEnv?", "migrate?", "opId?"] },
    OpDef { name: "sites.laravelRustRun", summary: "A Laravel for Rust site's command (action): migrate (migrate --force), routes (route:list) or build (npm run build + cargo build --release; returns the binary's path); {output, binary?}", mutates: true, entitlement: Entitlement::Free, params: &["name", "action", "opId?"] },
    OpDef { name: "sites.laravelGoCreatePlan", summary: "What the New Laravel (Go) dialog needs: Go 1.27+ found (EnvKit's or the user's), the Laravel CLI, Node, Git, and whether PostgreSQL and MySQL/MariaDB are installed/running", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.createLaravelGo", summary: "Create a Laravel for Go (beta) app: Go 1.27+ (EnvKit's Go runtime installed when none is here), Node, Git, the Laravel CLI (pinned, from EnvKit's mirror) and the database server (database: pgsql default, mysql, sqlite) made ready, `laravel new <name> --go`, the driver in bootstrap/app.go + go mod tidy, .env (APP_URL, DATABASE_URL), the database, go build, migrate --force, then served at https://<name>.test by `laravel dev` as the site's dev process; progress lines start with [step:<id>]; a failure rolls back the folder, site and database it made", mutates: true, entitlement: Entitlement::Free, params: &["name", "database?", "targetDir?", "opId?"] },
    OpDef { name: "sites.laravelGoPreparePlan", summary: "Prepare a Laravel for Go site, before it runs: Go, npm install needed, .env present, the .env changes EnvKit would make (APP_URL, DATABASE_URL for the driver bootstrap/app.go lists), APP_KEY empty, the database and whether it exists, built yet, dev process set", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.laravelGoPrepare", summary: "Prepare a Laravel for Go site: Go, npm install when node_modules is missing, .env from .env.example when missing (an existing .env changes only with setEnv), the database on EnvKit's server, go build, key:generate when APP_KEY is empty, migrate only with migrate, then `laravel dev` as the dev process; a failure puts the .env back and drops the database it made", mutates: true, entitlement: Entitlement::Free, params: &["name", "setEnv?", "migrate?", "opId?"] },
    OpDef { name: "sites.laravelGoRun", summary: "A Laravel for Go site's command (action): migrate (migrate --force), routes (route:list) or build (npm run build + go build -o app .; returns the binary's path); {output, binary?}", mutates: true, entitlement: Entitlement::Free, params: &["name", "action", "opId?"] },
    OpDef { name: "node.siteInfo", summary: "A site's Node: its .nvmrc/.node-version pin and whether EnvKit may remove it, the Node it runs on (and without the pin), the nvm and EnvKit versions it could pin", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "node.setSiteVersion", summary: "Pin a site's Node through .nvmrc; an empty version removes only a .nvmrc EnvKit wrote (unchanged, not in Git), never .node-version", mutates: true, entitlement: Entitlement::Free, params: &["name", "version?"] },
    OpDef { name: "git.status", summary: "The git EnvKit uses: its own copy in the data folder (installed from Tools → Git), else the system one; version and whether an update is available", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "git.install", summary: "Install EnvKit's own git: PortableGit on Windows, the mirrored build on macOS (Linux uses the system git); each step is a progress line with opId", mutates: true, entitlement: Entitlement::Free, params: &["opId?"] },
    OpDef { name: "sites.gitOverview", summary: "The site's Git panel: status (branch, upstream, ahead/behind, changed files), local and remote branches, the last 15 commits", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.gitRun", summary: "A Git action in the site: pull, push, fetch, fetchQuiet, fetchTry, stageAll, stage, unstage, discardFile (a copy is kept under backups), ignore, commit, checkout, createBranch, deleteGoneBranches (git branch -d on local branches whose upstream was deleted; unmerged ones kept with their count), forceDeleteGoneBranch (git branch -D on one); payload {file?, message?, all?, branch?, branches?}", mutates: true, entitlement: Entitlement::Free, params: &["name", "action", "payload:json?"] },
    OpDef { name: "sites.gitDiff", summary: "The unified diff of one changed file (staged against the index, else the working tree; an untracked file as all added)", mutates: false, entitlement: Entitlement::Free, params: &["name", "file", "staged:boolean?"] },
    OpDef { name: "sites.gitStatus", summary: "A site's Git status read from .git without running git: branch, detached, origin URL, its GitHub repo, and whether the branch matches origin/<branch>", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.scripts", summary: "A site's package.json scripts, the package manager (npm/pnpm/yarn/bun) that runs them and the exact install and run commands", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.startScriptRun", summary: "Run one package.json script inside EnvKit with the site's Node and PHP on PATH; its output comes from sites.scriptRunOutput", mutates: true, entitlement: Entitlement::Free, params: &["name", "script"] },
    OpDef { name: "sites.stopScriptRun", summary: "Stop a running script and everything it started; false when it isn't running", mutates: true, entitlement: Entitlement::Free, params: &["name", "script"] },
    OpDef { name: "sites.scriptRuns", summary: "The site's script runs inside EnvKit, newest first", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.scriptRunOutput", summary: "A script run and its output as plain text (the last 256 KB); null when there is none", mutates: false, entitlement: Entitlement::Free, params: &["name", "script"] },
    OpDef { name: "sites.clearScriptRun", summary: "Forget a finished script run and its output", mutates: true, entitlement: Entitlement::Free, params: &["name", "script"] },
    OpDef { name: "sites.cancelCreate", summary: "Cancel a project creation still running (the opId given to it); false when unknown or finished. The creation then rolls back what it made and answers {cancelled, cleanupErrors}", mutates: true, entitlement: Entitlement::Free, params: &["opId"] },
    OpDef { name: "sites.createNode", summary: "Create a Node project with the framework's official scaffolder (nextjs, nuxtjs, vite, angular; node = npm init + a minimal server) on EnvKit's Node (else the one on PATH), linked with its dev server on a free port", mutates: true, entitlement: Entitlement::Free, params: &["name", "framework", "targetDir?", "opId?"] },
    OpDef { name: "sites.createCodeIgniter", summary: "Create a CodeIgniter 4 project (composer create-project codeigniter4/appstarter), served from public/, then prepared like sites.prepareCodeIgniter", mutates: true, entitlement: Entitlement::Free, params: &["name", "targetDir?", "opId?"] },
    OpDef { name: "sites.prepareCodeIgniter", summary: "CodeIgniter 4 .env for the local stack (from the env sample when missing, else only EnvKit's keys) and its database on the main MariaDB", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.createBedrock", summary: "Create a Roots Bedrock project (composer create-project roots/bedrock, PHP 8.3+), served from web/, then prepared like sites.prepareBedrock", mutates: true, entitlement: Entitlement::Free, params: &["name", "targetDir?", "opId?"] },
    OpDef { name: "sites.prepareBedrock", summary: "Bedrock .env (written only when missing or an untouched .env.example; otherwise suggestions) and its database on the main MariaDB", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.createHyde", summary: "Create a HydePHP static site (#269): the newest installed PHP 8.2+, Composer and the web server installed when missing, composer create-project hyde/hyde, linked and shown live through php hyde serve. No database. A failure rolls back the folder and site", mutates: true, entitlement: Entitlement::Free, params: &["name", "targetDir?", "opId?"] },
    OpDef { name: "sites.check", summary: "Does a site's own address answer with a page: {state: ok|empty|error, status, reason: database|packages|null, error, pageIn?, canAddPage?}. Asked through EnvKit's web server on this machine (no hosts file or trusted certificate needed), waiting up to 25 s for a dev server that is still starting", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.addStartPage", summary: "Write the starter index.html into a site folder that has no start page (never replaces a file)", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.prepareNode", summary: "Get a linked project's JavaScript side running: its packages installed with its own package manager when node_modules is missing (this runs the project's install scripts), then its dev server on; a Laravel app with Vite and no built assets gets its build script run instead", mutates: true, entitlement: Entitlement::Free, params: &["name", "opId?"] },
    OpDef { name: "sites.prepareHyde", summary: "Get a linked HydePHP project running: the PHP its composer.json asks for, composer install when vendor/ is missing (it runs the project's Composer scripts), then its live preview (php hyde serve) on", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.createFlarum", summary: "Create a Flarum forum (#233): the newest installed PHP 8.3–8.5 (8.5 installed when none fits; the site is pinned to it), Composer, MariaDB and the web server installed/started when missing, Flarum's PHP extensions turned on, composer create-project flarum/flarum, its MariaDB database, served from public/, then php flarum install with admin {title?, user, password (8+), email}; a failure rolls back the folder, site and database. {sites, forum:{kind,name,url,adminUrl,dbName,php,adminUser}}", mutates: true, entitlement: Entitlement::Free, params: &["name", "admin:json", "targetDir?", "opId?"] },
    OpDef { name: "sites.createPhpbb", summary: "Create a phpBB board (#233): the pinned release zip (EnvKit's mirror, download.phpbb.com as the fallback, sha256), PHP (newest up to 8.4 preferred), MariaDB and the web server installed/started when missing, its extensions turned on, its MariaDB database, the phpbb rewrite template, then phpBB's CLI installer with admin {title?, user, password (8+), email} and install/ removed; a failure rolls back. {sites, forum:{kind,name,url,adminUrl,dbName,php,adminUser,version}}", mutates: true, entitlement: Entitlement::Free, params: &["name", "admin:json", "targetDir?", "opId?"] },
    OpDef { name: "composer.status", summary: "Composer: installed, its folder, phar and launcher, and whether it is EnvKit's or the system's", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "composer.install", summary: "Install Composer (the checked mirror phar) into <data>/tools/composer with its launcher", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.createWordPress", summary: "Create a WordPress site: download (checked), unpack into the projects folder, create its MariaDB database (MariaDB started when idle), write wp-config.php, link it; admin {title?, user, password, email} also runs the install so /wp-admin logs in; version = the pinned release (default, EnvKit's mirror, sha256), \"latest\" or a release number (downloads.wordpress.org, checked against its .sha1)", mutates: true, entitlement: Entitlement::Free, params: &["name", "dbName?", "admin:json?", "targetDir?", "version?", "opId?"] },
    OpDef { name: "wordpress.versions", summary: "WordPress releases New project offers: {pinned, latest, versions[]} from wordpress.org's version-check feed; offline = the pinned one only, with error", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "hosts.status", summary: "Whether the hosts file maps every enabled site to loopback (read-only)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "hosts.sync", summary: "Write the managed /etc/hosts block (admin prompt)", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "ca.status", summary: "Is the local CA trusted by the system and browsers", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "ca.trust", summary: "Trust the local CA (system store: admin prompt; NSS: per user)", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "ca.untrust", summary: "Remove the local CA from the system store and NSS", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "ports.enableLow", summary: "Let nginx use ports 80/443 without root (admin prompt)", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "ports.get", summary: "Settings → Ports: every service's port", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "ports.set", summary: "Save service ports; the running services whose port changed restart on it, the others keep running", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "ports.suggest", summary: "The next free port for a database or cache whose port another program holds, by its Settings → Ports key (mysql, postgres, redis, memcached, valkey, mongodb): {key, current, port}; port is null when none of the next 100 is free. A web server id (nginx, apache, caddy, frankenphp) answers {key, current, http, https, patch} instead, patch being what to give ports.set, or null. Changes nothing", mutates: false, entitlement: Entitlement::Free, params: &["key"] },
    OpDef { name: "ports.holder", summary: "The program outside EnvKit on a port: {port, holders:[{pid, exe}], closable, keep?}. keep is why it can't be closed: system, envkit, docker, service, admin, database or other. Changes nothing", mutates: false, entitlement: Entitlement::Free, params: &["port:integer"] },
    OpDef { name: "ports.close", summary: "Close the program outside EnvKit on a port, after the user clicked Close next to its name: exe is the image ports.holder gave (and pid its process), and nothing is closed when another program holds the port by then. Web/PHP servers and runtimes are ended, MySQL/MariaDB (and every database on macOS/Linux) shut down cleanly, everything else is refused", mutates: true, entitlement: Entitlement::Free, params: &["port:integer", "exe", "pid:integer?"] },
    OpDef { name: "ports.conflict", summary: "The Dashboard's port warning: what holds the HTTP/HTTPS ports besides EnvKit's running web server, {message, port, pid, exe, process, ours} or null", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "ports.stopConflict", summary: "Stop it on the port warning: only a listener whose image is one of EnvKit's own binaries (a leftover) is stopped, never a foreign program: {stopped, process?, pid?, error?}", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.setDomain", summary: "Set a site's primary domain (null or empty = <name>.<tld>) and aliases; re-renders the vhost, certificate and hosts. A real internet name (shop.com) new to the site needs allowPublic: true (the user confirmed it opens this site on this computer) or false (saved, not used here); without it the op fails with PUBLIC_DOMAIN_NEEDS_CONFIRM", mutates: true, entitlement: Entitlement::Free, params: &["name", "domain:string|null?", "aliases:array?", "allowPublic:boolean?"] },
    OpDef { name: "sites.setPublicHosts", summary: "Site → Configuration → Use on this computer: whether the site's real internet names (shop.com) open it on this computer (hosts file) or the real website still does; the names stay saved", mutates: true, entitlement: Entitlement::Free, params: &["name", "enabled:boolean"] },
    OpDef { name: "sites.setRewrite", summary: "A site's URL-rewrite template (laravel/wordpress/static/spa/thinkphp, null = the framework's), extra nginx directives (empty clears; linted) and force_https (true/false, null = the global default)", mutates: true, entitlement: Entitlement::Free, params: &["name", "patch:json"] },
    OpDef { name: "sites.setSsl", summary: "Patch a site's SSL settings (mode local | letsencrypt, plus ACME fields; null removes a field; local clears the rest) and apply; a site in letsencrypt mode serves certs/letsencrypt/<host>/ when they exist", mutates: true, entitlement: Entitlement::Free, params: &["name", "patch:json"] },
    OpDef { name: "sites.issueLetsEncrypt", summary: "Issue (or renew) a Let's Encrypt certificate for a site's real domain (and its real-domain aliases), then serve it: opts {challenge: http-01 | dns-01, email? (default general.acme_email), dnsProvider?: cloudflare | manual, cloudflareToken?, staging?}. HTTP-01 stops the running web server while it answers on port 80; each step (and a manual dns-01's TXT record to add) is sent live as a progress event with opId. Answers {sites, progress}", mutates: true, entitlement: Entitlement::Free, params: &["name", "opts:json", "opId?"] },
    OpDef { name: "sites.renewLetsEncrypt", summary: "Renew now, one after the other, every Let's Encrypt certificate that expires within 30 days and uses HTTP-01 (dns-01 needs a token that is never stored), as the daemon does once after it starts. A failure is recorded on the site (ssl.status error, last_error) and the old certificate stays. Each site's lines go out live as progress events with opId. Answers [{name, status: issued, expires_at, progress} | {name, status: error, error, progress}]", mutates: true, entitlement: Entitlement::Free, params: &["opId?"] },
    OpDef { name: "sites.sslStatus", summary: "A site's stored SSL settings (null when none)", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.setQueueWorkers", summary: "Replace a Laravel site's queue workers (id, label, enabled, mode work|listen, connection, queue, tries, timeout, sleep, memory, maxJobs, processes 1-10, extraArgs); running ones follow", mutates: true, entitlement: Entitlement::Free, params: &["name", "workers:list"] },
    OpDef { name: "sites.setScheduler", summary: "Turn a Laravel site's scheduler (schedule:work) on or off", mutates: true, entitlement: Entitlement::Free, params: &["name", "patch:json"] },
    OpDef { name: "sites.workersStatus", summary: "A site's queue workers (running/total per worker), scheduler state and custom processes", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.setProcesses", summary: "Replace a site's custom processes (id, label, enabled, command, cwd relative to the site, restart always|on-failure|never, env); running ones follow", mutates: true, entitlement: Entitlement::Free, params: &["name", "processes:list"] },
    OpDef { name: "sites.commandEnv", summary: "The environment variables a site's commands get (Site → Run), {NAME: value}. Kept out of sites.list, because values can be secrets", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.setCommandEnv", summary: "Replace the environment variables ({NAME: value}) every command EnvKit starts for a site gets: queue workers, scheduler, processes, Reverb, Octane, dev server, builds, scripts, cron jobs, artisan, terminals. Not composer install while a project is prepared, and never web requests served by PHP. A process's own env wins; PATH, PHPRC, PHP_INI_SCAN_DIR and other names EnvKit sets are refused. Running programs start again with them; an error that begins with \"The variables are saved\" names the ones that did not", mutates: true, entitlement: Entitlement::Free, params: &["name", "env:json"] },
    OpDef { name: "sites.startProcess", summary: "Start one custom process of a site; returns its state", mutates: true, entitlement: Entitlement::Free, params: &["name", "processId"] },
    OpDef { name: "sites.stopProcess", summary: "Stop one custom process of a site until it is started again; returns its state", mutates: true, entitlement: Entitlement::Free, params: &["name", "processId"] },
    OpDef { name: "sites.restartProcess", summary: "Restart one custom process of a site; returns its state", mutates: true, entitlement: Entitlement::Free, params: &["name", "processId"] },
    OpDef { name: "sites.restartQueueWorker", summary: "Restart every process of one queue worker", mutates: true, entitlement: Entitlement::Free, params: &["name", "workerId"] },
    OpDef { name: "sites.restartScheduler", summary: "Restart a site's scheduler", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.setFramework", summary: "Override a site's detected framework (laravel, wordpress, generic, nextjs, nuxtjs, vite, angular, node, proxy; null/empty = detect again)", mutates: true, entitlement: Entitlement::Free, params: &["name", "framework:string|null?"] },
    OpDef { name: "sites.artisan", summary: "Run php artisan <args> in a Laravel site (its app folder, the default PHP) and return the output", mutates: true, entitlement: Entitlement::Free, params: &["name", "args:array"] },
    OpDef { name: "sites.tinkerEval", summary: "Run PHP code with artisan tinker --execute on the site's PHP (a bare last expression is dumped) and return the output", mutates: true, entitlement: Entitlement::Free, params: &["name", "code"] },
    OpDef { name: "services.killCompeting", summary: "End other local stacks' web/PHP servers (nginx, httpd, php-cgi, … inside Laragon/XAMPP/WAMP/MAMP/Herd folders); never databases, system installs or EnvKit's own. Returns what was ended", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "apply", summary: "Re-render every config, check it and reload nginx; returns the status", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "reloadAll", summary: "Apply, then restart every running service; returns the status", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "settings.paths", summary: "EnvKit's folders: data, config file, projects, logs and the hosts file", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "settings.setProjectsDir", summary: "Use a custom folder for new projects (created when missing; never inside the install folder); empty or null goes back to <data>/projects", mutates: true, entitlement: Entitlement::Free, params: &["dir?"] },
    OpDef { name: "settings.listProjectRoots", summary: "The primary projects folder and the extra parked roots", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "settings.addProjectRoot", summary: "Add an existing folder as an extra project root (not inside the install or services folder, never nested with another root)", mutates: true, entitlement: Entitlement::Free, params: &["dir"] },
    OpDef { name: "settings.removeProjectRoot", summary: "Remove an extra project root; sites under it stay", mutates: true, entitlement: Entitlement::Free, params: &["dir"] },
    OpDef { name: "general.setTld", summary: "Change the site TLD (normalized, empty = test); vhosts, certificates and hosts follow", mutates: true, entitlement: Entitlement::Free, params: &["tld"] },
    OpDef { name: "park", summary: "Retired in the Electron app: always refused with its message", mutates: false, entitlement: Entitlement::Free, params: &["directory?"] },
    OpDef { name: "php.cgiWorkers", summary: "php-cgi workers of one PHP version (default = the default version) and the sites its pool serves", mutates: false, entitlement: Entitlement::Free, params: &["version:string|null?"] },
    OpDef { name: "php.setCgiWorkers", summary: "Save a PHP version's php-cgi worker count (1-32, null = default 4); restarts only that pool on Windows", mutates: true, entitlement: Entitlement::Free, params: &["version", "workers:integer|null?"] },
    OpDef { name: "config.open", summary: "Open a service's config file in the user's editor (kind: php, mysql, postgres, nginx, redis, phpmyadmin)", mutates: true, entitlement: Entitlement::Free, params: &["kind", "version:string|null?"] },
    OpDef { name: "redis.settings", summary: "Redis's Settings tab: port, password, maxmemory, policy, appendonly", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "redisBrowser.info", summary: "Redis browser: key count, memory, hit ratio and the databases holding keys; {ok,value} or {ok:false,code,message}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "redisBrowser.scan", summary: "Redis browser: one page of keys (SCAN; plain text matches *text*, a * pattern is used as-is); {keys, cursor} ('0' = done)", mutates: false, entitlement: Entitlement::Free, params: &["db:integer", "query", "cursor?"] },
    OpDef { name: "redisBrowser.get", summary: "Redis browser: a key's type, TTL and value (strings to 512 KB, collections to 200 members); binary when a part of it is not text", mutates: false, entitlement: Entitlement::Free, params: &["db:integer", "key"] },
    OpDef { name: "redisBrowser.set", summary: "Redis browser: write a key's whole value {type, value}; mode create refuses an existing key, replace keeps its TTL", mutates: true, entitlement: Entitlement::Free, params: &["db:integer", "key", "value:json", "mode"] },
    OpDef { name: "redisBrowser.delete", summary: "Redis browser: delete a key", mutates: true, entitlement: Entitlement::Free, params: &["db:integer", "key"] },
    OpDef { name: "redisBrowser.expire", summary: "Redis browser: seconds until a key expires, or null to remove its expiry", mutates: true, entitlement: Entitlement::Free, params: &["db:integer", "key", "seconds:json?"] },
    OpDef { name: "redisBrowser.flushDb", summary: "Redis browser: delete every key in one database", mutates: true, entitlement: Entitlement::Free, params: &["db:integer"] },
    // --- mongoBrowser
    OpDef { name: "mongoBrowser.status", summary: "MongoDB browser: {moduleInstalled (always true: the wire protocol is built in), serverRunning, moduleSizeBytes (0)}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "mongoBrowser.install", summary: "MongoDB browser: nothing to download (no driver module); reports done as an install progress line with opId", mutates: false, entitlement: Entitlement::Free, params: &["opId?"] },
    OpDef { name: "mongoBrowser.listDatabases", summary: "MongoDB browser: database names, MongoDB's own (admin, config, local) hidden; {ok,value} or {ok:false,code,message} (stopped, timeout, gone, invalid, badJson, server)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "mongoBrowser.listCollections", summary: "MongoDB browser: a database's collections, system.* hidden, sorted", mutates: false, entitlement: Entitlement::Free, params: &["db:json?"] },
    OpDef { name: "mongoBrowser.find", summary: "MongoDB browser: one page {docs, canonical}: relaxed extended JSON, and the text of each document as canonical extended JSON; filter is extended-JSON text (empty = all), skip >= 0, limit 1-200 (default 50)", mutates: false, entitlement: Entitlement::Free, params: &["db:json?", "coll:json?", "filter:json?", "skip:json?", "limit:json?"] },
    OpDef { name: "mongoBrowser.count", summary: "MongoDB browser: matching documents (the collection's estimate for an empty filter)", mutates: false, entitlement: Entitlement::Free, params: &["db:json?", "coll:json?", "filter:json?"] },
    OpDef { name: "mongoBrowser.insert", summary: "MongoDB browser: insert one document (extended-JSON text, up to 16 MB); returns its _id", mutates: true, entitlement: Entitlement::Free, params: &["db:json?", "coll:json?", "doc:json?"] },
    OpDef { name: "mongoBrowser.replace", summary: "MongoDB browser: replace the document with this _id (extended-JSON text); gone when it no longer exists", mutates: true, entitlement: Entitlement::Free, params: &["db:json?", "coll:json?", "id:json?", "doc:json?"] },
    OpDef { name: "mongoBrowser.update", summary: "MongoDB browser: change only some top-level fields of the document with this _id: set is extended-JSON text of an object, unset a list of names; gone when it no longer exists", mutates: true, entitlement: Entitlement::Free, params: &["db:json?", "coll:json?", "id:json?", "set:json?", "unset:json?"] },
    OpDef { name: "mongoBrowser.delete", summary: "MongoDB browser: delete the document with this _id; gone when it no longer exists", mutates: true, entitlement: Entitlement::Free, params: &["db:json?", "coll:json?", "id:json?"] },
    // --- memcached
    OpDef { name: "ftp.settings", summary: "The built-in FTP server's Settings tab: {settings: {enabled, port, passiveStart, passiveEnd, root, ftps, allowLan}, rootResolved, users: [{name, home}], usersError (users.json unreadable: user changes refused), hosts, lanAccess, lanOpen (other devices can connect: allowLan and LAN access both on), status}; start/stop it with services.start/stop id \"ftp\"", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "ftp.saveSettings", summary: "Save FTP settings ({enabled?, port?, passiveStart?, passiveEnd?, root?, ftps?, allowLan?}; ports clash-checked; FTP binds 127.0.0.1 unless allowLan AND general.lan_access are both on); a running server restarts on them", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "ftp.addUser", summary: "Add an FTP user (password stored as a bcrypt hash; home = a folder under the FTP folder, empty = all of it); answers the users", mutates: true, entitlement: Entitlement::Free, params: &["name", "password", "home?"] },
    OpDef { name: "ftp.setPassword", summary: "Change an FTP user's password", mutates: true, entitlement: Entitlement::Free, params: &["name", "password"] },
    OpDef { name: "ftp.setHome", summary: "Keep an FTP user to a folder under the FTP folder (empty = all of it)", mutates: true, entitlement: Entitlement::Free, params: &["name", "home?"] },
    OpDef { name: "ftp.removeUser", summary: "Remove an FTP user", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "memcached.settings", summary: "Memcached's Settings tab: {port, memoryMb, maxConnections}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "memcached.saveSettings", summary: "Save Memcached's port, memoryMb and maxConnections (finite numbers only), then restart it; answers the saved settings", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "memcached.stats", summary: "Live stats of the running Memcached (uptime, version, items, bytes, connections, hits/misses, hitRatio, evictions)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "memcached.flush", summary: "flush_all: drop every item Memcached holds", mutates: true, entitlement: Entitlement::Free, params: &[] },
    // --- silo
    OpDef { name: "silo.info", summary: "SILO (the maintained MinIO fork): {supported, unsupportedReason?, minMacos, installed, installedVersion?, offeredVersion, replacesMinio, minioInstalled}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "silo.settings", summary: "SILO's endpoint, root credentials and public buckets: {port, consolePort, accessKey, secretKey, publicBuckets, replacesMinio}; refused when SILO is not installed", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "silo.saveSettings", summary: "Save SILO's public-bucket list (invalid names dropped); a running SILO gets the download policy on each and loses it on removed ones: {publicBuckets, applied:[{bucket,outcome,error?}]}", mutates: true, entitlement: Entitlement::Free, params: &["publicBuckets:array"] },
    OpDef { name: "silo.switchToSilo", summary: "Switch to SILO: SILO (installed if needed) takes MinIO's ports, data dir and public buckets, MinIO is stopped and disabled (never deleted); the bucket list is compared and any failure rolls back. {ok, from, to, before, after?, failedAt?, error?, rolledBack?, rollbackError?, steps, progress}", mutates: true, entitlement: Entitlement::Free, params: &["opId?"] },
    OpDef { name: "silo.switchToMinio", summary: "Switch back to MinIO: the exact reverse of silo.switchToSilo, with the same verification and rollback", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "redis.saveSettings", summary: "Save Redis settings into redis.conf and restart Redis", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "redis.restart", summary: "Stop and start Redis", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "nginx.settings", summary: "nginx's Settings tab: http-level options, ports and file paths (null = not installed)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "nginx.saveSettings", summary: "Save nginx options and ports (a value nginx would refuse is refused); reloads nginx", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "nginx.restart", summary: "Stop and start nginx", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "php.settings", summary: "A PHP version's php.ini values shown in Settings (null = not installed)", mutates: false, entitlement: Entitlement::Free, params: &["version:string|null?"] },
    OpDef { name: "mysql.settings", summary: "The MySQL/MariaDB my.ini values shown in Settings (null = not installed)", mutates: false, entitlement: Entitlement::Free, params: &["version:string|null?"] },
    OpDef { name: "mysql.saveSettings", summary: "Write my.ini values (max_connections, sql_mode, …) and the port, keeping hand edits; restarts the server if it runs", mutates: true, entitlement: Entitlement::Free, params: &["patch:json", "version:string|null?"] },
    OpDef { name: "adminUi.status", summary: "pgAdmin and mongo-express: enabled, port, hostname, installed and state (starting while pgAdmin doesn't serve yet)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "adminUi.setPgAdmin", summary: "Turn pgAdmin on (downloading its bundle the first time, starting PostgreSQL; served at pgadmin.test) or off; steps come back as progress", mutates: true, entitlement: Entitlement::Free, params: &["enabled:boolean", "opId?"] },
    OpDef { name: "adminUi.setMongoExpress", summary: "Turn mongo-express on (downloading it the first time, needs Node; served at mongo.test) or off; steps come back as progress", mutates: true, entitlement: Entitlement::Free, params: &["enabled:boolean", "opId?"] },
    OpDef { name: "adminUi.setPhpMyAdmin", summary: "Turn phpMyAdmin on (installing it when missing; served at phpmyadmin.test) or off", mutates: true, entitlement: Entitlement::Free, params: &["enabled:boolean", "opId?"] },
    OpDef { name: "phpmyadmin.settings", summary: "phpMyAdmin's config.inc.php values, hostname and URL (null = not installed)", mutates: false, entitlement: Entitlement::Free, params: &["version:string|null?"] },
    OpDef { name: "phpmyadmin.saveSettings", summary: "Write phpMyAdmin's settings (auth, user, upload size, language, hostname); rewrites config.inc.php", mutates: true, entitlement: Entitlement::Free, params: &["patch:json", "version:string|null?"] },
    OpDef { name: "sites.setReverb", summary: "Laravel Reverb for a site: patch { enabled?, port? (8080-8099, null = pick one) }; starts or stops `php artisan reverb:start` and proxies Reverb's paths", mutates: true, entitlement: Entitlement::Free, params: &["name", "patch:object"] },
    OpDef { name: "sites.reverbStatus", summary: "A site's Reverb process state", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.restartReverb", summary: "Restart a site's Reverb process", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.applyReverbEnv", summary: "Write the Reverb host/port keys into the site's .env (REVERB_APP_* are never touched); the keys that changed", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.installReverb", summary: "composer require laravel/reverb, then php artisan reverb:install, in a Laravel site", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.boostGuidelineStatus", summary: "Laravel Boost: is .ai/guidelines/envkit.md missing, outdated, current or someone else's?", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.addBoostGuideline", summary: "Laravel Boost: write .ai/guidelines/envkit.md, then php artisan boost:update --no-interaction with the site's PHP", mutates: true, entitlement: Entitlement::Free, params: &["name", "overwrite:boolean?"] },
    OpDef { name: "node.nvmStatus", summary: "nvm-windows from disk: installed (nvm.exe), its versions (settings.txt root: or NVM_HOME) and the active one (the NVM_SYMLINK junction); never runs nvm.exe", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "node.nvmAvailable", summary: "Node versions nvm-windows can install (`nvm list available`), LTS ones flagged; [] without nvm", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "node.nvmInstall", summary: "Install a Node version with nvm-windows (x, x.y, x.y.z, latest or lts) and make it active when none is; progress:true returns the streamed lines in progress, each also sent live as a progress event with opId", mutates: true, entitlement: Entitlement::Free, params: &["version", "progress:boolean?", "opId?"] },
    OpDef { name: "node.nvmUse", summary: "Switch the active Node with nvm-windows (retried once elevated when the junction didn't change)", mutates: true, entitlement: Entitlement::Free, params: &["version"] },
    OpDef { name: "node.nvmUninstall", summary: "Remove an installed Node version with nvm-windows; refuses the one in use and checks it is really gone", mutates: true, entitlement: Entitlement::Free, params: &["version"] },
    OpDef { name: "node.nvmInstallSelf", summary: "Install nvm-windows itself (winget, else the GitHub installer, both elevated); Windows only", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.createWorktree", summary: "Check out a branch as a git worktree in <root>/.worktrees/<slug> and serve it at <slug>.<site host>; ownDatabase shared (default), clone or empty on the same EnvKit server; replaceDatabase snapshots and replaces an existing branch database", mutates: true, entitlement: Entitlement::Free, params: &["name", "branch", "ownDatabase?", "replaceDatabase?"] },
    OpDef { name: "sites.cloneGit", summary: "Clone a git repository into the projects folder (or a configured root) and link it as a site; Node projects get their dev server saved (left off), PHP projects a composer install without the repo's scripts; returns {site, sites, notes}", mutates: true, entitlement: Entitlement::Free, params: &["url", "name?", "targetDir?"] },
    OpDef { name: "sites.terminal", summary: "Open a terminal window at a site's folder with its Node, PHP and Composer first on PATH", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.devTerminal", summary: "Open the site's dev server in a terminal window (EnvKit's own dev server stops first)", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.tinker", summary: "Open `php artisan tinker` in a terminal window with the site's PHP", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.runScript", summary: "Open a terminal running one package.json script (script null = install dependencies) with the site's Node and package manager", mutates: true, entitlement: Entitlement::Free, params: &["name", "script?"] },
    OpDef { name: "sites.setOctane", summary: "Laravel Octane for a site: patch { enabled?, port? (8000-8049, null = pick one), server? ('frankenphp' | 'swoole' | 'roadrunner', null = .env / auto), workers? }; starts or stops `php artisan octane:start` and proxies the site to it", mutates: true, entitlement: Entitlement::Free, params: &["name", "patch:object"] },
    OpDef { name: "sites.octaneStatus", summary: "A site's Octane process state", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.restartOctane", summary: "Restart a site's Octane server", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.stopOctane", summary: "Stop a site's Octane server (the vhost keeps proxying until Octane is turned off or restarted)", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.installOctane", summary: "composer require laravel/octane, then php artisan octane:install --server=<server>, in a Laravel site", mutates: true, entitlement: Entitlement::Free, params: &["name", "server?"] },
    OpDef { name: "services.setExtraWebServer", summary: "Also run an installed web server that isn't the active one on its own HTTP/HTTPS ports (enabled true; taken ports move to its defaults, e.g. Apache 8080/8443), serving every site with the same .test certificates; false stops it. Answers {server, enabled, state, http, https}", mutates: true, entitlement: Entitlement::Free, params: &["server", "enabled:boolean"] },
    OpDef { name: "services.setWebServer", summary: "Switch the active web server (nginx, caddy, apache on Windows, frankenphp on Windows and macOS): the old one stops, the new one starts if the old one ran", mutates: true, entitlement: Entitlement::Free, params: &["server"] },
    OpDef { name: "mysql.startVersion", summary: "Start one installed MySQL/MariaDB version: the active one is the main server, any other runs next to it on its own port and comes back with Start all", mutates: true, entitlement: Entitlement::Free, params: &["version"] },
    OpDef { name: "mysql.stopVersion", summary: "Stop one MySQL/MariaDB version (the active one stops the main server; another stops and no longer comes back with Start all)", mutates: true, entitlement: Entitlement::Free, params: &["version"] },
    OpDef { name: "mysql.restart", summary: "Restart MySQL/MariaDB (starts it when stopped)", mutates: true, entitlement: Entitlement::Free, params: &["version:string|null?"] },
    OpDef { name: "php.saveSettings", summary: "Write php.ini values (memory_limit, upload_max_filesize, …); restarts that PHP if it runs", mutates: true, entitlement: Entitlement::Free, params: &["patch:object", "version:string|null?"] },
    OpDef { name: "php.extensions", summary: "A PHP version's extensions: compiled in, and the loadable ones with their php.ini state", mutates: false, entitlement: Entitlement::Free, params: &["version:string|null?"] },
    OpDef { name: "php.setExtension", summary: "Turn a PHP extension on or off for a version (checked with php -m); restarts that PHP if it runs", mutates: true, entitlement: Entitlement::Free, params: &["name", "enabled:boolean", "version:string|null?"] },
    OpDef { name: "php.enableRecommended", summary: "Turn on the recommended PHP extensions this version has (curl, gd, intl, mbstring, pdo_mysql, …)", mutates: true, entitlement: Entitlement::Free, params: &["version:string|null?"] },
    OpDef { name: "php.peclInstallable", summary: "The PECL packages (Windows) and the ionCube / SourceGuardian loaders installable into a PHP version, with what is on disk and on: {version, build?, packages:[{peclName,label,iniName,dllPresent,enabled,requires?,unavailable?}]}; null on Linux or for a version that isn't installed", mutates: false, entitlement: Entitlement::Free, params: &["version:string|null?"] },
    OpDef { name: "php.installPecl", summary: "Download and turn on a PECL extension (Windows) or the 'ioncube' (Windows) / 'sourceguardian' (Windows x64, macOS arm64) loader for a PHP version, then restart PHP: {name, extensions, pecl}", mutates: true, entitlement: Entitlement::Free, params: &["name", "version:string|null?"] },
    OpDef { name: "php.refreshBuild", summary: "Bring an installed PHP version up to the catalog's build in place (bin/ and ext/ swapped, php.ini kept), restarting it when it ran; returns its extensions (legacyBuild says when this is needed); the download/extract/update steps go out live as progress events with opId", mutates: true, entitlement: Entitlement::Free, params: &["version:string|null?", "opId?"] },
    OpDef { name: "php.startVersion", summary: "Start one PHP version's FastCGI pool", mutates: true, entitlement: Entitlement::Free, params: &["version"] },
    OpDef { name: "php.stopVersion", summary: "Stop one PHP version's FastCGI pool (the default version stops PHP)", mutates: true, entitlement: Entitlement::Free, params: &["version"] },
    OpDef { name: "php.restart", summary: "Restart the default PHP", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.laragonDir", summary: "Laragon's projects (www) folder if Laragon is installed in the default place, else an empty string", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.laragonRoot", summary: "Laragon's install folder if it is in the default place, else an empty string", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "services.downloadSizes", summary: "How many bytes each of these downloads takes, from the server it comes from: items [{id, version?}] -> {id: bytes|null}", mutates: false, entitlement: Entitlement::Free, params: &["items"] },
    OpDef { name: "projects.inspect", summary: "What a project folder needs to run, read from its files (composer.json, package.json, .env, wp-config.php…); read-only: {path, framework, needs: [{id, from, version, port, running}], composerInstall, npmInstall, empty}. version is set only when the default does not fit; running: a program already listens on that port", mutates: false, entitlement: Entitlement::Free, params: &["path"] },
    OpDef { name: "sites.laragonDetect", summary: "Detect a Laragon install (projects folders, PHP versions, Node, its database server and databases); read-only", mutates: false, entitlement: Entitlement::Free, params: &["root?"] },
    OpDef { name: "sites.herdDetect", summary: "Detect a Laravel Herd install (parked folders, sites, isolated PHP, PHP builds); null when none; read-only", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.xamppDetect", summary: "Detect an XAMPP install (htdocs projects, virtual hosts, PHP, database); read-only", mutates: false, entitlement: Entitlement::Free, params: &["root?"] },
    OpDef { name: "sites.wampDetect", summary: "Detect a WampServer install (sites, PHP, every database engine with its port, the ports WampServer holds); read-only", mutates: false, entitlement: Entitlement::Free, params: &["root?"] },
    OpDef { name: "sites.migrateHerd", summary: "Import the sites of Laravel Herd (databases are not imported); returns {imported, skipped, missingPhp, notes, sites}", mutates: true, entitlement: Entitlement::Free, params: &["opId?"] },
    OpDef { name: "sites.migrateLaragon", summary: "Import a Laragon projects folder: each folder becomes a site, Laragon's PHP extensions are mirrored, missing PHP/MariaDB installed and its databases copied (best-effort, problems in dbNote); returns {added, skipped, phpExtensions, databases, installedVersions, dbNote?, sites, progress}", mutates: true, entitlement: Entitlement::Free, params: &["projectsDir", "root?", "stopServices:boolean?", "opId?"] },
    OpDef { name: "sites.migrateXampp", summary: "Import an XAMPP install: htdocs projects and vhosts (hostnames, aliases) become sites, missing runtimes installed, PHP extensions enabled, databases read-only dumped and imported unless importDatabases is false; returns {added, skipped, phpExtensions, databases, installedVersions, dbNote?, sites, progress}", mutates: true, entitlement: Entitlement::Free, params: &["root?", "importDatabases:boolean?", "opId?"] },
    OpDef { name: "sites.migrateWamp", summary: "Import a WampServer install: vhosts and www projects become sites (FCGI PHP pinned when installed), missing runtimes installed, PHP extensions enabled, every engine's databases imported unless importDatabases is false; returns {added, skipped, phpExtensions, databases, installedVersions, dbNote?, note?, sites, progress}", mutates: true, entitlement: Entitlement::Free, params: &["root?", "importDatabases:boolean?", "opId?"] },
    OpDef { name: "cli.phpEnv", summary: "The PHP CLI, its php.ini and Composer for the site that holds a folder (else the default PHP): what the envkit php / composer / artisan commands run", mutates: false, entitlement: Entitlement::Free, params: &["path"] },
    OpDef { name: "php.commands", summary: "The user's own PHP commands (php-legacy): {supported, onPath, commands:[{name, version, installed, foreign}]}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "php.addCommand", summary: "Add a command that always runs one installed PHP version, next to php84, php85, …", mutates: true, entitlement: Entitlement::Free, params: &["name", "version"] },
    OpDef { name: "php.setCommand", summary: "Give one of the user's PHP commands another installed version", mutates: true, entitlement: Entitlement::Free, params: &["name", "version"] },
    OpDef { name: "php.removeCommand", summary: "Remove one of the user's PHP commands and its launcher", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "php.versions", summary: "Installed PHP versions, the default and their ports", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "sites.envList", summary: "A site's env files (.env, .env.example, .env.<name>)", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.envRead", summary: "Read one of a site's env files (empty when missing)", mutates: false, entitlement: Entitlement::Free, params: &["name", "file"] },
    OpDef { name: "sites.envWrite", summary: "Write a site env file; the old one is backed up outside the project", mutates: true, entitlement: Entitlement::Free, params: &["name", "file", "content"] },
    OpDef { name: "sites.createProxy", summary: "Register a reverse-proxy site: <name>.test forwards to 127.0.0.1:<port>", mutates: true, entitlement: Entitlement::Free, params: &["name", "port:integer", "domain:string|null?"] },
    OpDef { name: "sites.setProxyPort", summary: "Change a reverse-proxy site's target port", mutates: true, entitlement: Entitlement::Free, params: &["name", "port:integer"] },
    OpDef { name: "sites.setDocRoot", summary: "The folder a site serves, inside its project (null = the project folder)", mutates: true, entitlement: Entitlement::Free, params: &["name", "docRoot:string|null?"] },
    OpDef { name: "sites.restartDevServer", summary: "(Re)start a site's dev server (wakes an asleep site first)", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.stopDevServer", summary: "Stop a site's dev server until it is restarted", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.setMeta", summary: "A site's favorite / group / notes / sleep_suggest (sites.json only, nothing re-rendered)", mutates: true, entitlement: Entitlement::Free, params: &["name", "patch:object"] },
    OpDef { name: "sites.renameGroup", summary: "Rename a site group for every site in it (to null = ungroup them)", mutates: true, entitlement: Entitlement::Free, params: &["from", "to:string|null?"] },
    OpDef { name: "sites.setEnabled", summary: "Enable or disable a site (a disabled site has no vhost and no dev server)", mutates: true, entitlement: Entitlement::Free, params: &["name", "enabled:boolean"] },
    OpDef { name: "sites.sleep", summary: "Put a site to sleep: its background processes stop and its URL shows the sleep page (503)", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.wake", summary: "Wake an asleep site (minutes: only 60, back to sleep after an hour)", mutates: true, entitlement: Entitlement::Free, params: &["name", "minutes:integer|null?"] },
    OpDef { name: "sites.phpFile", summary: "The PHP version a site's .php-version asks for next to what the site runs: {asks, version (the installed one it means, or null), runs, same}; null without such a file", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.setPhp", summary: "Use another PHP version for a site (null = default)", mutates: true, entitlement: Entitlement::Free, params: &["name", "version:string|null?"] },
    OpDef { name: "logs.reveal", summary: "Show a log file selected in the OS file manager (its folder on Linux); nothing for an unknown name", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "settings.openPath", summary: "Open a folder in the file manager or a file in the editor; only inside the data dir, the projects folders or the hosts file (a missing EnvKit folder is created)", mutates: true, entitlement: Entitlement::Free, params: &["path"] },
    OpDef { name: "xdebug.status", summary: "On-demand Xdebug: the default PHP's version, whether it has Xdebug and whether EnvKit can fetch it (Windows): {phpVersion, available, canInstall}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "xdebug.install", summary: "Fetch Xdebug for the default PHP (Windows, PECL) and leave it off in php.ini; the Xdebug twin loads it. Returns xdebug.status", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "monitor.processes", summary: "Monitor page: every process EnvKit started with memory and CPU, grouped by service, site, app (the daemon, the window `shell` pid and its web view's helper processes, plus any `app` pids passed) and other: {measured, cpuReady, memoryMetric, rssBytes, cpuPercent, processCount, groups, sampledAt}", mutates: false, entitlement: Entitlement::Free, params: &["app:array?", "shell:integer?"] },
    OpDef { name: "monitor.endProcess", summary: "Monitor page: end one process of monitor.processes and what it started. `started` is the start time the report gave with the pid; a process with a Stop of its own, a database, the daemon and the window are refused: {ended, pids} or {ended: false, reason}", mutates: true, entitlement: Entitlement::Free, params: &["pid:integer", "started", "shell:integer?"] },
    OpDef { name: "services.usedBy", summary: "The sites a service serves, asked before it is stopped: {known, sites}; `known` is false when there may be others", mutates: false, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "sites.usage", summary: "Every site's managed processes (dev server, workers, scheduler, custom, Octane, Reverb) with their process trees: {<site>: {rssBytes, cpuPercent, groups, lastVisit, running}}; lastVisit from the access logs", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "services.update", summary: "Move a service to another offered version (an install of it, made active, or beside the active one for a service that keeps its data per version and for another line of PHP, Node.js, Python or Java; the active version again is a no-op). Returns the status", mutates: true, entitlement: Entitlement::Free, params: &["id", "version"] },
    OpDef { name: "sites.openEditor", summary: "Open a site's project folder in its editor (per-framework override, the preferred one, else the first installed; the file manager when none): {opened, editor}", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "sites.openInExplorer", summary: "Open a site's project folder in the OS file manager: {opened}", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "services.carryMysqlCheck", summary: "Before a MySQL/MariaDB data move: {bytes, files, need, free (null when unknown)}, or {refused, blocking} when it is refused; changes nothing", mutates: false, entitlement: Entitlement::Free, params: &["from", "to"] },
    OpDef { name: "services.discardMysqlCarry", summary: "End an unfinished MySQL/MariaDB data move: a committed one is finished; one before its commit is discarded (target not active, nothing running on it): the copy set aside, the target's own data and my.ini put back, the record deleted; nothing is deleted", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "services.stopMysqlCarryServer", summary: "Stop the private upgrade server an unfinished MySQL/MariaDB data move left running on its copy (only that server)", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "services.carryMysqlData", summary: "MySQL/MariaDB update or move to a newer line of the same family WITH the user's databases: clean stop of the active `from`, its data folder copied into `to` (the old one stays as the backup), my.ini carried, `to` made active and started, mariadb-upgrade/mysql_upgrade; rolls back to `from` on any failure: {from, to, kind, backup, bytes, upgrade, progress}", mutates: true, entitlement: Entitlement::Free, params: &["from", "to", "opId?"] },
    OpDef { name: "services.pgUpgradeCheck", summary: "Before a PostgreSQL data move (update or upgrade): {bytes, files, need, free (null when unknown), dataDir}, or {refused} when it is refused; changes nothing", mutates: false, entitlement: Entitlement::Free, params: &["from", "to"] },
    OpDef { name: "services.pgUpdateMinor", summary: "PostgreSQL update of the same major WITH the databases (18.4 -> 18.7): installs `to` if needed, clean stop of the active `from`, its cluster folder copied into `to` (the old one is kept), `to` made active and started, SELECT version() checked; rolls back to `from` on any failure: {from, to, kind, oldDataDir, dataDir, version, warnings, progress}", mutates: true, entitlement: Entitlement::Free, params: &["from", "to", "opId?"] },
    OpDef { name: "services.pgUpgradeMajor", summary: "PostgreSQL major upgrade WITH the databases (18 -> 19), user-confirmed only: installs `to` if needed, initdb with the old cluster's encoding/locale/superuser, pg_upgrade --check then pg_upgrade in copy mode (pg_dumpall | psql when pg_upgrade can't be used); the old data folder is never modified; `to` made active and started; rolls back to `from` on any failure: {from, to, kind, method, oldDataDir, dataDir, version, logDir, warnings, progress}", mutates: true, entitlement: Entitlement::Free, params: &["from", "to", "opId?"] },
    OpDef { name: "services.updatePhpPatch", summary: "Install a newer patch of an installed PHP's branch, carry its php.ini (paths re-rooted) and extra extension files, keep the default, move its pinned sites; the install's steps go out live as progress events with opId: {to, sitesMoved, carried: {ini, extensions}, progress}", mutates: true, entitlement: Entitlement::Free, params: &["from", "to", "opId?"] },
    OpDef { name: "services.badges", summary: "Services page badges: the system Python ({installed, exe, version, source}) and, on Windows, nvm-windows (null elsewhere)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "python.status", summary: "A Python interpreter on the system's PATH (the Windows Store alias doesn't count): {installed, exe, version, source}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "services.movePhpSites", summary: "Point every site pinned to PHP `from` at the installed PHP `to` (sites following the default are not touched): {sitesMoved}", mutates: true, entitlement: Entitlement::Free, params: &["from", "to"] },
    OpDef { name: "sites.setDevServer", summary: "Proxy a site to a dev server port and run its command (port null = PHP again)", mutates: true, entitlement: Entitlement::Free, params: &["name", "port:integer|null", "command?"] },
    OpDef { name: "sites.setDevServerPatch", summary: "Electron's setSiteDevServer patch (Site → Run → Dev server): enabled, port (null = a free one), script (a package.json script name, empty = dev/start), runtime (node/bun/deno), mode, build_script, start_script, output_dir, prod_port; a dev server turned on again keeps its saved port, script and runtime", mutates: true, entitlement: Entitlement::Free, params: &["name", "patch:json"] },
    OpDef { name: "services.cancelInstall", summary: "Stop install: end the install of a service in flight (its download stops; the install fails with `<id> install cancelled` and leaves nothing). Always true, as Electron answers", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "services.refresh", summary: "Refresh versions: probe the installed binaries' versions again and answer the services", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "services.installedVersions", summary: "The installed versions of a downloadable service (its version folders)", mutates: false, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "services.versionInfo", summary: "One version of a downloadable service: {version, installed, active, path} (path = its install folder, '' when not installed)", mutates: false, entitlement: Entitlement::Free, params: &["id", "version"] },
    OpDef { name: "minio.settings", summary: "MinIO's endpoint, root credentials and public buckets: {port, consolePort, accessKey, secretKey, publicBuckets}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "minio.saveSettings", summary: "Save MinIO's public-bucket list (invalid names dropped); a running MinIO gets the download policy on each and loses it on removed ones: {publicBuckets, applied:[{bucket,outcome,error?}]}", mutates: true, entitlement: Entitlement::Free, params: &["publicBuckets:array"] },
    OpDef { name: "mercure.settings", summary: "Mercure's connection for an app: {port, url, publicUrl, jwtSecret, subscriberJwtSecret, issuer, hostname, debuggerUrl, defaultHostname}; the JWT secret is made on first read", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "mercure.saveSettings", summary: "Mercure's port (1-65535) and/or a fresh JWT secret (patch {port?, regenerateSecret?}); answers the settings", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "opensearch.settings", summary: "OpenSearch's Settings tab (Windows): {port, transportPort, heapMb, lan, lanAccess, listensOnNetwork, url, env}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "opensearch.saveSettings", summary: "Save OpenSearch's port, transportPort (1-65535, different, not another EnvKit port), heapMb (256-16384) and lan (listen on the network when general.lan_access is on too; it has no password); a running OpenSearch restarts. patch {port?, transportPort?, heapMb?, lan?}", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "rabbitmq.settings", summary: "RabbitMQ's Settings tab (Windows): {port, managementPort, lanAccess, user, password, vhost, managementUrl, amqpUrl, env}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "rabbitmq.saveSettings", summary: "Save RabbitMQ's AMQP port (1-45535; port+20000 is its inter-node port) and managementPort (different, not another EnvKit port); a running RabbitMQ restarts. patch {port?, managementPort?}", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "tomcat.settings", summary: "Tomcat's Settings tab: {port, heapMb, java (pinned Java version, '' = the active one), javaVersions, javaActive, javaRunsOn, url, base, webapps, env}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "tomcat.saveSettings", summary: "Save Tomcat's HTTP port (1-65535, 127.0.0.1 only, not another EnvKit port), heapMb (128-16384) and java (an installed Java version, '' = the active Java); a running Tomcat restarts. patch {port?, heapMb?, java?}", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "valkey.settings", summary: "Valkey's connection: {host, port}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "valkey.saveSettings", summary: "Valkey's port (patch {port?}; an unusable port keeps the stored one); answers the settings", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "typesense.settings", summary: "Typesense's connection: {host, port, peeringPort, apiKey}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "typesense.saveSettings", summary: "Typesense's ports (they must differ) and/or a new admin API key (patch {port?, peeringPort?, regenerateApiKey?}); answers the settings", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "rustfs.settings", summary: "RustFS's S3 connection and Laravel .env block: {port, consolePort, endpoint, consoleUrl, accessKey, secretKey, region, bucket, env}; credentials are made on first read", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "rustfs.saveSettings", summary: "RustFS's ports (they must differ) and/or bucket (patch {port?, consolePort?, bucket?}); answers the connection", mutates: true, entitlement: Entitlement::Free, params: &["patch:object"] },
    OpDef { name: "frankenphp.extensions", summary: "FrankenPHP's PHP extensions: {available (loadable ext/ modules, Windows), enabled, builtin (compiled in), usingDefaults}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "frankenphp.setExtensions", summary: "Save FrankenPHP's enabled extensions (names null = back to the recommended set), render its php.ini and restart it when it runs; answers the extensions", mutates: true, entitlement: Entitlement::Free, params: &["names:array|null"] },
    OpDef { name: "frankenphp.pecl", summary: "PECL packages installable into FrankenPHP's PHP (Windows): {build: {version, variantKey, zendModuleApi} | null, packages: [{peclName, label, iniName, dllPresent, enabled}]}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "frankenphp.installPecl", summary: "Download a PECL extension for FrankenPHP's PHP (Windows), prove it loads, and turn it on; answers the extensions", mutates: true, entitlement: Entitlement::Free, params: &["peclName"] },
    OpDef { name: "service.explain", summary: "Explain with AI why a service failed: its error and EnvKit's diagnosis go to the agent picked in AI → Connect (Claude Code, Codex or OpenCode), run with no tools and no MCP servers: {agent, text}", mutates: true, entitlement: Entitlement::Free, params: &["id", "errorText?"] },
    OpDef { name: "service.cmdAutoRunStatus", summary: "cmd.exe's AutoRun (Windows): every value (local only, never sent anywhere), whether cmd prints something, and the change a fix would make: {supported, noisy, probeOutput, values:[{hive,key,type,value}], changes:[{hive,key,before,after}]}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "service.fixCmdAutoRun", summary: "Apply the AutoRun change the user confirmed (expect: the [{hive, before}] it was shown; refused when the values changed since), after a .reg backup: {ok, changed, backupFile?, stillNoisy, error?}", mutates: true, entitlement: Entitlement::Free, params: &["expect:list"] },
    OpDef { name: "mysql.freshRepairCheck", summary: "Can the main MySQL/MariaDB data folder be re-initialized safely (stopped, its programs work, no user schema)? {dataDir, running, userData (null = unreadable), eligible, lastError?, guide?, program? ({message, version, reinstall}: the server's own files are missing or can't run, so a reset can't help; reinstall = mysql.reinstallFiles brings them back)}. Read-only", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "mysql.reinitFreshDataDir", summary: "Repair a fresh MySQL/MariaDB: move its data folder aside (<data>.broken-<stamp>, never deleted) and start it, which initializes a new one. Refused while it runs or when the folder holds any user schema: {movedTo?, started, error?}", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "mysql.reinstallFiles", summary: "Bring back the program files of the active MySQL/MariaDB version (one an antivirus removed): the same version is downloaded and checked again and its program folders are swapped in, the data folder and my.ini untouched, then it starts: {version, started, error?}. Refused while it runs", mutates: true, entitlement: Entitlement::Free, params: &["opId?"] },
    OpDef { name: "postgres.pgvectorStatus", summary: "pgvector in an installed PostgreSQL version: {pgVersion, pgMajor, supportedMajors, installedVersion, availableVersion, unavailableReason ('not-installed' | 'unknown-layout' | 'no-artifact' | null), package (Linux: the distro package Install adds)}", mutates: false, entitlement: Entitlement::Free, params: &["version"] },
    OpDef { name: "postgres.installPgvector", summary: "Download pgvector for that PostgreSQL major (mirror only, sha256-checked) and copy it into the install (Linux: the distribution's pgvector package through the admin prompt; a Debian/Ubuntu release without one answers needsRepository, and addRepository=true, only after the user agreed, adds apt.postgresql.org first); runs no SQL. Answers the pgvector status", mutates: true, entitlement: Entitlement::Free, params: &["version", "addRepository"] },
    OpDef { name: "services.install", summary: "Download, verify and install a service (version: one the catalog offers, default the newest); each step (download 0-70 %, extract 72, configure 92, done 100) goes out live as a progress event with opId and comes back as progress", mutates: true, entitlement: Entitlement::Free, params: &["id", "version?", "opId?"] },
    OpDef { name: "databases.shell", summary: "The Databases page's engine cards (installed/running), without lists", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "databases.overview", summary: "The Databases page: each engine with its databases and users when running", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "databases.setMysqlRootPassword", summary: "Save (or clear, with '') the root password EnvKit's own MySQL/MariaDB tools send (MYSQL_PWD, active server only); never changes the server's password: {saved}", mutates: true, entitlement: Entitlement::Free, params: &["password"] },
    OpDef { name: "databases.hasMysqlRootPassword", summary: "Whether a root password is saved for the active MySQL/MariaDB", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "databases.listClients", summary: "Desktop database clients (HeidiSQL on Windows, TablePlus on Windows and macOS): installed, installable, the engines each connects to", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "databases.openClient", summary: "Open a desktop client (heidisql | tableplus) connected to an engine's local server (mysql | postgres | mongodb), on database when the client takes one", mutates: true, entitlement: Entitlement::Free, params: &["engine", "clientId", "database?", "instance?"] },
    OpDef { name: "databases.installClient", summary: "Install HeidiSQL's portable bundle from EnvKit's mirror (Windows); TablePlus is commercial and refused (the app opens its download page). Returns the client list", mutates: true, entitlement: Entitlement::Free, params: &["clientId"] },
    OpDef { name: "db.list", summary: "Databases of a running engine (mariadb, postgres, mongodb). Here and in every db op, instance is the version of a MySQL/MariaDB server running next to the main one ('5.7.44'); left out, the main one", mutates: false, entitlement: Entitlement::Free, params: &["engine", "instance?"] },
    OpDef { name: "db.create", summary: "Create a database", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name", "instance?"] },
    OpDef { name: "db.listUsers", summary: "Accounts of a running engine with their database access (mariadb, postgres)", mutates: false, entitlement: Entitlement::Free, params: &["engine", "instance?"] },
    OpDef { name: "db.createUser", summary: "Create a login with full or read access to chosen databases ({name, password, hosts?, grants:[{database, access}]})", mutates: true, entitlement: Entitlement::Free, params: &["engine", "input:json", "instance?"] },
    OpDef { name: "db.updateUser", summary: "Change a user's password and/or database access ({password?, grants?})", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name", "patch:json", "instance?"] },
    OpDef { name: "db.deleteUser", summary: "Delete a user (what it owns is kept); EnvKit's own and system accounts are refused", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name", "instance?"] },
    OpDef { name: "db.snapshots", summary: "Snapshots of a database, newest first (id, createdAt, size, port, from: the server it was taken on)", mutates: false, entitlement: Entitlement::Free, params: &["engine", "name", "instance?"] },
    OpDef { name: "db.snapshotDatabases", summary: "The databases a server has snapshots of, also dropped ones ([{database, count, createdAt, size}])", mutates: false, entitlement: Entitlement::Free, params: &["engine", "instance?"] },
    OpDef { name: "db.snapshot", summary: "Take a snapshot (a dump) of one database, saved under <data>/snapshots/<engine>/<name>/", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name", "instance?"] },
    OpDef { name: "db.snapshotAll", summary: "Take a snapshot of every database on a server (a stopped server is started for it and stopped again). keep: how many of the copies taken with keep stay per database, counted per job; older ones are deleted once the new one is complete. {server, done, failed: [{name, error}], deleted}", mutates: true, entitlement: Entitlement::Free, params: &["engine", "instance?", "keep:integer?", "job?"] },
    OpDef { name: "db.restoreSnapshot", summary: "Replace a database with one of its snapshots (drops it first; a safety snapshot of the current data is taken unless safetySnapshot is false)", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name", "id", "safetySnapshot:boolean?", "instance?"] },
    OpDef { name: "db.deleteSnapshot", summary: "Delete one snapshot of a database", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name", "id", "instance?"] },
    OpDef { name: "db.openSnapshotsFolder", summary: "Open a database's snapshots folder in the file manager (created when missing); returns its path", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name"] },
    OpDef { name: "db.export", summary: "Dump one database to a .sql file at path (an existing file is replaced only when the dump succeeds)", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name", "path", "instance?"] },
    OpDef { name: "db.schema", summary: "The structure of one database, no data (mysqldump --no-data / pg_dump --schema-only from EnvKit's running server), for the ER diagram: {sql, dialect} with dialect mysql or postgres; engine mysql (or mariadb) or postgres", mutates: false, entitlement: Entitlement::Free, params: &["engine", "database", "instance?"] },
    OpDef { name: "db.schemaOpen", summary: "Open a database's ER diagram in the default browser: reads the structure as db.schema does and returns {url}, a one-time http://127.0.0.1 link to EnvKit's local diagram server (the schema stays in the server, not the link); theme dark or light", mutates: true, entitlement: Entitlement::Free, params: &["engine", "database", "theme?", "instance?"] },
    OpDef { name: "db.import", summary: "Import a .sql or .sql.gz file into a database (created when missing; a safety snapshot first unless safetySnapshot is false)", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name", "path", "safetySnapshot:boolean?", "instance?"] },
    OpDef { name: "db.drop", summary: "Drop a database (system databases are refused). With snapshotFirst a snapshot of it is kept first ({snapshotId}, restored with db.restoreSnapshot), and nothing is dropped when that snapshot fails; not for mongodb", mutates: true, entitlement: Entitlement::Free, params: &["engine", "name", "snapshotFirst:boolean?", "instance?"] },
    OpDef { name: "logs.list", summary: "Log files with size and time", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "logs.tail", summary: "Last lines of a log", mutates: false, entitlement: Entitlement::Free, params: &["name", "lines:integer?"] },
    OpDef { name: "logs.search", summary: "Lines of a log containing a text (case-insensitive)", mutates: false, entitlement: Entitlement::Free, params: &["name", "query", "limit:integer?"] },
    OpDef { name: "logs.clear", summary: "Empty a log file", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "logs.searchFiles", summary: "Search whole log files on disk (up to 50 names): matching entries (a timestamped line plus its stack lines) with byte offsets; plain text or a regex matched per line; a new search with the same searchId replaces the old one; {hits, files, truncated, cancelled, scannedBytes, totalBytes}", mutates: false, entitlement: Entitlement::Free, params: &["searchId?", "names:array", "query", "regex:boolean?", "caseSensitive:boolean?", "maxResults:integer?", "timeoutMs:integer?", "maxHitChars:integer?", "opId?"] },
    OpDef { name: "logs.cancelSearch", summary: "Stop a running log search (it answers with what it found); false when unknown", mutates: false, entitlement: Entitlement::Free, params: &["searchId"] },
    OpDef { name: "logs.entries", summary: "A window of a log parsed into entries (Logs viewer): the last maxBytes (2 MB, 64 KB to 16 MB) or maxBytes from a quarter before `anchor`, format detected (access, laravel, php, nginx-error, apache-error, mysql, postgres, redis, generic); {file, size, mtime, start, end, format, entries, parseMs}", mutates: false, entitlement: Entitlement::Free, params: &["name", "maxBytes", "anchor"] },
    OpDef { name: "logs.readRange", summary: "Whole lines of a log around a byte offset: up to `before` bytes before and `after` after, 256 KB at most; {file, size, start, end, lines:[{offset,text}]}", mutates: false, entitlement: Entitlement::Free, params: &["name", "offset:integer", "before:integer?", "after:integer?"] },
    OpDef { name: "logs.saveCopy", summary: "Copy a log to a file (Save as); the folder must exist", mutates: true, entitlement: Entitlement::Free, params: &["name", "path"] },
    OpDef { name: "logs.delete", summary: "Delete a log file (its service makes a new one on its next write)", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "logs.clearAll", summary: "Empty every log; one a running service locks is skipped. {cleared, skipped}", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "cron.list", summary: "Scheduled tasks with next and last run", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "cron.save", summary: "Add or change a scheduled task", mutates: true, entitlement: Entitlement::Free, params: &["id", "name?", "schedule", "command", "site?", "enabled:boolean?"] },
    OpDef { name: "cron.remove", summary: "Remove a scheduled task", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "cron.run", summary: "Run a scheduled task now and wait for it", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "cron.tailLog", summary: "The last lines of a scheduled task's output log (<logs>/cron/<id>.log), joined by newlines; \"\" before its first run", mutates: false, entitlement: Entitlement::Free, params: &["id", "lines:integer?"] },
    OpDef { name: "cron.clearLog", summary: "Empty a scheduled task's output log", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "blueprints.list", summary: "Saved project blueprints (user zips that become a site in one step), from <data>/blueprints.json", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "blueprints.add", summary: "Save a blueprint {name, zipPath, kind? (wordpress|laravel|generic), createDatabase?, dbNameTemplate?, postCreate?}; a known id updates it. Returns the record", mutates: true, entitlement: Entitlement::Free, params: &["name", "zipPath", "kind?", "createDatabase:boolean?", "dbNameTemplate?", "postCreate?", "id?"] },
    OpDef { name: "blueprints.update", summary: "Change a saved blueprint (the id must exist); omitted fields are kept. Returns the record", mutates: true, entitlement: Entitlement::Free, params: &["id", "name", "zipPath", "kind?", "createDatabase:boolean?", "dbNameTemplate?", "postCreate?"] },
    OpDef { name: "blueprints.remove", summary: "Forget a saved blueprint (its zip is left alone)", mutates: true, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "blueprints.inspect", summary: "Read a blueprint zip: {kind, stripTopLevelFolder, hasSqlDump}", mutates: false, entitlement: Entitlement::Free, params: &["zipPath"] },
    OpDef { name: "blueprints.createSite", summary: "Create a site from a saved blueprint: unpack into the projects folder, optionally create its MariaDB database and rewrite wp-config.php / the Laravel .env, link it, run postCreate; admin {title?, user, password, email} finishes a dump-less WordPress install. {sites, blueprint, progress}", mutates: true, entitlement: Entitlement::Free, params: &["blueprintId", "name", "dbName?", "admin:json?", "opId?"] },
    OpDef { name: "mail.list", summary: "Mail caught by Mailpit (newest first; query searches)", mutates: false, entitlement: Entitlement::Free, params: &["query?", "start:integer?", "limit:integer?"] },
    OpDef { name: "mail.get", summary: "One caught message with its body and links", mutates: false, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "mail.headers", summary: "A caught message's headers", mutates: false, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "mail.markRead", summary: "Mark messages read (no ids = all)", mutates: true, entitlement: Entitlement::Free, params: &["ids:array?"] },
    OpDef { name: "mail.delete", summary: "Delete caught messages (no ids = all)", mutates: true, entitlement: Entitlement::Free, params: &["ids:array?"] },
    // --- debug (the Debug window; live events go out as `debug.event`)
    OpDef { name: "debug.status", summary: "A site's Debug window state: {enabled, passthrough, slowMs, captureWorkers, collector:{framework, installed}, branch}", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "debug.setEnabled", summary: "Capture a site's collector events (the state file the collector reads); turning it on re-renders the vhosts", mutates: true, entitlement: Entitlement::Free, params: &["name", "on:boolean"] },
    OpDef { name: "debug.setPassthrough", summary: "Also render a site's dumps inline in the response", mutates: true, entitlement: Entitlement::Free, params: &["name", "on:boolean"] },
    OpDef { name: "debug.setSlowMs", summary: "Flag a site's queries at or over this many ms as slow (rounded, at least 0)", mutates: true, entitlement: Entitlement::Free, params: &["name", "ms:integer"] },
    OpDef { name: "debug.setCaptureWorkers", summary: "Capture a site's queue workers (CLI) too", mutates: true, entitlement: Entitlement::Free, params: &["name", "on:boolean"] },
    OpDef { name: "debug.installCollector", summary: "Copy EnvKit's debug collector into a Laravel or Symfony project (App\\EnvKit) and register it; {framework, installed}", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "debug.removeCollector", summary: "Take the debug collector out of a project again; {framework, installed}", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "debug.tail", summary: "A site's captured events, oldest first: one branch and/or one type, the last `limit`", mutates: false, entitlement: Entitlement::Free, params: &["name", "branch?", "type?", "limit:integer?"] },
    OpDef { name: "debug.branches", summary: "The git branches a site has captured events on, most recent first", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "debug.clear", summary: "Drop a site's captured events (one branch, or all)", mutates: true, entitlement: Entitlement::Free, params: &["name", "branch?"] },
    // --- dumps (the Dumps page; live rows ride `debug.event` with type dump)
    OpDef { name: "dumps.status", summary: "The Dumps page: {global, sites:[{name, enabled, unavailable?}], ingestReady}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "dumps.setGlobal", summary: "Capture dump()/dd() from every PHP site (general.dumps); the first switch on restarts PHP", mutates: true, entitlement: Entitlement::Free, params: &["on:boolean"] },
    OpDef { name: "dumps.setSite", summary: "Capture one site's dump()/dd() (refused with Custom config or a user's own auto_prepend_file); returns the sites", mutates: true, entitlement: Entitlement::Free, params: &["name", "on:boolean"] },
    OpDef { name: "dumps.tail", summary: "Captured dumps across sites, or one site, oldest first (the last `limit`)", mutates: false, entitlement: Entitlement::Free, params: &["site?", "limit:integer?"] },
    OpDef { name: "dumps.clear", summary: "Drop the captured dumps of one site, or of all", mutates: true, entitlement: Entitlement::Free, params: &["site?"] },
    // --- logs (follow: new text goes out as `logs.append`)
    OpDef { name: "logs.follow", summary: "Follow a log from a byte offset (default its end): new text and continuity events (switched, rotated, truncated, missing, gap) go out as logs.append events", mutates: false, entitlement: Entitlement::Free, params: &["name", "fromOffset:integer?"] },
    OpDef { name: "logs.unfollow", summary: "Stop following a log", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "logs.open", summary: "Open a log file in the editor; nothing for an unknown name", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    // --- mailpit (new mail and unread counts go out as `mailpit.new` / `mailpit.stats` events)
    OpDef { name: "mailpit.getNotify", summary: "Whether new mail raises a desktop notice (on unless turned off)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "mailpit.setNotify", summary: "Turn desktop notices for new mail on or off (<data>/mailpit.json)", mutates: true, entitlement: Entitlement::Free, params: &["on:boolean"] },
    OpDef { name: "mailpit.open", summary: "A notice for message `id` was clicked: sends mailpit.open {id} to every window", mutates: false, entitlement: Entitlement::Free, params: &["id"] },
    // --- backup (site backups: each create/restore step goes out live as a progress event with opId)
    OpDef { name: "backup.create", summary: "Zip a site's files (node_modules, vendor, .git, storage/logs skipped) plus a dump of the database its .env (DB_DATABASE or DATABASE_URL) / wp-config.php names, else the one saved with backup.setDatabase (which also wins over a DATABASE_URL), into destDir (default <data>/backups/<site>): {path, skipped, leftOut, databasesLeftOut, databases}; leftOut lists what could not be archived (unreadable folders, links to folders, and a DATABASE_URL database EnvKit doesn't have, which is also in databasesLeftOut with the reason)", mutates: true, entitlement: Entitlement::Free, params: &["name", "destDir?", "opId?"] },
    OpDef { name: "backup.list", summary: "A site's backups, newest first: [{path, fileName, size, createdAt, siteName, databases}]", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "backup.restore", summary: "Restore a site backup: files (the current root is kept as <root>.pre-restore-<stamp>) and/or its databases (created when missing); both unless false. A copy of each database is kept until its dump is in; when an import fails, the files and databases go back to what they were. {files, databases, preRestorePath, leftOut?, warning?}", mutates: true, entitlement: Entitlement::Free, params: &["name", "zipPath", "files:boolean?", "databases:boolean?", "opId?"] },
    OpDef { name: "backup.remove", summary: "Delete one backup .zip", mutates: true, entitlement: Entitlement::Free, params: &["zipPath"] },
    OpDef { name: "backup.database", summary: "The database a site backup includes: {detected: {engine, name, source, url} | null (from .env / .env.local / wp-config.php; url = named by DATABASE_URL), chosen: {engine, name} | null (saved with backup.setDatabase), chosenNone (none saved: files only), effective: {engine, name, from: detected|chosen} | null (a database the config names by key wins; a saved choice wins over a DATABASE_URL), available: [{engine, name}] (databases of the running MySQL/MariaDB and PostgreSQL), running: {mysql, postgres}}", mutates: false, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "backup.setDatabase", summary: "Save the database a site's backups include when its config names none or only a DATABASE_URL (engine mysql|postgres + database; a running server must have it), none: true for files only, or clear the choice (all omitted or null); returns backup.database", mutates: true, entitlement: Entitlement::Free, params: &["name", "engine?", "database?", "none:boolean?"] },
    OpDef { name: "backup.openFolder", summary: "Open a site's backups folder (made when missing) in the OS file manager: {opened}", mutates: true, entitlement: Entitlement::Free, params: &["name"] },
    OpDef { name: "ca.info", summary: "Local CA certificate path and PEM", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "daemon.stop", summary: "Stop every service and end the daemon", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "license.status", summary: "Always {tier: free} (kept for older clients)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    // --- Environment Path, runtime tools, Node package managers, Composer-global tools, config export/import
    OpDef { name: "env.info", summary: "Tools → Environment Path: the folders EnvKit can put on PATH ({id, label, path, service}, in PATH order), the ticked ids (general.path_env_selected, [] by default), their paths and the scope (user | machine)", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "env.sync", summary: "Write the ticked folders as EnvKit's PATH entries (Windows user/machine Path; macOS/Linux a managed block in .zprofile, .zshrc, .profile and fish's conf.d), dropping only EnvKit's last batch, stale EnvKit folders and competing stacks; never fails: {ok, enabled, paths, message}", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "env.addToPath", summary: "Tick tools in Environment Path and write PATH before saving the tick; only folders that exist inside the data folder (Node's may be nvm's); never unticks. {onPath}: the requested ids now on PATH", mutates: true, entitlement: Entitlement::Free, params: &["ids:array"] },
    OpDef { name: "env.machinePath", summary: "Windows: the classic EnvKit's own folders still in the SYSTEM Path (services\\…, tools\\…, bin, python under an EnvKit data folder, or an EnvKit install folder), which Windows reads before the user Path. {supported, entries: [{entry, path, exists}]}; read-only", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "env.cleanMachinePath", summary: "Remove exactly the given system Path entries (each one listed by env.machinePath, as written) through the elevated helper: one administrator prompt; the helper re-checks each as EnvKit's and refuses the lot if one is not. {removed, supported, entries}", mutates: true, entitlement: Entitlement::Free, params: &["entries:array"] },
    OpDef { name: "env.restart", summary: "PATH sync, the WM_SETTINGCHANGE broadcast and (Windows, openTerminal) a new terminal with the new PATH: the sync result plus {broadcast, openedNewTerminal}", mutates: true, entitlement: Entitlement::Free, params: &["openTerminal:boolean?"] },
    OpDef { name: "runtimeTool.info", summary: "Go / Bun / Deno / Rust as ServiceDetail shows them: installed, binary, installDir, version, pathCandidateId, onPath (missing: xcode-clt for Rust on a Mac without the Command Line Tools)", mutates: false, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "runtimeTool.probe", summary: "The first line of `<binary> version|--version` (Rust adds cargo's); `not installed` without a binary", mutates: false, entitlement: Entitlement::Free, params: &["id"] },
    OpDef { name: "runtimeTool.setOnPath", summary: "Tick or untick a runtime's bin folder in Environment Path and resync PATH; returns runtimeTool.info", mutates: true, entitlement: Entitlement::Free, params: &["id", "onPath:boolean"] },
    OpDef { name: "node.pmStatus", summary: "npm / pnpm / yarn / bun for the active Node: {nodeDir, nodeVersion, globalPrefix, corepack, tools, pmPath: {dir, onPath, addable} | null}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "node.pmAddToPath", summary: "Tick Node.js in Environment Path (where the global pnpm/yarn are), writing PATH before the tick is saved; returns node.pmStatus", mutates: true, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "node.pmInstall", summary: "Install or update pnpm or yarn globally with the active Node's npm (`install --global <pm>@latest`, again with --force over a leftover shim); each npm line goes out live as a progress event with opId: {output, progress}", mutates: true, entitlement: Entitlement::Free, params: &["pm", "opId?"] },
    OpDef { name: "composerGlobal.list", summary: "Composer-global CLIs (laravel, statamic, wp): installed (the launcher in COMPOSER_HOME/vendor/bin), version from installed.json, dir, exePath", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "composerGlobal.latest", summary: "Newest stable version of each on Packagist (cached 30 min unless force): [{id, latest, updateAvailable, error?}]; a failed lookup is that row's error", mutates: false, entitlement: Entitlement::Free, params: &["force:boolean?"] },
    OpDef { name: "composerGlobal.run", summary: "install | update | remove one Composer-global CLI (`composer global require … -W` / `remove`) with PHP and Composer first on PATH, checked afterwards, then a PATH sync; each Composer line goes out live as a progress event with opId", mutates: true, entitlement: Entitlement::Free, params: &["id", "action", "opId?"] },
    OpDef { name: "laravel.status", summary: "The Laravel installer (`laravel new`, the laravel/installer Composer global package): {installed, dir, exePath}", mutates: false, entitlement: Entitlement::Free, params: &[] },
    OpDef { name: "laravel.install", summary: "composer global require laravel/installer (as composerGlobal.run laravel install, Electron's own wording when PHP or Composer is missing), then a PATH sync: {installed, dir, exePath, progress}; each Composer line goes out live as a progress event with opId", mutates: true, entitlement: Entitlement::Free, params: &["opId?"] },
    OpDef { name: "portable.export", summary: "Write the shareable config (installed service versions, sites relative to the projects folder, cron jobs, safe settings; no secrets, no custom nginx directives) to path as JSON: {ok, path}; a path outside the home folder needs confirm (the user picked it)", mutates: true, entitlement: Entitlement::Free, params: &["path", "confirm:boolean?"] },
    OpDef { name: "portable.import", summary: "Replay a config file: install missing service versions, apply its settings, register sites whose folder exists (proxy sites recreated) with their settings, add its cron jobs, apply; goes on past failures. Each step goes out live as a progress event with opId: {installedServices, alreadyInstalled, addedSites, skippedSites, addedCron, errors, progress}", mutates: true, entitlement: Entitlement::Free, params: &["path", "opId?"] },
];

/// A Git-tab action git itself refused because of the user's repository or working tree (it ran
/// and exited 1 or 128; the message is its own output, in the user's language). Not FAILED, so
/// `error_report::op_failed` leaves it out of error telemetry; the window shows the message as
/// for any other failure.
pub const GIT_REFUSED: &str = "GIT_REFUSED";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpError {
    pub code: String,
    pub message: String,
    /// A service that limits EnvKit's requests: ask again in this many seconds (the window counts down).
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "retryInS")]
    pub retry_in_s: Option<u64>,
    /// EnvKit's error telemetry has it (`error_report::op_failed`): the window may say so.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reported: bool,
}

impl OpError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into(), retry_in_s: None, reported: false }
    }
}

impl std::fmt::Display for OpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

pub fn find(name: &str) -> Option<&'static OpDef> {
    all().find(|o| o.name == name)
}

/// Every op: the registry above, then the Electron-named MCP tools (mcp_tools.rs).
pub fn all() -> impl Iterator<Item = &'static OpDef> {
    OPS.iter().chain(crate::api::mcp_tools::TOOLS).chain(crate::ai::aiops::OPS).chain(crate::api::mcp_setup::OPS).chain(crate::api::app_ops::OPS).chain(crate::app::analytics::OPS).chain(crate::extensions::ops()).chain(crate::sites::site_detail::OPS).chain(crate::sites::site_icon::OPS).chain(crate::ai::ai_answer::OPS).chain(crate::sharing::share_local::OPS).chain(crate::remote::ssh::OPS).chain(crate::remote::vfs::ops::OPS).chain(crate::app::vault::OPS).chain(crate::sites::git_profiles::OPS)
}

/// Removes data or trust: MCP clients are told to confirm it.
pub fn is_destructive(name: &str) -> bool {
    DESTRUCTIVE.contains(&name) || crate::api::mcp_tools::DESTRUCTIVE.contains(&name)
}

/// An object parameter; a missing or null one reads as `{}` (an empty patch).
fn obj_param(params: &Value, key: &str) -> serde_json::Map<String, Value> {
    params.get(key).and_then(Value::as_object).cloned().unwrap_or_default()
}

fn port_param(params: &Value) -> Result<u16, OpError> {
    let port = params.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
    port.ok_or_else(|| OpError::new("BAD_PARAMS", "missing parameter \"port\" (1-65535)".to_string()))
}

fn str_param<'a>(params: &'a Value, key: &str) -> Result<&'a str, OpError> {
    params
        .get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| OpError::new("BAD_PARAMS", format!("missing string parameter {key:?}")))
}

/// `instance` of a database op: the version of an extra MySQL/MariaDB server. One that is no text
/// is refused: read as absent, it would send a drop to the main server.
fn instance(params: &Value) -> Result<Option<&str>, OpError> {
    match params.get("instance") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(v)) => Ok(Some(v)),
        Some(_) => Err(OpError::new("BAD_PARAMS", "instance must be a version as text, like \"5.7.44\"")),
    }
}

/// What `sites.setLanPort` changes: the ports, and whether the site has the IP address; None for a
/// part that stays as it is.
type LanChange = (Option<Vec<i64>>, Option<bool>);

/// Its own function: `dispatch` is one future, and what it keeps on the stack every operation pays for.
fn lan_change(params: &Value) -> Result<LanChange, OpError> {
    let failed = |m: String| OpError::new("FAILED", m);
    let invalid = || failed("Enter a port between 1 and 65535.".to_string());
    let port = |v: &Value| v.as_i64().or_else(|| v.as_str()?.trim().parse().ok()).ok_or_else(invalid);
    let ip = match params.get("ip") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_bool().ok_or_else(|| failed("ip must be true or false".to_string()))?),
    };
    let ports = match (params.get("ports"), params.get("port")) {
        (Some(Value::Array(list)), _) => Some(list.iter().map(port).collect::<Result<Vec<_>, _>>()?),
        (Some(v), _) if !v.is_null() => return Err(invalid()),
        (_, Some(v)) if !v.is_null() => Some(vec![port(v)?]),
        (_, None) if ip.is_some() => None,
        _ => Some(vec![]),
    };
    Ok((ports, ip))
}

/// db.schemaOpen: the structure as db.schema reads it, registered with the local ER diagram server
/// (erd_server.rs) under a one-time token; the window opens the returned URL through its usual
/// link opener (ENVKIT_URL_OPENER in tests).
async fn erd_schema_open(engine: &Arc<Engine>, params: &Value) -> Result<Value, OpError> {
    let failed = |m: String| OpError::new("FAILED", m);
    let asked = str_param(params, "engine")?;
    let database = str_param(params, "database")?;
    let on = instance(params)?;
    let e = if asked == "mysql" { "mariadb" } else { asked };
    let schema = Box::pin(engine.db_files("schema", e, database, Value::Null, on)).await.map_err(failed)?;
    let dialect = schema["dialect"].as_str().unwrap_or("mysql").to_string();
    let theme = match params.get("theme").and_then(Value::as_str) {
        Some("light") => "light",
        _ => "dark",
    };
    let data = serde_json::json!({
        "sql": schema["sql"],
        "dialect": dialect,
        // The in-app dialog's names (erd-share.ts erdKey / erdDocName), so the browser's
        // "My diagrams" keeps one entry per database the same way. The engine as normalized
        // (mysql = mariadb): the window and the CLI land on the same entry.
        "key": match on.filter(|v| !v.is_empty()) {
            Some(v) => format!("{e}@{v}:{database}"),
            None => format!("{e}:{database}"),
        },
        "name": format!("{database} ({})", if dialect == "mysql" { "MySQL" } else { "PostgreSQL" }),
        "theme": theme,
    });
    let url = crate::databases::erd_server::open(data).await.map_err(failed)?;
    Ok(serde_json::json!({ "url": url }))
}

fn num_param(params: &Value, key: &str, default: usize) -> usize {
    params.get(key).and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok()))).map(|n| n as usize).unwrap_or(default)
}

/// Every op from every client (window, CLI, MCP): runs it, then records the engine's feature
/// event for it, if it has one (telemetry::track_op; a no-op while sending is off).
pub async fn dispatch(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    dispatch_from(engine, name, params, false).await
}

/// [`dispatch`] for a call an AI client made (envkit-mcp's connection or the HTTP endpoint). Only
/// these count as `mcp.call`: the window runs some of the same ops itself (`db_connections`).
/// Refused while AI access is off.
pub async fn dispatch_mcp(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    crate::api::mcp_setup::refuse_if_off(engine)?;
    let _turn = crate::sharing::share_assistant::guard(engine, name, &params).await?;
    dispatch_from(engine, name, params, true).await
}

async fn dispatch_from(engine: &Arc<Engine>, name: &str, params: Value, mcp: bool) -> Result<Value, OpError> {
    let tracked = crate::app::telemetry::telemetry_enabled().then(|| params.clone());
    let ini_op = touches_php_ini(name, &params);
    let res = Box::pin(dispatch_op(engine, name, params)).await;
    // `<data>/bin`'s `php` / `php84` / … launchers follow the installed PHPs, the default and the
    // sites' own versions after any op that may have changed one (a no-op when they match).
    // Before the PATH sync below: a launcher folder created just now joins the PATH there.
    // Not after daemon.stop: the daemon is shutting down, and waiting on a blocking task here
    // let it exit before the answer went out ("envkitd closed the connection", macOS e2e).
    if name != "daemon.stop" && find(name).is_some_and(|d| d.mutates) {
        engine.refresh_php_shims_async().await;
    }
    // A runtime's binary changed during the op (install, update, version switch, uninstall,
    // envkit.json or stack import): a ticked `<id>:bin` is written to the PATH again. Also after
    // a failed op, which may have changed one before failing.
    if engine.runtime_path_stale.swap(false, std::sync::atomic::Ordering::SeqCst) {
        let _ = engine.env_sync().await;
    }
    // An op that changed a php.ini: the php.ini in each PHP's install folder follows it (#221).
    if ini_op && res.is_ok() {
        engine.sync_php_install_copies();
    }
    // A failed op is otherwise only a toast in the window, gone in seconds: keep it in the
    // daemon's log (never in telemetry) so a report can say what failed.
    // (Not the SSH section's or the AI SSH tools': their messages can name the user's servers.)
    if let Err(e) = res.as_ref().err().filter(|_| !crate::remote::ssh::private_op(name)).map_or(Ok(()), Err) {
        tracing::warn!(op = name, code = %e.code, "op failed: {}", e.message.replace('\n', " | "));
    }
    if let Some(params) = tracked.filter(|_| !crate::remote::ssh::private_op(name)) {
        crate::app::telemetry::track_op(name, &params, &res, mcp);
    }
    res
}

/// Ops that write a PHP version's php.ini (or add, remove or re-root a PHP version) without
/// going through apply, which syncs the install-folder copy itself (#221).
fn touches_php_ini(name: &str, params: &Value) -> bool {
    let php = params.get("id").and_then(Value::as_str) == Some("php");
    (name.starts_with("php.") && find(name).is_some_and(|d| d.mutates))
        || matches!(name, "xdebug.install" | "services.updatePhpPatch" | "services.movePhpSites" | "sites.setPhp" | "sites.createLaravel" | "sites.laravelPrepare")
        || (php && matches!(name, "services.install" | "services.update" | "services.setActive" | "services.uninstall"))
}

/// After a Laravel (Rust) create/prepare: the Laravel CLI (and EnvKit's MSVC Rust) ticked on the
/// Environment Path, so a terminal finds `laravel`. Best effort: a PATH that can't be written
/// never fails the flow.
async fn laravel_rust_on_path(engine: &Arc<Engine>) {
    // Windows: the `laravel` wrapper that runs app commands through cargo (CLI 0.3.0's bug).
    let wrapper = engine.laravel_rust_write_shim().await.is_some();
    // The CLI, EnvKit's Rust and its build tools, so `cargo` and `laravel` work in a terminal.
    match engine.env_add_to_path(&["laravel-rust:cli".to_string(), "rust:bin".to_string(), "mingw:bin".to_string()]).await {
        // Windows: the CLI's entry is the wrapper's folder now; a selection that was already ticked
        // isn't rewritten by env_add_to_path, so PATH is synced again (idempotent).
        Ok(_) if wrapper => {
            engine.env_sync().await;
        }
        Ok(_) => {}
        Err(e) => tracing::warn!("Laravel CLI on PATH: {e}"),
    }
}

/// After a Laravel (Go) create/prepare: the Laravel CLI and EnvKit's Go ticked on the Environment
/// Path, so a terminal finds `laravel` and `go`. Best effort.
async fn laravel_go_on_path(engine: &Arc<Engine>) {
    if let Err(e) = engine.env_add_to_path(&["laravel-rust:cli".to_string(), "go:bin".to_string()]).await {
        tracing::warn!("Laravel CLI on PATH: {e}");
    }
}

async fn dispatch_op(engine: &Arc<Engine>, name: &str, params: Value) -> Result<Value, OpError> {
    find(name).ok_or_else(|| OpError::new("UNKNOWN_OP", format!("no operation {name:?}")))?;
    let failed = |m: String| OpError::new("FAILED", m);
    // Project creations: another project root to create in, and the id a cancel refers to.
    let (op_id, target) = (params.get("opId").and_then(Value::as_str).map(str::to_string), params.get("targetDir").and_then(Value::as_str).map(str::to_string));
    let (op_id, target) = (op_id.as_deref(), target.as_deref());
    match name {
        "ops.list" => Ok(json!(all().collect::<Vec<_>>())),
        "version" => Ok(json!({ "version": crate::VERSION, "build": crate::build_id(), "platform": std::env::consts::OS, "arch": std::env::consts::ARCH, "onDemand": engine.on_demand() })),
        "status" => Ok(engine.status()),
        "services.list" => Ok(engine.status()["services"].clone()),
        "services.start" => {
            let id = str_param(&params, "id")?;
            if id == crate::services::ftp::UNIT {
                return engine.ftp_start().await.map_err(failed);
            }
            // No default PHP (none could start on this PC): say that, not "no binary".
            // With only one version installed, it is made the default first.
            if id == "php" {
                engine.php_default_for_start().await.map_err(failed)?;
            }
            if let Some(why) = engine.not_installed_service(id) {
                return Err(failed(why));
            }
            if let Some(why) = engine.inactive_web_server(id) {
                return Err(failed(why));
            }
            engine.start_service_healing(id, false).await.map(|s| json!(s)).map_err(failed)
        }
        "services.stop" => {
            let id = str_param(&params, "id")?;
            if id == crate::services::ftp::UNIT {
                return Ok(engine.ftp_stop().await);
            }
            if let Some(why) = engine.not_installed_service(id) {
                return Err(failed(why));
            }
            engine.supervisor.stop(id).await.map(|s| json!(s)).map_err(failed)
        }
        "services.diagnose" => engine.diagnose_service(str_param(&params, "id")?).map_err(failed),
        "services.repair" => engine.repair_service(str_param(&params, "id")?, params.get("killConflicting").and_then(Value::as_bool).unwrap_or(false)).await.map_err(failed),
        "php.setDefault" => engine.set_default_php(str_param(&params, "version")?).await.map_err(failed),
        "services.setActive" => engine.set_active_version(str_param(&params, "id")?, str_param(&params, "version")?).await.map_err(failed),
        "services.uninstall" => engine
            .uninstall_service_with(str_param(&params, "id")?, params.get("version").and_then(Value::as_str), params.get("deleteData").and_then(Value::as_bool).unwrap_or(false))
            .await
            .map_err(failed),
        "services.uninstallPlan" => engine.uninstall_plan(str_param(&params, "id")?, params.get("version").and_then(Value::as_str)).map_err(failed),
        "services.restart" => {
            let id = str_param(&params, "id")?;
            if id == crate::services::ftp::UNIT {
                return engine.ftp_restart().await.map_err(failed);
            }
            if let Some(why) = engine.not_installed_service(id) {
                return Err(failed(why));
            }
            if let Some(why) = engine.inactive_web_server(id) {
                return Err(failed(why));
            }
            engine.start_service_healing(id, true).await.map(|s| json!(s)).map_err(failed)
        }
        "services.startAll" => Box::pin(engine.start_all()).await.map(|r| json!(r)).map_err(failed),
        "launch.autostart" => Ok(Box::pin(engine.launch_autostart()).await),
        "launch.recover" => Ok(Box::pin(engine.recover_after_death()).await),
        "handover.snapshot" => engine.snapshot_for_handover().map_err(failed),
        "handover.restore" => Ok(Box::pin(engine.restore_after_handover()).await),
        "services.stopAll" => Box::pin(engine.stop_all_asked()).await.map_err(failed),
        "sites.list" => Ok(engine.status()["sites"].clone()),
        "sites.add" => {
            let name = str_param(&params, "name")?;
            let root = str_param(&params, "root")?;
            let doc_root = params.get("docRoot").and_then(Value::as_str).unwrap_or("");
            let mut site = engine.add_site(name, root, doc_root).await.map_err(failed)?;
            // An existing Laravel app runs on the PHP its composer.json asks for, unless its
            // .php-version already said which.
            let added = site["name"].as_str().unwrap_or(name).to_string();
            if !engine.site_follows_php_file(&added) {
                if let Some(v) = engine.laravel_pick_site_php(name).await {
                    site["php"] = json!(v);
                }
            }
            Ok(site)
        }
        "sites.setServeMode" => Box::pin(engine.set_serve_mode(str_param(&params, "name")?, str_param(&params, "mode")?)).await.map_err(failed),
        "sites.setAllServeMode" => Box::pin(engine.set_all_serve_mode(str_param(&params, "mode")?)).await.map_err(failed),
        "sites.build" => Box::pin(engine.build_site(str_param(&params, "name")?)).await.map_err(failed),
        "sites.buildStatus" => Ok(engine.site_build_status(str_param(&params, "name")?)),
        "sites.clearCache" => Box::pin(engine.clear_site_cache(str_param(&params, "name")?)).await.map_err(failed),
        "sites.proxyRoutes" => engine.site_proxy_routes(str_param(&params, "name")?).map_err(failed),
        "sites.setLiveReload" => engine.set_site_live_reload(str_param(&params, "name")?, params.get("enabled").and_then(Value::as_bool), params.get("database").and_then(Value::as_bool), params.get("skipAdmin").and_then(Value::as_bool)).await.map_err(failed),
        "sites.setLogPaths" => engine.set_site_log_paths(str_param(&params, "name")?, params.get("paths").unwrap_or(&Value::Null)).map_err(failed),
        "sites.resolveLog" => engine.resolve_site_log(str_param(&params, "name")?).map_err(failed),
        "sites.setProxyRoutes" => Box::pin(engine.set_site_proxy_routes(str_param(&params, "name")?, params.get("routes").unwrap_or(&Value::Null))).await.map_err(failed),
        "sites.setCustomConfig" => {
            let enabled = params.get("enabled").and_then(Value::as_bool).ok_or_else(|| failed("enabled must be true or false".to_string()))?;
            Box::pin(engine.set_site_custom_config(str_param(&params, "name")?, enabled)).await.map_err(failed)
        }
        "sites.webConfig" => engine.site_web_config(str_param(&params, "name")?, params.get("open").and_then(Value::as_bool).unwrap_or(true)).map_err(failed),
        "sites.setLanPort" => {
            let (ports, ip) = lan_change(&params)?;
            Box::pin(engine.set_site_lan(str_param(&params, "name")?, ports, ip)).await.map_err(failed)
        }
        "lan.info" => Ok(engine.lan_info(params.get("site").and_then(Value::as_str))),
        "lan.exportCa" => engine.lan_export_ca(str_param(&params, "path")?).map_err(failed),
        "settings.general" => Ok(engine.general_settings()),
        "supporter.status" => Ok(engine.supporter_status()),
        "supporter.verify" => Box::pin(engine.supporter_verify(str_param(&params, "email")?)).await.map_err(failed),
        "supporter.icon" => Ok(json!({ "icon": engine.supporter_icon() })),
        "settings.save" => {
            let patch = params.get("patch").unwrap_or(&Value::Null);
            let out = Box::pin(engine.settings_save(patch)).await.map_err(failed)?;
            // saveAppSettings → apply() re-syncs PATH; here only when the PATH settings changed.
            if patch.get("general").is_some_and(crate::os::env_path::touches_path) {
                let _ = engine.env_sync().await;
            }
            Ok(out)
        }
        "sites.setRoot" => Box::pin(engine.set_site_root(str_param(&params, "name")?, str_param(&params, "root")?)).await.map_err(failed),
        "sites.clonePlan" => Box::pin(engine.site_clone_plan(str_param(&params, "name")?, params.get("newName").and_then(Value::as_str), params.get("dbName").and_then(Value::as_str), params.get("targetDir").and_then(Value::as_str))).await.map_err(failed),
        "sites.clone" => {
            let skip_uploads = params.get("skipUploads").and_then(Value::as_bool).unwrap_or(false);
            Box::pin(engine.clone_site(str_param(&params, "name")?, str_param(&params, "newName")?, params.get("dbName").and_then(Value::as_str), params.get("targetDir").and_then(Value::as_str), skip_uploads)).await.map_err(failed)
        }
        "sites.deletePlan" => engine.site_delete_plan(str_param(&params, "name")?).map_err(failed),
        "sites.delete" => {
            let b = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
            Box::pin(engine.delete_site(str_param(&params, "name")?, b("deleteFiles"), b("dropDatabases"), b("background"))).await.map_err(failed)
        }
        "sites.remove" => engine.remove_site(str_param(&params, "name")?).await.map(|_| json!({ "ok": true })).map_err(failed),
        "ca.info" => engine.ca_info().map_err(failed),
        "sites.create" => engine.create_site(str_param(&params, "name")?, params.get("starter").and_then(Value::as_str)).await.map_err(failed),
        "sites.createLaravel" => {
            let name = str_param(&params, "name")?;
            let kit = params.get("starterKit").and_then(Value::as_str);
            match params.get("database").and_then(Value::as_str).filter(|d| !d.trim().is_empty()) {
                Some(db) => {
                    let database = crate::sites::laravel_setup::Db::parse(db).map_err(failed)?;
                    let external = match params.get("externalDb").filter(|v| v.is_object()) {
                        Some(x) => Some(crate::engine::ExternalDb::from_params(x).map_err(failed)?),
                        None => None,
                    };
                    let o = crate::engine::NewLaravel { name, starter_kit: kit, database, php: params.get("php").and_then(Value::as_str), target_dir: target, external };
                    Box::pin(engine.with_create(op_id, engine.create_laravel_app(o))).await.map_err(failed)
                }
                None => Box::pin(engine.with_create(op_id, engine.create_laravel(name, kit, target))).await.map_err(failed),
            }
        }
        "sites.laravelCreatePlan" => Ok(engine.laravel_create_plan()),
        "sites.laravelPreparePlan" => Box::pin(engine.laravel_prepare_plan(str_param(&params, "name")?)).await.map_err(failed),
        "sites.laravelPrepare" => {
            let b = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
            Box::pin(engine.laravel_prepare(str_param(&params, "name")?, b("setEnv"), b("migrate"))).await.map_err(failed)
        }
        "sites.laravelRustCreatePlan" => Ok(engine.laravel_rust_create_plan().await),
        "buildTools.status" => {
            let data = engine.data.clone();
            tokio::task::spawn_blocking(move || crate::services::build_tools::status(&data)).await.map_err(|e| failed(e.to_string()))
        }
        "buildTools.install" => {
            Box::pin(engine.ensure_build_tools()).await.map_err(failed)?;
            laravel_rust_on_path(engine).await;
            let data = engine.data.clone();
            tokio::task::spawn_blocking(move || crate::services::build_tools::status(&data)).await.map_err(|e| failed(e.to_string()))
        }
        "sites.createLaravelRust" => {
            let name = str_param(&params, "name")?;
            let database = crate::sites::laravel_setup::Db::parse(params.get("database").and_then(Value::as_str).unwrap_or("pgsql")).map_err(failed)?;
            let o = crate::engine::NewLaravelRust { name, database, target_dir: target };
            let r = Box::pin(engine.with_create(op_id, engine.create_laravel_rust_app(o))).await.map_err(failed)?;
            laravel_rust_on_path(engine).await;
            Ok(r)
        }
        "sites.laravelRustPreparePlan" => Box::pin(engine.laravel_rust_prepare_plan(str_param(&params, "name")?)).await.map_err(failed),
        "sites.laravelRustPrepare" => {
            let b = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
            let r = Box::pin(engine.laravel_rust_prepare(str_param(&params, "name")?, b("setEnv"), b("migrate"))).await.map_err(failed)?;
            laravel_rust_on_path(engine).await;
            Ok(r)
        }
        "sites.laravelRustRun" => Box::pin(engine.laravel_rust_run(str_param(&params, "name")?, str_param(&params, "action")?)).await.map_err(failed),
        "sites.laravelGoCreatePlan" => Ok(engine.laravel_go_create_plan().await),
        "sites.createLaravelGo" => {
            let name = str_param(&params, "name")?;
            let database = crate::sites::laravel_setup::Db::parse(params.get("database").and_then(Value::as_str).unwrap_or("pgsql")).map_err(failed)?;
            let o = crate::engine::NewLaravelGo { name, database, target_dir: target };
            let r = Box::pin(engine.with_create(op_id, engine.create_laravel_go_app(o))).await.map_err(failed)?;
            laravel_go_on_path(engine).await;
            Ok(r)
        }
        "sites.laravelGoPreparePlan" => Box::pin(engine.laravel_go_prepare_plan(str_param(&params, "name")?)).await.map_err(failed),
        "sites.laravelGoPrepare" => {
            let b = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
            let r = Box::pin(engine.laravel_go_prepare(str_param(&params, "name")?, b("setEnv"), b("migrate"))).await.map_err(failed)?;
            laravel_go_on_path(engine).await;
            Ok(r)
        }
        "sites.laravelGoRun" => Box::pin(engine.laravel_go_run(str_param(&params, "name")?, str_param(&params, "action")?)).await.map_err(failed),
        "node.siteInfo" => engine.node_site_info(str_param(&params, "name")?).map_err(failed),
        "node.setSiteVersion" => engine.set_site_node_version(str_param(&params, "name")?, params.get("version").and_then(Value::as_str)).await.map_err(failed),
        "sites.createNode" => {
            let (name, framework) = (str_param(&params, "name")?, str_param(&params, "framework")?);
            Box::pin(engine.with_create(op_id, engine.create_node(name, framework, target))).await.map_err(failed)
        }
        "sites.createCodeIgniter" => {
            let name = str_param(&params, "name")?;
            Box::pin(engine.with_create(op_id, engine.create_codeigniter(name, target))).await.map_err(failed)
        }
        "sites.prepareCodeIgniter" => engine.prepare_codeigniter(str_param(&params, "name")?).await.map_err(failed),
        "sites.createBedrock" => {
            let name = str_param(&params, "name")?;
            Box::pin(engine.with_create(op_id, engine.create_bedrock(name, target))).await.map_err(failed)
        }
        "sites.createHyde" => {
            let name = str_param(&params, "name")?;
            Box::pin(engine.with_create(op_id, engine.create_hyde(name, target))).await.map_err(failed)
        }
        "sites.check" => engine.site_check(str_param(&params, "name")?).await.map_err(failed),
        "sites.addStartPage" => engine.add_start_page(str_param(&params, "name")?).map_err(failed),
        "services.downloadSizes" => {
            let items: Vec<(String, Option<String>)> = params
                .get("items")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .take(16)
                .filter_map(|i| Some((i["id"].as_str()?.to_string(), i["version"].as_str().map(str::to_string))))
                .collect();
            let asked = items.into_iter().map(|(id, version)| {
                tokio::task::spawn_blocking(move || {
                    let size = crate::services::installer::find_requested(&id, version.as_deref()).and_then(|a| crate::services::installer::download_size(&a));
                    (id, json!(size))
                })
            });
            let sizes: Vec<_> = asked.collect();
            let mut out = serde_json::Map::new();
            for s in sizes {
                let (id, size) = s.await.map_err(|e| failed(e.to_string()))?;
                out.insert(id, size);
            }
            Ok(Value::Object(out))
        }
        "sites.prepareNode" => Box::pin(engine.node_prepare(str_param(&params, "name")?)).await.map_err(failed),
        "sites.prepareHyde" => Box::pin(engine.hyde_prepare(str_param(&params, "name")?)).await.map_err(failed),
        "sites.createFlarum" | "sites.createPhpbb" => {
            let flarum = name == "sites.createFlarum";
            let name = str_param(&params, "name")?;
            let admin = crate::sites::forums::admin_from(params.get("admin"), name.trim()).map_err(|e| OpError::new("BAD_PARAMS", e))?;
            if flarum {
                Box::pin(engine.with_create(op_id, engine.create_flarum(name, admin, target))).await.map_err(failed)
            } else {
                Box::pin(engine.with_create(op_id, engine.create_phpbb(name, admin, target))).await.map_err(failed)
            }
        }
        "sites.cancelCreate" => Ok(json!(engine.cancel_create(str_param(&params, "opId")?))),
        "git.status" => Ok(engine.git_tool_status()),
        "git.install" => engine.git_tool_install().await.map_err(failed),
        "sites.gitOverview" => Ok(engine.site_git_overview(str_param(&params, "name")?).await),
        // git's own refusal (the user's working tree) is GIT_REFUSED: shown as-is, never reported.
        "sites.gitRun" => Box::pin(engine.site_git_action(str_param(&params, "name")?, str_param(&params, "action")?, params.get("payload").cloned().unwrap_or(json!({})))).await.map_err(|e| OpError::new(if e.git_refused { GIT_REFUSED } else { "FAILED" }, e.message)),
        "sites.gitDiff" => Ok(json!(engine.site_git_diff(str_param(&params, "name")?, str_param(&params, "file")?, params.get("staged").and_then(Value::as_bool).unwrap_or(false)).await.map_err(failed)?)),
        "sites.gitStatus" => engine.site_git_status(str_param(&params, "name")?).map_err(failed),
        "sites.scripts" => engine.site_scripts(str_param(&params, "name")?).map_err(failed),
        "sites.startScriptRun" => engine.start_script_run(str_param(&params, "name")?, str_param(&params, "script")?).map_err(failed),
        "sites.stopScriptRun" => Ok(json!(engine.stop_script_run(str_param(&params, "name")?, str_param(&params, "script")?))),
        "sites.scriptRuns" => Ok(json!(engine.script_runs(str_param(&params, "name")?))),
        "sites.scriptRunOutput" => Ok(engine.script_run_output(str_param(&params, "name")?, str_param(&params, "script")?)),
        "sites.clearScriptRun" => {
            engine.clear_script_run(str_param(&params, "name")?, str_param(&params, "script")?);
            Ok(Value::Null)
        }
        "sites.prepareBedrock" => engine.prepare_bedrock(str_param(&params, "name")?).await.map_err(failed),
        "composer.status" => Ok(engine.composer_status()),
        "composer.install" => engine.composer_install().await.map_err(failed),
        "sites.createWordPress" => {
            let name = str_param(&params, "name")?;
            let version = crate::sites::wordpress::version_param(params.get("version")).map_err(|e| OpError::new("BAD_PARAMS", e))?;
            let admin = params.get("admin").and_then(|a| crate::sites::wordpress::admin_from(a, name.trim()));
            Box::pin(engine.with_create(op_id, engine.create_wordpress(name, params.get("dbName").and_then(Value::as_str), admin, target, version, params.get("tablePrefix").and_then(Value::as_str)))).await.map_err(failed)
        }
        "wordpress.versions" => Ok(tokio::task::spawn_blocking(|| crate::sites::wordpress::versions(&crate::sites::wordpress::http_text)).await.unwrap_or_else(|e| json!({ "pinned": crate::sites::wordpress::VERSION, "latest": Value::Null, "versions": [], "error": e.to_string() }))),
        "hosts.status" => Ok(engine.hosts_status()),
        "hosts.sync" => Ok(engine.hosts_sync().await),
        #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
        "ca.status" => engine.ca_status().await.map_err(failed),
        #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
        "ca.trust" => engine.ca_trust(true).await.map_err(failed),
        #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
        "ca.untrust" => engine.ca_trust(false).await.map_err(failed),
        #[cfg(target_os = "linux")]
        "ports.enableLow" => engine.enable_low_ports().await.map_err(failed),
        "mysql.settings" => engine.mysql_settings(params.get("version").and_then(Value::as_str)).map_err(failed),
        "mysql.saveSettings" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().unwrap_or_default();
            engine.save_mysql_settings(&patch, params.get("version").and_then(Value::as_str)).await.map_err(failed)
        }
        "adminUi.status" => Ok(engine.admin_ui_status()),
        "adminUi.setPgAdmin" => Box::pin(engine.set_pgadmin(params.get("enabled").and_then(Value::as_bool).unwrap_or(false))).await.map_err(failed),
        "adminUi.setMongoExpress" => Box::pin(engine.set_mongo_express(params.get("enabled").and_then(Value::as_bool).unwrap_or(false))).await.map_err(failed),
        "adminUi.setPhpMyAdmin" => {
            let on = params.get("enabled").and_then(Value::as_bool).ok_or_else(|| OpError::new("BAD_PARAMS", "missing boolean parameter \"enabled\""))?;
            engine.set_phpmyadmin(on).await.map_err(failed)
        }
        "phpmyadmin.settings" => engine.phpmyadmin_settings(params.get("version").and_then(Value::as_str)).map_err(failed),
        "phpmyadmin.saveSettings" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().unwrap_or_default();
            engine.save_phpmyadmin_settings(&patch, params.get("version").and_then(Value::as_str)).await.map_err(failed)
        }
        "sites.setReverb" => {
            let patch = params.get("patch").cloned().filter(Value::is_object).ok_or_else(|| OpError::new("BAD_PARAMS", "missing object parameter \"patch\""))?;
            Box::pin(engine.set_site_reverb(str_param(&params, "name")?, &patch)).await.map_err(failed)
        }
        "sites.reverbStatus" => Ok(engine.reverb_status(str_param(&params, "name")?)),
        "sites.restartReverb" => Box::pin(engine.restart_site_reverb(str_param(&params, "name")?)).await.map_err(failed),
        "sites.applyReverbEnv" => engine.apply_site_reverb_env(str_param(&params, "name")?).map_err(failed),
        "sites.installReverb" => Box::pin(engine.install_site_reverb(str_param(&params, "name")?)).await.map_err(failed),
        "sites.boostGuidelineStatus" => engine.boost_guideline_status(str_param(&params, "name")?).map_err(failed),
        "sites.addBoostGuideline" => Box::pin(engine.add_boost_guideline(str_param(&params, "name")?, params.get("overwrite") == Some(&Value::Bool(true)))).await.map_err(failed),
        "node.nvmStatus" => Ok(crate::services::nvm::status()),
        "node.nvmAvailable" => crate::services::nvm::available().await.map_err(failed),
        "node.nvmInstall" => {
            let version = str_param(&params, "version")?;
            let mut lines: Vec<String> = vec![];
            let output = if params.get("progress") == Some(&Value::Bool(true)) {
                let sink = crate::base::progress::current();
                let mut push = |l: String| {
                    if let Some(s) = &sink {
                        s.send(&l, None);
                    }
                    lines.push(l);
                };
                crate::services::nvm::install(version, Some(&mut push)).await
            } else {
                crate::services::nvm::install(version, None).await
            }
            .map_err(failed)?;
            // Make the new Node usable: activate it when nothing is active yet (best-effort).
            if crate::services::nvm::status()["current"].is_null() {
                let _ = crate::services::nvm::use_version(version).await;
            }
            // Then onto the persisted PATH for every terminal (best-effort, as Electron).
            let _ = engine.env_sync().await;
            Ok(json!({ "output": output, "progress": lines }))
        }
        "node.nvmUse" | "node.nvmUninstall" => {
            let version = str_param(&params, "version")?;
            let out = if name == "node.nvmUse" {
                crate::services::nvm::use_version(version).await
            } else {
                // Asked only when nvm left the folder: the processes still running from it.
                let platform = engine.platform.clone();
                crate::services::nvm::uninstall(version, |dir| async move {
                    tokio::task::spawn_blocking(move || {
                        // Process images are real paths without Windows' `\\?\` prefix.
                        let real = std::fs::canonicalize(&dir).unwrap_or(dir);
                        let real = real.to_string_lossy();
                        let real = std::path::PathBuf::from(real.strip_prefix(r"\\?\").unwrap_or(&real));
                        crate::services::kill_competing::list_processes(platform.as_ref())
                            .into_iter()
                            .filter(|p| crate::services::supervisor::path_under(std::path::Path::new(&p.path), &real))
                            .map(|p| (p.pid, p.path))
                            .collect()
                    })
                    .await
                    .unwrap_or_default()
                })
                .await
            }
            .map_err(failed)?;
            let _ = engine.env_sync().await;
            Ok(json!({ "output": out }))
        }
        "node.nvmInstallSelf" => crate::services::nvm::install_self().await.map(|o| json!({ "output": o })).map_err(failed),
        "sites.createWorktree" => Box::pin(engine.create_site_worktree(str_param(&params, "name")?, str_param(&params, "branch")?, params.get("ownDatabase").and_then(Value::as_str), params.get("replaceDatabase").and_then(Value::as_bool).unwrap_or(false))).await.map_err(failed),
        "sites.cloneGit" => Box::pin(engine.clone_git_site(str_param(&params, "url")?, params.get("name").and_then(Value::as_str), params.get("targetDir").and_then(Value::as_str))).await.map_err(failed),
        // Off the async workers: on Windows opening a terminal waits up to a second per way it
        // tries, to see that the window really started (#230).
        "sites.terminal" => {
            let (e, name) = (engine.clone(), str_param(&params, "name")?.to_string());
            tokio::task::spawn_blocking(move || e.open_site_terminal(&name)).await.map_err(|e| failed(e.to_string()))?.map_err(failed)
        }
        "sites.devTerminal" => Box::pin(engine.open_dev_terminal(str_param(&params, "name")?)).await.map_err(failed),
        "sites.tinker" => {
            let (e, name) = (engine.clone(), str_param(&params, "name")?.to_string());
            tokio::task::spawn_blocking(move || e.open_site_tinker(&name)).await.map_err(|e| failed(e.to_string()))?.map_err(failed)
        }
        "sites.runScript" => {
            let (e, name) = (engine.clone(), str_param(&params, "name")?.to_string());
            let script = params.get("script").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
            tokio::task::spawn_blocking(move || e.run_site_script(&name, script.as_deref())).await.map_err(|e| failed(e.to_string()))?.map_err(failed)
        }
        "sites.setOctane" => {
            let patch = params.get("patch").cloned().unwrap_or_else(|| json!({}));
            Box::pin(engine.set_site_octane(str_param(&params, "name")?, &patch)).await.map_err(failed)
        }
        "sites.octaneStatus" => Ok(engine.octane_status(str_param(&params, "name")?)),
        "sites.restartOctane" => Box::pin(engine.restart_site_octane(str_param(&params, "name")?)).await.map_err(failed),
        "sites.stopOctane" => Box::pin(engine.stop_site_octane(str_param(&params, "name")?)).await.map_err(failed),
        "sites.installOctane" => Box::pin(engine.install_site_octane(str_param(&params, "name")?, params.get("server").and_then(Value::as_str))).await.map_err(failed),
        "services.setExtraWebServer" => {
            let enabled = params.get("enabled").and_then(Value::as_bool).ok_or_else(|| OpError::new("BAD_PARAMS", "missing boolean parameter \"enabled\""))?;
            Box::pin(engine.set_extra_web_server(str_param(&params, "server")?, enabled)).await.map_err(failed)
        }
        "services.setWebServer" => Box::pin(engine.set_web_server(str_param(&params, "server")?)).await.map_err(failed),
        "mysql.startVersion" => engine.start_mysql_version(str_param(&params, "version")?).await.map_err(failed),
        "mysql.stopVersion" => engine.stop_mysql_version(str_param(&params, "version")?).await.map_err(failed),
        "mysql.restart" => engine.restart_mysql(params.get("version").and_then(Value::as_str)).await.map_err(failed),
        "ports.get" => Ok(engine.ports_get()),
        "ports.set" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().ok_or_else(|| OpError::new("BAD_PARAMS", "missing object parameter \"patch\""))?;
            engine.ports_set(&patch).await.map_err(failed)
        }
        "sites.setDomain" => {
            let aliases: Vec<String> = params.get("aliases").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            let public = match params.get("allowPublic").and_then(Value::as_bool) {
                None => crate::engine::PublicHosts::Ask,
                Some(true) => crate::engine::PublicHosts::Confirm,
                Some(false) => crate::engine::PublicHosts::Off,
            };
            engine.set_site_domain(str_param(&params, "name")?, params.get("domain").and_then(Value::as_str), &aliases, public).await.map_err(|m| match m.strip_prefix(crate::engine::PUBLIC_DOMAIN_NEEDS_CONFIRM) {
                Some(rest) => OpError::new(crate::engine::PUBLIC_DOMAIN_NEEDS_CONFIRM, rest.trim_start_matches(':').trim().to_string()),
                None => failed(m),
            })
        }
        "sites.setPublicHosts" => {
            let on = params.get("enabled").and_then(Value::as_bool).ok_or_else(|| OpError::new("BAD_PARAMS", "missing boolean parameter \"enabled\""))?;
            engine.set_site_public_hosts(str_param(&params, "name")?, on).await.map_err(failed)
        }
        "sites.setQueueWorkers" => {
            let workers = params.get("workers").and_then(Value::as_array).cloned().unwrap_or_default();
            engine.set_queue_workers(str_param(&params, "name")?, &workers).await.map_err(failed)
        }
        "sites.setScheduler" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().unwrap_or_default();
            engine.set_scheduler(str_param(&params, "name")?, &patch).await.map_err(failed)
        }
        "sites.workersStatus" => Ok(engine.workers_status(str_param(&params, "name")?)),
        "sites.setProcesses" => {
            let processes = params.get("processes").and_then(Value::as_array).cloned().unwrap_or_default();
            engine.set_site_processes(str_param(&params, "name")?, &processes).await.map_err(failed)
        }
        "sites.commandEnv" => engine.site_command_env(str_param(&params, "name")?).map_err(failed),
        "sites.setCommandEnv" => {
            let env = params.get("env").ok_or_else(|| OpError::new("BAD_PARAMS", "missing parameter \"env\""))?;
            Box::pin(engine.set_site_command_env(str_param(&params, "name")?, env)).await.map_err(failed)
        }
        "sites.startProcess" => engine.start_site_process(str_param(&params, "name")?, str_param(&params, "processId")?).await.map_err(failed),
        "sites.stopProcess" => engine.stop_site_process(str_param(&params, "name")?, str_param(&params, "processId")?).await.map_err(failed),
        "sites.restartProcess" => engine.restart_site_process(str_param(&params, "name")?, str_param(&params, "processId")?).await.map_err(failed),
        "sites.restartQueueWorker" => engine.restart_queue_worker(str_param(&params, "name")?, str_param(&params, "workerId")?).await.map(|_| Value::Null).map_err(failed),
        "sites.restartScheduler" => engine.restart_scheduler(str_param(&params, "name")?).await.map(|_| Value::Null).map_err(failed),
        "sites.setFramework" => engine.set_site_framework(str_param(&params, "name")?, params.get("framework").and_then(Value::as_str)).await.map_err(failed),
        "sites.artisan" => {
            let args = params.get("args").and_then(Value::as_array).map(|a| a.iter().map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).collect()).unwrap_or_default();
            engine.site_artisan(str_param(&params, "name")?, args).await.map(Value::from).map_err(failed)
        }
        "sites.tinkerEval" => engine.site_tinker_eval(str_param(&params, "name")?, params.get("code").and_then(Value::as_str).unwrap_or("")).await.map(Value::from).map_err(failed),
        "services.killCompeting" => Ok(engine.kill_competing().await),
        "sites.setSsl" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().unwrap_or_default();
            engine.set_site_ssl(str_param(&params, "name")?, &patch).await.map_err(failed)
        }
        "sites.issueLetsEncrypt" => {
            let opts = params.get("opts").and_then(Value::as_object).cloned().unwrap_or_default();
            Box::pin(engine.issue_letsencrypt(str_param(&params, "name")?, &opts)).await.map_err(failed)
        }
        "sites.renewLetsEncrypt" => Ok(Box::pin(engine.renew_letsencrypt(false)).await),
        "sites.sslStatus" => engine.site_ssl_status(str_param(&params, "name")?).map_err(failed),
        "sites.setRewrite" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().unwrap_or_default();
            let extra = match patch.get("nginx_extra") {
                None => None,
                Some(Value::Null) => Some(""),
                Some(v) => Some(v.as_str().ok_or_else(|| failed("nginx_extra must be a string".to_string()))?),
            };
            let force = match patch.get("force_https") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(v) => Some(Some(v.as_bool().ok_or_else(|| failed("force_https must be true, false or null".to_string()))?)),
            };
            let rewrite = match patch.get("rewrite") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(v) => Some(Some(v.as_str().filter(|t| !t.is_empty()).ok_or_else(|| failed("rewrite must be a template name or null".to_string()))?)),
            };
            engine.set_site_rewrite(str_param(&params, "name")?, extra, force, rewrite).await.map_err(failed)
        }
        "apply" => engine.apply_all().await.map_err(failed),
        "reloadAll" => engine.reload_all().await.map_err(failed),
        "settings.paths" => Ok(engine.app_paths()),
        "settings.setProjectsDir" => engine.set_projects_dir(params.get("dir").and_then(Value::as_str)).map(|_| engine.app_paths()).map_err(failed),
        "settings.listProjectRoots" => {
            let (primary, extra) = engine.project_roots();
            Ok(json!({ "primary": primary, "extra": extra }))
        }
        "settings.addProjectRoot" => engine.add_project_root(str_param(&params, "dir")?).map(|_| Value::Null).map_err(failed),
        "settings.removeProjectRoot" => engine.remove_project_root(str_param(&params, "dir")?).map(|_| Value::Null).map_err(failed),
        "general.setTld" => engine.set_tld(params.get("tld").and_then(Value::as_str).unwrap_or("")).await.map_err(failed),
        // Electron's park(): kept as an API, always refused the same way.
        "park" => Err(failed("Park folder is no longer used. Add projects from Sites → New Laravel or Link existing.".to_string())),
        "php.cgiWorkers" => Ok(engine.php_cgi_workers(params.get("version").and_then(Value::as_str))),
        "php.setCgiWorkers" => {
            let workers = params.get("workers").filter(|v| !v.is_null());
            engine.set_php_cgi_workers(params.get("version").and_then(Value::as_str).unwrap_or(""), workers).await.map_err(failed)
        }
        "config.open" => engine.open_config(str_param(&params, "kind")?, params.get("version").and_then(Value::as_str)).map_err(failed),
        "redis.settings" => Ok(engine.redis_settings()),
        "redisBrowser.info" => Ok(engine.redis_browser(|b| b.info()).await),
        "redisBrowser.scan" | "redisBrowser.get" | "redisBrowser.set" | "redisBrowser.delete" | "redisBrowser.expire" | "redisBrowser.flushDb" => {
            let db = params.get("db").and_then(Value::as_i64).unwrap_or(-1);
            let key = params.get("key").and_then(Value::as_str).unwrap_or_default().to_string();
            let p = params.clone();
            let op = name.to_string();
            Ok(engine
                .redis_browser(move |b| match op.as_str() {
                    "redisBrowser.scan" => b.scan(db, p.get("query").and_then(Value::as_str).unwrap_or_default(), p.get("cursor").and_then(Value::as_str).unwrap_or("0")),
                    "redisBrowser.get" => b.get(db, &key),
                    "redisBrowser.set" => b.set(db, &key, &p["value"], p.get("mode").and_then(Value::as_str).unwrap_or_default()),
                    "redisBrowser.delete" => b.delete(db, &key),
                    "redisBrowser.expire" => b.expire(db, &key, p.get("seconds")),
                    _ => b.flush_db(db),
                })
                .await)
        }
        // --- mongoBrowser
        "mongoBrowser.status" => Ok(engine.mongo_browser_status()),
        "mongoBrowser.install" => Ok(engine.mongo_browser_install()),
        "mongoBrowser.listDatabases" | "mongoBrowser.listCollections" | "mongoBrowser.find" | "mongoBrowser.count" | "mongoBrowser.insert" | "mongoBrowser.replace" | "mongoBrowser.update" | "mongoBrowser.delete" => {
            let (p, op) = (params.clone(), name.to_string());
            Ok(engine
                .mongo_browser(move |b| {
                    let g = |k: &str| p.get(k);
                    match op.as_str() {
                        "mongoBrowser.listDatabases" => b.list_databases(),
                        "mongoBrowser.listCollections" => b.list_collections(g("db")),
                        "mongoBrowser.find" => b.find(g("db"), g("coll"), g("filter"), g("skip"), g("limit")),
                        "mongoBrowser.count" => b.count(g("db"), g("coll"), g("filter")),
                        "mongoBrowser.insert" => b.insert(g("db"), g("coll"), g("doc")),
                        "mongoBrowser.replace" => b.replace(g("db"), g("coll"), g("id"), g("doc")),
                        "mongoBrowser.update" => b.update(g("db"), g("coll"), g("id"), g("set"), g("unset")),
                        _ => b.delete(g("db"), g("coll"), g("id")),
                    }
                })
                .await)
        }
        // --- memcached
        "memcached.settings" => Ok(engine.memcached_settings()),
        "ftp.settings" => Ok(engine.ftp_info()),
        "ftp.saveSettings" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().unwrap_or_default();
            engine.ftp_save(&patch).await.map_err(failed)
        }
        "ftp.addUser" => engine.ftp_add_user(str_param(&params, "name")?, str_param(&params, "password")?, params.get("home").and_then(Value::as_str).unwrap_or("")).map_err(failed),
        "ftp.setPassword" => engine.ftp_set_password(str_param(&params, "name")?, str_param(&params, "password")?).map_err(failed),
        "ftp.setHome" => engine.ftp_set_home(str_param(&params, "name")?, params.get("home").and_then(Value::as_str).unwrap_or("")).map_err(failed),
        "ftp.removeUser" => engine.ftp_remove_user(str_param(&params, "name")?).map_err(failed),
        "memcached.saveSettings" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().ok_or_else(|| OpError::new("BAD_PARAMS", "missing object parameter \"patch\""))?;
            engine.save_memcached_settings(&patch).await.map_err(failed)
        }
        "memcached.stats" => engine.memcached_stats().await.map_err(failed),
        "memcached.flush" => engine.memcached_flush().await.map_err(failed),
        // --- silo
        "silo.info" => Ok(engine.silo_info()),
        "silo.settings" => engine.silo_settings().map_err(failed),
        "silo.saveSettings" => {
            let list: Vec<String> = params.get("publicBuckets").and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
            engine.save_silo_settings(&list).await.map_err(failed)
        }
        "silo.switchToSilo" => Box::pin(engine.switch_to_silo()).await.map_err(failed),
        "silo.switchToMinio" => Box::pin(engine.switch_to_minio()).await.map_err(failed),
        "redis.saveSettings" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().ok_or_else(|| OpError::new("BAD_PARAMS", "missing object parameter \"patch\""))?;
            engine.save_redis_settings(&patch).await.map_err(failed)
        }
        "redis.restart" => engine.restart_redis().await.map_err(failed),
        "nginx.settings" => engine.nginx_settings().map_err(failed),
        "nginx.saveSettings" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().ok_or_else(|| OpError::new("BAD_PARAMS", "missing object parameter \"patch\""))?;
            engine.save_nginx_settings(&patch).await.map_err(failed)
        }
        "nginx.restart" => engine.restart_nginx().await.map_err(failed),
        "php.settings" => engine.php_settings(params.get("version").and_then(Value::as_str)).map_err(failed),
        "php.saveSettings" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().ok_or_else(|| OpError::new("BAD_PARAMS", "missing object parameter \"patch\""))?;
            engine.save_php_settings(&patch, params.get("version").and_then(Value::as_str)).await.map_err(failed)
        }
        "sites.laragonDir" => Ok(json!(engine.laragon_projects_dir())),
        "sites.laragonRoot" => Ok(json!(engine.laragon_root_dir())),
        "projects.inspect" => {
            let (e, path) = (engine.clone(), std::path::PathBuf::from(str_param(&params, "path")?));
            tokio::task::spawn_blocking(move || e.project_inspect(&path)).await.map_err(|e| failed(e.to_string()))?.map_err(failed)
        }
        "sites.laragonDetect" => Ok(engine.laragon_detect(params.get("root").and_then(Value::as_str))),
        "sites.herdDetect" => Ok(engine.herd_detect()),
        "sites.xamppDetect" => Ok(engine.xampp_detect(params.get("root").and_then(Value::as_str))),
        "sites.wampDetect" => Ok(engine.wamp_detect(params.get("root").and_then(Value::as_str)).await),
        "sites.migrateHerd" => Box::pin(engine.migrate_from_herd()).await.map_err(failed),
        "sites.migrateLaragon" => {
            let dir = str_param(&params, "projectsDir")?;
            let stop = params.get("stopServices").and_then(Value::as_bool).unwrap_or(false);
            Box::pin(engine.migrate_from_laragon(dir, params.get("root").and_then(Value::as_str), stop)).await.map_err(failed)
        }
        "sites.migrateXampp" => {
            let dbs = params.get("importDatabases").and_then(Value::as_bool).unwrap_or(true);
            Box::pin(engine.migrate_from_xampp(params.get("root").and_then(Value::as_str), dbs)).await.map_err(failed)
        }
        "sites.migrateWamp" => {
            let dbs = params.get("importDatabases").and_then(Value::as_bool).unwrap_or(true);
            Box::pin(engine.migrate_from_wamp(params.get("root").and_then(Value::as_str), dbs)).await.map_err(failed)
        }
        "cli.phpEnv" => engine.cli_php_env(str_param(&params, "path")?).map_err(failed),
        "php.versions" => Ok(engine.php_versions()),
        "php.commands" => {
            let e = engine.clone();
            tokio::task::spawn_blocking(move || e.php_commands()).await.map_err(|e| failed(e.to_string()))
        }
        "php.addCommand" => engine.add_php_command(str_param(&params, "name")?, str_param(&params, "version")?).await.map_err(failed),
        "php.setCommand" => engine.set_php_command(str_param(&params, "name")?, str_param(&params, "version")?).await.map_err(failed),
        "php.removeCommand" => engine.remove_php_command(str_param(&params, "name")?).await.map_err(failed),
        "sites.phpFile" => {
            let (e, name) = (engine.clone(), str_param(&params, "name")?.to_string());
            tokio::task::spawn_blocking(move || e.site_php_file(&name)).await.map_err(|e| failed(e.to_string()))?.map_err(failed)
        }
        "php.extensions" => engine.php_extensions(params.get("version").and_then(Value::as_str)).map_err(failed),
        "php.setExtension" => {
            let on = params.get("enabled").and_then(Value::as_bool).ok_or_else(|| OpError::new("BAD_PARAMS", "missing boolean parameter \"enabled\""))?;
            engine.set_php_extension(str_param(&params, "name")?, on, params.get("version").and_then(Value::as_str)).await.map_err(failed)
        }
        "php.enableRecommended" => engine.php_enable_recommended(params.get("version").and_then(Value::as_str)).await.map_err(failed),
        "php.peclInstallable" => engine.php_pecl_installable(params.get("version").and_then(Value::as_str)).map_err(failed),
        "php.installPecl" => Box::pin(engine.php_install_pecl(str_param(&params, "name")?, params.get("version").and_then(Value::as_str))).await.map_err(failed),
        "php.refreshBuild" => Box::pin(engine.php_refresh_build(params.get("version").and_then(Value::as_str))).await.map_err(failed),
        "php.startVersion" => engine.php_start_version(str_param(&params, "version")?).await.map_err(failed),
        "php.stopVersion" => engine.php_stop_version(str_param(&params, "version")?).await.map_err(failed),
        "php.restart" => engine.php_restart().await.map_err(failed),
        "sites.envList" => engine.site_env_list(str_param(&params, "name")?).map_err(failed),
        "sites.envRead" => engine.site_env_read(str_param(&params, "name")?, str_param(&params, "file")?).map_err(failed),
        "sites.envWrite" => engine.site_env_write(str_param(&params, "name")?, str_param(&params, "file")?, str_param(&params, "content")?).map_err(failed),
        "sites.createProxy" => {
            let port = params.get("port").and_then(Value::as_u64).ok_or_else(|| OpError::new("BAD_PARAMS", "Enter a port between 1 and 65535."))?;
            engine.create_proxy_site(str_param(&params, "name")?, port, params.get("domain").and_then(Value::as_str)).await.map_err(failed)
        }
        "sites.setProxyPort" => {
            let port = params.get("port").and_then(Value::as_u64).ok_or_else(|| OpError::new("BAD_PARAMS", "Enter a port between 1 and 65535."))?;
            engine.set_site_proxy_port(str_param(&params, "name")?, port).await.map_err(failed)
        }
        "sites.setDocRoot" => engine.set_site_doc_root(str_param(&params, "name")?, params.get("docRoot").and_then(Value::as_str)).await.map_err(failed),
        "sites.restartDevServer" => engine.restart_dev_server(str_param(&params, "name")?).await.map_err(failed),
        "sites.stopDevServer" => engine.stop_dev_server(str_param(&params, "name")?).await.map_err(failed),
        "sites.setMeta" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().ok_or_else(|| OpError::new("BAD_PARAMS", "missing object parameter \"patch\""))?;
            engine.set_site_meta(str_param(&params, "name")?, &patch).map_err(failed)
        }
        "sites.renameGroup" => engine.rename_site_group(str_param(&params, "from")?, params.get("to").and_then(Value::as_str)).map_err(failed),
        "sites.setEnabled" => {
            let on = params.get("enabled").and_then(Value::as_bool).ok_or_else(|| OpError::new("BAD_PARAMS", "missing boolean parameter \"enabled\""))?;
            engine.set_site_enabled(str_param(&params, "name")?, on).await.map_err(failed)
        }
        "sites.sleep" => engine.sleep_site(str_param(&params, "name")?).await.map_err(failed),
        "sites.wake" => {
            let minutes = match params.get("minutes").filter(|m| !m.is_null()) {
                None => None,
                Some(m) => Some(m.as_u64().ok_or_else(|| OpError::new("BAD_PARAMS", "minutes must be a whole number"))?),
            };
            engine.wake_site(str_param(&params, "name")?, minutes).await.map_err(failed)
        }
        "sites.usage" => Ok(engine.sites_usage_report().await),
        "logs.reveal" => engine.logs_reveal(str_param(&params, "name")?).map_err(failed),
        "settings.openPath" => engine.open_path(str_param(&params, "path")?).map_err(failed),
        "xdebug.status" => Ok(engine.xdebug_status()),
        "xdebug.install" => Box::pin(engine.xdebug_install()).await.map_err(failed),
        "monitor.processes" => {
            let app: Vec<(u32, String, String)> = params["app"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|p| Some((u32::try_from(p["pid"].as_u64()?).ok()?, p["type"].as_str().unwrap_or("").to_string(), p["label"].as_str().unwrap_or("").to_string())))
                .collect();
            // `shell`: the window's pid (the Tauri shell adds it); its web view's helpers are found
            // from it and counted under the app.
            let shell = params["shell"].as_u64().and_then(|p| u32::try_from(p).ok());
            Ok(engine.process_monitor(&app, shell).await)
        }
        "monitor.endProcess" => {
            let int = |k: &str| params[k].as_u64().and_then(|p| u32::try_from(p).ok());
            let pid = int("pid").ok_or_else(|| failed("pid must be a process id".to_string()))?;
            engine.end_process(pid, str_param(&params, "started")?, int("shell")).await.map_err(failed)
        }
        "services.usedBy" => Ok(engine.service_used_by(str_param(&params, "id")?)),
        "services.update" => engine.update_service(str_param(&params, "id")?, str_param(&params, "version")?).await.map_err(failed),
        "sites.openEditor" => engine.open_site_in_editor(str_param(&params, "name")?).map_err(failed),
        "sites.openInExplorer" => engine.open_site_in_explorer(str_param(&params, "name")?).map_err(failed),
        "services.carryMysqlCheck" => Box::pin(engine.carry_mysql_check(str_param(&params, "from")?, str_param(&params, "to")?)).await.map_err(failed),
        "services.discardMysqlCarry" => engine.discard_mysql_carry().await.map_err(failed),
        "services.stopMysqlCarryServer" => engine.stop_carry_server().await.map_err(failed),
        "services.carryMysqlData" => Box::pin(engine.carry_mysql_data(str_param(&params, "from")?, str_param(&params, "to")?)).await.map_err(failed),
        "services.pgUpgradeCheck" => Box::pin(engine.pg_upgrade_check(str_param(&params, "from")?, str_param(&params, "to")?)).await.map_err(failed),
        "services.pgUpdateMinor" => Box::pin(engine.pg_update_minor(str_param(&params, "from")?, str_param(&params, "to")?)).await.map_err(failed),
        "services.pgUpgradeMajor" => Box::pin(engine.pg_upgrade_major(str_param(&params, "from")?, str_param(&params, "to")?)).await.map_err(failed),
        "services.updatePhpPatch" => Box::pin(engine.update_php_patch(str_param(&params, "from")?, str_param(&params, "to")?)).await.map_err(failed),
        "services.badges" => Ok(tokio::task::spawn_blocking(|| json!({ "python": crate::services::python::status(), "nvm": if cfg!(windows) { crate::services::nvm::status() } else { Value::Null } })).await.map_err(|e| failed(e.to_string()))?),
        "python.status" => Ok(tokio::task::spawn_blocking(crate::services::python::status).await.map_err(|e| failed(e.to_string()))?),
        "services.movePhpSites" => Box::pin(engine.move_php_sites(str_param(&params, "from")?, str_param(&params, "to")?)).await.map_err(failed),
        "sites.setPhp" => {
            let name = str_param(&params, "name")?;
            let r = engine.set_site_php(name, params.get("version").and_then(Value::as_str)).await.map_err(failed);
            // Queue workers and the scheduler run on the site's PHP.
            engine.sync_workers(name).await;
            engine.hyde_follow_php(name).await;
            r
        }
        "sites.setDevServer" => {
            let port = match params.get("port") {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_u64().filter(|p| *p <= u16::MAX as u64).ok_or_else(|| OpError::new("BAD_PARAMS", "port must be a number 1024-65535"))? as u16),
            };
            engine.set_dev_server(str_param(&params, "name")?, port, params.get("command").and_then(Value::as_str)).await.map_err(failed)
        }
        "sites.setDevServerPatch" => {
            let patch = params.get("patch").and_then(Value::as_object).cloned().unwrap_or_default();
            Box::pin(engine.set_dev_server_patch(str_param(&params, "name")?, &patch)).await.map_err(failed)
        }
        "services.cancelInstall" => Ok(json!(engine.cancel_install(str_param(&params, "id")?))),
        "services.refresh" => Ok(engine.refresh_services()),
        "services.installedVersions" => engine.installed_service_versions(str_param(&params, "id")?).map(|v| json!(v)).map_err(failed),
        "services.versionInfo" => engine.service_version_info(str_param(&params, "id")?, str_param(&params, "version")?).map_err(failed),
        "minio.settings" => Ok(engine.minio_settings()),
        "minio.saveSettings" => {
            let list: Vec<String> = params.get("publicBuckets").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
            engine.save_minio_settings(&list).await.map_err(failed)
        }
        "mercure.settings" => engine.mercure_settings().map_err(failed),
        "mercure.saveSettings" => Box::pin(engine.save_mercure_settings(&obj_param(&params, "patch"))).await.map_err(failed),
        "opensearch.settings" => Ok(engine.opensearch_settings()),
        "opensearch.saveSettings" => Box::pin(engine.save_opensearch_settings(&obj_param(&params, "patch"))).await.map_err(failed),
        "rabbitmq.settings" => Ok(engine.rabbitmq_settings()),
        "rabbitmq.saveSettings" => Box::pin(engine.save_rabbitmq_settings(&obj_param(&params, "patch"))).await.map_err(failed),
        "tomcat.settings" => Ok(engine.tomcat_settings()),
        "tomcat.saveSettings" => Box::pin(engine.save_tomcat_settings(&obj_param(&params, "patch"))).await.map_err(failed),
        "valkey.settings" => Ok(engine.valkey_settings()),
        "valkey.saveSettings" => Box::pin(engine.save_valkey_settings(&obj_param(&params, "patch"))).await.map_err(failed),
        "typesense.settings" => Ok(engine.typesense_settings()),
        "typesense.saveSettings" => Box::pin(engine.save_typesense_settings(&obj_param(&params, "patch"))).await.map_err(failed),
        "rustfs.settings" => engine.rustfs_settings().map_err(failed),
        "rustfs.saveSettings" => Box::pin(engine.save_rustfs_settings(&obj_param(&params, "patch"))).await.map_err(failed),
        "frankenphp.extensions" => Ok(engine.frankenphp_extensions().await),
        "frankenphp.setExtensions" => {
            let names = params.get("names").and_then(Value::as_array).map(|a| a.iter().map(|v| v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string())).collect());
            Box::pin(engine.set_frankenphp_extensions(names)).await.map_err(failed)
        }
        "frankenphp.pecl" => Ok(engine.frankenphp_pecl().await),
        "frankenphp.installPecl" => Box::pin(engine.install_frankenphp_pecl(str_param(&params, "peclName")?)).await.map_err(failed),
        "service.explain" => engine.explain_service(str_param(&params, "id")?, params.get("errorText").and_then(Value::as_str).unwrap_or("")).await.map_err(failed),
        "service.cmdAutoRunStatus" => Ok(engine.cmd_autorun_status().await),
        "service.fixCmdAutoRun" => {
            // Electron's handler keeps only well-formed {hive: 'HKCU' | 'HKLM', before: string} entries.
            let expect = params
                .get("expect")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|x| {
                    let hive = x.get("hive").and_then(Value::as_str).filter(|h| *h == "HKCU" || *h == "HKLM")?;
                    Some((hive.to_string(), x.get("before").and_then(Value::as_str)?.to_string()))
                })
                .collect();
            Ok(engine.fix_cmd_autorun(expect).await)
        }
        "mysql.freshRepairCheck" => engine.mysql_fresh_repair_check().await.map_err(failed),
        "mysql.reinitFreshDataDir" => engine.reinit_fresh_mysql_data_dir().await.map_err(failed),
        "mysql.reinstallFiles" => Box::pin(engine.mysql_reinstall_files()).await.map_err(failed),
        "postgres.pgvectorStatus" => engine.pgvector_status(str_param(&params, "version")?).map_err(failed),
        "postgres.installPgvector" => engine.install_pgvector(str_param(&params, "version")?, params.get("addRepository").and_then(Value::as_bool).unwrap_or(false)).await.map_err(failed),
        "services.install" => engine.install_service(str_param(&params, "id")?, params.get("version").and_then(Value::as_str)).await.map_err(failed),
        "databases.shell" => Ok(engine.databases_shell()),
        "databases.overview" => Ok(engine.databases_overview().await),
        "databases.setMysqlRootPassword" => engine.set_mysql_root_password(params.get("password")).map_err(failed),
        "databases.hasMysqlRootPassword" => Ok(json!(engine.config.get().mysql_root_password.is_some())),
        "databases.listClients" => Ok(crate::databases::db_clients::list(&engine.data)),
        "databases.openClient" => engine.open_db_client(str_param(&params, "engine")?, str_param(&params, "clientId")?, params.get("database").and_then(Value::as_str), instance(&params)?).map_err(failed),
        "databases.installClient" => Box::pin(engine.install_db_client(str_param(&params, "clientId")?)).await.map_err(failed),
        "db.list" => engine.db_on("list", str_param(&params, "engine")?, None, instance(&params)?).await.map_err(failed),
        "db.create" => engine.db_on("create", str_param(&params, "engine")?, Some(str_param(&params, "name")?), instance(&params)?).await.map_err(failed),
        "db.listUsers" => engine.db_users("list", str_param(&params, "engine")?, None, Value::Null, instance(&params)?).await.map_err(failed),
        "db.createUser" => engine.db_users("create", str_param(&params, "engine")?, None, params.get("input").cloned().unwrap_or(Value::Null), instance(&params)?).await.map_err(failed),
        "db.updateUser" => engine.db_users("update", str_param(&params, "engine")?, Some(str_param(&params, "name")?), params.get("patch").cloned().unwrap_or(Value::Null), instance(&params)?).await.map_err(failed),
        "db.deleteUser" => engine.db_users("delete", str_param(&params, "engine")?, Some(str_param(&params, "name")?), Value::Null, instance(&params)?).await.map_err(failed),
        "db.snapshots" => engine.db_files("list", str_param(&params, "engine")?, str_param(&params, "name")?, params.clone(), instance(&params)?).await.map_err(failed),
        "db.snapshotDatabases" => engine.db_snapshot_databases(str_param(&params, "engine")?, instance(&params)?).await.map_err(failed),
        "db.snapshot" => engine.db_files("create", str_param(&params, "engine")?, str_param(&params, "name")?, params.clone(), instance(&params)?).await.map_err(failed),
        "db.snapshotAll" => {
            let keep = match params.get("keep") {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_u64().filter(|n| *n > 0).ok_or_else(|| OpError::new("BAD_PARAMS", "keep must be a whole number, 1 or more"))? as usize),
            };
            let job = params.get("job").and_then(Value::as_str).filter(|j| !j.is_empty());
            engine.db_snapshot_all(str_param(&params, "engine")?, instance(&params)?, keep, job).await.map_err(failed)
        }
        "db.restoreSnapshot" => engine.db_files("restore", str_param(&params, "engine")?, str_param(&params, "name")?, params.clone(), instance(&params)?).await.map_err(failed),
        "db.deleteSnapshot" => engine.db_files("delete", str_param(&params, "engine")?, str_param(&params, "name")?, params.clone(), instance(&params)?).await.map_err(failed),
        "db.openSnapshotsFolder" => engine.open_snapshots_folder(str_param(&params, "engine")?, str_param(&params, "name")?).map_err(failed),
        "db.export" => engine.db_files("export", str_param(&params, "engine")?, str_param(&params, "name")?, params.clone(), instance(&params)?).await.map_err(failed),
        "db.schema" => {
            let e = match str_param(&params, "engine")? {
                "mysql" => "mariadb",
                other => other,
            };
            engine.db_files("schema", e, str_param(&params, "database")?, Value::Null, instance(&params)?).await.map_err(failed)
        }
        "db.schemaOpen" => Box::pin(erd_schema_open(engine, &params)).await,
        "db.import" => engine.db_files("import", str_param(&params, "engine")?, str_param(&params, "name")?, params.clone(), instance(&params)?).await.map_err(failed),
        "db.drop" => {
            let first = match params.get("snapshotFirst") {
                None | Some(Value::Null) => false,
                Some(Value::Bool(b)) => *b,
                Some(_) => return Err(OpError::new("BAD_PARAMS", "snapshotFirst must be true or false")),
            };
            let name = str_param(&params, "name")?;
            let copy = Box::pin(engine.drop_with_copy(str_param(&params, "engine")?, name, instance(&params)?, first)).await.map_err(failed)?;
            let mut out = json!({ "ok": true, "name": name });
            if let Some(id) = copy {
                out["snapshotId"] = json!(id);
            }
            Ok(out)
        }
        "logs.list" => engine.logs_list().map_err(failed),
        "logs.tail" => engine.logs_tail(str_param(&params, "name")?, num_param(&params, "lines", 200)).map_err(failed),
        "logs.search" => engine.logs_search(str_param(&params, "name")?, str_param(&params, "query")?, num_param(&params, "limit", 200)).map_err(failed),
        "logs.clear" => engine.logs_clear(str_param(&params, "name")?).map_err(failed),
        "logs.clearAll" => engine.logs_clear_all().map_err(failed),
        "logs.saveCopy" => engine.logs_save_copy(str_param(&params, "name")?, str_param(&params, "path")?).map_err(failed),
        "logs.delete" => engine.logs_delete(str_param(&params, "name")?).map_err(failed),
        "logs.entries" => {
            let max = params.get("maxBytes").and_then(Value::as_f64).filter(|m| m.is_finite() && *m > 0.0).map(|m| m.floor() as u64);
            let anchor = params.get("anchor").and_then(Value::as_f64);
            let name = str_param(&params, "name")?.to_string();
            let e = engine.clone();
            tokio::task::spawn_blocking(move || e.logs_entries(&name, max, anchor)).await.map_err(|e| OpError::new("FAILED", e.to_string()))?.map_err(failed)
        }
        "logs.readRange" => {
            let n = |k: &str, d: u64| params.get(k).and_then(Value::as_u64).unwrap_or(d);
            engine.logs_read_range(str_param(&params, "name")?, n("offset", 0), n("before", 0), n("after", 0)).map_err(failed)
        }
        "logs.cancelSearch" => Ok(json!(engine.logs_cancel_search(str_param(&params, "searchId")?))),
        "logs.searchFiles" => {
            let b = |k: &str| params.get(k).and_then(Value::as_bool).unwrap_or(false);
            let names: Vec<String> = params.get("names").and_then(Value::as_array).into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
            let max = params.get("maxResults").and_then(Value::as_u64).map(|n| n as usize);
            let req = crate::sites::logs::normalize_request(str_param(&params, "query")?, b("regex"), b("caseSensitive"), max, crate::sites::logs::MAX_SEARCH_RESULTS, crate::sites::logs::DEFAULT_SEARCH_RESULTS).map_err(failed)?;
            let timeout = std::time::Duration::from_millis(params.get("timeoutMs").and_then(Value::as_u64).unwrap_or(300_000).clamp(1, 300_000));
            let hit_chars = params.get("maxHitChars").and_then(Value::as_u64).map(|n| n as usize).unwrap_or(8000).clamp(1, 8000);
            let id = params.get("searchId").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(|| {
                static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
                format!("op-{}", NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
            });
            Box::pin(engine.logs_search_files(&id, &names, req, timeout, hit_chars)).await.map_err(failed)
        }
        "cron.list" => engine.cron_list().map_err(failed),
        "cron.save" => {
            let job = crate::sites::cron::Job {
                id: str_param(&params, "id")?.to_string(),
                name: params.get("name").and_then(Value::as_str).unwrap_or_default().trim().to_string(),
                schedule: str_param(&params, "schedule")?.to_string(),
                command: str_param(&params, "command")?.to_string(),
                cwd: params.get("cwd").and_then(Value::as_str).filter(|s| !s.trim().is_empty()).map(str::to_string),
                site: params.get("site").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
                enabled: params.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                extra: Default::default(),
            };
            engine.cron_save(job).map_err(failed)
        }
        "cron.remove" => engine.cron_remove(str_param(&params, "id")?).map_err(failed),
        "cron.run" => engine.cron_run_now(str_param(&params, "id")?).await.map_err(failed),
        "cron.tailLog" => crate::sites::cron::tail_log(&engine.data.logs(), str_param(&params, "id")?, num_param(&params, "lines", 200)).map(Value::String).map_err(failed),
        "cron.clearLog" => crate::sites::cron::clear_log(&engine.data.logs(), str_param(&params, "id")?).map(|_| Value::Null).map_err(failed),
        "blueprints.list" => Ok(Value::Array(crate::sites::blueprint::list(&engine.data))),
        "blueprints.add" => crate::sites::blueprint::add(&engine.data, &params).map_err(failed),
        "blueprints.update" => crate::sites::blueprint::update(&engine.data, &params).map_err(failed),
        "blueprints.remove" => crate::sites::blueprint::remove(&engine.data, str_param(&params, "id")?).map(|()| json!({ "ok": true })).map_err(failed),
        "blueprints.inspect" => crate::sites::blueprint::inspect(std::path::Path::new(str_param(&params, "zipPath")?)).map_err(failed),
        "blueprints.createSite" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let admin = params.get("admin").and_then(|a| crate::sites::wordpress::admin_from(a, name.trim()));
            let id = str_param(&params, "blueprintId")?;
            Box::pin(engine.with_create(op_id, engine.create_site_from_blueprint(id, name, params.get("dbName").and_then(Value::as_str), admin, params.get("tablePrefix").and_then(Value::as_str)))).await.map_err(failed)
        }
        "mail.list" | "mail.get" | "mail.headers" | "mail.markRead" | "mail.delete" => {
            let port = engine.config.get().ports.mailpit_http;
            let ids: Vec<String> = params.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default();
            let retried = name == "mail.list";
            let (name, params) = (name.to_string(), params.clone());
            let r = tokio::task::spawn_blocking(move || match name.as_str() {
                "mail.list" => crate::sites::mail::list(port, params.get("query").and_then(Value::as_str), num_param(&params, "start", 0), num_param(&params, "limit", 100)),
                "mail.get" => crate::sites::mail::get(port, str_param(&params, "id").map_err(|e| e.message)?),
                "mail.headers" => crate::sites::mail::headers(port, str_param(&params, "id").map_err(|e| e.message)?),
                "mail.markRead" => crate::sites::mail::mark_read(port, &ids),
                _ => crate::sites::mail::delete(port, &ids),
            })
            .await
            .map_err(|e| failed(e.to_string()))?;
            engine.server_gone_check("mailpit", port, r).await.map_err(|e| failed(crate::sites::mail::with_mailbox_diag(e, engine.data.root(), retried)))
        }
        // --- debug
        "debug.status" => engine.debug_status(str_param(&params, "name")?).map_err(failed),
        "debug.setEnabled" => Box::pin(engine.debug_set_enabled(str_param(&params, "name")?, params.get("on").and_then(Value::as_bool).unwrap_or(false))).await.map_err(failed),
        "debug.setPassthrough" | "debug.setCaptureWorkers" => {
            let key = if name == "debug.setPassthrough" { "passthrough" } else { "captureWorkers" };
            engine.debug_set(str_param(&params, "name")?, key, json!(params.get("on").and_then(Value::as_bool).unwrap_or(false))).map_err(failed)
        }
        "debug.setSlowMs" => {
            // Math.max(0, Math.round(ms)); a value that isn't a number stays null (NaN).
            let ms = params.get("ms").and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))).filter(|f| f.is_finite());
            engine.debug_set(str_param(&params, "name")?, "slowMs", ms.map_or(Value::Null, |f| json!(f.round().max(0.0) as i64))).map_err(failed)
        }
        "debug.installCollector" => engine.debug_install_collector(str_param(&params, "name")?).map_err(failed),
        "debug.removeCollector" => engine.debug_remove_collector(str_param(&params, "name")?).map_err(failed),
        "debug.tail" => {
            let branch = params.get("branch").filter(|b| !b.is_null()).map(|b| b.as_str().map(str::to_string).unwrap_or_else(|| b.to_string()));
            let kind = params.get("type").and_then(Value::as_str).filter(|t| !t.is_empty());
            Ok(engine.debug_tail(str_param(&params, "name")?, branch.as_deref(), kind, crate::api::mcp_tools::js_number(params.get("limit"))))
        }
        "debug.branches" => Ok(engine.debug_branches(str_param(&params, "name")?)),
        "debug.clear" => Ok(engine.debug_clear(str_param(&params, "name")?, params.get("branch").and_then(Value::as_str))),
        // --- dumps (Electron passes Boolean(on), a non-empty site, a numeric limit)
        "dumps.status" => Ok(engine.dumps_status()),
        "dumps.setGlobal" => Box::pin(engine.dumps_set_global(params.get("on").and_then(Value::as_bool).unwrap_or(false))).await.map_err(failed),
        "dumps.setSite" => Box::pin(engine.set_site_dumps(str_param(&params, "name")?, params.get("on").and_then(Value::as_bool).unwrap_or(false))).await.map_err(failed),
        "dumps.tail" => {
            let limit = params.get("limit").filter(|l| l.is_number()).and_then(|l| crate::api::mcp_tools::js_number(Some(l)));
            Ok(engine.dumps_tail(params.get("site").and_then(Value::as_str).filter(|s| !s.is_empty()), limit))
        }
        "dumps.clear" => Ok(engine.dumps_clear(params.get("site").and_then(Value::as_str).filter(|s| !s.is_empty()))),
        // --- logs
        "logs.follow" => engine.logs_follow(str_param(&params, "name")?, params.get("fromOffset").and_then(Value::as_f64)).map_err(failed),
        "logs.unfollow" => Ok(engine.logs_unfollow(str_param(&params, "name")?)),
        "logs.open" => engine.logs_open(str_param(&params, "name")?).map_err(failed),
        // --- mailpit (Electron: Boolean(on))
        "mailpit.getNotify" => Ok(json!(engine.mailpit_notify())),
        "mailpit.setNotify" => {
            engine.set_mailpit_notify(params.get("on").and_then(Value::as_bool).unwrap_or(false));
            Ok(Value::Null)
        }
        "mailpit.open" => engine.mailpit_open(str_param(&params, "id")?).map(|_| Value::Null).map_err(failed),
        // --- backup (Electron: files/databases default on unless false)
        "backup.create" => Box::pin(engine.backup_site(str_param(&params, "name")?, params.get("destDir").and_then(Value::as_str))).await.map_err(failed),
        "backup.list" => engine.list_site_backups(str_param(&params, "name")?).map(|v| v["backups"].clone()).map_err(failed),
        "backup.restore" => {
            let files = params.get("files") != Some(&Value::Bool(false));
            let databases = params.get("databases") != Some(&Value::Bool(false));
            Box::pin(engine.restore_site_backup(str_param(&params, "name")?, str_param(&params, "zipPath")?, files, databases)).await.map_err(failed)
        }
        "backup.remove" => engine.remove_site_backup(str_param(&params, "zipPath")?).map_err(failed),
        "backup.database" => Box::pin(engine.backup_database(str_param(&params, "name")?)).await.map_err(failed),
        "backup.setDatabase" => {
            // (A database's name can start with a space.)
            let pick = |k: &str| params.get(k).and_then(Value::as_str).filter(|v| !v.trim().is_empty());
            let choice = match (pick("engine").map(str::trim), pick("database")) {
                (Some(e), Some(d)) => Some((e, d)),
                (None, None) => None,
                _ => return Err(OpError::new("BAD_PARAMS", "engine and database go together (both, or neither to clear)")),
            };
            let none = params.get("none").and_then(Value::as_bool).unwrap_or(false);
            Box::pin(engine.set_backup_database(str_param(&params, "name")?, choice, none)).await.map_err(failed)
        }
        "backup.openFolder" => engine.open_site_backups_folder(str_param(&params, "name")?).map_err(failed),
        "daemon.stop" => {
            engine.shutdown.notify_one();
            Ok(json!({ "ok": true }))
        }
        "license.status" => Ok(json!({ "tier": "free" })),
        // --- Environment Path, runtime tools, Node package managers, Composer-global tools, config export/import
        "env.info" => Ok(engine.env_info().await),
        "env.sync" => Ok(engine.env_sync().await),
        "env.addToPath" => {
            let ids: Vec<String> = params.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            engine.env_add_to_path(&ids).await.map_err(failed)
        }
        "env.machinePath" => Ok(engine.env_machine_path().await),
        "env.cleanMachinePath" => {
            let entries: Vec<String> = params.get("entries").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
            engine.env_clean_machine_path(entries).await.map_err(failed)
        }
        "env.restart" => engine.env_restart(params.get("openTerminal") != Some(&Value::Bool(false))).await.map_err(failed),
        "runtimeTool.info" => engine.runtime_tool_info(str_param(&params, "id")?).map_err(failed),
        "runtimeTool.probe" => engine.runtime_tool_probe(str_param(&params, "id")?).await.map_err(failed),
        "runtimeTool.setOnPath" => {
            let on = params.get("onPath").and_then(Value::as_bool).ok_or_else(|| OpError::new("BAD_PARAMS", "missing boolean parameter \"onPath\""))?;
            engine.runtime_tool_set_on_path(str_param(&params, "id")?, on).await.map_err(failed)
        }
        "node.pmStatus" => Ok(engine.node_pm_status().await),
        "node.pmAddToPath" => engine.node_pm_add_to_path().await.map_err(failed),
        "node.pmInstall" => engine.node_pm_install(str_param(&params, "pm")?).await.map_err(failed),
        "composerGlobal.list" => Ok(tokio::task::spawn_blocking(crate::services::composer_global::list).await.map_err(|e| failed(e.to_string()))?),
        "composerGlobal.latest" => {
            let force = params.get("force") == Some(&Value::Bool(true));
            Ok(tokio::task::spawn_blocking(move || crate::services::composer_global::latest(force)).await.map_err(|e| failed(e.to_string()))?)
        }
        "composerGlobal.run" => Box::pin(engine.composer_global_run(str_param(&params, "id")?, str_param(&params, "action")?)).await.map_err(failed),
        "laravel.status" => Ok(tokio::task::spawn_blocking(crate::Engine::laravel_installer_status).await.map_err(|e| failed(e.to_string()))?),
        "laravel.install" => Box::pin(engine.laravel_install()).await.map_err(failed),
        "ports.suggest" => {
            let (e, key) = (engine.clone(), str_param(&params, "key")?.to_string());
            tokio::task::spawn_blocking(move || e.port_suggest(&key)).await.map_err(|e| failed(e.to_string()))?.map_err(failed)
        }
        "ports.holder" => engine.port_holder(port_param(&params)?).await.map_err(failed),
        "ports.close" => engine.port_close(port_param(&params)?, str_param(&params, "exe")?.to_string(), params.get("pid").and_then(Value::as_u64).and_then(|p| u32::try_from(p).ok())).await.map_err(failed),
        "ports.conflict" => {
            let e = engine.clone();
            tokio::task::spawn_blocking(move || e.port_conflict()).await.map_err(|e| failed(e.to_string()))
        }
        "ports.stopConflict" => Ok(engine.stop_conflicting_web_process().await),
        "portable.export" => engine.portable_export(str_param(&params, "path")?, params.get("confirm").and_then(Value::as_bool) == Some(true)).map_err(failed),
        "portable.import" => Box::pin(engine.portable_import(str_param(&params, "path")?)).await.map_err(failed),
        w5 if crate::api::app_ops::handles(w5) => Box::pin(crate::api::app_ops::call(engine, w5, params)).await,
        a if crate::app::analytics::handles(a) => Box::pin(crate::app::analytics::call(engine, a, params)).await,
        e if crate::extensions::handles(e) => Box::pin(crate::extensions::call(engine, e, params)).await,
        e if crate::remote::ssh::handles(e) => Box::pin(crate::remote::ssh::call(engine, e, params)).await,
        e if crate::remote::vfs::ops::handles(e) => Box::pin(crate::remote::vfs::ops::call(engine, e, params)).await,
        e if crate::app::vault::handles(e) => Box::pin(crate::app::vault::call(engine, e, params)).await,
        tool if crate::api::mcp_tools::is_tool(tool) => crate::api::mcp_tools::call(engine, tool, params).await,
        op if crate::sites::site_detail::is_op(op) => Box::pin(crate::sites::site_detail::call(engine, op, params)).await,
        op if crate::sites::site_icon::is_op(op) => Box::pin(crate::sites::site_icon::call(engine, op, params)).await,
        op if crate::sites::git_profiles::is_op(op) => Box::pin(crate::sites::git_profiles::call(engine, op, params)).await,
        op if crate::ai::ai_answer::is_op(op) => Box::pin(crate::ai::ai_answer::call(engine, op, params)).await,
        op if crate::sharing::share_local::is_op(op) => Box::pin(crate::sharing::share_local::call(engine, op, params)).await,
        n if n.starts_with("aiops.") => Box::pin(crate::ai::aiops::dispatch(engine, n, params)).await,
        n if n.starts_with("mcp.") => Box::pin(crate::api::mcp_setup::dispatch(engine, n, params)).await,
        _ => Err(OpError::new("UNKNOWN_OP", format!("{name} is registered but has no handler"))),
    }
}

#[cfg(test)]
mod tests {
    /// Review of #221: the install-folder php.ini copies are synced after ops that write a
    /// php.ini, not after every mutating op.
    #[test]
    fn only_php_ini_ops_sync_the_install_folder_copies() {
        let id = |v: &str| json!({ "id": v, "version": "1" });
        for (name, params) in [("php.setExtension", json!({})), ("php.setDefault", json!({})), ("php.saveSettings", json!({})), ("xdebug.install", json!({})), ("services.install", id("php")), ("services.setActive", id("php")), ("services.uninstall", id("php"))] {
            assert!(touches_php_ini(name, &params), "{name}");
        }
        for (name, params) in [("php.extensions", json!({})), ("php.settings", json!({})), ("services.install", id("mysql")), ("services.start", id("php")), ("sites.remove", json!({})), ("db.drop", json!({}))] {
            assert!(!touches_php_ini(name, &params), "{name}");
        }
    }

    use super::*;

    #[test]
    fn names_are_unique() {
        let mut names: Vec<_> = all().map(|o| o.name).collect();
        names.sort();
        let n = names.len();
        names.dedup();
        assert_eq!(n, names.len());
    }

    /// Nothing in the registry may ask for a paid version or announce one, and an older client
    /// still gets its answer to license.status.
    #[test]
    fn no_op_asks_for_a_paid_version() {
        let code = include_str!("ops.rs").split("#[cfg(test)]").next().unwrap();
        for text in ["EnvKit Pro", "NOT_ENTITLED", "paid", "license.json"] {
            assert!(!code.contains(text), "ops.rs still says {text:?}");
        }
        assert!(all().all(|o| serde_json::to_value(o).unwrap()["entitlement"] == "free"));
        assert!(find("license.status").is_some_and(|o| !o.mutates && o.params.is_empty()));
    }

    #[test]
    fn param_specs_and_schemas() {
        let dev = find("sites.setDevServer").unwrap();
        assert_eq!(
            dev.param_specs(),
            vec![
                ParamSpec { name: "name", ty: "string", nullable: false, required: true },
                ParamSpec { name: "port", ty: "integer", nullable: true, required: true },
                ParamSpec { name: "command", ty: "string", nullable: false, required: false },
            ]
        );
        let schema = dev.input_schema();
        assert_eq!(schema["required"], json!(["name", "port"]));
        assert_eq!(schema["properties"]["port"]["type"], json!(["integer", "null"]));
        for d in DESTRUCTIVE {
            assert!(find(d).is_some_and(|o| o.mutates), "{d}");
        }
        for d in crate::api::mcp_tools::DESTRUCTIVE {
            assert!(find(d).is_some_and(|o| o.mutates), "{d}");
        }
        for op in all() {
            for p in op.param_specs() {
                assert!(["string", "integer", "boolean", "array", "list", "object", "json"].contains(&p.ty), "{}: {}", op.name, p.ty);
            }
        }
    }
}
