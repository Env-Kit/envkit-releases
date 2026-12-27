//! List view preferences in `config.toml` `[general]` (Electron's `src/engine/view-prefs.ts`):
//! `hidden_sites` (site names), `hidden_services` (bundled service ids), `sites_sort` (the
//! Sites page order) and `sites_order` (the Custom order's site names). They change what the
//! app lists, never what runs. A key is written only when it says something: an empty list or the
//! default order ("name") removes it.

use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// The name lists, cleaned alike (`hidden_*` and the Custom order).
pub const HIDDEN_KEYS: &[&str] = &["hidden_sites", "hidden_services", "sites_order"];
pub const SITES_SORTS: &[&str] = &["name", "recent", "added", "running", "framework", "custom"];
/// The lists a removed site's name drops out of.
const SITE_LISTS: &[&str] = &["hidden_sites", "sites_order"];

/// A clean list (trimmed strings, no empties, no duplicates); anything but a list of strings
/// is refused with Electron's message.
pub fn clean_list(key: &str, v: &Value) -> Result<Vec<String>, String> {
    let bad = || format!("{key} must be a list of names.");
    let arr = v.as_array().ok_or_else(bad)?;
    let mut out: Vec<String> = Vec::new();
    for item in arr {
        let s = item.as_str().ok_or_else(bad)?.trim();
        if !s.is_empty() && !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    }
    Ok(out)
}

/// `general` (a settings.save patch) with the view keys normalized: an empty list or the default
/// order becomes null (which settings.save turns into "remove the key"); every other key is
/// passed through. Refuses a malformed list or an unknown order before anything is stored.
pub fn normalize(general: &Map<String, Value>) -> Result<Map<String, Value>, String> {
    let mut out = general.clone();
    for key in HIDDEN_KEYS {
        match general.get(*key) {
            None | Some(Value::Null) => {}
            Some(v) => {
                let list = clean_list(key, v)?;
                out.insert((*key).to_string(), if list.is_empty() { Value::Null } else { Value::from(list) });
            }
        }
    }
    match general.get("sites_sort") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) if s == "name" => {
            out.insert("sites_sort".into(), Value::Null);
        }
        Some(Value::String(s)) if SITES_SORTS.contains(&s.as_str()) => {}
        Some(_) => return Err(format!("sites_sort must be one of {}.", SITES_SORTS.join(", "))),
    }
    Ok(out)
}

/// Drops `name` from `[general] hidden_sites` and `sites_order` (the site was removed); a list
/// goes once it is empty (Electron's forgetHiddenSite).
pub fn forget_hidden_site(general: &mut BTreeMap<String, Value>, name: &str) {
    for key in SITE_LISTS {
        let Some(Value::Array(list)) = general.get_mut(*key) else { continue };
        list.retain(|v| v.as_str() != Some(name));
        if list.is_empty() {
            general.remove(*key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().cloned().unwrap()
    }

    #[test]
    fn cleans_lists_and_turns_empty_into_removal() {
        let n = normalize(&obj(json!({ "hidden_sites": ["blog", " blog", "", "shop"], "hidden_services": [], "start_minimized": true }))).unwrap();
        assert_eq!(n["hidden_sites"], json!(["blog", "shop"]));
        assert_eq!(n["hidden_services"], Value::Null);
        assert_eq!(n["start_minimized"], json!(true));
    }

    #[test]
    fn default_order_is_removed_unknown_refused() {
        assert_eq!(normalize(&obj(json!({ "sites_sort": "name" }))).unwrap()["sites_sort"], Value::Null);
        assert_eq!(normalize(&obj(json!({ "sites_sort": "recent" }))).unwrap()["sites_sort"], json!("recent"));
        assert!(normalize(&obj(json!({ "sites_sort": "size" }))).unwrap_err().contains("sites_sort"));
        assert!(normalize(&obj(json!({ "hidden_sites": "blog" }))).unwrap_err().contains("hidden_sites"));
        assert!(normalize(&obj(json!({ "hidden_sites": ["ok", 3] }))).unwrap_err().contains("hidden_sites"));
    }

    #[test]
    fn custom_order_is_a_clean_list() {
        let n = normalize(&obj(json!({ "sites_sort": "custom", "sites_order": ["shop", " shop", "blog", ""] }))).unwrap();
        assert_eq!(n["sites_sort"], json!("custom"));
        assert_eq!(n["sites_order"], json!(["shop", "blog"]));
        assert_eq!(normalize(&obj(json!({ "sites_order": [] }))).unwrap()["sites_order"], Value::Null);
        assert!(normalize(&obj(json!({ "sites_order": "shop" }))).unwrap_err().contains("sites_order"));
    }

    #[test]
    fn forgets_a_removed_site_from_the_custom_order() {
        let mut g: BTreeMap<String, Value> = [("sites_order".to_string(), json!(["blog", "shop"])), ("hidden_sites".to_string(), json!(["shop"]))].into();
        forget_hidden_site(&mut g, "blog");
        assert_eq!(g["sites_order"], json!(["shop"]));
        forget_hidden_site(&mut g, "shop");
        assert!(g.is_empty(), "{g:?}");
    }

    #[test]
    fn forgets_a_removed_site() {
        let mut g: BTreeMap<String, Value> = [("hidden_sites".to_string(), json!(["blog", "shop"]))].into();
        forget_hidden_site(&mut g, "blog");
        assert_eq!(g["hidden_sites"], json!(["shop"]));
        forget_hidden_site(&mut g, "nope");
        forget_hidden_site(&mut g, "shop");
        assert!(!g.contains_key("hidden_sites"));
    }
}
