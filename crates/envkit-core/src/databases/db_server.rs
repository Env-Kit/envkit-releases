//! Which database server an action goes to: the main one or a second instance.

use serde_json::Value;

use crate::settings::config::{Config, Ports};
use crate::databases::db::MysqlOn;
use crate::databases::db_clients::Conn;
use crate::engine::Engine;
use crate::services::supervisor::State;
use crate::base::sync::Lock;

/// The database servers in use right now, by unit.
#[derive(Default)]
pub struct Users(std::sync::Mutex<std::collections::HashMap<String, std::sync::Arc<tokio::sync::Mutex<InUse>>>>);

/// Who works on one server. Locked while it is started for the first user or stopped after the
/// last, not while they work.
#[derive(Default)]
struct InUse {
    users: usize,
    /// The start that was ours ([`crate::services::supervisor::Supervisor::starts`]): the last user stops
    /// the server again, unless somebody asked for it since.
    ours: Option<u64>,
}

/// One server's unit, so the counting can be tested without a server.
trait Unit {
    fn state(&self) -> Option<State>;
    /// How often anybody asked for it to start.
    fn starts(&self) -> u64;
    async fn start(&self) -> Result<(), String>;
    async fn stop(&self);
}

/// A user more. A stopped server is started when `may_start`.
async fn enter(on: &impl Unit, used: &tokio::sync::Mutex<InUse>, may_start: bool) -> Result<(), String> {
    let mut used = used.lock().await;
    let asked = on.starts();
    let state = on.state();
    if state != Some(State::Running) {
        if !may_start {
            return Err("not running".into());
        }
        // (One that is on its way up already was asked for by somebody else; one the user is
        // stopping right now is to be stopped afterwards.)
        let ours = matches!(state, None | Some(State::Stopped | State::Failed | State::Stopping));
        if let Err(e) = on.start().await {
            if ours && on.starts() == asked + 1 {
                on.stop().await;
            }
            return Err(e);
        }
        if ours {
            used.ours = Some(asked + 1);
        }
    }
    used.users += 1;
    Ok(())
}

async fn leave(on: &impl Unit, used: &tokio::sync::Mutex<InUse>) {
    let mut used = used.lock().await;
    used.users = used.users.saturating_sub(1);
    if used.users == 0 && used.ours.take().is_some_and(|n| n == on.starts()) {
        on.stop().await;
    }
}

/// The server one action runs on. `ports` are the config's, with `mysql` this server's own.
#[derive(Clone, Debug)]
pub(crate) struct DbServer {
    /// The supervisor's unit: `mariadb`, `postgres`, `mongodb`, or `mysql-<version>`.
    pub unit: String,
    /// As `db.rs` names it: `mariadb`, `postgres`, `mongodb`.
    pub engine: &'static str,
    pub ports: Ports,
    /// The extra version, None for the main server.
    pub instance: Option<String>,
}

impl DbServer {
    pub fn port(&self) -> u16 {
        match self.engine {
            "mariadb" => self.ports.mysql,
            "postgres" => self.ports.postgres,
            _ => self.ports.mongodb,
        }
    }
}

/// A server on this computer that EnvKit runs, for work on a site's database.
struct Running<'a> {
    engine: &'a Engine,
    server: &'a DbServer,
}

impl Unit for Running<'_> {
    fn state(&self) -> Option<State> {
        self.engine.supervisor.status(&self.server.unit).map(|s| s.state)
    }

    fn starts(&self) -> u64 {
        self.engine.supervisor.starts(&self.server.unit)
    }

    async fn start(&self) -> Result<(), String> {
        self.engine.start_db_server(self.server).await
    }

    async fn stop(&self) {
        if let Err(e) = self.engine.supervisor.stop_within(&self.server.unit, std::time::Duration::from_secs(60)).await {
            tracing::warn!("{} was started for a moment and could not be stopped again: {e}", self.server.unit);
        }
    }
}

/// Where a site's database is, when that isn't a server on this computer that can be told by its
/// port: the end of a sentence.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Elsewhere {
    /// The host its config names.
    Host(String),
    /// A DB_PORT that is no port.
    Port(String),
    /// A unix socket that is none of EnvKit's servers'.
    Socket(String),
}

impl std::fmt::Display for Elsewhere {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Elsewhere::Host(h) => write!(f, "the site's database server is {h}, not EnvKit's"),
            Elsewhere::Port(p) => write!(f, "the site's DB_PORT is {p}, which EnvKit can't read as a port"),
            Elsewhere::Socket(s) => write!(f, "the site's database is reached through the socket {s}, which isn't one of EnvKit's servers"),
        }
    }
}

/// The port of the server EnvKit runs on a unix socket.
type SocketPort<'a> = &'a dyn Fn(&str) -> Option<u16>;

/// The port the site's own config gives its database server, None when it names none. An error when
/// that server is on another computer or its port can't be read: a database of the same name on
/// EnvKit's server is another one. (WordPress and Bedrock write the port in DB_HOST.)
///
/// A socket the config names wins over its host and port, as it does in Laravel and WordPress:
/// `socket_port` is the port of the server EnvKit runs on one. None on Windows, where PHP has none.
fn config_server(root: &std::path::Path, socket_port: Option<SocketPort>) -> Result<Option<u16>, Elsewhere> {
    let Some(db) = crate::sites::doctor::site_database_detail(root).filter(|d| !d.from_url) else { return Ok(None) };
    let env = std::fs::read_to_string(root.join(".env")).map(|t| crate::sites::doctor::env_values(&t)).unwrap_or_default();
    let host = match db.source {
        "wp-config.php" => crate::sites::site_clone::wp_define(&std::fs::read_to_string(root.join("wp-config.php")).unwrap_or_default(), "DB_HOST"),
        // (Its reader already refuses another computer's.)
        "config.php" => None,
        _ => env.get("DB_HOST").cloned(),
    };
    let host = host.unwrap_or_default();
    if let Some(port_of) = socket_port.filter(|_| db.engine == "mysql") {
        // `localhost:/tmp/mysql.sock`, `localhost:3306:/tmp/mysql.sock`, or Laravel's own key.
        let in_host = host.find(":/").filter(|i| crate::sites::site_clone::db_host(&host[..*i]).0).map(|i| host[i + 1..].trim());
        let own_key = env.get("DB_SOCKET").map(|s| s.trim()).filter(|_| db.source == ".env");
        if let Some(s) = in_host.or(own_key).filter(|s| !s.is_empty()) {
            return port_of(s).map(Some).ok_or_else(|| Elsewhere::Socket(s.into()));
        }
    }
    let (local, host_port) = crate::sites::site_clone::db_host(&host);
    if !local {
        return Err(Elsewhere::Host(host));
    }
    let named = env.get("DB_PORT").map(|p| p.trim()).filter(|p| !p.is_empty() && db.source == ".env");
    match (named, db.port) {
        (Some(p), None) if db.engine != "mysql" || host_port.is_none() => Err(Elsewhere::Port(p.into())),
        (_, port) => Ok(port.or(host_port)),
    }
}

