//! PATH-only runtimes (Electron's runtime-tools.ts): Go, Bun, Deno, Rust and Java as the
//! ServiceDetail panel shows them, their version probe and the Environment Path switch.
//! This build doesn't install them: an install is what config.toml (`services.<id>.binary`,
//! `installed_version`) and the services manifest record say, as Electron writes them.

use serde_json::{json, Value};

use crate::engine::Engine;
use crate::base::winpath::PathApi;

pub const IDS: [&str; 5] = ["go", "bun", "deno", "rust", "java"];

fn check(id: &str) -> Result<(), String> {
    if IDS.contains(&id) { Ok(()) } else { Err(format!("Unknown runtime tool: {id}")) }
}

/// runtimeToolVersionArgs: `go version` has no `--version`.
pub fn version_args(id: &str) -> &'static [&'static str] {
    if id == "go" { &["version"] } else { &["--version"] }
}

/// rustCargoBinary: cargo next to rustc.
pub fn cargo_binary(rustc: &str) -> String {
    let api = PathApi::native();
    let name = api.basename(rustc);
    let ext = name.rfind('.').filter(|i| *i > 0).map(|i| &name[i..]).unwrap_or("");
    api.join(&[&api.dirname(rustc), &format!("cargo{ext}")])
}

fn first_line(binary: &str, args: &[&str]) -> Result<String, String> {
    let mut cmd = crate::base::process::std_command(binary);
    cmd.args(args).stdin(std::process::Stdio::null());
    let out = cmd.output().map_err(|e| e.to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let text = text.trim();
    if !out.status.success() && text.is_empty() {
        return Err(format!("{binary} exited with {}", out.status));
    }
    Ok(text.lines().next().unwrap_or_default().to_string())
}

/// probeRuntimeToolVersion: the first line of `<binary> <version args>`; Rust adds cargo's.
pub fn probe(id: &str, binary: &str) -> Result<String, String> {
    if binary.is_empty() {
        return Err("not installed".into());
    }
    let first = first_line(binary, version_args(id))?;
    if id != "rust" {
        return Ok(first);
    }
    let cargo = first_line(&cargo_binary(binary), &["--version"])?;
    Ok(format!("{first}\n{cargo}"))
}

/// hasXcodeCommandLineTools (macOS): `xcode-select -p` answers with a folder.
fn has_xcode_clt() -> bool {
    if !cfg!(target_os = "macos") {
        return true;
    }
    crate::base::process::std_command("xcode-select").arg("-p").output().is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
}

impl Engine {
    /// runtimeToolInfo (+ withRuntimeToolHints).
    pub fn runtime_tool_info(&self, id: &str) -> Result<Value, String> {
        check(id)?;
        let binary = self.raw_binary(id);
        let record = crate::services::installer::manifest_record(&self.data, id);
        let candidate = format!("{id}:bin");
        let general = self.config.get().general;
        let selected = general.get("path_env_selected").and_then(Value::as_array).is_some_and(|a| a.iter().any(|v| v.as_str() == Some(&candidate)));
        let api = PathApi::native();
        let install_dir = record.as_ref().and_then(|r| r["path"].as_str().map(str::to_string)).unwrap_or_else(|| if binary.is_empty() { String::new() } else { api.dirname(&api.dirname(&binary)) });
        let version = record
            .as_ref()
            .and_then(|r| r["version"].as_str().map(str::to_string))
            .or_else(|| self.config.raw_value(&["services", id, "installed_version"]).and_then(|v| v.as_str().map(str::to_string)))
            .unwrap_or_default();
        let installed = !binary.is_empty() || record.is_some();
        let mut info = json!({
            "id": id, "installed": installed, "binary": binary, "installDir": install_dir, "version": version,
            "pathCandidateId": candidate, "onPath": general.get("path_in_env") != Some(&Value::Bool(false)) && selected,
        });
        if id == "rust" && installed && !has_xcode_clt() {
            info["missing"] = json!("xcode-clt");
        }
        // What EnvKit's site terminals export as JAVA_HOME (the Settings tab shows it).
        if id == "java" && !binary.is_empty() {
            info["javaHome"] = json!(crate::services::runtimes::java_home(std::path::Path::new(&binary)));
        }
        Ok(info)
    }

    /// probeRuntimeTool.
    pub async fn runtime_tool_probe(&self, id: &str) -> Result<Value, String> {
        check(id)?;
        let (id, binary) = (id.to_string(), self.raw_binary(id));
        let line = tokio::task::spawn_blocking(move || probe(&id, &binary)).await.map_err(|e| e.to_string())??;
        Ok(json!(line))
    }

    /// setRuntimeToolOnPath: tick / untick `<id>:bin` (saveAppSettings, which resyncs PATH).
    pub async fn runtime_tool_set_on_path(self: &std::sync::Arc<Self>, id: &str, on: bool) -> Result<Value, String> {
        check(id)?;
        let candidate = format!("{id}:bin");
        self.config
            .update(|c| {
                let mut selected: Vec<String> = c.general.get("path_env_selected").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default();
                if !on {
                    selected.retain(|s| s != &candidate);
                } else if !selected.contains(&candidate) {
                    selected.push(candidate.clone());
                }
                c.general.insert("path_env_selected".into(), json!(selected));
                if on {
                    c.general.insert("path_in_env".into(), json!(true));
                }
                Ok(())
            })
            .map_err(|e| e.to_string())?;
        let _ = self.env_sync().await;
        self.runtime_tool_info(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_commands() {
        assert_eq!(version_args("go"), &["version"]);
        assert_eq!(version_args("deno"), &["--version"]);
        if cfg!(windows) {
            assert_eq!(cargo_binary(r"C:\r\bin\rustc.exe"), r"C:\r\bin\cargo.exe");
        } else {
            assert_eq!(cargo_binary("/r/bin/rustc"), "/r/bin/cargo");
        }
        assert_eq!(probe("go", "").unwrap_err(), "not installed");
        assert_eq!(check("zig").unwrap_err(), "Unknown runtime tool: zig");
    }
}
