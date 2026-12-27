//! New Laravel projects (Electron's createLaravelProject in site-actions.ts and the .env
//! keys vite-env.ts writes at creation).

use std::path::Path;

/// safeProjectName: everything but letters, digits, `_`, `.` and `-` dropped.
pub fn safe_project_name(name: &str) -> String {
    name.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')).collect()
}

/// parseStarterKitPackage: `vendor/package` with an optional `:constraint`. Rejected, never
/// stripped: on Windows the value goes into a cmd.exe line.
pub fn parse_starter_kit(input: &str) -> Result<(String, Option<String>), String> {
    let t = input.trim();
    if t.is_empty() {
        return Err("Enter a starter kit package name (vendor/package).".into());
    }
    if t.chars().count() > 100 {
        return Err("Starter kit package name is too long.".into());
    }
    let invalid = || "Invalid starter kit — use a Packagist name like vendor/package (optionally vendor/package:^1.0).".to_string();
    let (pkg, version) = match t.split_once(':') {
        Some((p, v)) => (p, Some(v)),
        None => (t, None),
    };
    let part = |s: &str| {
        let mut c = s.chars();
        c.next().is_some_and(|f| f.is_ascii_alphanumeric()) && c.all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
    };
    match pkg.split_once('/') {
        Some((v, p)) if part(v) && part(p) => {}
        _ => return Err(invalid()),
    }
    let version = match version {
        None => None,
        Some(v) if !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric() || "^~><=*.@ -".contains(c)) => Some(v.trim().to_string()).filter(|v| !v.is_empty()),
        Some(_) => return Err(invalid()),
    };
    if version.as_deref().is_some_and(|v| v.starts_with('-')) {
        return Err("Invalid starter kit version constraint.".into());
    }
    Ok((pkg.to_string(), version))
}

/// `parse_starter_kit` plus what follows the folder in `composer create-project <kit> <dir> …`.
/// Starter kits, Laravel's own included, are rarely tagged: the newest tag of
/// laravel/vue-starter-kit and laravel/react-starter-kit is v1.0.x from February 2025, which
/// requires Laravel 12, while their main branch is on Laravel 13 (#250). With no constraint,
/// take the default branch the way `laravel new` does (`--stability=dev`); a constraint the
/// user typed (vendor/package:^1.0) is passed as given.
pub fn starter_kit_create_args(input: &str) -> Result<(String, Option<String>), String> {
    let (pkg, version) = parse_starter_kit(input)?;
    Ok((pkg, Some(version.unwrap_or_else(|| "--stability=dev".into()))))
}

/// One `dev` script line without the Pail pane: its quoted command and its `logs` name.
fn strip_pail_line(line: &str) -> String {
    let Some(at) = line.find("artisan pail") else { return line.to_string() };
    let mut out = line.to_string();
    if let (Some(open), Some(close)) = (line[..at].rfind('"'), line[at..].find('"').map(|i| at + i)) {
        let start = line[..open].trim_end().len();
        out = format!("{}{}", &line[..start], &line[close + 1..]);
    }
    if let Some(n) = out.find("--names=") {
        let from = n + "--names=".len();
        let end = out[from..].find(|c: char| c.is_whitespace() || c == '"').map_or(out.len(), |i| from + i);
        let names: Vec<&str> = out[from..end].split(',').collect();
        if let Some(i) = names.iter().position(|x| *x == "logs") {
            let kept: Vec<&str> = names.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, x)| *x).collect();
            out = format!("{}{}{}", &out[..from], kept.join(","), &out[end..]);
        }
    }
    out
}

/// stripPailFromComposerDev: Pail needs pcntl, which PHP on Windows lacks, so a fresh project's
/// `composer run dev` drops that pane. An unrecognized composer.json is left alone.
pub fn strip_pail(root: &Path) -> bool {
    let file = root.join("composer.json");
    let Ok(raw) = std::fs::read_to_string(&file) else { return false };
    let Ok(mut json) = serde_json::from_str::<serde_json::Value>(&raw) else { return false };
    let Some(dev) = json.pointer_mut("/scripts/dev") else { return false };
    let mut changed = false;
    let mut patch = |v: &mut serde_json::Value| {
        if let Some(line) = v.as_str().filter(|l| l.contains("artisan pail")) {
            let next = strip_pail_line(line);
            if next != line {
                changed = true;
                *v = next.into();
            }
        }
    };
    match dev {
        serde_json::Value::Array(lines) => lines.iter_mut().for_each(&mut patch),
        v @ serde_json::Value::String(_) => patch(v),
        _ => return false,
    }
    if !changed {
        return false;
    }
    // Laravel's composer.json: 4-space indent, trailing newline.
    let mut buf = vec![];
    let fmt = serde_json::ser::PrettyFormatter::with_indent(b"    ");
    let mut ser = serde_json::Serializer::with_formatter(&mut buf, fmt);
    if serde::Serialize::serialize(&json, &mut ser).is_err() {
        return false;
    }
    buf.push(b'\n');
    std::fs::write(&file, buf).is_ok()
}