fn engine_id(engine: &str) -> Result<&'static str, String> {
    match engine {
        "mariadb" | "mysql" => Ok("mariadb"),
        "postgres" => Ok("postgres"),
        "mongodb" => Ok("mongodb"),
        _ => Err(format!("unknown database engine {engine:?}")),
    }
}

/// `instance` as a version EnvKit runs. The main server only for None, "" and its own version:
/// a version EnvKit doesn't know is an error, or a drop would land on the wrong server.
fn pick(cfg: &Config, active: Option<&str>, engine: &str, instance: Option<&str>) -> Result<DbServer, String> {
    let engine = engine_id(engine)?;
    let main = DbServer { unit: engine.into(), engine, ports: cfg.ports.clone(), instance: None };
    let Some(v) = instance.filter(|v| !v.is_empty()) else { return Ok(main) };
    if engine != "mariadb" {
        return Err(format!("Only MySQL and MariaDB run a second version, so {v} can't be a {engine} server."));
    }
    if active == Some(v) {
        return Ok(main);
    }
    let label = crate::databases::mysql_instances::engine_label(v);
    let Some(i) = cfg.mysql_instances.get(v) else { return Err(format!("{label} {v} is not set up in EnvKit.")) };
    if i.port == cfg.ports.mysql || cfg.mysql_instances.values().filter(|o| o.port == i.port).count() > 1 {
        return Err(format!("{label} {v} has the same port ({}) as another MySQL/MariaDB server in EnvKit, so it isn't clear which one would answer.", i.port));
    }
    Ok(DbServer { unit: crate::databases::mysql_instances::unit(v), engine, ports: Ports { mysql: i.port, ..cfg.ports.clone() }, instance: Some(v.into()) })
}

/// Which MySQL/MariaDB a port is, for `db.rs`.
pub(crate) fn server_on(cfg: &Config, port: u16) -> Option<MysqlOn> {
    if port == cfg.ports.mysql {
        return Some(MysqlOn::Main);
    }
    let mut on = cfg.mysql_instances.iter().filter(|(_, i)| i.port == port).map(|(v, _)| v);
    Some(match (on.next(), on.next()) {
        (Some(v), None) => MysqlOn::Extra(v.clone()),
        _ => MysqlOn::Unknown,
    })
}

/// What a drop does on the server, so its order can be tested without one.
trait DropSteps {
    /// Whether the database is there. A server that can't say is an error.
    fn exists(&self) -> Result<bool, String>;
    /// Snapshots the database: the snapshot's id.
    fn copy(&self) -> Result<String, String>;
    fn drop(&self) -> Result<(), String>;
}

fn drop_steps(on: &dyn DropSteps, snapshot_first: bool) -> Result<Option<String>, String> {
    // (A database that is already gone has nothing to keep: a drop of it is done, as before.)
    let copy = if snapshot_first { on.exists().and_then(|there| there.then(|| on.copy()).transpose()).map_err(|e| format!("The snapshot failed, so nothing was dropped: {e}"))? } else { None };
    on.drop().map_err(|e| copy.iter().fold(e, |e, id| format!("{e} A snapshot was kept: {id}.")))?;
    Ok(copy)
}

struct OnServer<'a> {
    data: &'a crate::DataDir,
    server: &'a DbServer,
    name: &'a str,
}

impl DropSteps for OnServer<'_> {
    fn exists(&self) -> Result<bool, String> {
        crate::databases::db_snapshots::database_exists(self.data, &self.server.ports, self.server.engine, self.name)
    }

    fn copy(&self) -> Result<String, String> {
        let made = crate::databases::db_snapshots::create_before_drop(self.data, &self.server.ports, self.server.engine, self.name)?;
        made["id"].as_str().map(str::to_string).ok_or_else(|| "it has no id".into())
    }

    fn drop(&self) -> Result<(), String> {
        crate::databases::db::run(self.data, &self.server.ports, self.server.engine, "drop", Some(self.name)).map(|_| ())
    }
}

impl Engine {
    /// The server `instance` names (see [`pick`]).
    pub(crate) fn db_server(&self, engine: &str, instance: Option<&str>) -> Result<DbServer, String> {
        pick(&self.config.get(), self.active_mysql_version().as_deref(), engine, instance)
    }

    pub(crate) fn running_db_server(&self, engine: &str, instance: Option<&str>) -> Result<DbServer, String> {
        let server = self.db_server(engine, instance)?;
        if self.supervisor.status(&server.unit).map(|s| s.state) != Some(State::Running) {
            return Err(self.not_running(&server));
        }
        Ok(server)
    }

    /// The server as the user knows it: `MySQL 8.0.44`, `PostgreSQL`.
    pub(crate) fn db_server_name(&self, server: &DbServer) -> String {
        match server.engine {
            "postgres" => "PostgreSQL".into(),
            "mongodb" => "MongoDB".into(),
            _ => match server.instance.clone().or_else(|| self.active_mysql_version()) {
                Some(v) => format!("{} {v}", crate::databases::mysql_instances::engine_label(&v)),
                None => "MySQL/MariaDB".into(),
            },
        }
    }

