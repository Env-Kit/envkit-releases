//! Get a linked project's JavaScript side running (the first-run wizard's "I have a project on
//! this computer"): packages, then the dev server or a Laravel app's front-end build.

use std::path::Path;

use serde_json::{json, Value};

use super::Engine;
use crate::sites::site_scripts::{read_package_scripts, render_script_command, resolve_script_tool};
use crate::services::supervisor::State;

/// Frameworks EnvKit shows through their own dev server.
const DEV_SERVER: &[&str] = &["nextjs", "nuxtjs", "vite", "angular", "node"];

/// What `node_prepare` has to do in an app folder.
#[derive(Debug, PartialEq, Default)]
struct Steps {
    install: bool,
    build: bool,
    serve: bool,
}

fn steps(framework: &str, app: &Path) -> Steps {
    let scripts = read_package_scripts(app);
    if !scripts.exists {
        return Steps::default();
    }
    let install = crate::sites::doctor::node_modules_missing(app);
    if DEV_SERVER.contains(&framework) {
        return Steps { install, build: false, serve: true };
    }
    // `@vite` in a page throws without a manifest, so a fresh clone answers 500 until it is built.
    let vite = ["vite.config.js", "vite.config.ts", "vite.config.mjs"].iter().any(|f| app.join(f).is_file());
    let public = app.join("public");
    let built = public.join("build").join("manifest.json").is_file() || public.join("hot").is_file();
    let build = framework == "laravel" && vite && !built && scripts.scripts.iter().any(|(n, _)| n == "build");
    Steps { install: install && build, build, serve: false }
}

impl Engine {
    /// `sites.prepareNode`: install the project's packages with its own package manager when
    /// node_modules is missing, then start its dev server (a Laravel app: build its Vite assets).
    /// Only from the user's click: it runs the project's code.
    pub async fn node_prepare(&self, name: &str) -> Result<Value, String> {
        let site = self.site_record(name)?;
        let framework = site.framework();
        let app = crate::sites::framework::site_app_dir(&framework, &site.root, crate::sites::framework::subfolder_laravel_docroot(&site.root).as_deref());
        let todo = steps(&framework, &app);
        if todo.install {
            self.package_step(&site, &app, None).await?;
        }
        if todo.build {
            self.package_step(&site, &app, Some("build")).await?;
        }
        if todo.serve {
            self.say("Starting the dev server…");
            let mut patch = serde_json::Map::from_iter([("enabled".to_string(), json!(true))]);
            // Another program can have taken the site's port since it was given one.
            let running = self.supervisor.status(&super::dev_unit(name)).is_some_and(|s| s.state == State::Running);
            if !running && site.dev_server_port().is_some_and(crate::base::process::port_in_use) {
                patch.insert("port".into(), json!(self.free_dev_port_for(name, true)?));
            }
            self.set_dev_server_patch(name, &patch).await?;
            // Started is not the same as listening: a missing script or a crash ends here.
            let status = self.supervisor.status(&super::dev_unit(name));
            if !status.as_ref().is_some_and(|s| s.state == State::Running) {
                let why = status.and_then(|s| s.reason).filter(|r| !r.trim().is_empty());
                return Err(format!("The dev server didn't start{}", why.map(|w| format!(": {w}")).unwrap_or_else(|| ". Open the site's log for details.".into())));
            }
            self.emit_sites();
        }
        Ok(json!({ "sites": self.sites_json(&self.config.get()), "installed": todo.install, "built": todo.build, "serving": todo.serve }))
    }

    /// `<pm> install`, or `<pm> run <script>`, streamed as create progress.
    async fn package_step(&self, site: &crate::settings::config::Site, app: &Path, script: Option<&str>) -> Result<(), String> {
        let node = crate::sites::node_pin::site_dir(&self.data, app);
        let tool = resolve_script_tool(app, node.as_deref());
        let shown = render_script_command(&tool, script, false);
        self.say(&format!("{shown}…"));
        let (program, args) = crate::base::process::shell_program(&render_script_command(&tool, script, cfg!(windows)));
        let mut cmd = crate::base::process::command(program);
        crate::base::process::set_args(&mut cmd, &args);
        let path = std::env::join_paths(node.into_iter().chain(tool.bin_dir.clone()).chain(crate::base::user_path::dirs())).map_err(|e| e.to_string())?;
        cmd.current_dir(app).envs(crate::sites::command_env::vars(site)).env("PATH", path).env("COREPACK_ENABLE_DOWNLOAD_PROMPT", "0");
        self.stream_step("npm", cmd, &shown).await.map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(framework: &str, files: &[(&str, &str)]) -> Steps {
        let d = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let p = d.path().join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        steps(framework, d.path())
    }

    const EXPRESS: (&str, &str) = ("package.json", r#"{"scripts":{"dev":"node s.js"},"dependencies":{"express":"5"}}"#);
    const VITE: (&str, &str) = ("package.json", r#"{"scripts":{"build":"vite build"},"devDependencies":{"vite":"7"}}"#);

    #[test]
    fn a_node_project_installs_once_and_serves() {
        assert_eq!(look("node", &[EXPRESS]), Steps { install: true, build: false, serve: true });
        assert_eq!(look("node", &[EXPRESS, ("node_modules/x/a.js", "")]), Steps { install: false, build: false, serve: true });
    }

    #[test]
    fn a_laravel_project_builds_its_assets_only_when_it_has_none() {
        let conf = ("vite.config.js", "");
        assert_eq!(look("laravel", &[VITE, conf]), Steps { install: true, build: true, serve: false });
        assert_eq!(look("laravel", &[VITE, conf, ("public/build/manifest.json", "{}")]), Steps::default(), "assets are there: nothing to install for");
        assert_eq!(look("laravel", &[VITE]), Steps::default(), "no Vite");
        assert_eq!(look("laravel", &[("composer.json", "{}")]), Steps::default());
    }

    #[test]
    fn other_php_projects_are_left_alone() {
        assert_eq!(look("wordpress", &[VITE, ("vite.config.js", "")]), Steps::default());
    }
}
