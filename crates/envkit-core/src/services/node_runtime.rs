//! Node.js: EnvKit's own (Electron's `nodejs` service, a runtime that is installed and never
//! started) and the scaffolds of a new Node project (createNodeProject in site-actions.ts).

use std::path::{Path, PathBuf};

use crate::base::paths::DataDir;

pub const FRAMEWORKS: [&str; 5] = ["nextjs", "nuxtjs", "vite", "angular", "node"];

fn exe(name: &str) -> String {
    if cfg!(windows) { format!("{name}.exe") } else { name.to_string() }
}

/// The folder holding `node` of EnvKit's active Node (`<version>/` on Windows, `<version>/bin`
/// elsewhere), when it is installed.
pub fn envkit_bin_dir(data: &DataDir) -> Option<PathBuf> {
    // The active version's folder as recorded: a Node the classic app installed outside this
    // data dir keeps working (its PATH entry, sites, the card), as for every other service.
    let root = crate::services::installer::active_dir(data, "nodejs")?;
    let dir = if cfg!(windows) { root } else { root.join("bin") };
    dir.join(exe("node")).is_file().then_some(dir)
}

/// The Node a new project and a site's dev server run on: EnvKit's own, else the first `node`
/// on PATH.
pub fn bin_dir(data: &DataDir) -> Option<PathBuf> {
    envkit_bin_dir(data).or_else(|| {
        crate::base::user_path::dirs().into_iter().find(|d| d.is_absolute() && d.join(exe("node")).is_file())
    })
}

/// PATH with `dir` first.
pub fn path_with(dir: Option<&Path>) -> std::ffi::OsString {
    let rest = crate::base::user_path::dirs();
    std::env::join_paths(dir.map(Path::to_path_buf).into_iter().chain(rest)).unwrap_or_default()
}

/// The scaffold commands (program, args, run in the project folder instead of the projects
/// folder) for a framework, as Electron runs them.
pub fn scaffold_steps(framework: &str, name: &str) -> Vec<(&'static str, Vec<String>, bool)> {
    let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    match framework {
        "nextjs" => vec![("npx", a(&["--yes", "create-next-app@latest", name, "--ts", "--eslint", "--tailwind", "--app", "--src-dir", "--no-turbopack", "--use-npm", "--import-alias", "@/*"]), false)],
        "nuxtjs" => vec![("npx", a(&["--yes", "nuxi@latest", "init", name, "--packageManager", "npm", "--no-gitInit"]), false)],
        "vite" => vec![("npm", a(&["create", "vite@latest", name, "--", "--template", "react-ts"]), false), ("npm", a(&["install"]), true)],
        "angular" => vec![("npx", a(&["--yes", "@angular/cli@latest", "new", name, "--defaults", "--skip-git"]), false)],
        _ => vec![("npm", a(&["init", "-y"]), true)],
    }
}

/// writeMinimalNodeServer: index.js on PORT/HOST and the dev/start scripts.
pub fn write_minimal_server(target: &Path, name: &str) -> Result<(), String> {
    let index = format!(
        "const http = require('http');\nconst port = process.env.PORT || 3000;\nconst host = process.env.HOST || '127.0.0.1';\nhttp\n  .createServer((_req, res) => {{\n    res.writeHead(200, {{ 'Content-Type': 'text/html; charset=utf-8' }});\n    res.end('<h1>{name}</h1><p>EnvKit Node app is running on port ' + port + '.</p>');\n  }})\n  .listen(port, host, () => console.log('listening on http://' + host + ':' + port));\n"
    );
    std::fs::write(target.join("index.js"), index).map_err(|e| e.to_string())?;
    let pkg = target.join("package.json");
    if let Ok(mut v) = std::fs::read_to_string(&pkg).map_err(|_| ()).and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|_| ())) {
        if !v["scripts"].is_object() {
            v["scripts"] = serde_json::json!({});
        }
        v["scripts"]["dev"] = "node index.js".into();
        v["scripts"]["start"] = "node index.js".into();
        if let Ok(text) = serde_json::to_string_pretty(&v) {
            let _ = std::fs::write(&pkg, format!("{text}\n"));
        }
    }
    Ok(())
}

/// The dev server command for a new project (buildDevServerSpawn): the framework's own dev
/// binary bound to 127.0.0.1 and the port, else the project's `dev` script.
pub fn dev_command(framework: &str, port: u16) -> String {
    match framework {
        "nextjs" => format!("node node_modules/next/dist/bin/next dev -H 127.0.0.1 -p {port}"),
        "nuxtjs" => format!("node node_modules/nuxt/bin/nuxt.mjs dev --host 127.0.0.1 --port {port}"),
        "vite" => format!("node node_modules/vite/bin/vite.js --host 127.0.0.1 --port {port} --strictPort"),
        "angular" => format!("node node_modules/@angular/cli/bin/ng.js serve --host 127.0.0.1 --port {port}"),
        // The port reaches the server as SERVER_PORT (engine.rs dev_server_prepare).
        "laravel-rust" | "laravel-go" => "laravel dev".into(),
        // Its port is added at start (hyde::serve_command).
        "hyde" => crate::sites::hyde::SERVE.into(),
        _ => "npm run dev".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaffolds_follow_electron() {
        assert_eq!(scaffold_steps("vite", "App").iter().map(|(p, a, inside)| format!("{p} {} {inside}", a.join(" "))).collect::<Vec<_>>(), ["npm create vite@latest App -- --template react-ts false", "npm install true"]);
        assert_eq!(scaffold_steps("node", "App")[0].1, ["init", "-y"]);
        assert_eq!(dev_command("vite", 3001), "node node_modules/vite/bin/vite.js --host 127.0.0.1 --port 3001 --strictPort");
        let d = std::env::temp_dir().join(format!("ek-node-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("package.json"), "{\"name\":\"app\",\"scripts\":{\"test\":\"x\"}}").unwrap();
        write_minimal_server(&d, "App").unwrap();
        let pkg: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("package.json")).unwrap()).unwrap();
        assert_eq!((pkg["scripts"]["dev"].as_str(), pkg["scripts"]["test"].as_str()), (Some("node index.js"), Some("x")));
        assert!(std::fs::read_to_string(d.join("index.js")).unwrap().contains("<h1>App</h1>"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