    /// Whose snapshots a server's page has.
    pub(crate) fn snapshot_scope(&self, server: &DbServer) -> crate::databases::db_snapshots::Scope {
        if server.engine != "mariadb" {
            return Default::default();
        }
        crate::databases::db_snapshots::Scope { instance: server.instance.clone(), main: self.active_mysql_version(), extras: self.config.get().mysql_instances.keys().cloned().collect() }
    }

    /// The databases a server has snapshots of (`db_snapshots::databases`), running or not.
    pub async fn db_snapshot_databases(&self, engine: &str, instance: Option<&str>) -> Result<Value, String> {
        let server = self.db_server(engine, instance)?;
        if server.engine == "mongodb" {
            return Ok(serde_json::json!([]));
        }
        let (data, on) = (self.data.clone(), self.snapshot_scope(&server));
        tokio::task::spawn_blocking(move || crate::databases::db_snapshots::databases(&data, &on, server.engine)).await.map_err(|e| e.to_string())?
    }

    /// Databases → list, create, drop, on the main server or a version running next to it.
    pub async fn db_on(&self, action: &str, engine: &str, name: Option<&str>, instance: Option<&str>) -> Result<Value, String> {
        // (MongoDB has a rule of its own; a drop's is `db::run`'s.)
        if let Some(n) = name.filter(|_| action == "create" && engine != "mongodb") {
            crate::databases::db::validate_name(n)?;
        }
        let server = self.running_db_server(engine, instance)?;
        if server.engine == "mongodb" {
            return self.mongo_db(action, name).await;
        }
        let (data, on) = (self.data.clone(), server.clone());
        let (action, name) = (action.to_string(), name.map(str::to_string));
        self.on_running_server(&server, move || crate::databases::db::run(&data, &on.ports, on.engine, &action, name.as_deref())).await
    }

    /// Has `unit` up for work that goes on after this call, a new site for one. One that runs is
    /// asked for as well: a backup that started it for itself sees by that ([`leave`]) that it is
    /// wanted, and leaves it up.
    pub(crate) async fn want_up(&self, unit: &str) -> Result<(), String> {
        self.supervisor.start_up(unit).await.map(|_| ())
    }

    /// The use of `server` ([`Users`]).
    fn use_of(&self, server: &DbServer) -> std::sync::Arc<tokio::sync::Mutex<InUse>> {
        self.db_users_of.0.guard().entry(server.unit.clone()).or_default().clone()
    }

    /// Has `server` up until [`Self::leave_db_server`]: a stopped one is started, and stopped again
    /// after its last user, unless the user started it meanwhile. What Start all brings up
    /// (`autostart`) stays as it is.
    pub(crate) async fn enter_db_server(&self, server: &DbServer) -> Result<(), String> {
        enter(&Running { engine: self, server }, &self.use_of(server), true).await
    }

    pub(crate) async fn leave_db_server(&self, server: &DbServer) {
        leave(&Running { engine: self, server }, &self.use_of(server)).await;
    }

    /// Runs `work` with the server up ([`Self::enter_db_server`]), also when `work` fails.
    async fn with_db_server<T>(&self, server: &DbServer, work: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
        self.enter_db_server(server).await?;
        let r = work.await;
        self.leave_db_server(server).await;
        r
    }

    /// `envkit snapshot`: a snapshot of every database on a server, which is started for it when it
    /// is stopped. One that can't be copied doesn't keep the others from it. `keep`: how many
    /// copies of this `job` stay of each database. `{server, done: [name], failed: [{name, error}],
    /// deleted}`.
    pub async fn db_snapshot_all(&self, engine: &str, instance: Option<&str>, keep: Option<usize>, job: Option<&str>) -> Result<Value, String> {
        let server = self.db_server(engine, instance)?;
        if server.engine == "mongodb" {
            return Err("Snapshots support MySQL/MariaDB and PostgreSQL only.".into());
        }
        if keep == Some(0) {
            return Err("The number of snapshots to keep must be 1 or more.".into());
        }
        let label = self.db_server_name(&server);
        if !self.can_start_db_server(&server) {
            return Err(format!("{label} is not installed in EnvKit."));
        }
        self.with_db_server(&server, async {
            let names: Vec<String> = serde_json::from_value(self.db_on("list", server.engine, None, server.instance.as_deref()).await?).map_err(|e| e.to_string())?;
            let (data, on, scope, job) = (self.data.clone(), server.clone(), self.snapshot_scope(&server), job.map(str::to_string));
            let copies = move || {
                let (mut done, mut failed, mut deleted) = (vec![], vec![], 0);
                for name in names {
                    match crate::databases::db_snapshots::create_scheduled(&data, &on.ports, &scope, on.engine, &name, keep, job.as_deref()) {
                        Ok((gone, wrong)) => {
                            deleted += gone;
                            failed.extend(wrong.map(|error| serde_json::json!({ "name": name, "error": error })));
                            done.push(name);
                        }
                        Err(error) => failed.push(serde_json::json!({ "name": name, "error": error })),
                    }
                }
                Ok(serde_json::json!({ "server": label, "done": done, "failed": failed, "deleted": deleted }))
            };
            self.on_running_server(&server, copies).await
        })
        .await
    }

