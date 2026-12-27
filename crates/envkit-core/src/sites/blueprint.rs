//! Project blueprints (Electron's engine/blueprints.ts + blueprints/registry.ts): a zip the user
//! keeps (a WordPress base theme, a Laravel skeleton, …) that becomes a new site in one step.
//! The registry is `<data>/blueprints.json` (`{ "blueprints": [...] }`, the zip referenced by
//! path, never copied); the pure parts — zip inspection, the wp-config / .env rewrites, the
//! WordPress URL update — live here, the creation flow in `Engine::create_site_from_blueprint`.

use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use crate::base::paths::DataDir;

pub fn registry_path(data: &DataDir) -> PathBuf {
    data.root().join("blueprints.json")
}

/// normalizeBlueprint: name and zipPath required; kind defaults to generic, createDatabase to
/// true; empty optional strings dropped. A missing id/createdAt is filled in (on read, as in
/// Electron, so an entry written by hand still lists).
/// The record's keys come out in Electron's order (id, name, zipPath, kind, createDatabase,
/// dbNameTemplate?, postCreate?, createdAt), so a rewritten registry is byte-identical.
fn normalize(raw: &Value) -> Option<Value> {
    let text = |k: &str| raw.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let (name, zip) = (text("name")?, text("zipPath")?);
    // isBlueprintKind is an exact match: " wordpress" is not a kind.
    let kind = raw.get("kind").and_then(Value::as_str).filter(|k| matches!(*k, "wordpress" | "laravel" | "generic")).unwrap_or("generic");
    let mut bp = serde_json::Map::new();
    bp.insert("id".into(), json!(text("id").unwrap_or_else(new_uuid)));
    bp.insert("name".into(), json!(name));
    bp.insert("zipPath".into(), json!(zip));
    bp.insert("kind".into(), json!(kind));
    bp.insert("createDatabase".into(), json!(raw.get("createDatabase") != Some(&Value::Bool(false))));
    for k in ["dbNameTemplate", "postCreate"] {
        if let Some(v) = text(k) {
            bp.insert(k.into(), json!(v));
        }
    }
    let created = raw.get("createdAt").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(now_iso);
    bp.insert("createdAt".into(), json!(created));
    Some(Value::Object(bp))
}

fn now_iso() -> String {
    crate::services::installer::iso_now()
}

/// crypto.randomUUID(): a version 4 UUID in lowercase hex.
pub fn new_uuid() -> String {
    let mut b = [0u8; 16];
    if ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut b).is_err() {
        // No OS randomness: fall back to the time-seeded ids the other registries use.
        for (i, chunk) in b.chunks_mut(4).enumerate() {
            let id = u32::from_str_radix(&crate::sites::queue_workers::new_id(), 16).unwrap_or(i as u32);
            chunk.copy_from_slice(&id.to_be_bytes());
        }
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let h: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &h[0..8], &h[8..12], &h[12..16], &h[16..20], &h[20..32])
}

