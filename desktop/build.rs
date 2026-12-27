//! Tells main.rs which name and app id the window is built with: `tauri.conf.json` (EnvKit Dev) with
//! the overlay in `TAURI_CONFIG` merged in, as tauri-codegen does (the Tauri CLI passes its --config
//! files that way). main.rs refuses to compile when they are not this build's (envkit-core identity.rs).

//! Writes the window's bridge script too: bridge/envkit-bridge.js, with the feature
//! `private-extensions` after the scripts of bridge/extensions-private (envkit-core extensions.rs).

/// The scripts in `dir` and its folders, by path.
fn scripts(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut found: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).collect();
    found.sort();
    found.into_iter().flat_map(|p| if p.is_dir() { scripts(&p) } else { vec![p] }).filter(|p| p.extension().is_some_and(|e| e == "js")).collect()
}

fn write_bridge() -> std::io::Result<()> {
    println!("cargo:rerun-if-changed=bridge");
    let private = if std::env::var_os("CARGO_FEATURE_PRIVATE_EXTENSIONS").is_some() { scripts("bridge/extensions-private".as_ref()) } else { vec![] };
    let mut all = String::new();
    for file in private.into_iter().chain(["bridge/envkit-bridge.js".into()]) {
        all.push_str(&std::fs::read_to_string(&file)?);
    }
    let out = std::env::var_os("OUT_DIR").ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::write(std::path::Path::new(&out).join("bridge.js"), all)
}

fn main() {
    if let Err(e) = write_bridge() {
        println!("cargo::error=the bridge script could not be written: {e}");
    }
    println!("cargo:rerun-if-env-changed=TAURI_CONFIG");
    println!("cargo:rerun-if-changed=tauri.conf.json");
    let parse = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
    let conf = parse(&std::fs::read_to_string("tauri.conf.json").unwrap_or_default());
    let overlay = parse(&std::env::var("TAURI_CONFIG").unwrap_or_default());
    for (key, var) in [("productName", "ENVKIT_CONF_NAME"), ("identifier", "ENVKIT_CONF_APP_ID")] {
        let value = overlay[key].as_str().or(conf[key].as_str()).unwrap_or_default();
        println!("cargo:rustc-env={var}={value}");
    }
    tauri_build::build()
}