    /// Runs `work` on a server that is running, which stays up until it is done.
    pub(crate) async fn on_running_server<T: Send + 'static>(&self, server: &DbServer, work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
        let (unit, used) = (Running { engine: self, server }, self.use_of(server));
        if enter(&unit, &used, false).await.is_err() {
            return Err(self.not_running(server));
        }
        let r = tokio::task::spawn_blocking(work).await.map_err(|e| e.to_string()).and_then(|r| r);
        let r = self.server_gone_check(&server.unit, server.port(), r).await;
        leave(&unit, &used).await;
        self.newer_macos_answer(r)
    }

    fn not_running(&self, server: &DbServer) -> String {
        format!("{} is not running; start it first", self.db_server_name(server))
    }

    /// The server a site's database is on: `port` from its config (None: the main one). One that
    /// EnvKit doesn't run is refused, never taken for the main server. `own_tools` ends the message.
    pub(crate) fn site_db_server(&self, site: &str, engine: &str, port: Option<u16>, own_tools: &str) -> Result<DbServer, String> {
        let Some(port) = port else { return self.db_server(engine, None) };
        let label = if engine == "mysql" { "MySQL/MariaDB" } else { "PostgreSQL" };
        self.db_server_by_port(engine, port)?.ok_or_else(|| format!("{site}'s database is on port {port}, which is not a {label} server EnvKit runs — {own_tools}."))
    }

    /// [`config_server`] for the site in `root`.
    pub(crate) fn site_config_server(&self, root: &std::path::Path) -> Result<Option<u16>, Elsewhere> {
        let port_of = |s: &str| crate::databases::db::port_of_socket(&self.data, &self.config.get(), s);
        config_server(root, (!cfg!(windows)).then_some(&port_of))
    }

    /// The server EnvKit runs on `port`, None when none of them has it.
    pub(crate) fn db_server_by_port(&self, engine: &str, port: u16) -> Result<Option<DbServer>, String> {
        let main = self.db_server(engine, None)?;
        if main.port() == port {
            return Ok(Some(main));
        }
        if main.engine != "mariadb" {
            return Ok(None);
        }
        let version = self.config.get().mysql_instances.iter().find(|(_, i)| i.port == port).map(|(v, _)| v.clone());
        version.map(|v| self.db_server(engine, Some(&v))).transpose()
    }

    /// Drops a database. With `snapshot_first` a copy is kept in its snapshots, whose id is the
    /// answer, and nothing is dropped when that copy can't be made.
    pub(crate) async fn drop_with_copy(&self, engine: &str, name: &str, instance: Option<&str>, snapshot_first: bool) -> Result<Option<String>, String> {
        let server = self.running_db_server(engine, instance)?;
        if server.engine == "mongodb" {
            if snapshot_first {
                return Err("MongoDB databases can't be snapshotted here.".into());
            }
            return self.mongo_db("drop", Some(name)).await.map(|_| None);
        }
        crate::databases::db::names::check(server.engine, name)?;
        if crate::databases::db_users::is_system_database(server.engine, name) {
            return Err(crate::databases::db::system_drop_refusal(name));
        }
        let (data, on, name) = (self.data.clone(), server.clone(), name.to_string());
        self.on_running_server(&server, move || {
            let _held = crate::databases::db_snapshots::hold(on.engine, &on.ports, &name);
            drop_steps(&OnServer { data: &data, server: &on, name: &name }, snapshot_first)
        })
        .await
    }

    /// How a desktop client reaches a server. A version running next to the main one keeps
    /// root without a password (`db::root_password_for`).
    pub(crate) fn client_conn(&self, engine: &str, database: Option<&str>, instance: Option<&str>) -> Result<Conn, String> {
        let database = database.filter(|d| !d.is_empty()).map(str::to_string);
        if instance.is_some_and(|v| !v.is_empty()) {
            let server = self.db_server(engine, instance)?;
            if server.instance.is_some() {
                return Ok(Conn { engine: engine.into(), host: "127.0.0.1".into(), port: server.port(), user: "root".into(), password: String::new(), database });
            }
        }
        let label = match engine {
            "mysql" => "MySQL",
            "postgres" => "PostgreSQL",
            "mongodb" => "MongoDB",
            _ => return Err(format!("No desktop client is set up for {engine}.")),
        };
        let all = self.db_connections();
        let m = all[engine].as_object().ok_or_else(|| format!("{label} is not installed."))?;
        let s = |f: &str| m.get(f).and_then(Value::as_str).unwrap_or_default().to_string();
        let port = m.get("port").and_then(Value::as_u64).and_then(|p| u16::try_from(p).ok()).unwrap_or_default();
        Ok(Conn { engine: engine.into(), host: s("host"), port, user: s("username"), password: s("password"), database })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn with_instance(tmp: &std::path::Path) -> std::sync::Arc<Engine> {
        let e = crate::test_engine::engine(tmp);
        e.config
            .update(|c| {
                c.ports.mysql = 3306;
                c.mysql_instances.insert("5.7.44".into(), crate::databases::mysql_instances::Instance { port: 3307, autostart: false });
                Ok(())
            })
            .unwrap();
        e
    }

    #[test]
    fn a_database_on_another_server_is_never_looked_for_on_envkits() {
        let tmp = tempfile::tempdir().unwrap();
        let of = |file: &str, text: &str| {
            let _ = std::fs::remove_file(tmp.path().join(".env"));
            std::fs::write(tmp.path().join(file), text).unwrap();
            config_server(tmp.path(), None)
        };
        let elsewhere = |h: &str| Err(Elsewhere::Host(h.into()));
        let laravel = "DB_CONNECTION=mysql\nDB_DATABASE=shop\n";
        assert_eq!(of(".env", laravel), Ok(None));
        assert_eq!(of(".env", &format!("{laravel}DB_HOST=127.0.0.1\nDB_PORT=3307\n")), Ok(Some(3307)));
        assert_eq!(of(".env", &format!("{laravel}DB_HOST=db.example.com\nDB_PORT=3306\n")), elsewhere("db.example.com"));
        assert_eq!(of(".env", &format!("{laravel}DB_PORT=${{FORWARD_DB_PORT}}\n")), Err(Elsewhere::Port("${FORWARD_DB_PORT}".into())));
        // Bedrock and WordPress.
        assert_eq!(of(".env", "DB_NAME=shop\nDB_HOST=localhost:3307\n"), Ok(Some(3307)));
        assert_eq!(of("wp-config.php", "<?php\ndefine( 'DB_NAME', 'shop' );\ndefine( 'DB_HOST', '127.0.0.1:3307' );\n"), Ok(Some(3307)));
        assert_eq!(of("wp-config.php", "<?php\ndefine( 'DB_NAME', 'shop' );\ndefine( 'DB_HOST', 'db.example.com' );\n"), elsewhere("db.example.com"));
    }

    /// Laravel and WordPress use a socket whatever the host and port next to it say. EnvKit writes
    /// none, so one is mostly another server's (Homebrew, DBngin) with a database of its own.
    #[tokio::test]
    async fn a_site_on_a_socket_is_only_on_envkits_server_when_the_socket_is() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        let run = |sock: &str| e.data.run().join(sock).display().to_string();
        let port_of = |s: &str| crate::databases::db::port_of_socket(&e.data, &e.config.get(), s);
        let on = |file: &str, text: String, sockets: bool| {
            let root = tmp.path().join("projects/shop");
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(file), text).unwrap();
            config_server(&root, sockets.then_some(&port_of))
        };
        let laravel = |s: &str| format!("DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=3306\nDB_DATABASE=shop\nDB_SOCKET={s}\n");
        let brew = "/tmp/mysql.sock";
        let other = Err(Elsewhere::Socket(brew.into()));
        assert_eq!(on(".env", laravel(brew), true), other);
        assert_eq!(on(".env", laravel(""), true), Ok(Some(3306)));
        assert_eq!(on(".env", laravel(&run("mysqld.sock")), true), Ok(Some(3306)));
        assert_eq!(on(".env", laravel(&run("mysqld-5.7.44.sock")), true), Ok(Some(3307)));
        assert_eq!(on(".env", laravel(brew), false), Ok(Some(3306)), "Windows: PHP leaves it out");
        assert_eq!(on(".env", laravel(brew).replace("=mysql", "=pgsql"), true), Ok(Some(3306)), "MySQL's only");
        assert_eq!(on("wp-config.php", wp("localhost:/tmp/mysql.sock"), true), other);
        assert_eq!(on("wp-config.php", wp("localhost:3306:/tmp/mysql.sock"), true), other);
        if !cfg!(windows) {
            assert_eq!(on("wp-config.php", wp(&format!("localhost:{}", run("mysqld.sock"))), true), Ok(Some(3306)));
        }
        assert_eq!(on("wp-config.php", wp("localhost:3307"), true), Ok(Some(3307)));
        assert_eq!(on("wp-config.php", wp("db.example.com:/tmp/mysql.sock"), true), Err(Elsewhere::Host("db.example.com:/tmp/mysql.sock".into())));
        assert_eq!(format!("shop: {}", Elsewhere::Socket(brew.into())), "shop: the site's database is reached through the socket /tmp/mysql.sock, which isn't one of EnvKit's servers");
    }

    #[tokio::test]
    async fn extra_version_is_found_by_its_port() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        let on = |engine: &str, port: u16| e.site_db_server("shop", engine, Some(port), "use its tools").map(|s| (s.unit, s.ports.mysql));
        assert_eq!(on("mysql", 3307), Ok(("mysql-5.7.44".into(), 3307)));
        assert_eq!(on("mysql", 3306), Ok(("mariadb".into(), 3306)));
        assert_eq!(e.site_db_server("shop", "mysql", None, "").unwrap().unit, "mariadb");
        assert_eq!(on("mysql", 3399), Err("shop's database is on port 3399, which is not a MySQL/MariaDB server EnvKit runs — use its tools.".into()));
        // A MySQL's port is no PostgreSQL server either.
        assert_eq!(on("postgres", 3307), Err("shop's database is on port 3307, which is not a PostgreSQL server EnvKit runs — use its tools.".into()));
    }

    /// A site called shop whose files are `files`.
    fn site(e: &Engine, root: &std::path::Path, files: &[(&str, &str)]) {
        for (name, text) in files {
            std::fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
            std::fs::write(root.join(name), text).unwrap();
        }
        e.config.add_site(serde_json::from_value(serde_json::json!({ "name": "shop", "root": root })).unwrap()).unwrap();
    }

    fn wp(host: &str) -> String {
        format!("<?php\ndefine( 'DB_NAME', 'shop' );\ndefine( 'DB_HOST', '{host}' );\n")
    }

    #[tokio::test]
    async fn extra_version_backup_never_falls_back_to_the_main_server() {
        for (host, refusal) in [
            ("127.0.0.1:3399", "shop's database is on port 3399, which is not a MySQL/MariaDB server EnvKit runs — back it up with that server's own tools."),
            ("db.example.com", "shop: the site's database server is db.example.com, not EnvKit's — back it up with that server's own tools."),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let e = with_instance(tmp.path());
            site(&e, &tmp.path().join("www/shop"), &[("wp-config.php", &wp(host))]);
            let r = e.backup_site("shop", None).await.unwrap_err();
            assert_eq!(r, refusal, "{host}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn extra_version_backup_leaves_autostart_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        let server = e.site_db_server("shop", "mysql", Some(3307), "").unwrap();
        assert_eq!(e.enter_db_server(&server).await, Err("MySQL 5.7.44 is not installed".into()));
        // Linux has the distribution's one MySQL/MariaDB: an extra version is never installed.
        if cfg!(target_os = "linux") {
            return;
        }
        std::fs::create_dir_all(e.data.root().join("services/mysql/5.7.44/bin")).unwrap();
        for exe in ["mysqld", "mysql"] {
            std::fs::write(e.data.root().join("services/mysql/5.7.44/bin").join(format!("{exe}{}", std::env::consts::EXE_SUFFIX)), "").unwrap();
        }
        assert!(e.enter_db_server(&server).await.is_err());
        assert!(!e.config.get().mysql_instances["5.7.44"].autostart);

        // With a server that starts: on or off with Start all, work that is done and work that
        // fails, the server is stopped again and the setting is what it was.
        crate::test_engine::stand_in(&e, tmp.path(), "mysql-5.7.44").await;
        for autostart in [true, false] {
            e.config.update(|c| { c.mysql_instances.get_mut("5.7.44").unwrap().autostart = autostart; Ok(()) }).unwrap();
            for work in [Ok(7), Err("Lost connection".to_string())] {
                let state = || e.supervisor.status("mysql-5.7.44").unwrap().state;
                let r = e.with_db_server(&server, async { (state() == State::Running).then_some(()).ok_or("not up")?; work.clone() }).await;
                assert_eq!((r, state(), e.config.get().mysql_instances["5.7.44"].autostart), (work, State::Stopped, autostart));
            }
        }
    }

    /// A site that is made, cloned or deleted while a backup has the server up finds it running:
    /// it says that it needs it, or the backup's end stops it in the middle of `migrate`.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_server_somebody_found_running_stays_after_the_backup() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        installed(&e, "mysql", "8.4.3");
        crate::test_engine::program_file(&crate::services::installer::install_dir(&e.data, "mysql", "8.4.3").join("bin").join(format!("mysqld{}", std::env::consts::EXE_SUFFIX)));
        crate::test_engine::stand_in(&e, tmp.path(), "mariadb").await;
        let server = e.db_server("mysql", None).unwrap();
        let state = || e.supervisor.status("mariadb").unwrap().state;
        e.with_db_server(&server, async { Ok(()) }).await.unwrap();
        assert_eq!(state(), State::Stopped, "nobody else wanted it");
        // (Each fails later on: the server is no MySQL. It is about what it asked for before.)
        for who in ["new site", "new Laravel project", "forum"] {
            // (Linux: the distribution's, which can't be made up in a temp folder as above.)
            if who == "new site" && e.installed_mysql_versions().is_empty() {
                eprintln!("SKIP {who}: no MySQL/MariaDB on this computer");
                continue;
            }
            e.enter_db_server(&server).await.unwrap();
            match who {
                "new site" => drop(e.ensure_mysql_db("shop").await),
                "forum" => e.forum_ensure_running("mariadb", "MySQL").await.unwrap(),
                _ => e.ensure_running("db", "mariadb", "MySQL").await.unwrap(),
            }
            e.leave_db_server(&server).await;
            assert_eq!(state(), State::Running, "{who}");
            e.supervisor.stop("mariadb").await.unwrap();
        }
    }

    #[tokio::test]
    async fn extra_version_restore_goes_where_the_restored_site_looks() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        // The site is on the main server now, and was on 5.7 when it was backed up.
        let root = tmp.path().join("www/shop");
        site(&e, &root, &[("wp-config.php", &wp("127.0.0.1:3306"))]);
        let zip = |config: Option<(&str, String)>| {
            use std::io::Write;
            let path = tmp.path().join("b.zip");
            let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
            let manifest = r#"{"databases":[{"name":"shop","engine":"mysql"},{"name":"geo","engine":"postgres"}]}"#;
            for (name, text) in [("manifest.json", manifest), ("db/shop.sql", ""), ("db/geo.sql", "")].into_iter().chain(config.as_ref().map(|(n, t)| (*n, t.as_str()))) {
                z.start_file(name, zip::write::SimpleFileOptions::default()).unwrap();
                z.write_all(text.as_bytes()).unwrap();
            }
            z.finish().unwrap();
            path
        };
        let site = e.config.get().sites[0].clone();
        let units = |r: Result<Vec<DbServer>, String>| r.map(|v| v.into_iter().map(|s| s.unit).collect::<Vec<_>>());
        let on = |units: [&str; 2]| Ok(units.map(String::from).to_vec());
        let on57 = zip(Some(("files/wp-config.php", wp("127.0.0.1:3307"))));
        assert_eq!(units(e.restore_servers(&site, &on57, true).await), on(["mysql-5.7.44", "postgres"]));
        assert_eq!(units(e.restore_servers(&site, &on57, false).await), on(["mariadb", "postgres"]), "its files stay as they are");
        assert_eq!(units(e.restore_servers(&site, &zip(None), true).await), on(["mariadb", "postgres"]));
        // Laravel in core/.
        let laravel = "DB_CONNECTION=mysql\nDB_DATABASE=shop\nDB_PORT=3307\n".to_string();
        assert_eq!(units(e.restore_servers(&site, &zip(Some(("files/core/.env", laravel))), true).await), on(["mysql-5.7.44", "postgres"]));
        let away = zip(Some(("files/wp-config.php", wp("127.0.0.1:3399"))));
        assert!(e.restore_servers(&site, &away, true).await.unwrap_err().starts_with("shop's database is on port 3399, which is not a"));
        assert!(std::fs::read_dir(e.data.run()).unwrap().all(|f| !f.unwrap().file_name().to_string_lossy().starts_with("restore-config-")), "the archive's config is gone again");
    }

    /// A unit that does what it is asked to, and counts it.
    struct FakeUnit {
        state: std::sync::Mutex<State>,
        starts: std::sync::atomic::AtomicU64,
        stops: std::sync::atomic::AtomicU64,
        fails: bool,
    }

    impl FakeUnit {
        fn new(state: State) -> Self {
            Self { state: std::sync::Mutex::new(state), starts: Default::default(), stops: Default::default(), fails: false }
        }

        /// (started, stopped, running)
        fn seen(&self) -> (u64, u64, bool) {
            use std::sync::atomic::Ordering::SeqCst;
            (self.starts.load(SeqCst), self.stops.load(SeqCst), *self.state.guard() == State::Running)
        }
    }

    impl Unit for FakeUnit {
        fn state(&self) -> Option<State> {
            Some(*self.state.guard())
        }
        fn starts(&self) -> u64 {
            self.starts.load(std::sync::atomic::Ordering::SeqCst)
        }
        async fn start(&self) -> Result<(), String> {
            self.starts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            *self.state.guard() = if self.fails { State::Failed } else { State::Running };
            if self.fails { Err("no".into()) } else { Ok(()) }
        }
        async fn stop(&self) {
            self.stops.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.state.guard() = State::Stopped;
        }
    }

    #[tokio::test]
    async fn extra_version_two_users_stop_it_once() {
        let (on, used) = (FakeUnit::new(State::Stopped), tokio::sync::Mutex::default());
        let (a, b) = tokio::join!(enter(&on, &used, true), enter(&on, &used, true));
        assert_eq!((a, b, on.seen()), (Ok(()), Ok(()), (1, 0, true)));
        leave(&on, &used).await;
        assert_eq!(on.seen(), (1, 0, true), "one still works on it");
        leave(&on, &used).await;
        assert_eq!(on.seen(), (1, 1, false));

        // The user asked for it meanwhile (Start, Start all, a site that needs it): it stays.
        enter(&on, &used, true).await.unwrap();
        on.start().await.unwrap();
        leave(&on, &used).await;
        assert_eq!(on.seen(), (3, 1, true));

        // One that ran before, or was on its way up, is not ours to stop.
        // (One that is being stopped is: it ends as the user asked.)
        let (on, used) = (FakeUnit::new(State::Stopping), tokio::sync::Mutex::default());
        enter(&on, &used, true).await.unwrap();
        leave(&on, &used).await;
        assert_eq!(on.seen(), (1, 1, false));
        for state in [State::Running, State::Starting] {
            let (on, used) = (FakeUnit::new(state), tokio::sync::Mutex::default());
            enter(&on, &used, true).await.unwrap();
            leave(&on, &used).await;
            assert_eq!(on.seen().1, 0, "{state:?}");
        }
    }

    #[tokio::test]
    async fn extra_version_that_cannot_start_is_left_stopped() {
        let (on, used) = (FakeUnit { fails: true, ..FakeUnit::new(State::Stopped) }, tokio::sync::Mutex::default());
        assert_eq!(enter(&on, &used, true).await, Err("no".into()));
        assert_eq!((on.seen(), used.lock().await.users), ((1, 1, false), 0));
        // Work that only wants a running server never starts one.
        let on = FakeUnit::new(State::Stopped);
        assert!(enter(&on, &used, false).await.is_err());
        assert_eq!(on.seen(), (0, 0, false));
    }

    #[tokio::test]
    async fn an_unknown_instance_is_never_the_main_server() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        let own = e.db_server("mysql", Some("5.7.44")).unwrap();
        assert_eq!((own.unit.as_str(), own.port(), own.instance.as_deref()), ("mysql-5.7.44", 3307, Some("5.7.44")));
        for main in [None, Some("")] {
            let s = e.db_server("mariadb", main).unwrap();
            assert_eq!((s.unit.as_str(), s.port(), s.instance), ("mariadb", 3306, None));
        }
        assert_eq!(e.db_server("mariadb", Some("9.9")).unwrap_err(), "MySQL 9.9 is not set up in EnvKit.");
        assert!(e.db_server("postgres", Some("5.7.44")).is_err() && e.db_server("mongodb", Some("5.7.44")).is_err());
        // Every way in answers the same, and never that the main server isn't running.
        let no = "MySQL 9.9 is not set up in EnvKit.";
        assert_eq!(e.db_on("drop", "mariadb", Some("shop"), Some("9.9")).await.unwrap_err(), no);
        assert_eq!(e.db_users("delete", "mariadb", Some("ann"), Value::Null, Some("9.9")).await.unwrap_err(), no);
        assert_eq!(e.db_files("list", "mariadb", "shop", Value::Null, Some("9.9")).await.unwrap_err(), no);
        assert_eq!(e.db_on("drop", "mariadb", Some("shop"), Some("5.7.44")).await.unwrap_err(), "MySQL 5.7.44 is not running; start it first");
        let on = |port| server_on(&e.config.get(), port).unwrap();
        assert_eq!((on(3306), on(3307), on(3308)), (MysqlOn::Main, MysqlOn::Extra("5.7.44".into()), MysqlOn::Unknown));
        // Two servers on one port: whichever answers would be a guess.
        e.config.update(|c| { c.ports.mysql = 3307; Ok(()) }).unwrap();
        assert!(e.db_server("mariadb", Some("5.7.44")).unwrap_err().contains("same port (3307)"));
    }

    /// Every op refuses an instance it can't read (a number, a list) and an unknown one.
    #[tokio::test]
    async fn no_database_op_drops_the_instance_it_was_given() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        let base = json!({ "engine": "mysql", "name": "shop", "database": "shop", "id": "20261107-041500", "path": "x.sql", "clientId": "tableplus", "input": {}, "patch": {} });
        let ops: Vec<_> = crate::api::ops::OPS.iter().filter(|o| (o.name.starts_with("db.") && o.name != "db.openSnapshotsFolder") || o.name == "databases.openClient").collect();
        assert_eq!(ops.len(), 18, "{:?}", ops.iter().map(|o| o.name).collect::<Vec<_>>());
        for op in ops {
            assert!(op.params.contains(&"instance?"), "{} takes instance", op.name);
            for (bad, want) in [(json!("9.9"), "MySQL 9.9 is not set up in EnvKit."), (json!(5.7), "instance")] {
                let mut p = base.clone();
                p["instance"] = bad;
                let err = crate::api::ops::dispatch(&e, op.name, p).await.unwrap_err().message;
                assert!(err.contains(want), "{}: {err}", op.name);
            }
        }
    }

    /// `(database, id, sidecar)` as files under `snapshots/<engine>/<folder>`.
    fn put(e: &Engine, engine: &str, folder: &str, id: &str, side: Value, dump: &str) {
        let dir = e.data.root().join("snapshots").join(engine).join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{id}.sql")), dump).unwrap();
        let mut full = json!({ "version": 1, "createdAt": "2026-12-01T10:00:00.000Z" });
        full.as_object_mut().unwrap().extend(side.as_object().unwrap().clone());
        std::fs::write(dir.join(format!("{id}.json")), full.to_string()).unwrap();
    }

    fn installed(e: &Engine, id: &str, version: &str) {
        std::fs::create_dir_all(crate::services::installer::install_dir(&e.data, id, version).join("bin")).unwrap();
        crate::services::installer::set_active(&e.data, id, version).unwrap();
    }

    async fn ids(e: &Engine, engine: &str, database: &str, instance: Option<&str>) -> Vec<String> {
        let l = e.db_files("list", engine, database, Value::Null, instance).await.unwrap();
        l.as_array().unwrap().iter().map(|s| s["id"].as_str().unwrap().to_string()).collect()
    }

    /// Every snapshot is on one server's page: its own while EnvKit runs that version, else the
    /// main server's. 1.0.15 wrote no version for the main server; its dump says it.
    #[tokio::test]
    #[cfg_attr(target_os = "linux", ignore = "about several MySQL versions; Linux has the distribution's one")]
    async fn a_snapshot_is_always_listed_and_says_its_version() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        installed(&e, "mysql", "8.0.44");
        let (gone, side, old, now) = ("20261201-100000", "20261201-100001", "20261201-100002", "20261201-100003");
        put(&e, "mysql", "shop", gone, json!({ "instance": "5.6.51" }), "-- MySQL dump");
        put(&e, "mysql", "shop", side, json!({ "instance": "5.7.44" }), "-- MySQL dump");
        // Taken when 11.4.2 was the main server; now 8.0.44 is.
        put(&e, "mysql", "shop", old, json!({}), "/*M!999999\\- enable the sandbox mode */ \n-- MariaDB dump 10.19-11.4.2-MariaDB, for Win64 (AMD64)\n--\n-- Host: 127.0.0.1    Database: shop\n-- ------------------------------------------------------\n-- Server version\t11.4.2-MariaDB\n");
        put(&e, "mysql", "shop", now, json!({ "server": "8.0.44" }), "-- MySQL dump");
        assert_eq!(ids(&e, "mysql", "shop", None).await, [now, old, gone]);
        assert_eq!(ids(&e, "mysql", "shop", Some("5.7.44")).await, [side]);
        let l = e.db_files("list", "mysql", "shop", Value::Null, None).await.unwrap();
        assert_eq!([&l[0]["from"], &l[1]["from"], &l[2]["from"]], [&json!("MySQL 8.0.44"), &json!("MariaDB 11.4.2"), &json!("MySQL 5.6.51")]);

        put(&e, "mysql", "blog", gone, json!({}), "");
        std::fs::create_dir_all(e.data.root().join("snapshots/mysql/none")).unwrap();
        let names = e.db_snapshot_databases("mysql", None).await.unwrap();
        assert_eq!([&names[0]["database"], &names[1]["database"], &names[1]["count"], &names[2]], [&json!("blog"), &json!("shop"), &json!(3), &Value::Null]);

        // 11.4.2 comes back as an extra version: its snapshot is on its page again, and only there.
        e.config.update(|c| { c.mysql_instances.insert("11.4.2".into(), crate::databases::mysql_instances::Instance { port: 3308, autostart: false }); Ok(()) }).unwrap();
        assert_eq!(ids(&e, "mysql", "shop", None).await, [now, gone]);
        assert_eq!(ids(&e, "mysql", "shop", Some("11.4.2")).await, [old]);
        // 5.7.44 is uninstalled.
        e.config.update(|c| { c.mysql_instances.remove("5.7.44"); Ok(()) }).unwrap();
        assert_eq!(ids(&e, "mysql", "shop", None).await, [now, side, gone]);
        e.db_files("delete", "mysql", "shop", json!({ "id": side }), None).await.unwrap();
        // No main version is left: the ones of nobody are on the page that is there.
        std::fs::remove_dir_all(crate::services::installer::install_dir(&e.data, "mysql", "8.0.44")).unwrap();
        assert_eq!(ids(&e, "mysql", "shop", Some("11.4.2")).await, [now, old, gone]);
    }

    /// `Shop` and `shop` are two PostgreSQL databases with one folder on Windows and macOS.
    #[tokio::test]
    async fn a_postgres_snapshot_is_only_its_own_databases() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        put(&e, "postgres", "shop", "20261201-100000", json!({ "database": "Shop" }), "--\n-- PostgreSQL database dump\n--\n\n-- Dumped from database version 18.4\n");
        assert!(ids(&e, "postgres", "shop", None).await.is_empty());
        let err = e.db_files("delete", "postgres", "shop", json!({ "id": "20261201-100000" }), None).await;
        assert!(err.is_ok() && e.data.root().join("snapshots/postgres/shop/20261201-100000.sql").is_file(), "{err:?}");
    }

    struct Fake {
        dropped: Result<(), String>,
        there: Result<bool, String>,
        copy: Result<String, String>,
        did: std::cell::RefCell<Vec<&'static str>>,
    }
    impl DropSteps for Fake {
        fn exists(&self) -> Result<bool, String> {
            self.there.clone()
        }
        fn copy(&self) -> Result<String, String> {
            self.did.borrow_mut().push("copy");
            self.copy.clone()
        }
        fn drop(&self) -> Result<(), String> {
            self.did.borrow_mut().push("drop");
            self.dropped.clone()
        }
    }

    #[test]
    fn snapshot_first_a_failed_copy_drops_nothing() {
        let run = |there: Result<bool, String>, copy: Result<String, String>, first: bool| {
            let f = Fake { there, copy, dropped: Ok(()), did: Default::default() };
            let r = drop_steps(&f, first);
            (r, f.did.into_inner())
        };
        let id = || Ok("20261224-101500".to_string());
        assert_eq!(run(Ok(true), Err("disk full".into()), true), (Err("The snapshot failed, so nothing was dropped: disk full".into()), vec!["copy"]));
        assert_eq!(run(Ok(true), id(), true), (Ok(Some("20261224-101500".into())), vec!["copy", "drop"]));
        // Not knowing whether it is there is no reason to drop it without a copy.
        assert_eq!(run(Err("no answer".into()), id(), true), (Err("The snapshot failed, so nothing was dropped: no answer".into()), vec![]));
        assert_eq!(run(Ok(false), id(), true), (Ok(None), vec!["drop"]));
        assert_eq!(run(Ok(true), id(), false), (Ok(None), vec!["drop"]));
        // The copy of a drop that failed stays, and the error names it.
        let f = Fake { there: Ok(true), copy: id(), dropped: Err("shop is in use.".into()), did: Default::default() };
        assert_eq!(drop_steps(&f, true).unwrap_err(), "shop is in use. A snapshot was kept: 20261224-101500.");
    }

    #[tokio::test]
    async fn snapshot_first_is_a_plain_yes_or_no() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        let p = json!({ "engine": "mariadb", "name": "shop", "snapshotFirst": "true" });
        assert!(crate::api::ops::dispatch(&e, "db.drop", p).await.unwrap_err().message.contains("snapshotFirst"));
    }

    #[tokio::test]
    async fn a_client_opens_on_the_instances_port() {
        let tmp = tempfile::tempdir().unwrap();
        let e = with_instance(tmp.path());
        e.config.update(|c| { c.mysql_root_password = Some("main-only".into()); Ok(()) }).unwrap();
        let c = e.client_conn("mysql", Some("shop"), Some("5.7.44")).unwrap();
        assert_eq!((c.host.as_str(), c.port, c.user.as_str(), c.password.as_str(), c.database.as_deref()), ("127.0.0.1", 3307, "root", "", Some("shop")));
        assert_eq!(e.client_conn("mysql", None, Some("9.9")).err().unwrap(), "MySQL 9.9 is not set up in EnvKit.");
    }
}