/// applyViteDevServerCertEnv + applyLaravelAppUrl: laravel-vite-plugin serves Vite over HTTPS
/// with the site's cert, bound to APP_URL's host. Only when the project has a .env.
pub fn apply_env(root: &Path, app_url: &str, crt: &Path, key: &Path) -> Result<Vec<String>, String> {
    let env = root.join(".env");
    if !env.is_file() {
        return Ok(vec![]);
    }
    let slash = |p: &Path| p.to_string_lossy().replace('\\', "/");
    crate::base::env_file::upsert(
        &env,
        &[("VITE_DEV_SERVER_KEY", slash(key)), ("VITE_DEV_SERVER_CERT", slash(crt)), ("APP_URL", app_url.to_string())],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_kits_follow_electron() {
        assert_eq!(safe_project_name(" my shop!/x "), "myshopx");
        assert_eq!(parse_starter_kit(" laravel/react-starter-kit ").unwrap(), ("laravel/react-starter-kit".into(), None));
        assert_eq!(parse_starter_kit("vendor/pkg:^1.0").unwrap(), ("vendor/pkg".into(), Some("^1.0".into())));
        assert!(parse_starter_kit("").unwrap_err().contains("Enter a starter kit"));
        for bad in ["vendor", "-x/y", "a/b;rm", "a/b:&x", "a/b c"] {
            assert!(parse_starter_kit(bad).unwrap_err().starts_with("Invalid starter kit"), "{bad}");
        }
        assert_eq!(parse_starter_kit("a/b: -x").unwrap_err(), "Invalid starter kit version constraint.");
    }

    #[test]
    fn untagged_starter_kits_take_the_default_branch() {
        // #250: "When creating a new Laravel PHP project with the Vue or React starter set,
        // EnvKit is creating old Laravel 12 applications based on the releases of last year."
        for kit in ["laravel/vue-starter-kit", "laravel/react-starter-kit"] {
            assert_eq!(starter_kit_create_args(kit).unwrap(), (kit.to_string(), Some("--stability=dev".into())), "{kit}");
        }
        assert_eq!(starter_kit_create_args("vendor/pkg:^1.0").unwrap(), ("vendor/pkg".into(), Some("^1.0".into())));
        assert!(starter_kit_create_args("not a kit").unwrap_err().starts_with("Invalid starter kit"));
    }

    #[test]
    fn pail_leaves_the_dev_script() {
        let line = r##"npx concurrently -c "#93c5fd,#c4b5fd,#fb7185,#fdba74" "php artisan serve" "php artisan queue:listen --tries=1" "php artisan pail --timeout=0" "npm run dev" --names=server,queue,logs,vite --kill-others"##;
        assert_eq!(
            strip_pail_line(line),
            r##"npx concurrently -c "#93c5fd,#c4b5fd,#fb7185,#fdba74" "php artisan serve" "php artisan queue:listen --tries=1" "npm run dev" --names=server,queue,vite --kill-others"##
        );
        let d = std::env::temp_dir().join(format!("ek-pail-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("composer.json"), format!("{{\"name\":\"laravel/laravel\",\"scripts\":{{\"dev\":[\"Composer\\\\Config::disableProcessTimeout\",{}]}}}}", serde_json::to_string(line).unwrap())).unwrap();
        assert!(strip_pail(&d));
        let text = std::fs::read_to_string(d.join("composer.json")).unwrap();
        assert!(text.starts_with("{\n    \"name\": \"laravel/laravel\",") && text.ends_with("}\n") && !text.contains("pail"), "{text}");
        assert!(!strip_pail(&d), "nothing left to strip");
        let _ = std::fs::remove_dir_all(&d);
    }
}
