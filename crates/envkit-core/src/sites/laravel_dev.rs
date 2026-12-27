//! "Laravel dev" (Electron's src/engine/site-processes/laravel-dev.ts): what Laravel's
//! `composer dev` runs, inside EnvKit instead of a terminal. The skeleton's script starts four
//! things through concurrently:
//!
//! - `php artisan serve`: skipped, EnvKit already serves the site at its .test URL.
//! - `php artisan queue:listen --tries=1 --timeout=0`: a queue worker in listen mode.
//! - `php artisan pail`: skipped, Site → Logs already tails laravel.log.
//! - `npm run dev`: a custom process running the package.json `dev` script.
//!
//! Turning it on only writes ordinary queue-worker and process rows, so every part stays
//! editable per site in Workers and Processes. Pure: the engine passes in what it read from disk.

use serde_json::{json, Value};

/// Stable ids of the rows this preset adds, so a second click never duplicates them.
pub const QUEUE_ID: &str = "dev-queue";
pub const VITE_ID: &str = "dev-vite";

#[derive(Debug, Clone)]
pub struct Inputs {
    /// package.json has a runnable `dev` script.
    pub has_dev_script: bool,
    /// The command that runs it with the site's package manager, e.g. `npm run dev`.
    pub vite_command: String,
}

fn enabled(row: &Value) -> bool {
    row.get("enabled").and_then(Value::as_bool) == Some(true)
}

fn id_of(row: &Value) -> &str {
    row.get("id").and_then(Value::as_str).unwrap_or("")
}

fn label_of(row: &Value) -> &str {
    row.get("label").and_then(Value::as_str).unwrap_or("")
}

/// A process that runs the site's `dev` script with any package manager (isViteDevProcess).
pub fn is_vite_dev_process(proc: &Value, vite_command: &str) -> bool {
    let cmd = proc.get("command").and_then(Value::as_str).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
    if cmd == vite_command.trim() {
        return true;
    }
    // ^(?:call )?(?:corepack )?(?:npm run|pnpm(?: run)?|yarn(?: run)?|bun run) dev$
    let mut rest = cmd.as_str();
    rest = rest.strip_prefix("call ").unwrap_or(rest);
    rest = rest.strip_prefix("corepack ").unwrap_or(rest);
    matches!(rest, "npm run dev" | "pnpm dev" | "pnpm run dev" | "yarn dev" | "yarn run dev" | "bun run dev")
}

/// laravelDevState: `{enabled, queue, vite, viteCommand}`, each part 'on' | 'off' | 'unavailable'.
pub fn state(queue_workers: &[Value], processes: &[Value], inputs: &Inputs) -> Value {
    let queue = if queue_workers.iter().any(enabled) { "on" } else { "off" };
    let vite = if !inputs.has_dev_script {
        "unavailable"
    } else if processes.iter().any(|p| enabled(p) && is_vite_dev_process(p, &inputs.vite_command)) {
        "on"
    } else {
        "off"
    };
    json!({ "enabled": queue == "on" && vite != "off", "queue": queue, "vite": vite, "viteCommand": inputs.vite_command })
}

fn free_label(taken: &[&str], wanted: &[&str]) -> String {
    let used: Vec<String> = taken.iter().map(|l| l.trim().to_lowercase()).collect();
    for label in wanted {
        if !used.contains(&label.to_lowercase()) {
            return (*label).to_string();
        }
    }
    let mut n = 2;
    loop {
        let label = format!("{} {n}", wanted[0]);
        if !used.contains(&label.to_lowercase()) {
            return label;
        }
        n += 1;
    }
}

fn with_enabled(row: &Value, on: bool) -> Value {
    let mut r = row.clone();
    r["enabled"] = json!(on);
    r
}

