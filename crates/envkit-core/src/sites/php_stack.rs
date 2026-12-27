//! A site's PHP "stack" and Node stack, finer than its framework (Electron's
//! src/engine/php-stack.ts and node-stack.ts, models in shared/php-stack.ts / node-stack.ts).
//! Informational only, derived from the folder on every status: the Sites page shows
//! "CodeIgniter 4" or "NestJS", filters by it, and warns when the project's composer.json
//! `require.php` isn't met by the site's PHP. Never fails: an unreadable file gives less detail.

use std::path::Path;

use serde_json::{json, Map, Value};

fn exists(root: &Path, names: &[&str]) -> bool {
    names.iter().any(|n| root.join(n).exists())
}

fn read_json(path: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    v.is_object().then_some(v)
}

/// Leading major from a composer constraint: "^4.5" → "4", ">=3.1 <4" → "3".
fn major(constraint: Option<&str>) -> Option<String> {
    let c = constraint?;
    let start = c.find(|ch: char| ch.is_ascii_digit())?;
    Some(c[start..].chars().take_while(char::is_ascii_digit).collect())
}

fn label(id: &str) -> &'static str {
    match id {
        "codeigniter" => "CodeIgniter",
        "symfony" => "Symfony",
        "cakephp" => "CakePHP",
        "yii" => "Yii",
        "drupal" => "Drupal",
        "joomla" => "Joomla",
        "processwire" => "ProcessWire",
        "slim" => "Slim",
        "laravel" => "Laravel",
        "statamic" => "Statamic",
        "wordpress" => "WordPress",
        "bedrock" => "Bedrock",
        "flarum" => "Flarum",
        "phpbb" => "phpBB",
        "php" => "PHP",
        _ => "Static",
    }
}

fn info(id: &str, version: Option<String>, php_req: Option<&str>) -> Value {
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    m.insert("label".into(), json!(match &version {
        Some(v) => format!("{} {v}", label(id)),
        None => label(id).to_string(),
    }));
    if let Some(v) = version {
        m.insert("version".into(), json!(v));
    }
    if let Some(r) = php_req {
        m.insert("phpRequirement".into(), json!(r));
    }
    Value::Object(m)
}

/// `const versionMajor = 3;` in wire/core/ProcessWire.php, when readable.
fn processwire_major(root: &Path) -> Option<String> {
    let src = std::fs::read_to_string(root.join("wire").join("core").join("ProcessWire.php")).ok()?;
    let at = src.find("versionMajor")?;
    let rest = src[at + "versionMajor".len()..].trim_start().strip_prefix('=')?.trim_start();
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!digits.is_empty()).then_some(digits)
}

/// Electron's detectPhpStack: composer packages win (they carry the version); file markers cover
/// apps installed without composer.
pub fn detect_php_stack(root: &Path) -> Value {
    let composer = read_json(&root.join("composer.json"));
    let req = composer.as_ref().and_then(|c| c.get("require")).and_then(Value::as_object);
    let pkg = |name: &str| req.and_then(|r| r.get(name)).and_then(Value::as_str);
    let php_req = pkg("php").map(str::trim).filter(|s| !s.is_empty());

    if crate::sites::framework::is_bedrock_project(root) {
        return info("bedrock", None, php_req);
    }
    if let Some(c) = pkg("codeigniter4/framework") {
        return info("codeigniter", major(Some(c)), php_req);
    }
    if pkg("codeigniter/framework").is_some() {
        return info("codeigniter", Some("3".into()), php_req);
    }
    // Statamic requires laravel/framework too: checked first.
    for (package, id) in [("statamic/cms", "statamic"), ("laravel/framework", "laravel"), ("symfony/framework-bundle", "symfony"), ("cakephp/cakephp", "cakephp")] {
        if let Some(c) = pkg(package) {
            return info(id, major(Some(c)), php_req);
        }
    }
    if let Some(c) = pkg("flarum/core") {
        return info("flarum", major(Some(c)), php_req);
    }
    // A phpBB release ships its composer.json without phpBB itself in `require`.
    if crate::sites::forums::is_phpbb(root) {
        return info("phpbb", crate::sites::forums::phpbb_version(root).and_then(|v| v.split('.').next().map(str::to_string)), php_req);
    }
    if pkg("yiisoft/yii2").is_some() {
        return info("yii", Some("2".into()), php_req);
    }
    if let Some(c) = pkg("yiisoft/yii") {
        return info("yii", major(Some(c)), php_req);
    }
    if let Some(c) = pkg("drupal/core").or_else(|| pkg("drupal/core-recommended")) {
        return info("drupal", major(Some(c)), php_req);
    }
    if let Some(c) = pkg("joomla/cms").or_else(|| pkg("joomla/framework")) {
        return info("joomla", major(Some(c)), php_req);
    }
    for (package, id) in [("processwire/processwire", "processwire"), ("slim/slim", "slim")] {
        if let Some(c) = pkg(package) {
            return info(id, major(Some(c)), php_req);
        }
    }

    if exists(root, &["artisan"]) {
        return info("laravel", None, php_req);
    }
    if exists(root, &["wp-config.php", "wp-config-sample.php"]) && exists(root, &["wp-includes"]) {
        return info("wordpress", None, php_req);
    }
    if exists(root, &["spark"]) && (root.join("app").join("Config").exists() || root.join("public").join("index.php").exists()) {
        return info("codeigniter", Some("4".into()), php_req);
    }
    if root.join("system").join("CodeIgniter.php").exists() && exists(root, &["application"]) {
        return info("codeigniter", Some("3".into()), php_req);
    }
    if root.join("bin").join("console").exists() && exists(root, &["symfony.lock", "config/bundles.php"]) {
        return info("symfony", None, php_req);
    }
    if root.join("bin").join("cake").exists() || (root.join("config").join("app.php").exists() && exists(root, &["src/Application.php"])) {
        return info("cakephp", None, php_req);
    }
    if exists(root, &["yii"]) && exists(root, &["config/web.php"]) {
        return info("yii", Some("2".into()), php_req);
    }
    if exists(root, &["core/lib/Drupal.php", "web/core/lib/Drupal.php"]) {
        return info("drupal", None, php_req);
    }
    if exists(root, &["administrator/index.php"]) && exists(root, &["libraries/src"]) {
        return info("joomla", None, php_req);
    }
    if root.join("wire").join("core").join("ProcessWire.php").exists() && exists(root, &["index.php"]) {
        return info("processwire", processwire_major(root), php_req);
    }
    if composer.is_some() || exists(root, &["index.php"]) || root.join("public").join("index.php").exists() {
        return info("php", None, php_req);
    }
    info("static", None, None)
}

