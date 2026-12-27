//! User-extensible UI translations (Electron's main/user-locales.ts): `<data>/locales/` gets a
//! README and a full English `_template.json` on every setup, and every `<code>.json` a user drops
//! there is read back (files starting with `_` are ignored). A file overrides a built-in language
//! of the same code; a new code shows in the language picker.

use std::path::Path;

use serde_json::{json, Value};

const README: &str = r#"EnvKit language files
=====================

Drop a <code>.json file in this folder to add or override a UI language — e.g.
"fr.json" for French. EnvKit loads every *.json here at startup (files starting
with "_" are ignored) and shows them in the language picker.

Format (see _template.json for the full, current key list):

  {
    "_meta": { "label": "Français", "dir": "ltr" },   // "dir": "rtl" for right-to-left
    "translation": { ...same keys as _template.json, values translated... }
  }

- The filename (minus .json) is the language code.
- "_meta.label" is the name shown in the picker (in that language's own script).
- Keep the keys; translate only the values. Missing keys fall back to English.
- Keep placeholders like {{name}} and tags like <mono>…</mono> intact.

Copy _template.json to <code>.json, set _meta, translate, and restart EnvKit.
"#;

/// publishLocaleTemplates: the folder, the README (ours, always refreshed) and the template
/// (tracks the current key set). Best-effort: a read-only data folder just means no user locales.
pub fn publish(dir: &Path, en: &Value) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let _ = std::fs::write(dir.join("_README.md"), README);
    let template = json!({ "_meta": { "label": "Language name", "dir": "ltr" }, "translation": en });
    if let Ok(text) = serde_json::to_string_pretty(&template) {
        let _ = std::fs::write(dir.join("_template.json"), text);
    }
}

/// readUserLocales: every `<code>.json`, tolerant (a malformed file is skipped).
pub fn read(dir: &Path) -> Vec<Value> {
    let Ok(entries) = std::fs::read_dir(dir) else { return vec![] };
    let mut names: Vec<String> = entries.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    // readdir order is the file system's; sorted here so the picker order is stable.
    names.sort();
    let mut out = vec![];
    for file in names {
        if !file.to_lowercase().ends_with(".json") || file.starts_with('_') {
            continue;
        }
        let code = file[..file.len() - ".json".len()].trim();
        if code.is_empty() {
            continue;
        }
        let Some(raw) = std::fs::read_to_string(dir.join(&file)).ok().and_then(|t| serde_json::from_str::<Value>(t.trim_start_matches('\u{feff}')).ok()) else { continue };
        let translation = match raw.get("translation") {
            None | Some(Value::Null) => json!({}),
            Some(t) if t.is_object() || t.is_array() => t.clone(),
            Some(_) => continue,
        };
        let meta = raw.get("_meta");
        let dir_attr = if meta.and_then(|m| m.get("dir")).and_then(Value::as_str) == Some("rtl") { "rtl" } else { "ltr" };
        let label = match meta.and_then(|m| m.get("label")) {
            Some(Value::String(s)) if !s.is_empty() => s.clone(),
            Some(v @ (Value::Number(_) | Value::Bool(true))) => v.to_string(),
            _ => code.to_string(),
        };
        out.push(json!({ "code": code, "label": label, "dir": dir_attr, "translation": translation }));
    }
    out
}

/// setupUserLocales.
pub fn setup(dir: &Path, en: &Value) -> Value {
    publish(dir, en);
    json!(read(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publishes_and_reads_user_files() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("locales");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("fr.json"), r#"{"_meta":{"label":"Français"},"translation":{"nav":{"sites":"Sites"}}}"#).unwrap();
        std::fs::write(dir.join("ar.json"), r#"{"_meta":{"dir":"rtl"}}"#).unwrap();
        std::fs::write(dir.join("bad.json"), "{nope").unwrap();
        std::fs::write(dir.join("str.json"), r#"{"translation":"x"}"#).unwrap();
        std::fs::write(dir.join("notes.txt"), "x").unwrap();
        let got = setup(&dir, &json!({ "nav": { "sites": "Sites" } }));
        assert_eq!(got, json!([
            { "code": "ar", "label": "ar", "dir": "rtl", "translation": {} },
            { "code": "fr", "label": "Français", "dir": "ltr", "translation": { "nav": { "sites": "Sites" } } },
        ]));
        assert!(std::fs::read_to_string(dir.join("_README.md")).unwrap().starts_with("EnvKit language files"));
        let t: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("_template.json")).unwrap()).unwrap();
        assert_eq!(t, json!({ "_meta": { "label": "Language name", "dir": "ltr" }, "translation": { "nav": { "sites": "Sites" } } }));
    }
}