/// writeBlueprints: `JSON.stringify({ blueprints }, null, 2)` (no trailing newline), atomically.
pub fn write(data: &DataDir, list: &[Value]) -> Result<(), String> {
    let path = registry_path(data);
    let text = serde_json::to_string_pretty(&json!({ "blueprints": list })).map_err(|e| e.to_string())?;
    crate::base::atomic::write_atomic(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// upsertBlueprint: insert, or update the record with the same id. The input's keys override
/// the stored ones (a key that is absent keeps its value; "" or null clears an optional one);
/// createdAt is kept from the stored record. Returns the saved record.
pub fn upsert(data: &DataDir, input: &Value) -> Result<Value, String> {
    let mut list = list_to_change(data)?;
    let id = input.get("id").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).unwrap_or_else(new_uuid);
    let existing = list.iter().find(|b| b["id"] == id.as_str()).cloned();
    let mut merged = match &existing {
        Some(Value::Object(m)) => m.clone(),
        _ => serde_json::Map::new(),
    };
    if let Some(m) = input.as_object() {
        for (k, v) in m {
            merged.insert(k.clone(), v.clone());
        }
    }
    merged.insert("id".into(), json!(id));
    let created = existing.as_ref().and_then(|e| e.get("createdAt")).filter(|v| !v.is_null()).or_else(|| input.get("createdAt").filter(|v| !v.is_null())).cloned().unwrap_or_else(|| json!(now_iso()));
    merged.insert("createdAt".into(), created);
    let bp = normalize(&Value::Object(merged)).ok_or_else(|| "Blueprint name and zip path are required".to_string())?;
    match list.iter().position(|b| b["id"] == id.as_str()) {
        Some(i) => list[i] = bp.clone(),
        None => list.push(bp.clone()),
    }
    write(data, &list)?;
    Ok(bp)
}

/// Electron's addBlueprint (an upsert: a known id updates that record).
pub fn add(data: &DataDir, input: &Value) -> Result<Value, String> {
    upsert(data, input)
}

/// `input.id` as Electron interpolates it: a missing id reads "undefined".
fn id_text(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// updateBlueprint: the id must name a saved blueprint.
pub fn update(data: &DataDir, input: &Value) -> Result<Value, String> {
    let id = id_text(input.get("id"));
    if get(data, &id).is_none() {
        return Err(format!("Blueprint not found: {id}"));
    }
    upsert(data, input)
}

/// deleteBlueprint: refused for an unknown id; the rest is rewritten as read (normalized).
pub fn remove(data: &DataDir, id: &str) -> Result<(), String> {
    if get(data, id).is_none() {
        return Err(format!("Blueprint not found: {id}"));
    }
    let rest: Vec<Value> = list_to_change(data)?.into_iter().filter(|b| b["id"] != id).collect();
    write(data, &rest)
}

/// readBlueprints: tolerant of a missing or corrupt file; `{blueprints: [...]}` or a bare list.
pub fn list(data: &DataDir) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(registry_path(data)) else { return vec![] };
    serde_json::from_str::<Value>(text.trim()).map(|v| records(&v)).unwrap_or_default()
}

/// The blueprints, to be changed and written back.
fn list_to_change(data: &DataDir) -> Result<Vec<Value>, String> {
    crate::base::atomic::read_json_to_change::<Value>(&registry_path(data)).map(|v| records(&v))
}

fn records(v: &Value) -> Vec<Value> {
    let items = match v {
        Value::Array(a) => a.clone(),
        other => other.get("blueprints").and_then(Value::as_array).cloned().unwrap_or_default(),
    };
    items.iter().filter_map(normalize).collect()
}

pub fn get(data: &DataDir, id: &str) -> Option<Value> {
    list(data).into_iter().find(|b| b["id"] == id)
}

// ---- zip inspection ----

pub fn normalize_entry(e: &str) -> String {
    let e = e.replace('\\', "/");
    e.strip_prefix('/').map(str::to_string).unwrap_or(e)
}

/// findSingleTopLevelFolder: every entry under one top folder (with content inside it).
pub fn single_top_folder(entries: &[String]) -> Option<String> {
    let list: Vec<String> = entries.iter().map(|e| normalize_entry(e).trim_end_matches('/').to_string()).filter(|e| !e.is_empty()).collect();
    let first = list.first()?.split('/').next()?.to_string();
    if list.iter().any(|e| e.split('/').next() != Some(first.as_str())) {
        return None;
    }
    list.iter().any(|e| e.starts_with(&format!("{first}/"))).then_some(first)
}

/// pathsRelativeToRoot.
pub fn relative(entries: &[String], strip: Option<&str>) -> Vec<String> {
    let list = entries.iter().map(|e| normalize_entry(e));
    match strip {
        None => list.collect(),
        Some(s) => {
            let prefix = format!("{s}/");
            list.filter_map(|e| if e == s { None } else { e.strip_prefix(&prefix).map(str::to_string) }).filter(|e| !e.is_empty()).collect()
        }
    }
}

/// detectBlueprintKind.
pub fn detect_kind(entries: &[String]) -> &'static str {
    let rel = relative(entries, single_top_folder(entries).as_deref());
    // Electron's regexes, segment for segment: a trailing slash (a directory entry) only counts
    // for wp-includes, and artisan / composer.json are matched case-sensitively.
    let last = |p: &str| p.rsplit('/').next().unwrap_or("").to_string();
    let wp = rel.iter().any(|p| {
        let l = p.to_lowercase();
        matches!(last(&l).as_str(), "wp-config.php" | "wp-config-sample.php") || l.split('/').any(|seg| seg == "wp-includes")
    });
    if wp {
        return "wordpress";
    }
    if rel.iter().any(|p| last(p) == "artisan") && rel.iter().any(|p| last(p) == "composer.json") {
        return "laravel";
    }
    "generic"
}

