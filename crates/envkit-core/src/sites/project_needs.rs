//! What a project folder needs before it can run (the first-run wizard's "I have a project on
//! this computer"): read from its own files, nothing is changed.

use std::path::Path;

use serde_json::{json, Value};

use crate::sites::doctor::{composer_requirements, env_values, node_modules_missing, site_database_with_source};

/// One thing to have installed: the wizard's tool id, the project file that asks for it, the
/// version to install when the project limits it, and (databases, Redis) the port its config names.
#[derive(Debug, Clone, PartialEq)]
struct Need {
    id: &'static str,
    from: Option<String>,
    version: Option<String>,
    /// PHP only: a version that fits the project is installed already.
    installed: Option<bool>,
    port: Option<u16>,
}

/// The PHP versions to choose from: installed ones first, then what EnvKit can install.
pub struct PhpVersions<'a> {
    pub installed: &'a [String],
    pub offered: &'a [String],
    pub offered_default: Option<&'a str>,
}

/// The version the project needs (None = the default does) and whether it is installed. A site
/// runs on the newest installed PHP unless told otherwise, so that one is the default here.
fn php_for(php: &PhpVersions, constraint: Option<&str>) -> (Option<String>, bool) {
    use crate::sites::laravel_setup::pick_existing_php;
    let current = php.installed.last().map(|v| v.as_str());
    if let Some(v) = pick_existing_php(php.installed, current, constraint) {
        return (Some(v).filter(|v| Some(v.as_str()) != current), true);
    }
    match pick_existing_php(php.offered, php.offered_default, constraint) {
        // With another PHP installed the version is always named: "the default" would be that one.
        Some(v) => (Some(v).filter(|v| current.is_some() || Some(v.as_str()) != php.offered_default), false),
        // Nothing EnvKit has fits: whatever is installed has to do.
        None => (None, current.is_some()),
    }
}

fn need(id: &'static str, from: Option<&str>) -> Need {
    Need { id, from: from.map(str::to_string), version: None, installed: None, port: None }
}

fn is_local(host: Option<&String>) -> bool {
    host.is_none_or(|h| matches!(h.trim(), "" | "127.0.0.1" | "localhost" | "::1"))
}

/// The first of `names` that is a file in `dir`.
fn first_file<'a>(dir: &Path, names: &[&'a str]) -> Option<&'a str> {
    names.iter().find(|n| dir.join(n).is_file()).copied()
}

fn needs(root: &Path, framework: &str, php_versions: &PhpVersions) -> Vec<Need> {
    let app = crate::sites::framework::site_app_dir(framework, root, crate::sites::framework::subfolder_laravel_docroot(root).as_deref());
    let mut out = vec![];
    let composer = app.join("composer.json").is_file();
    let python = first_file(root, &["requirements.txt", "pyproject.toml", "manage.py", "Pipfile"]);
    let go = first_file(root, &["go.mod"]);
    let rust = first_file(root, &["Cargo.toml"]);
    let has_php = composer || first_file(root, &["index.php", "public/index.php"]).is_some();
    // `generic` is also what a folder of plain HTML, Python or Go reads as: PHP only when it has some.
    if crate::sites::framework::uses_php(framework) && (framework != "generic" || has_php) {
        let (constraint, _) = composer_requirements(&app);
        let mut php = need("php", composer.then_some("composer.json"));
        let (version, installed) = php_for(php_versions, constraint.as_deref());
        (php.version, php.installed) = (version, Some(installed));
        out.push(php);
        if composer {
            out.push(need("composer", Some("composer.json")));
        }
    }
    let env_file = first_file(&app, &[".env", ".env.example"]);
    let env = env_file.and_then(|f| std::fs::read_to_string(app.join(f)).ok()).map(|t| env_values(&t)).unwrap_or_default();
    let db = site_database_with_source(&app).map(|(engine, _, port, from)| (if engine == "postgres" { "postgres" } else { "mysql" }, port, from.to_string()));
    let db = db.or_else(|| {
        let engine = match env.get("DB_CONNECTION").map(|s| s.as_str())? {
            "mysql" | "mariadb" => "mysql",
            "pgsql" => "postgres",
            _ => return None,
        };
        Some((engine, env.get("DB_PORT").and_then(|p| p.parse().ok()), env_file.unwrap_or(".env").to_string()))
    });
    let db = db.or_else(|| (framework == "wordpress").then(|| ("mysql", None, "wp-config.php".to_string())));
    if let Some((id, port, from)) = db.filter(|_| is_local(env.get("DB_HOST"))) {
        out.push(Need { id, from: Some(from), version: None, installed: None, port: Some(port.unwrap_or(if id == "postgres" { 5432 } else { 3306 })) });
    }
    let on_redis = ["CACHE_STORE", "CACHE_DRIVER", "SESSION_DRIVER", "QUEUE_CONNECTION"].iter().any(|k| env.get(*k).is_some_and(|v| v == "redis"));
    if on_redis && is_local(env.get("REDIS_HOST")) {
        out.push(Need { port: Some(env.get("REDIS_PORT").and_then(|p| p.parse().ok()).unwrap_or(6379)), ..need("redis", env_file) });
    }
    if app.join("package.json").is_file() {
        out.push(need("nodejs", Some("package.json")));
    }
    if python.is_some() {
        out.push(need("python", python));
    }
    if go.is_some() {
        out.push(need("go", go));
    }
    if rust.is_some() {
        out.push(need("rust", rust));
    }
    out
}