/// Electron's detectNodeStack: NestJS from package.json (dependencies or devDependencies).
pub fn detect_node_stack(root: &Path) -> Option<Value> {
    let pkg = read_json(&root.join("package.json"))?;
    let has = |name: &str| ["dependencies", "devDependencies"].iter().any(|k| pkg.get(*k).and_then(Value::as_object).is_some_and(|d| d.contains_key(name)));
    has("@nestjs/core").then(|| json!({ "id": "nestjs", "label": "NestJS" }))
}

fn has_php_file(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|d| d.flatten().take(500).any(|e| Path::new(&e.file_name()).extension().is_some_and(|x| x.eq_ignore_ascii_case("php"))))
}

/// The `stack` / `nodeStack` pair a site gets (Electron's registeredToSite): no PHP stack for a
/// Node or proxy site, a Node stack only for a plain `node` one. `served` is the folder the web
/// server opens: a project whose PHP is only there (htdocs, web) is a PHP one all the same.
pub fn site_stacks(framework: &str, root: &Path, served: &Path) -> (Value, Value) {
    let node_like = crate::sites::framework::NODE_FRAMEWORKS.contains(&framework) || framework == "proxy";
    let stack = if node_like { Value::Null } else { detect_php_stack(root) };
    let stack = if stack["id"] == "static" && (has_php_file(served) || has_php_file(root)) { info("php", None, None) } else { stack };
    let node = if framework == "node" { detect_node_stack(root).unwrap_or(Value::Null) } else { Value::Null };
    (stack, node)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn php_only_in_the_served_folder_is_still_php() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        let web = d.join("htdocs");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("index.html"), "").unwrap();
        assert_eq!(site_stacks("generic", d, &web).0["id"], "static");
        std::fs::write(web.join("contact.php"), "").unwrap();
        assert_eq!(site_stacks("generic", d, &web).0["id"], "php");
        assert_eq!(site_stacks("node", d, &web).0, Value::Null);
    }

    #[test]
    fn composer_frameworks_carry_major_and_php_requirement() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::write(d.join("composer.json"), r#"{"require":{"php":"^8.1","codeigniter4/framework":"^4.5"}}"#).unwrap();
        assert_eq!(detect_php_stack(d), json!({ "id": "codeigniter", "label": "CodeIgniter 4", "version": "4", "phpRequirement": "^8.1" }));
        std::fs::write(d.join("composer.json"), r#"{"require":{"laravel/framework":"^11.0","statamic/cms":"^5.0"}}"#).unwrap();
        assert_eq!(detect_php_stack(d)["label"], "Statamic 5");
        let f = tmp.path().join("f");
        std::fs::create_dir(&f).unwrap();
        std::fs::write(f.join("composer.json"), r#"{"require":{"flarum/core":"^2.0.0","php":"^8.3"}}"#).unwrap();
        assert_eq!(detect_php_stack(&f)["label"], "Flarum 2");
        let b = tmp.path().join("b");
        std::fs::create_dir(&b).unwrap();
        std::fs::create_dir_all(b.join("includes")).unwrap();
        std::fs::write(b.join("viewtopic.php"), "<?php").unwrap();
        std::fs::write(b.join("includes/constants.php"), "<?php @define('PHPBB_VERSION', '3.3.19');").unwrap();
        assert_eq!(detect_php_stack(&b)["label"], "phpBB 3");
        std::fs::write(d.join("composer.json"), r#"{"require":{"symfony/framework-bundle":">=7.1 <8"}}"#).unwrap();
        assert_eq!(detect_php_stack(d)["label"], "Symfony 7");
    }

    #[test]
    fn file_markers_plain_php_and_static() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        assert_eq!(detect_php_stack(d), json!({ "id": "static", "label": "Static" }));
        std::fs::write(d.join("index.php"), "<?php").unwrap();
        assert_eq!(detect_php_stack(d), json!({ "id": "php", "label": "PHP" }));
        std::fs::create_dir_all(d.join("wire/core")).unwrap();
        std::fs::write(d.join("wire/core/ProcessWire.php"), "class ProcessWire { const versionMajor = 3; }").unwrap();
        assert_eq!(detect_php_stack(d)["label"], "ProcessWire 3");
        std::fs::write(d.join("artisan"), "").unwrap();
        assert_eq!(detect_php_stack(d)["id"], "laravel");
    }

    #[test]
    fn node_stack_and_site_pairs() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        std::fs::write(d.join("package.json"), r#"{"devDependencies":{"@nestjs/core":"^10"}}"#).unwrap();
        assert_eq!(site_stacks("node", d, d), (Value::Null, json!({ "id": "nestjs", "label": "NestJS" })));
        assert_eq!(site_stacks("vite", d, d), (Value::Null, Value::Null));
        assert_eq!(site_stacks("generic", d, d).0["id"], "static");
    }
}