pub fn zip_entries(zip: &Path) -> Result<Vec<String>, String> {
    if !zip.is_file() {
        return Err(format!("Blueprint zip not found: {}", zip.display()));
    }
    let f = std::fs::File::open(zip).map_err(|e| e.to_string())?;
    let z = zip::ZipArchive::new(f).map_err(|e| format!("zip: {e}"))?;
    Ok(z.file_names().map(normalize_entry).collect())
}

/// inspectBlueprintZip.
pub fn inspect(zip: &Path) -> Result<Value, String> {
    let entries = zip_entries(zip)?;
    let strip = single_top_folder(&entries);
    let dump = relative(&entries, strip.as_deref()).iter().any(|p| {
        let l = p.to_lowercase();
        l.strip_prefix("db/").is_some_and(|f| !f.contains('/') && f.ends_with(".sql") && f.len() > 4)
    });
    Ok(json!({ "kind": detect_kind(&entries), "stripTopLevelFolder": strip, "hasSqlDump": dump }))
}

/// extractBlueprintZip: into a staging folder beside `target`, the single top folder (if any)
/// moved into place, staging removed whatever happens. `target` must not exist.
pub fn extract(zip: &Path, target: &Path, strip: Option<&str>) -> Result<(), String> {
    if target.exists() {
        return Err(format!("Folder already exists: {}", target.display()));
    }
    let staging = crate::sites::wordpress::staging_beside(target);
    let res = (|| {
        std::fs::create_dir_all(&staging).map_err(|e| format!("{}: {e}", staging.display()))?;
        let f = std::fs::File::open(zip).map_err(|e| e.to_string())?;
        let mut z = zip::ZipArchive::new(f).map_err(|e| format!("zip: {e}"))?;
        for i in 0..z.len() {
            let mut entry = z.by_index(i).map_err(|e| format!("zip: {e}"))?;
            let rel = entry.enclosed_name().ok_or_else(|| format!("archive entry {:?} points outside the project folder", entry.name()))?;
            let dest = staging.join(rel);
            if entry.is_dir() {
                std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
                continue;
            }
            if let Some(p) = dest.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            let mut out = std::fs::File::create(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            std::io::copy(&mut entry, &mut out).map_err(|e| format!("extract {}: {e}", dest.display()))?;
            #[cfg(unix)]
            if let Some(mode) = entry.unix_mode() {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(mode & 0o777));
            }
        }
        let source = match strip {
            Some(s) => {
                let inner = staging.join(s);
                if !inner.exists() {
                    return Err(format!("Blueprint zip was expected to contain a top-level \"{s}/\" folder."));
                }
                inner
            }
            None => staging.clone(),
        };
        if let Some(p) = target.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::rename(&source, target).map_err(|e| format!("{}: {e}", target.display()))
    })();
    let _ = std::fs::remove_dir_all(&staging);
    res
}

/// findBlueprintSqlDump: the first `db/*.sql` by name.
pub fn sql_dump(root: &Path) -> Option<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(root.join("db")).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sql"))).collect();
    files.sort();
    files.into_iter().next()
}

/// resolveBlueprintDbName: `{{name}}` (any case and spacing) → the site name, sanitized.
pub fn db_name_from_template(template: Option<&str>, site: &str) -> String {
    let t = template.unwrap_or("{{name}}");
    let raw = regex::Regex::new(r"(?i)\{\{\s*name\s*\}\}").map(|re| re.replace_all(t, regex::NoExpand(site.trim())).into_owned()).unwrap_or_else(|_| t.to_string());
    crate::sites::wordpress::sanitize_db_name(&raw)
}

pub struct DbSettings<'a> {
    pub name: &'a str,
    pub user: &'a str,
    pub password: &'a str,
    pub host: &'a str,
    pub port: u16,
}