/// laravelDevPatch: the queue workers and processes after turning Laravel dev on or off.
///
/// On: an already enabled queue worker counts, else the preset's listen worker is added or
/// re-enabled; a process that already runs the `dev` script is re-enabled, else the preset's
/// Vite process is added. Off: the preset's worker and every process running the `dev` script
/// are disabled, never deleted; the user's own workers are left alone.
pub fn patch(queue_workers: &[Value], processes: &[Value], inputs: &Inputs, enable: bool) -> (Vec<Value>, Vec<Value>) {
    let mut workers = queue_workers.to_vec();
    let mut procs = processes.to_vec();

    if !enable {
        let workers = workers.iter().map(|w| if id_of(w) == QUEUE_ID { with_enabled(w, false) } else { w.clone() }).collect();
        let procs = procs.iter().map(|p| if enabled(p) && is_vite_dev_process(p, &inputs.vite_command) { with_enabled(p, false) } else { p.clone() }).collect();
        return (workers, procs);
    }

    if !workers.iter().any(enabled) {
        if let Some(i) = workers.iter().position(|w| id_of(w) == QUEUE_ID) {
            workers[i] = with_enabled(&workers[i], true);
        } else {
            let label = free_label(&workers.iter().map(label_of).collect::<Vec<_>>(), &["dev", "dev listener"]);
            workers.push(json!({ "id": QUEUE_ID, "label": label, "enabled": true, "mode": "listen", "tries": 1, "timeout": 0, "processes": 1 }));
        }
    }

    if inputs.has_dev_script && !procs.iter().any(|p| enabled(p) && is_vite_dev_process(p, &inputs.vite_command)) {
        let existing = procs.iter().position(|p| id_of(p) == VITE_ID).or_else(|| procs.iter().position(|p| is_vite_dev_process(p, &inputs.vite_command)));
        if let Some(i) = existing {
            procs[i] = with_enabled(&procs[i], true);
        } else {
            let label = free_label(&procs.iter().map(label_of).collect::<Vec<_>>(), &["Vite", "Vite (dev)"]);
            procs.push(json!({ "id": VITE_ID, "label": label, "enabled": true, "command": inputs.vite_command, "restart": "on-failure" }));
        }
    }

    (workers, procs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(has: bool) -> Inputs {
        Inputs { has_dev_script: has, vite_command: "npm run dev".into() }
    }

    #[test]
    fn vite_process_matches_any_package_manager() {
        for c in ["npm run dev", "call npm run dev", "corepack pnpm run dev", "pnpm dev", "yarn dev", "bun run dev", "  npm   run  dev "] {
            assert!(is_vite_dev_process(&json!({ "command": c }), "npm run dev"), "{c}");
        }
        for c in ["npm run build", "npm run dev:ssr", "php artisan serve"] {
            assert!(!is_vite_dev_process(&json!({ "command": c }), "npm run dev"), "{c}");
        }
        assert!(is_vite_dev_process(&json!({ "command": "npm exec --yes --package=pnpm@9 -- pnpm run dev" }), "npm exec --yes --package=pnpm@9 -- pnpm run dev"));
    }

    #[test]
    fn on_adds_the_preset_rows_once() {
        let (w, p) = patch(&[], &[], &inputs(true), true);
        assert_eq!(w, vec![json!({ "id": "dev-queue", "label": "dev", "enabled": true, "mode": "listen", "tries": 1, "timeout": 0, "processes": 1 })]);
        assert_eq!(p, vec![json!({ "id": "dev-vite", "label": "Vite", "enabled": true, "command": "npm run dev", "restart": "on-failure" })]);
        assert_eq!(state(&w, &p, &inputs(true)), json!({ "enabled": true, "queue": "on", "vite": "on", "viteCommand": "npm run dev" }));
        let (w2, p2) = patch(&w, &p, &inputs(true), true);
        assert_eq!((w2, p2), (w, p));
    }

    #[test]
    fn on_keeps_an_enabled_user_worker_and_picks_free_labels() {
        let mine = json!({ "id": "q1", "label": "dev", "enabled": true });
        let vite = json!({ "id": "p1", "label": "Vite", "enabled": true, "command": "npm run build" });
        let (w, p) = patch(std::slice::from_ref(&mine), std::slice::from_ref(&vite), &inputs(true), true);
        assert_eq!(w, vec![mine]);
        assert_eq!(p[1]["label"], "Vite (dev)");
    }

    #[test]
    fn off_disables_without_deleting_and_leaves_user_workers() {
        let mine = json!({ "id": "q1", "label": "emails", "enabled": true });
        let (w, p) = patch(std::slice::from_ref(&mine), &[], &inputs(true), true);
        let (w, p) = patch(&w, &p, &inputs(true), false);
        assert_eq!(w, vec![mine]);
        assert_eq!(p[0]["enabled"], false);
        assert_eq!(state(&w, &p, &inputs(true))["vite"], "off");
        // Back on re-enables the same rows.
        let (_, p) = patch(&w, &p, &inputs(true), true);
        assert_eq!(p.len(), 1);
        assert_eq!(p[0]["enabled"], true);
    }

    #[test]
    fn no_dev_script_means_vite_unavailable() {
        let (w, p) = patch(&[], &[], &inputs(false), true);
        assert!(p.is_empty());
        assert_eq!(state(&w, &p, &inputs(false)), json!({ "enabled": true, "queue": "on", "vite": "unavailable", "viteCommand": "npm run dev" }));
    }
}