/// `projects.inspect`. `held(port)`: a program already listens there (the user's own MySQL, a
/// Laragon left running), so the project may already have that server.
pub fn inspect(root: &Path, php_versions: &PhpVersions, held: &dyn Fn(u16) -> bool) -> Result<Value, String> {
    if root.is_file() {
        // A project's .zip dropped on "drop it here". The wizard words this one itself
        // (onboarding-plan.ts droppedFileName) and it isn't reported (error_report.rs).
        let name = root.file_name().unwrap_or(root.as_os_str()).to_string_lossy();
        return Err(format!("\"{name}\" is a file, not a folder. Choose the project's folder; extract an archive first."));
    }
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    let framework = crate::sites::framework::detect(root);
    let app = crate::sites::framework::site_app_dir(framework, root, crate::sites::framework::subfolder_laravel_docroot(root).as_deref());
    let list: Vec<Value> = needs(root, framework, php_versions)
        .into_iter()
        .map(|n| json!({ "id": n.id, "from": n.from, "version": n.version, "installed": n.installed, "port": n.port, "running": n.port.is_some_and(held) }))
        .collect();
    Ok(json!({
        "path": root,
        "framework": framework,
        // Names a `generic` folder: plain PHP, CodeIgniter, Symfony… or static files.
        "stack": crate::sites::php_stack::detect_php_stack(root),
        "needs": list,
        "composerInstall": app.join("composer.json").is_file() && !app.join("vendor").join("autoload.php").is_file(),
        "npmInstall": node_modules_missing(&app),
        // Something to show: a known project, or a folder with a first page.
        "page": framework != "generic" || ["index.html", "index.htm", "index.php", "public/index.php", "public/index.html"].iter().any(|f| root.join(f).is_file()),
        "empty": std::fs::read_dir(root).map(|mut d| d.next().is_none()).unwrap_or(false),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let p = d.path().join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        d
    }

    fn look(files: &[(&str, &str)]) -> Value {
        look_with(files, &[])
    }

    fn look_with(files: &[(&str, &str)], installed: &[&str]) -> Value {
        let d = project(files);
        let installed: Vec<String> = installed.iter().map(|v| v.to_string()).collect();
        let php = ["8.5.1", "8.4.9", "8.2.30", "7.4.33"].map(String::from);
        inspect(d.path(), &PhpVersions { installed: &installed, offered: &php, offered_default: Some("8.5.1") }, &|p| p == 3307).unwrap()
    }

    fn ids(v: &Value) -> Vec<&str> {
        v["needs"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap()).collect()
    }

    const COMPOSER: &str = r#"{"require":{"php":"^8.2","laravel/framework":"^12.0"}}"#;

    #[test]
    fn a_dropped_file_is_named_and_not_reported() {
        // It was "Error occurred in handler for
        // 'envkit:projects:inspect': Error: ~\Documents\my-shop-main.zip is not a folder".
        let d = project(&[("my-shop-main.zip", "PK")]);
        let php = PhpVersions { installed: &[], offered: &[], offered_default: None };
        let why = inspect(&d.path().join("my-shop-main.zip"), &php, &|_| false).unwrap_err();
        assert_eq!(why, "\"my-shop-main.zip\" is a file, not a folder. Choose the project's folder; extract an archive first.");
        assert!(crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:projects:inspect': Error: {why}")));
        // A folder that isn't there is still reported.
        let gone = inspect(&d.path().join("gone"), &php, &|_| false).unwrap_err();
        assert!(gone.ends_with("gone is not a folder"), "{gone}");
        assert!(!crate::app::error_report::is_benign(&format!("Error occurred in handler for 'envkit:projects:inspect': Error: {gone}")));
    }

    #[test]
    fn a_laravel_project_names_its_stack() {
        let v = look(&[("artisan", ""), ("bootstrap/app.php", ""), ("composer.json", COMPOSER), ("package.json", r#"{"devDependencies":{"vite":"7"}}"#), (".env", "DB_CONNECTION=mysql\nDB_HOST=127.0.0.1\nDB_PORT=3307\nDB_DATABASE=shop\nCACHE_STORE=redis\n")]);
        assert_eq!(v["framework"], "laravel");
        assert_eq!(ids(&v), ["php", "composer", "mysql", "redis", "nodejs"]);
        // The default PHP fits, so no version is asked for; the user's own MySQL already answers.
        assert_eq!(v["needs"][0]["version"], Value::Null);
        assert_eq!((v["needs"][2]["running"].clone(), v["needs"][2]["from"].clone()), (json!(true), json!(".env")));
        assert_eq!((v["composerInstall"].clone(), v["npmInstall"].clone()), (json!(true), json!(true)));
    }

    /// The wizard called a plain PHP folder a "Static project": `generic` alone doesn't say.
    #[test]
    fn a_plain_php_folder_is_not_static() {
        let kind = |files: &[(&str, &str)]| {
            let v = look(files);
            (v["framework"].clone(), v["stack"]["id"].clone())
        };
        assert_eq!(kind(&[("index.php", "<?php")]), (json!("generic"), json!("php")));
        assert_eq!(kind(&[("index.html", "<p>")]), (json!("generic"), json!("static")));
    }

    #[test]
    fn an_older_project_gets_a_php_that_fits() {
        let v = look(&[("composer.json", r#"{"require":{"php":"~8.2.0"}}"#), ("index.php", "")]);
        assert_eq!(v["needs"][0]["version"], "8.2.30");
    }

    /// With only PHP 8.5 installed, a `~8.3.0` project must not read as "PHP ready": Composer
    /// refuses it.
    #[test]
    fn an_installed_php_counts_only_when_it_fits() {
        let old = [("composer.json", r#"{"require":{"php":"~8.2.0"}}"#), ("index.php", "")];
        let php = |v: Value| (v["needs"][0]["installed"].clone(), v["needs"][0]["version"].clone());
        assert_eq!(php(look_with(&old, &["8.5.1"])), (json!(false), json!("8.2.30")));
        assert_eq!(php(look_with(&old, &["8.2.10", "8.5.1"])), (json!(true), json!("8.2.10")), "an older one is there");
        assert_eq!(php(look_with(&old, &["8.2.10"])), (json!(true), Value::Null));
        let any = [("composer.json", COMPOSER), ("index.php", "")];
        assert_eq!(php(look_with(&any, &[])), (json!(false), Value::Null));
        assert_eq!(php(look_with(&any, &["8.4.9"])), (json!(true), Value::Null));
        let new = [("composer.json", r#"{"require":{"php":"^8.5"}}"#), ("index.php", "")];
        assert_eq!(php(look_with(&new, &["8.4.9"])), (json!(false), json!("8.5.1")), "named, or 8.4 would be used");
        let odd = [("composer.json", r#"{"require":{"php":"^5.6"}}"#), ("index.php", "")];
        assert_eq!(php(look_with(&odd, &["8.4.9"])), (json!(true), Value::Null), "nothing to offer");
    }

    #[test]
    fn a_remote_or_sqlite_database_installs_none() {
        assert_eq!(ids(&look(&[("artisan", ""), ("composer.json", COMPOSER), (".env", "DB_CONNECTION=mysql\nDB_HOST=db.example.com\nDB_DATABASE=a\n")])), ["php", "composer"]);
        assert_eq!(ids(&look(&[("artisan", ""), ("composer.json", COMPOSER), (".env", "DB_CONNECTION=sqlite\n")])), ["php", "composer"]);
    }

    #[test]
    fn other_projects() {
        assert_eq!(ids(&look(&[("wp-config.php", "<?php define('DB_NAME','wp'); define('DB_HOST','localhost');")])), ["php", "mysql"]);
        assert_eq!(ids(&look(&[("package.json", "{}"), ("vite.config.ts", "")])), ["nodejs"]);
        assert_eq!(ids(&look(&[("manage.py", ""), ("requirements.txt", "")])), ["python"]);
        assert_eq!(ids(&look(&[("go.mod", "")])), ["go"]);
        assert_eq!(ids(&look(&[("index.html", "")])), Vec::<&str>::new());
        assert_eq!(look(&[])["empty"], true);
        assert_eq!(look(&[("index.html", "")])["page"], true);
        assert_eq!(look(&[("go.mod", "")])["page"], false, "nothing the web server can show");
        assert_eq!(look(&[("photo.jpg", ""), ("notes/a.txt", "")])["page"], false);
    }
}