/// upsertWpConfigDb: DB_NAME / DB_USER / DB_PASSWORD / DB_HOST replaced in place (salts and
/// every other define kept); a missing one is refused.
pub fn upsert_wp_config_db(content: &str, db: &DbSettings) -> Result<String, String> {
    let host = if db.port != 0 { format!("{}:{}", db.host, db.port) } else { db.host.to_string() };
    let mut out = content.to_string();
    for (key, value) in [("DB_NAME", db.name), ("DB_USER", db.user), ("DB_PASSWORD", db.password), ("DB_HOST", host.as_str())] {
        let re = regex::Regex::new(&format!(r#"(?i)define\(\s*['"]{key}['"]\s*,\s*(?:'(?:\\'|[^'])*'|"(?:\\"|[^"])*")\s*\)"#)).map_err(|e| e.to_string())?;
        if !re.is_match(&out) {
            return Err(format!("wp-config.php: could not find the {key} setting"));
        }
        let line = format!("define( '{key}', {} )", crate::sites::wordpress::php_single_quoted(value));
        out = re.replacen(&out, 1, regex::NoExpand(&line)).into_owned();
    }
    Ok(out)
}

/// Every salt still on WordPress's `put your unique phrase here` placeholder gets a fresh one
/// from `salt` (issue #261: a blueprint's wp-config-sample.php kept them); real salts are kept.
pub fn fill_placeholder_salts(content: &str, mut salt: impl FnMut() -> String) -> String {
    let Ok(re) = regex::Regex::new(r#"(?:'put your unique phrase here'|"put your unique phrase here")"#) else {
        return content.to_string();
    };
    re.replace_all(content, |_: &regex::Captures| crate::sites::wordpress::php_single_quoted(&salt())).into_owned()
}

/// writeWpConfigDb: from wp-config.php, else wp-config-sample.php (a stock WordPress zip);
/// placeholder salts are filled.
pub fn write_wp_config_db(root: &Path, db: &DbSettings) -> Result<(), String> {
    let target = root.join("wp-config.php");
    let source = if target.exists() { target.clone() } else { root.join("wp-config-sample.php") };
    let text = std::fs::read_to_string(&source).map_err(|_| format!("Not a WordPress folder (no wp-config.php or wp-config-sample.php): {}", root.display()))?;
    let rendered = fill_placeholder_salts(&upsert_wp_config_db(&text, db)?, crate::sites::wordpress::generate_salt);
    crate::base::atomic::write_atomic(&target, rendered.as_bytes()).map_err(|e| format!("{}: {e}", target.display()))
}

/// readWpTablePrefix.
pub fn wp_table_prefix(content: &str) -> String {
    regex::Regex::new(r#"\$table_prefix\s*=\s*['"]([^'"]*)['"]"#)
        .ok()
        .and_then(|re| re.captures(content).map(|c| c[1].to_string()))
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "wp_".into())
}

/// renderWpUrlUpdateSql: siteurl + home to the new URL.
pub fn wp_url_update_sql(prefix: &str, site_url: &str) -> String {
    format!("UPDATE `{prefix}options` SET option_value='{}' WHERE option_name IN ('siteurl','home');", site_url.replace('\'', "''"))
}

/// ensureLaravelEnv: `.env`, else a copy of `.env.example`.
pub fn ensure_laravel_env(root: &Path) -> Result<PathBuf, String> {
    let env = root.join(".env");
    if env.exists() {
        return Ok(env);
    }
    let example = root.join(".env.example");
    if !example.exists() {
        return Err(format!("Laravel blueprint has neither .env nor .env.example in {}", root.display()));
    }
    std::fs::copy(&example, &env).map_err(|e| format!("{}: {e}", env.display()))?;
    Ok(env)
}

/// The APP_KEY value of an .env (quotes removed), "" when there is none.
pub fn env_value(text: &str, key: &str) -> String {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("export ").unwrap_or(l.trim()).split_once('='))
        .filter(|(k, _)| k.trim() == key)
        .map(|(_, v)| v.trim().trim_matches('"').trim_matches('\'').to_string())
        .next_back()
        .unwrap_or_default()
}

/// upsertLaravelEnvForSite: APP_URL and the DB_* keys; true when APP_KEY is empty.
pub fn upsert_laravel_env(root: &Path, db: &DbSettings, app_url: &str) -> Result<bool, String> {
    let env = ensure_laravel_env(root)?;
    crate::base::env_file::upsert(
        &env,
        &[
            ("APP_URL", app_url.trim_end_matches('/').to_string()),
            ("DB_CONNECTION", "mysql".into()),
            ("DB_HOST", db.host.into()),
            ("DB_PORT", db.port.to_string()),
            ("DB_DATABASE", db.name.into()),
            ("DB_USERNAME", db.user.into()),
            ("DB_PASSWORD", db.password.into()),
        ],
    )?;
    let key = env_value(&std::fs::read_to_string(&env).unwrap_or_default(), "APP_KEY");
    Ok(key.is_empty() || key.trim_start_matches("base64:").trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn inspects_zip_entry_lists() {
        let wp = v(&["wordpress/", "wordpress/wp-config-sample.php", "wordpress/wp-includes/x.php", "wordpress/db/dump.sql"]);
        assert_eq!(single_top_folder(&wp).as_deref(), Some("wordpress"));
        assert_eq!(detect_kind(&wp), "wordpress");
        let lara = v(&["artisan", "composer.json", "public/index.php"]);
        assert_eq!((single_top_folder(&lara), detect_kind(&lara)), (None, "laravel"));
        assert_eq!(detect_kind(&v(&["index.php"])), "generic");
        assert_eq!(single_top_folder(&v(&["only"])), None, "a lone file is not a folder");
        assert_eq!(relative(&wp, Some("wordpress")), v(&["wp-config-sample.php", "wp-includes/x.php", "db/dump.sql"]));
    }

    #[test]
    fn rewrites_wp_config_and_names() {
        let src = "<?php\ndefine( 'DB_NAME', 'database_name_here' );\ndefine(\"DB_USER\", \"u\");\ndefine('DB_PASSWORD','p\\'q');\ndefine( 'DB_HOST', 'localhost' );\ndefine( 'AUTH_KEY', 'keep' );\n$table_prefix = 'shop_';\n";
        let out = upsert_wp_config_db(src, &DbSettings { name: "shop", user: "root", password: "", host: "127.0.0.1", port: 3307 }).unwrap_or_default();
        assert!(out.contains("define( 'DB_NAME', 'shop' )") && out.contains("define( 'DB_USER', 'root' )") && out.contains("define( 'DB_PASSWORD', '' )"), "{out}");
        assert!(out.contains("define( 'DB_HOST', '127.0.0.1:3307' )") && out.contains("'AUTH_KEY', 'keep'"), "{out}");
        assert_eq!(wp_table_prefix(&out), "shop_");
        assert_eq!(upsert_wp_config_db("<?php\n", &DbSettings { name: "a", user: "b", password: "", host: "h", port: 0 }).err().as_deref(), Some("wp-config.php: could not find the DB_NAME setting"));
        assert_eq!(wp_url_update_sql("wp_", "https://it's.test"), "UPDATE `wp_options` SET option_value='https://it''s.test' WHERE option_name IN ('siteurl','home');");
        assert_eq!(db_name_from_template(Some("bp_{{ NAME }}"), "My Shop"), "bp_my_shop");
        assert_eq!(db_name_from_template(None, "shop"), "shop");
        assert_eq!(env_value("APP_KEY=\nAPP_KEY=\"base64:abc\"\n", "APP_KEY"), "base64:abc");
    }

    fn tmp_data() -> (tempfile::TempDir, DataDir) {
        let t = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let d = DataDir::new(t.path());
        (t, d)
    }

    // Electron blueprints.test.ts: resolveBlueprintDbName.
    #[test]
    fn blueprints_db_name_template() {
        assert_eq!(db_name_from_template(Some("{{name}}"), "My Blog"), "my_blog");
        assert_eq!(db_name_from_template(Some("pfx_{{name}}"), "Shop"), "pfx_shop");
        assert_eq!(db_name_from_template(None, "x"), "x");
    }

    // Electron: "writes and reads blueprints atomically".
    #[test]
    fn blueprints_registry_round_trip() {
        let (_t, data) = tmp_data();
        let saved = upsert(&data, &json!({ "name": "Base WP", "zipPath": "/zips/base.zip", "kind": "wordpress", "createDatabase": true, "postCreate": "composer install" })).unwrap_or_default();
        let id = saved["id"].as_str().unwrap_or_default().to_string();
        assert!(!id.is_empty());
        assert_eq!(list(&data).len(), 1);
        assert_eq!((list(&data)[0]["name"].clone(), list(&data)[0]["postCreate"].clone()), (json!("Base WP"), json!("composer install")));
        upsert(&data, &json!({ "id": id, "name": "Base WP 2", "zipPath": "/zips/base.zip", "kind": "wordpress" })).unwrap_or_default();
        let after = list(&data);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0]["name"], "Base WP 2");
        // Absent keys keep the stored values; createdAt never changes on update.
        assert_eq!((after[0]["postCreate"].clone(), after[0]["createdAt"].clone()), (json!("composer install"), saved["createdAt"].clone()));
        // "" clears an optional value.
        let cleared = update(&data, &json!({ "id": id, "name": "Base WP 2", "zipPath": "/zips/base.zip", "postCreate": "" })).unwrap_or_default();
        assert!(cleared.get("postCreate").is_none(), "{cleared}");
        remove(&data, &id).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(list(&data), Vec::<Value>::new());
    }

    // Electron: "tolerates a missing or corrupt file".
    #[test]
    fn blueprints_registry_tolerates_missing_or_corrupt() {
        let (_t, data) = tmp_data();
        assert!(list(&data).is_empty());
        std::fs::write(registry_path(&data), "{not json").unwrap_or_default();
        assert!(list(&data).is_empty());
        write(&data, &[]).unwrap_or_else(|e| panic!("{e}"));
        assert!(list(&data).is_empty());
        assert_eq!(std::fs::read_to_string(registry_path(&data)).unwrap_or_default(), "{\n  \"blueprints\": []\n}");
        // A bare array is read too; entries without a name or zip are dropped.
        std::fs::write(registry_path(&data), r#"[{"name":"A","zipPath":"/a.zip","kind":" laravel","createDatabase":0},{"name":"","zipPath":"x"}]"#).unwrap_or_default();
        let l = list(&data);
        assert_eq!((l.len(), l[0]["kind"].clone(), l[0]["createDatabase"].clone()), (1, json!("generic"), json!(true)));
    }

    // The file is what Electron's JSON.stringify({ blueprints }, null, 2) writes.
    #[test]
    fn blueprints_registry_file_is_electrons_bytes() {
        let (_t, data) = tmp_data();
        let bp = add(&data, &json!({ "id": "a1", "name": " Shop ", "zipPath": "/z/shop.zip", "kind": "laravel", "createDatabase": false, "dbNameTemplate": "s_{{name}}", "postCreate": "npm i", "createdAt": "2026-11-01T00:00:00.000Z" })).unwrap_or_default();
        add(&data, &json!({ "id": "b2", "name": "Plain", "zipPath": "/z/p.zip", "createdAt": "2026-11-02T00:00:00.000Z" })).unwrap_or_default();
        let expected = "{\n  \"blueprints\": [\n    {\n      \"id\": \"a1\",\n      \"name\": \"Shop\",\n      \"zipPath\": \"/z/shop.zip\",\n      \"kind\": \"laravel\",\n      \"createDatabase\": false,\n      \"dbNameTemplate\": \"s_{{name}}\",\n      \"postCreate\": \"npm i\",\n      \"createdAt\": \"2026-11-01T00:00:00.000Z\"\n    },\n    {\n      \"id\": \"b2\",\n      \"name\": \"Plain\",\n      \"zipPath\": \"/z/p.zip\",\n      \"kind\": \"generic\",\n      \"createDatabase\": true,\n      \"createdAt\": \"2026-11-02T00:00:00.000Z\"\n    }\n  ]\n}";
        assert_eq!(std::fs::read_to_string(registry_path(&data)).unwrap_or_default(), expected);
        assert_eq!(serde_json::to_string(&bp).unwrap_or_default(), r#"{"id":"a1","name":"Shop","zipPath":"/z/shop.zip","kind":"laravel","createDatabase":false,"dbNameTemplate":"s_{{name}}","postCreate":"npm i","createdAt":"2026-11-01T00:00:00.000Z"}"#);
    }

    #[test]
    fn blueprints_registry_refusals_and_ids() {
        let (_t, data) = tmp_data();
        assert_eq!(add(&data, &json!({ "name": " ", "zipPath": "/z.zip" })).err().as_deref(), Some("Blueprint name and zip path are required"));
        assert_eq!(update(&data, &json!({ "id": "nope", "name": "a", "zipPath": "/z.zip" })).err().as_deref(), Some("Blueprint not found: nope"));
        assert_eq!(update(&data, &json!({ "name": "a", "zipPath": "/z.zip" })).err().as_deref(), Some("Blueprint not found: undefined"));
        assert_eq!(remove(&data, "nope").err().as_deref(), Some("Blueprint not found: nope"));
        let id = add(&data, &json!({ "name": "a", "zipPath": "/z.zip" })).unwrap_or_default()["id"].as_str().unwrap_or_default().to_string();
        // crypto.randomUUID shape: 8-4-4-4-12, version 4, RFC 4122 variant.
        let parts: Vec<&str> = id.split('-').collect();
        assert_eq!(parts.iter().map(|p| p.len()).collect::<Vec<_>>(), [8, 4, 4, 4, 12], "{id}");
        assert!(parts[2].starts_with('4') && matches!(&parts[3][..1], "8" | "9" | "a" | "b"), "{id}");
        assert_ne!(new_uuid(), new_uuid());
    }

    // Electron: "detects wordpress / laravel / generic and single top-level folder".
    #[test]
    fn blueprints_detection_matches_electron() {
        assert_eq!(single_top_folder(&v(&["wordpress/wp-config.php", "wordpress/wp-includes/x.php"])).as_deref(), Some("wordpress"));
        assert_eq!(single_top_folder(&v(&["wp-config.php", "wp-includes/x.php"])), None);
        assert_eq!(single_top_folder(&v(&["a/foo", "b/bar"])), None);
        assert_eq!(detect_kind(&v(&["myapp/wp-config.php", "myapp/wp-includes/version.php"])), "wordpress");
        assert_eq!(detect_kind(&v(&["wp-config-sample.php", "index.php"])), "wordpress");
        assert_eq!(detect_kind(&v(&["app/artisan", "app/composer.json", "app/app/Http/Kernel.php"])), "laravel");
        assert_eq!(detect_kind(&v(&["site/index.html", "site/css/app.css"])), "generic");
        // A directory named artisan is not the artisan file; ARTISAN is not artisan.
        assert_eq!(detect_kind(&v(&["artisan/", "artisan/x", "composer.json"])), "generic");
        assert_eq!(detect_kind(&v(&["ARTISAN", "composer.json"])), "generic");
        assert_eq!(detect_kind(&v(&["x/", "x/WP-Includes/"])), "wordpress");
        assert_eq!(relative(&v(&["pack/db/a.sql"]), Some("pack")), v(&["db/a.sql"]));
    }

    fn write_zip(path: &Path, files: &[(&str, &str)]) {
        use std::io::Write;
        let f = std::fs::File::create(path).unwrap_or_else(|e| panic!("{e}"));
        let mut w = zip::ZipWriter::new(f);
        for (name, body) in files {
            let opts = zip::write::SimpleFileOptions::default();
            if name.ends_with('/') {
                w.add_directory(name.trim_end_matches('/'), opts).unwrap_or_else(|e| panic!("{e}"));
            } else {
                w.start_file(*name, opts).unwrap_or_else(|e| panic!("{e}"));
                w.write_all(body.as_bytes()).unwrap_or_else(|e| panic!("{e}"));
            }
        }
        w.finish().unwrap_or_else(|e| panic!("{e}"));
    }

    // Electron: "inspectBlueprintZip reads a real zip" + the extract strip cases.
    #[test]
    fn blueprints_inspect_and_extract_real_zip() {
        let t = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let zip = t.path().join("bp.zip");
        write_zip(&zip, &[("theme/wp-config.php", "<?php"), ("theme/wp-includes/version.php", "<?php"), ("theme/db/seed.sql", "SELECT 1;")]);
        assert_eq!(inspect(&zip).unwrap_or_default(), json!({ "kind": "wordpress", "stripTopLevelFolder": "theme", "hasSqlDump": true }));
        let pack = t.path().join("pack.zip");
        write_zip(&pack, &[("pack/sql/dump.sql", "x"), ("pack/index.php", "<?php")]);
        assert_eq!(inspect(&pack).unwrap_or_default()["hasSqlDump"], false);
        assert_eq!(inspect(&t.path().join("none.zip")).err(), Some(format!("Blueprint zip not found: {}", t.path().join("none.zip").display())));

        let site = t.path().join("site.zip");
        write_zip(&site, &[("bundle/index.php", "<?php echo 1;"), ("bundle/readme.txt", "hi")]);
        let target = t.path().join("mysite");
        extract(&site, &target, Some("bundle")).unwrap_or_else(|e| panic!("{e}"));
        assert!(target.join("index.php").is_file() && !target.join("bundle").exists());
        assert_eq!(extract(&site, &target, Some("bundle")).err(), Some(format!("Folder already exists: {}", target.display())));
        let other = t.path().join("other.zip");
        write_zip(&other, &[("other/index.php", "<?php")]);
        assert_eq!(extract(&other, &t.path().join("x"), Some("bundle")).err().as_deref(), Some("Blueprint zip was expected to contain a top-level \"bundle/\" folder."));
        let leftovers = std::fs::read_dir(t.path()).map(|d| d.flatten().filter(|e| e.file_name().to_string_lossy().contains(".extract-")).count()).unwrap_or(1);
        assert_eq!(leftovers, 0);
    }

    // Issue #261: a blueprint's wp-config-sample.php kept WordPress's placeholder salts.
    #[test]
    fn blueprint_wp_config_fills_placeholder_salts() {
        let t = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let root = t.path();
        let sample = "<?php
define( 'DB_NAME', 'database_name_here' );
define( 'DB_USER', 'username_here' );
define( 'DB_PASSWORD', 'password_here' );
define( 'DB_HOST', 'localhost' );
define( 'AUTH_KEY',         'put your unique phrase here' );
define( 'SECURE_AUTH_KEY',  'put your unique phrase here' );
define( 'LOGGED_IN_KEY', \"put your unique phrase here\" );
define( 'NONCE_SALT', 'mine' );
$table_prefix = 'wp_';
";
        std::fs::write(root.join("wp-config-sample.php"), sample).unwrap_or_default();
        let db = DbSettings { name: "fresh", user: "root", password: "", host: "127.0.0.1", port: 3306 };
        write_wp_config_db(root, &db).unwrap_or_else(|e| panic!("{e}"));
        let out = std::fs::read_to_string(root.join("wp-config.php")).unwrap_or_default();
        assert!(!out.contains("put your unique phrase here") && out.contains("define( 'NONCE_SALT', 'mine' )"), "{out}");
        let salts: Vec<&str> = out.lines().filter(|l| l.contains("_KEY'")).collect();
        assert_eq!(salts.len(), 3, "{out}");
        assert!(salts[0] != salts[1] && salts.iter().all(|l| l.len() > 70), "{salts:?}");
        let mut n = 0;
        let filled = fill_placeholder_salts("define( 'AUTH_KEY', 'put your unique phrase here' );
define( 'NONCE_KEY', 'x' );
", || { n += 1; format!("s{n}'") });
        assert_eq!(filled, "define( 'AUTH_KEY', 's1\\'' );
define( 'NONCE_KEY', 'x' );
");
    }

    // Electron: writeWpConfigDb from the sample, .env upsert, password quoting.
    #[test]
    fn blueprints_wp_config_and_laravel_env_files() {
        let t = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let root = t.path();
        let sample = "<?php\ndefine( 'DB_NAME', 'old_db' );\ndefine( 'DB_USER', 'old_user' );\ndefine( 'DB_PASSWORD', 'old_pass' );\ndefine( 'DB_HOST', 'localhost' );\ndefine( 'AUTH_KEY', 'keep-this-salt' );\n$table_prefix = 'wp_';\n";
        let db = DbSettings { name: "fresh", user: "root", password: "", host: "127.0.0.1", port: 3306 };
        assert!(write_wp_config_db(root, &db).err().unwrap_or_default().starts_with("Not a WordPress folder"));
        std::fs::write(root.join("wp-config-sample.php"), sample).unwrap_or_default();
        write_wp_config_db(root, &db).unwrap_or_else(|e| panic!("{e}"));
        let out = std::fs::read_to_string(root.join("wp-config.php")).unwrap_or_default();
        assert!(out.contains("define( 'DB_NAME', 'fresh' )") && !out.contains("old_db") && root.join("wp-config-sample.php").is_file(), "{out}");
        assert!(out.contains("'AUTH_KEY', 'keep-this-salt'"), "a real salt is kept: {out}");
        let quoted = upsert_wp_config_db(sample, &DbSettings { name: "d", user: "u", password: "a'b", host: "127.0.0.1", port: 3306 }).unwrap_or_default();
        assert!(quoted.contains("define( 'DB_PASSWORD', 'a\\'b' )"), "{quoted}");

        std::fs::write(root.join(".env.example"), "APP_URL=http://localhost\nDB_DATABASE=laravel\nAPP_KEY=\n").unwrap_or_default();
        let empty_key = upsert_laravel_env(root, &DbSettings { name: "shop", user: "root", password: "", host: "127.0.0.1", port: 3306 }, "https://shop.test").unwrap_or(false);
        assert!(empty_key);
        let env = std::fs::read_to_string(root.join(".env")).unwrap_or_default();
        assert!(env.contains("APP_URL=\"https://shop.test\"") && env.contains("DB_DATABASE=\"shop\"") && env.contains("DB_HOST=\"127.0.0.1\""), "{env}");
    }

    #[test]
    fn unreadable_blueprints_file_is_kept_aside() {
        let d = tempfile::tempdir().unwrap();
        let data = DataDir::new(d.path());
        let file = registry_path(&data);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"{\"half\": [\"caf\xe9").unwrap();
        upsert(&data, &json!({ "name": "A", "zipPath": "/a.zip" })).unwrap();
        assert_eq!(crate::base::atomic::test_files::set_aside(&file).as_deref(), Some(b"{\"half\": [\"caf\xe9".as_slice()), "what was in it is kept");
    }
}
